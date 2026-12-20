//! Watch rooms: people on this server watching one movie or episode together, each from their own
//! sign-in to the same media server. A room lives in memory only. Its members' commands change
//! where it is, and each member's event stream tells them.

use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use futures::{stream, Stream};
use tokio::sync::broadcast::{self, error::RecvError};
use uuid::Uuid;

use crate::{
    data_models::watch_room_model::{
        NewWatchRoom, RoomCommand, RoomItem, RoomMember, RoomState, RoomView,
    },
    video_errors::WatchRoomError,
};
use bookserver_core::{
    db::Database,
    error_types::AppErrors,
    models::UserMetadata,
    routes::{
        email_codes::{code_of_length, normalize_code},
        rate_limit::{Pace, AUTH_PACE},
    },
};

pub const MAX_MEMBERS: usize = 10;

/// How long a room outlives its last open stream: long enough for an app to come back after a
/// dropped connection or a fresh sign-in.
pub const EMPTY_ROOM_LIFETIME: Duration = Duration::from_secs(60);

/// How long a wait holds the room for a member that isn't ready: one slow device mustn't stop the
/// others for good.
pub const READY_WAIT: Duration = Duration::from_secs(10);

/// How often waits and empty rooms are looked at, which is how late either can run out.
pub const TICK: Duration = Duration::from_secs(1);

/// The auth routes' ten a minute: a person mistyping a code has room, while 31⁸ codes stay out of
/// a guesser's reach.
pub const CODE_PACE: Pace = AUTH_PACE;

const CODE_LENGTH: usize = 8;

/// The events a stream can fall behind by before it is sent the whole room again.
const EVENTS_BUFFER: usize = 32;

/// Media servers' ids are 40 characters at most; the room keeps what it is sent in memory.
const MAX_ID_LENGTH: usize = 128;
const MAX_NAME_LENGTH: usize = 512;

/// When a change happens: `instant` for waits and lifetimes, `unix_ms` for the members' apps.
#[derive(Debug, Clone, Copy)]
pub struct Now {
    pub instant: Instant,
    pub unix_ms: u64,
}

impl Now {
    pub fn current() -> Self {
        let since_epoch = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        Now {
            // Tokio's clock is the system's, except in a test that pauses it.
            instant: tokio::time::Instant::now().into_std(),
            unix_ms: u64::try_from(since_epoch.as_millis()).unwrap_or(u64::MAX),
        }
    }
}

/// A signed-in user, by the name the room shows them under.
#[derive(Debug, Clone)]
pub struct Viewer {
    pub user_id: i64,
    pub username: String,
}

/// The signed-in user `user_id`, as a room shows them.
pub async fn viewer(db: Arc<Database>, user_id: i64) -> Result<Viewer, AppErrors> {
    let user = db
        .read(move |conn| {
            Ok(Database::get_entry_with_connection::<UserMetadata>(
                conn, user_id,
            )?)
        })
        .await?;
    Ok(Viewer {
        user_id,
        username: user.username,
    })
}

/// What a member's event stream sends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RoomEvent {
    State(RoomState),
    Members(Vec<RoomMember>),
    Ended,
}

#[derive(Debug, Clone)]
enum Broadcast {
    Event(RoomEvent),
    /// The user left, or went to another room: their streams of this one end.
    Left(i64),
}

/// The open rooms; clones share them.
#[derive(Clone, Default)]
pub struct WatchRooms(Arc<Mutex<Rooms>>);

#[derive(Default)]
struct Rooms {
    rooms: HashMap<String, Room>,
    by_code: HashMap<String, String>,
    by_user: HashMap<i64, String>,
    /// Per user, when their wrong codes are paid off, as `Pace` counts it.
    code_misses: HashMap<i64, Instant>,
    /// Numbers each membership, so a stream of an earlier one never counts against a later one.
    memberships: u64,
}

struct Room {
    code: String,
    server_id: String,
    server_name: String,
    state: RoomState,
    members: Vec<Member>,
    /// When the wait stops holding the room for the members not ready.
    wait_until: Option<Instant>,
    /// Since when no member has a stream open.
    empty_since: Option<Instant>,
    events: broadcast::Sender<Broadcast>,
}

struct Member {
    user_id: i64,
    username: String,
    membership: u64,
    ready: bool,
    streams: u32,
}

impl WatchRooms {
    pub fn new() -> Self {
        Self::default()
    }

    /// Starts a room on `new`'s item for `viewer`, who leaves any room they are in. It starts
    /// paused, for the others to join before anyone plays.
    pub fn start(
        &self,
        viewer: Viewer,
        new: NewWatchRoom,
        now: Now,
    ) -> Result<RoomView, AppErrors> {
        let fits = fits(&new.server_id, MAX_ID_LENGTH)
            && new.server_name.len() <= MAX_NAME_LENGTH
            && item_fits(&new.item);
        if !fits {
            return Err(AppErrors::InvalidRequest);
        }
        let mut rooms = self.lock();
        rooms.leave_any(viewer.user_id, now);
        let code = rooms.unused_code();
        let id = Uuid::new_v4().to_string();
        let membership = rooms.next_membership();
        let user_id = viewer.user_id;
        let room = Room {
            code: code.clone(),
            server_id: new.server_id,
            server_name: new.server_name,
            state: RoomState {
                item: new.item,
                playing: false,
                waiting: false,
                position_ms: new.position_ms,
                at_ms: now.unix_ms,
                revision: 1,
            },
            members: vec![Member::new(viewer, membership)],
            wait_until: None,
            empty_since: Some(now.instant),
            events: broadcast::channel(EVENTS_BUFFER).0,
        };
        let view = room.view(&id, now);
        rooms.by_code.insert(code, id.clone());
        rooms.by_user.insert(user_id, id.clone());
        rooms.rooms.insert(id, room);
        Ok(view)
    }

    /// Adds `viewer` to the room with `code`, out of any other room they are in. Every attempt
    /// counts against the user's pace, and only a wrong code uses it up.
    pub fn join(&self, viewer: Viewer, code: &str, now: Now) -> Result<RoomView, AppErrors> {
        let mut rooms = self.lock();
        let back_at = rooms.code_misses.get(&viewer.user_id).copied();
        let missed = CODE_PACE
            .take(back_at, now.instant)
            .map_err(|retry_after| WatchRoomError::TooManyCodes { retry_after })?;
        let Some(id) = rooms.by_code.get(&normalize_code(code)).cloned() else {
            rooms.code_misses.insert(viewer.user_id, missed);
            return Err(WatchRoomError::NotFound.into());
        };
        let user_id = viewer.user_id;
        if rooms.by_user.get(&user_id) != Some(&id) {
            if rooms.rooms[&id].members.len() >= MAX_MEMBERS {
                return Err(WatchRoomError::Full.into());
            }
            rooms.leave_any(user_id, now);
            let membership = rooms.next_membership();
            rooms.by_user.insert(user_id, id.clone());
            let room = rooms.room_mut(&id);
            room.members.push(Member::new(viewer, membership));
            room.send_members();
        }
        Ok(rooms.rooms[&id].view(&id, now))
    }

    /// The room `id` as its member `user_id` sees it.
    pub fn view(&self, id: &str, user_id: i64, now: Now) -> Result<RoomView, AppErrors> {
        let mut rooms = self.lock();
        Ok(rooms.member_room(id, user_id)?.view(id, now))
    }

    /// Carries out `command` from the member `user_id`: where the room is, or that they are ready.
    pub fn command(
        &self,
        id: &str,
        user_id: i64,
        command: RoomCommand,
        now: Now,
    ) -> Result<RoomView, AppErrors> {
        if let RoomCommand::Item { item, .. } = &command {
            if !item_fits(item) {
                return Err(AppErrors::InvalidRequest);
            }
        }
        let mut rooms = self.lock();
        let room = rooms.member_room(id, user_id)?;
        match command {
            RoomCommand::Play { position_ms } => room.change(now, true, |state| {
                state.playing = true;
                state.position_ms = position_ms;
            }),
            RoomCommand::Pause { position_ms } => room.change(now, false, |state| {
                state.playing = false;
                state.position_ms = position_ms;
            }),
            // A paused room has no play to hold; the play after the seek waits.
            RoomCommand::Seek { position_ms } => {
                let playing = room.state.playing;
                room.change(now, playing, |state| state.position_ms = position_ms);
            }
            RoomCommand::Item { item, position_ms } => room.change(now, true, |state| {
                state.item = item;
                state.playing = true;
                state.position_ms = position_ms;
            }),
            RoomCommand::Ready { revision } => room.ready(user_id, revision, now),
        }
        Ok(room.view(id, now))
    }

    /// Takes the member `user_id` out of the room `id`, which ends with its last member.
    pub fn leave(&self, id: &str, user_id: i64, now: Now) -> Result<(), AppErrors> {
        let mut rooms = self.lock();
        rooms.member_room(id, user_id)?;
        rooms.leave(id, user_id, now);
        Ok(())
    }

    /// Opens an event stream of the room `id` for its member `user_id`. It starts with the room's
    /// state and members, and ends when the room does or the member leaves it.
    pub fn subscribe(&self, id: &str, user_id: i64) -> Result<RoomEvents, AppErrors> {
        let mut rooms = self.lock();
        let room = rooms.member_room(id, user_id)?;
        let member = room.member_mut(user_id);
        member.streams += 1;
        let membership = member.membership;
        if member.streams == 1 {
            room.send_members();
        }
        room.empty_since = None;
        Ok(RoomEvents {
            first: VecDeque::from([
                RoomEvent::State(room.state.clone()),
                RoomEvent::Members(room.members_view()),
            ]),
            receiver: room.events.subscribe(),
            ended: false,
            open: OpenStream {
                rooms: self.clone(),
                room: id.to_owned(),
                user_id,
                membership,
            },
        })
    }

    /// Ends the waits that ran out and the rooms empty for `EMPTY_ROOM_LIFETIME`, and forgets the
    /// users whose wrong codes are paid off.
    pub fn tick(&self, now: Now) {
        let mut rooms = self.lock();
        for room in rooms.rooms.values_mut() {
            if room.wait_until.is_some_and(|until| until <= now.instant) {
                room.end_wait(now);
            }
        }
        let empty: Vec<String> = rooms
            .rooms
            .iter()
            .filter(|(_, room)| {
                room.empty_since.is_some_and(|since| {
                    now.instant.saturating_duration_since(since) >= EMPTY_ROOM_LIFETIME
                })
            })
            .map(|(id, _)| id.clone())
            .collect();
        for id in empty {
            rooms.close(&id);
        }
        rooms
            .code_misses
            .retain(|_, back_at| *back_at > now.instant);
    }

    /// Ticks every `every`, for as long as the server runs.
    pub async fn tick_every(self, every: Duration) {
        let mut ticks = tokio::time::interval(every);
        loop {
            ticks.tick().await;
            self.tick(Now::current());
        }
    }

    /// Ends every room, as the server stops: their streams send `ended` and close.
    pub fn close_all(&self) {
        let mut rooms = self.lock();
        let ids: Vec<String> = rooms.rooms.keys().cloned().collect();
        for id in ids {
            rooms.close(&id);
        }
    }

    /// The room's state and members, while `open`'s membership lasts.
    fn snapshot(&self, open: &OpenStream) -> Option<(RoomState, Vec<RoomMember>)> {
        let rooms = self.lock();
        let room = rooms.rooms.get(&open.room)?;
        room.members
            .iter()
            .any(|member| member.membership == open.membership)
            .then(|| (room.state.clone(), room.members_view()))
    }

    fn stream_closed(&self, open: &OpenStream, now: Now) {
        let mut rooms = self.lock();
        let Some(room) = rooms.rooms.get_mut(&open.room) else {
            return;
        };
        let Some(member) = room
            .members
            .iter_mut()
            .find(|member| member.membership == open.membership)
        else {
            return;
        };
        member.streams = member.streams.saturating_sub(1);
        if member.streams == 0 {
            room.send_members();
            room.end_wait_if_ready(now);
        }
        if room.streams() == 0 {
            room.empty_since = Some(now.instant);
        }
    }

    #[cfg(test)]
    fn open_rooms(&self) -> usize {
        self.lock().rooms.len()
    }

    // A panic can't leave the rooms half-changed in a way that matters: at worst a room lingers
    // until its lifetime runs out.
    fn lock(&self) -> MutexGuard<'_, Rooms> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Rooms {
    fn unused_code(&self) -> String {
        loop {
            let code = code_of_length(CODE_LENGTH);
            if !self.by_code.contains_key(&code) {
                return code;
            }
        }
    }

    fn next_membership(&mut self) -> u64 {
        self.memberships += 1;
        self.memberships
    }

    /// The room `id` if `user_id` is in it; to anyone else it doesn't exist.
    fn member_room(&mut self, id: &str, user_id: i64) -> Result<&mut Room, WatchRoomError> {
        self.rooms
            .get_mut(id)
            .filter(|room| room.members.iter().any(|m| m.user_id == user_id))
            .ok_or(WatchRoomError::NotFound)
    }

    fn room_mut(&mut self, id: &str) -> &mut Room {
        self.rooms
            .get_mut(id)
            .expect("a room the maps name is open")
    }

    fn leave_any(&mut self, user_id: i64, now: Now) {
        if let Some(id) = self.by_user.get(&user_id).cloned() {
            self.leave(&id, user_id, now);
        }
    }

    fn leave(&mut self, id: &str, user_id: i64, now: Now) {
        self.by_user.remove(&user_id);
        let room = self.room_mut(id);
        room.members.retain(|member| member.user_id != user_id);
        room.send(Broadcast::Left(user_id));
        if room.members.is_empty() {
            self.close(id);
            return;
        }
        room.send_members();
        room.end_wait_if_ready(now);
        if room.streams() == 0 && room.empty_since.is_none() {
            room.empty_since = Some(now.instant);
        }
    }

    fn close(&mut self, id: &str) {
        let Some(room) = self.rooms.remove(id) else {
            return;
        };
        self.by_code.remove(&room.code);
        for member in &room.members {
            self.by_user.remove(&member.user_id);
        }
        room.send(Broadcast::Event(RoomEvent::Ended));
    }
}

impl Room {
    fn view(&self, id: &str, now: Now) -> RoomView {
        RoomView {
            id: id.to_owned(),
            code: self.code.clone(),
            server_id: self.server_id.clone(),
            server_name: self.server_name.clone(),
            state: self.state.clone(),
            members: self.members_view(),
            server_time_ms: now.unix_ms,
        }
    }

    fn members_view(&self) -> Vec<RoomMember> {
        self.members
            .iter()
            .map(|member| RoomMember {
                user_id: member.user_id,
                username: member.username.clone(),
                ready: member.ready,
                connected: member.streams > 0,
            })
            .collect()
    }

    fn member_mut(&mut self, user_id: i64) -> &mut Member {
        self.members
            .iter_mut()
            .find(|member| member.user_id == user_id)
            .expect("checked as a member")
    }

    fn streams(&self) -> u32 {
        self.members.iter().map(|member| member.streams).sum()
    }

    /// Changes the state at `now` as `change` says, waiting for the members to be ready if `wait`.
    fn change(&mut self, now: Now, wait: bool, change: impl FnOnce(&mut RoomState)) {
        change(&mut self.state);
        self.state.waiting = wait;
        self.state.at_ms = now.unix_ms;
        self.state.revision += 1;
        self.wait_until = wait.then(|| now.instant + READY_WAIT);
        if wait && self.members.iter().any(|member| member.ready) {
            for member in &mut self.members {
                member.ready = false;
            }
            self.send_members();
        }
        self.send_state();
    }

    /// Counts the member ready for the wait of `revision`; a stale revision is ignored.
    fn ready(&mut self, user_id: i64, revision: u64, now: Now) {
        if !self.state.waiting || revision != self.state.revision {
            return;
        }
        let member = self.member_mut(user_id);
        if member.ready {
            return;
        }
        member.ready = true;
        self.send_members();
        self.end_wait_if_ready(now);
    }

    /// Ends the wait once some member is connected and every connected one is ready.
    fn end_wait_if_ready(&mut self, now: Now) {
        let mut connected = self.members.iter().filter(|member| member.streams > 0);
        let all_ready = connected.clone().all(|member| member.ready);
        if self.state.waiting && connected.next().is_some() && all_ready {
            self.end_wait(now);
        }
    }

    fn end_wait(&mut self, now: Now) {
        self.state.waiting = false;
        self.state.at_ms = now.unix_ms;
        self.state.revision += 1;
        self.wait_until = None;
        self.send_state();
    }

    fn send_state(&self) {
        self.send(Broadcast::Event(RoomEvent::State(self.state.clone())));
    }

    fn send_members(&self) {
        self.send(Broadcast::Event(RoomEvent::Members(self.members_view())));
    }

    fn send(&self, broadcast: Broadcast) {
        // No stream open is no one to tell.
        let _ = self.events.send(broadcast);
    }
}

impl Member {
    fn new(viewer: Viewer, membership: u64) -> Self {
        Member {
            user_id: viewer.user_id,
            username: viewer.username,
            membership,
            ready: false,
            streams: 0,
        }
    }
}

fn fits(id: &str, max: usize) -> bool {
    !id.trim().is_empty() && id.len() <= max
}

fn item_fits(item: &RoomItem) -> bool {
    fits(&item.id, MAX_ID_LENGTH)
        && item.title.len() <= MAX_NAME_LENGTH
        && item
            .show_title
            .as_ref()
            .is_none_or(|show| show.len() <= MAX_NAME_LENGTH)
}

/// A member's event stream of a room, before it is read.
pub struct RoomEvents {
    first: VecDeque<RoomEvent>,
    receiver: broadcast::Receiver<Broadcast>,
    ended: bool,
    open: OpenStream,
}

impl RoomEvents {
    pub fn into_stream(self) -> impl Stream<Item = RoomEvent> {
        stream::unfold(self, |mut events| async move {
            let event = events.next().await?;
            Some((event, events))
        })
    }

    async fn next(&mut self) -> Option<RoomEvent> {
        if let Some(event) = self.first.pop_front() {
            return Some(event);
        }
        if self.ended {
            return None;
        }
        loop {
            match self.receiver.recv().await {
                Ok(Broadcast::Event(event)) => {
                    self.ended = event == RoomEvent::Ended;
                    return Some(event);
                }
                Ok(Broadcast::Left(user_id)) if user_id == self.open.user_id => return None,
                Ok(Broadcast::Left(_)) => {}
                Err(RecvError::Lagged(_)) => {
                    let (state, members) = self.open.rooms.snapshot(&self.open)?;
                    self.first.push_back(RoomEvent::Members(members));
                    return Some(RoomEvent::State(state));
                }
                Err(RecvError::Closed) => return None,
            }
        }
    }
}

/// Counts an open stream for its member until it is dropped.
struct OpenStream {
    rooms: WatchRooms,
    room: String,
    user_id: i64,
    membership: u64,
}

impl Drop for OpenStream {
    fn drop(&mut self) {
        let open: &OpenStream = self;
        open.rooms.stream_closed(open, Now::current());
    }
}

#[cfg(test)]
mod tests {
    use std::pin::Pin;

    use futures::{FutureExt, StreamExt};

    use super::*;
    use crate::data_models::watch_room_model::RoomItemKind;
    use bookserver_core::test_support::module_error;

    /// Paused test time, with the unix milliseconds following it from a fixed start.
    struct Clock(tokio::time::Instant);

    impl Clock {
        fn start() -> Self {
            Clock(tokio::time::Instant::now())
        }

        fn now(&self) -> Now {
            let instant = tokio::time::Instant::now();
            let since = u64::try_from((instant - self.0).as_millis()).unwrap();
            Now {
                instant: instant.into_std(),
                unix_ms: 1_800_000_000_000 + since,
            }
        }
    }

    async fn advance(secs: u64) {
        tokio::time::advance(Duration::from_secs(secs)).await;
    }

    type Events = Pin<Box<dyn Stream<Item = RoomEvent> + Send>>;

    fn alice() -> Viewer {
        viewer_named(1, "alice")
    }

    fn bob() -> Viewer {
        viewer_named(2, "bob")
    }

    fn viewer_named(user_id: i64, username: &str) -> Viewer {
        Viewer {
            user_id,
            username: username.to_string(),
        }
    }

    fn movie(id: &str) -> RoomItem {
        RoomItem {
            id: id.to_string(),
            kind: RoomItemKind::Movie,
            title: "A Movie".to_string(),
            show_title: None,
        }
    }

    fn new_room(position_ms: u64) -> NewWatchRoom {
        NewWatchRoom {
            server_id: "server-1".to_string(),
            server_name: "Home".to_string(),
            item: movie("m1"),
            position_ms,
        }
    }

    fn events(rooms: &WatchRooms, id: &str, user_id: i64) -> Events {
        Box::pin(rooms.subscribe(id, user_id).unwrap().into_stream())
    }

    /// The event the stream has ready: `None` when it has none yet, `Some(None)` once it ended.
    fn ready_event(events: &mut Events) -> Option<Option<RoomEvent>> {
        events.next().now_or_never()
    }

    fn next_event(events: &mut Events) -> RoomEvent {
        ready_event(events)
            .expect("an event ready")
            .expect("the stream still open")
    }

    fn next_state(events: &mut Events) -> RoomState {
        match next_event(events) {
            RoomEvent::State(state) => state,
            other => panic!("a state expected: {other:?}"),
        }
    }

    fn next_members(events: &mut Events) -> Vec<RoomMember> {
        match next_event(events) {
            RoomEvent::Members(members) => members,
            other => panic!("members expected: {other:?}"),
        }
    }

    /// Reads past everything the stream has ready.
    fn drain(events: &mut Events) {
        while let Some(Some(_)) = ready_event(events) {}
    }

    fn not_found(result: Result<impl std::fmt::Debug, AppErrors>) {
        assert!(
            matches!(
                module_error::<WatchRoomError>(&result),
                Some(WatchRoomError::NotFound)
            ),
            "not found expected: {result:?}"
        );
    }

    /// A room alice started with bob in it, both with a stream open, read up to now.
    fn room_of_two(rooms: &WatchRooms, clock: &Clock) -> (String, Events, Events) {
        let started = rooms.start(alice(), new_room(0), clock.now()).unwrap();
        rooms.join(bob(), &started.code, clock.now()).unwrap();
        let mut alices = events(rooms, &started.id, 1);
        let mut bobs = events(rooms, &started.id, 2);
        drain(&mut alices);
        drain(&mut bobs);
        (started.id, alices, bobs)
    }

    #[tokio::test(start_paused = true)]
    async fn a_new_room_has_a_code_of_eight_plain_letters_and_starts_paused() {
        let clock = Clock::start();
        let rooms = WatchRooms::new();
        let view = rooms.start(alice(), new_room(42_000), clock.now()).unwrap();

        assert_eq!(view.code.len(), 8);
        assert!(
            view.code
                .bytes()
                .all(|c| b"ABCDEFGHJKMNPQRSTUVWXYZ23456789".contains(&c)),
            "{}",
            view.code
        );
        assert_eq!(
            (view.server_id.as_str(), view.server_name.as_str()),
            ("server-1", "Home")
        );
        assert_eq!(
            view.state,
            RoomState {
                item: movie("m1"),
                playing: false,
                waiting: false,
                position_ms: 42_000,
                at_ms: clock.now().unix_ms,
                revision: 1,
            }
        );
        assert_eq!(
            view.members,
            vec![RoomMember {
                user_id: 1,
                username: "alice".to_string(),
                ready: false,
                connected: false,
            }]
        );
        assert_eq!(view.server_time_ms, clock.now().unix_ms);

        let mut alices = events(&rooms, &view.id, 1);
        assert_eq!(next_state(&mut alices), view.state);
        assert!(next_members(&mut alices)[0].connected);
        let ready = RoomCommand::Ready { revision: 1 };
        let after = rooms.command(&view.id, 1, ready, clock.now()).unwrap();
        assert_eq!(
            after.state, view.state,
            "nothing waits, so a ready changes nothing"
        );
        assert!(!after.members[0].ready);
        assert_eq!(ready_event(&mut alices), None);
    }

    #[tokio::test(start_paused = true)]
    async fn a_code_joins_in_any_case_with_spaces_or_dashes_and_only_once() {
        let clock = Clock::start();
        let rooms = WatchRooms::new();
        let started = rooms.start(alice(), new_room(0), clock.now()).unwrap();
        let mut alices = events(&rooms, &started.id, 1);
        drain(&mut alices);

        let typed = format!(
            "{}-{} ",
            started.code[..4].to_lowercase(),
            &started.code[4..]
        );
        let joined = rooms.join(bob(), &typed, clock.now()).unwrap();
        assert_eq!(joined.id, started.id);
        let names: Vec<_> = joined.members.iter().map(|m| m.username.as_str()).collect();
        assert_eq!(names, ["alice", "bob"]);
        assert_eq!(next_members(&mut alices).len(), 2, "the room hears of bob");

        let again = rooms.join(bob(), &started.code, clock.now()).unwrap();
        assert_eq!(again.members.len(), 2, "joining twice is one membership");
        assert_eq!(ready_event(&mut alices), None, "and no news");
    }

    #[tokio::test(start_paused = true)]
    async fn a_room_takes_ten_members() {
        let clock = Clock::start();
        let rooms = WatchRooms::new();
        let code = rooms.start(alice(), new_room(0), clock.now()).unwrap().code;
        for user_id in 2..=10 {
            rooms
                .join(viewer_named(user_id, "member"), &code, clock.now())
                .unwrap();
        }
        let full = rooms.join(viewer_named(11, "late"), &code, clock.now());
        assert!(matches!(
            module_error::<WatchRoomError>(&full),
            Some(WatchRoomError::Full)
        ));
        assert_eq!(
            rooms
                .join(viewer_named(10, "member"), &code, clock.now())
                .unwrap()
                .members
                .len(),
            10,
            "a member joining again isn't turned away"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_user_is_in_one_room_and_the_last_to_leave_ends_it() {
        let clock = Clock::start();
        let rooms = WatchRooms::new();
        let (first, mut alices, mut bobs) = room_of_two(&rooms, &clock);

        let second = rooms.start(bob(), new_room(0), clock.now()).unwrap();
        assert_eq!(
            ready_event(&mut bobs),
            Some(None),
            "bob's stream of the first room ends"
        );
        assert_eq!(next_members(&mut alices).len(), 1);
        not_found(rooms.view(&first, 2, clock.now()));

        rooms.join(alice(), &second.code, clock.now()).unwrap();
        assert_eq!(
            ready_event(&mut alices),
            Some(None),
            "alice leaves the first room for the second"
        );
        assert_eq!(rooms.open_rooms(), 1, "the first room ended with her");

        let mut bobs = events(&rooms, &second.id, 2);
        drain(&mut bobs);
        rooms.leave(&second.id, 1, clock.now()).unwrap();
        assert_eq!(next_members(&mut bobs).len(), 1);
        rooms.leave(&second.id, 2, clock.now()).unwrap();
        assert_eq!(ready_event(&mut bobs), Some(None));
        assert_eq!(rooms.open_rooms(), 0);
        let code = rooms.join(alice(), &second.code, clock.now());
        not_found(code);
    }

    #[tokio::test(start_paused = true)]
    async fn to_anyone_outside_it_a_room_doesnt_exist() {
        let clock = Clock::start();
        let rooms = WatchRooms::new();
        let id = rooms.start(alice(), new_room(0), clock.now()).unwrap().id;

        not_found(rooms.view(&id, 2, clock.now()));
        not_found(rooms.command(&id, 2, RoomCommand::Pause { position_ms: 0 }, clock.now()));
        not_found(rooms.leave(&id, 2, clock.now()));
        not_found(rooms.subscribe(&id, 2).map(|_| ()));
        not_found(rooms.view("no-such-room", 1, clock.now()));
        assert!(rooms.view(&id, 1, clock.now()).is_ok());
    }

    #[tokio::test(start_paused = true)]
    async fn wrong_codes_are_paced_per_user_and_the_right_one_waits_too() {
        let clock = Clock::start();
        let rooms = WatchRooms::new();
        let code = rooms.start(alice(), new_room(0), clock.now()).unwrap().code;
        for _ in 0..3 {
            rooms
                .join(viewer_named(3, "carol"), &code, clock.now())
                .unwrap();
        }
        let wrong = if code == "AAAAAAAA" {
            "BBBBBBBB"
        } else {
            "AAAAAAAA"
        };
        for _ in 0..10 {
            not_found(rooms.join(bob(), wrong, clock.now()));
        }

        let retry_after =
            |result: Result<RoomView, AppErrors>| match module_error::<WatchRoomError>(&result) {
                Some(WatchRoomError::TooManyCodes { retry_after }) => *retry_after,
                _ => panic!("429 expected: {result:?}"),
            };
        assert_eq!(
            retry_after(rooms.join(bob(), wrong, clock.now())),
            Duration::from_secs(6)
        );
        assert_eq!(
            retry_after(rooms.join(bob(), &code, clock.now())),
            Duration::from_secs(6),
            "the right code is refused as well, so a guesser learns nothing"
        );
        rooms
            .join(viewer_named(3, "carol"), &code, clock.now())
            .unwrap();

        advance(6).await;
        assert_eq!(
            rooms.join(bob(), &code, clock.now()).unwrap().members.len(),
            3
        );

        rooms.tick(clock.now());
        assert_eq!(
            rooms.lock().code_misses.len(),
            1,
            "bob's misses aren't paid off yet"
        );
        advance(54).await;
        rooms.tick(clock.now());
        assert!(rooms.lock().code_misses.is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn a_play_waits_until_every_connected_member_is_ready() {
        let clock = Clock::start();
        let rooms = WatchRooms::new();
        let (id, mut alices, _bobs) = room_of_two(&rooms, &clock);

        advance(1).await;
        let view = rooms
            .command(
                &id,
                2,
                RoomCommand::Play { position_ms: 5_000 },
                clock.now(),
            )
            .unwrap();
        let revision = view.state.revision;
        assert!(view.state.playing && view.state.waiting);
        assert_eq!(next_state(&mut alices), view.state);

        rooms
            .command(
                &id,
                1,
                RoomCommand::Ready {
                    revision: revision - 1,
                },
                clock.now(),
            )
            .unwrap();
        assert_eq!(ready_event(&mut alices), None, "a stale ready is ignored");

        rooms
            .command(&id, 1, RoomCommand::Ready { revision }, clock.now())
            .unwrap();
        let members = next_members(&mut alices);
        assert!(members[0].ready && !members[1].ready);

        advance(2).await;
        rooms
            .command(&id, 2, RoomCommand::Ready { revision }, clock.now())
            .unwrap();
        next_members(&mut alices);
        let playing = next_state(&mut alices);
        assert!(playing.playing && !playing.waiting);
        assert_eq!(playing.revision, revision + 1);
        assert_eq!(playing.position_ms, 5_000);
        assert_eq!(
            playing.at_ms,
            clock.now().unix_ms,
            "it plays from when the wait ended"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_member_without_a_stream_isnt_waited_for_and_one_closing_its_stream_stops_counting() {
        let clock = Clock::start();
        let rooms = WatchRooms::new();
        let started = rooms.start(alice(), new_room(0), clock.now()).unwrap();
        rooms.join(bob(), &started.code, clock.now()).unwrap();
        rooms
            .join(viewer_named(3, "carol"), &started.code, clock.now())
            .unwrap();
        let id = started.id;
        let mut alices = events(&rooms, &id, 1);
        let bobs = events(&rooms, &id, 2);

        let play = RoomCommand::Play { position_ms: 0 };
        rooms.command(&id, 1, play, clock.now()).unwrap();
        rooms
            .command(&id, 1, RoomCommand::Ready { revision: 2 }, clock.now())
            .unwrap();
        assert!(
            rooms.view(&id, 1, clock.now()).unwrap().state.waiting,
            "bob isn't ready"
        );

        drain(&mut alices);
        drop(bobs);
        let members = next_members(&mut alices);
        assert!(!members[1].connected);
        let state = next_state(&mut alices);
        assert!(!state.waiting, "carol has no stream, and bob closed his");
    }

    #[tokio::test(start_paused = true)]
    async fn a_wait_gives_up_on_the_members_not_ready_after_ten_seconds() {
        let clock = Clock::start();
        let rooms = WatchRooms::new();
        let (id, mut alices, _bobs) = room_of_two(&rooms, &clock);
        let ticking = tokio::spawn(rooms.clone().tick_every(TICK));

        let play = RoomCommand::Play { position_ms: 0 };
        rooms.command(&id, 1, play, clock.now()).unwrap();
        rooms
            .command(&id, 1, RoomCommand::Ready { revision: 2 }, clock.now())
            .unwrap();
        tokio::time::sleep(Duration::from_millis(9_500)).await;
        assert!(rooms.view(&id, 1, clock.now()).unwrap().state.waiting);
        tokio::time::sleep(Duration::from_millis(1_000)).await;
        drain(&mut alices);
        let view = rooms.view(&id, 1, clock.now()).unwrap();
        assert!(view.state.playing && !view.state.waiting);
        assert_eq!(view.state.revision, 3);
        ticking.abort();
    }

    #[tokio::test(start_paused = true)]
    async fn a_pause_doesnt_wait_a_seek_waits_only_while_playing_and_an_item_switches_and_waits() {
        let clock = Clock::start();
        let rooms = WatchRooms::new();
        let (id, mut alices, _bobs) = room_of_two(&rooms, &clock);

        let paused = rooms
            .command(
                &id,
                2,
                RoomCommand::Pause { position_ms: 7_000 },
                clock.now(),
            )
            .unwrap()
            .state;
        assert!(!paused.playing && !paused.waiting);
        assert_eq!((paused.position_ms, paused.revision), (7_000, 2));

        let sought = rooms
            .command(
                &id,
                2,
                RoomCommand::Seek {
                    position_ms: 60_000,
                },
                clock.now(),
            )
            .unwrap()
            .state;
        assert!(!sought.playing && !sought.waiting);
        assert_eq!(sought.position_ms, 60_000);

        rooms
            .command(
                &id,
                1,
                RoomCommand::Play {
                    position_ms: 60_000,
                },
                clock.now(),
            )
            .unwrap();
        let sought = rooms
            .command(
                &id,
                1,
                RoomCommand::Seek {
                    position_ms: 90_000,
                },
                clock.now(),
            )
            .unwrap()
            .state;
        assert!(sought.playing && sought.waiting);

        let mut episode = movie("e2");
        episode.kind = RoomItemKind::Episode;
        episode.show_title = Some("A Show".to_string());
        let switched = rooms
            .command(
                &id,
                2,
                RoomCommand::Item {
                    item: episode.clone(),
                    position_ms: 0,
                },
                clock.now(),
            )
            .unwrap()
            .state;
        assert_eq!(switched.item, episode);
        assert!(switched.playing && switched.waiting);
        assert_eq!((switched.position_ms, switched.revision), (0, 6));

        let states: Vec<u64> = std::iter::from_fn(|| match ready_event(&mut alices) {
            Some(Some(RoomEvent::State(state))) => Some(state.revision),
            Some(Some(_)) => Some(0),
            _ => None,
        })
        .filter(|revision| *revision > 0)
        .collect();
        assert_eq!(
            states,
            [2, 3, 4, 5, 6],
            "every change reaches the stream in order"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn an_item_or_a_room_that_breaks_the_size_rules_is_refused() {
        let clock = Clock::start();
        let rooms = WatchRooms::new();
        let mut blank_server = new_room(0);
        blank_server.server_id = " ".to_string();
        let mut long_title = new_room(0);
        long_title.item.title = "x".repeat(MAX_NAME_LENGTH + 1);
        let mut long_id = new_room(0);
        long_id.item.id = "1".repeat(MAX_ID_LENGTH + 1);
        for new in [blank_server, long_title, long_id] {
            assert!(matches!(
                rooms.start(alice(), new, clock.now()),
                Err(AppErrors::InvalidRequest)
            ));
        }

        let id = rooms.start(alice(), new_room(0), clock.now()).unwrap().id;
        let item = RoomCommand::Item {
            item: movie(""),
            position_ms: 0,
        };
        assert!(matches!(
            rooms.command(&id, 1, item, clock.now()),
            Err(AppErrors::InvalidRequest)
        ));
        assert_eq!(rooms.view(&id, 1, clock.now()).unwrap().state.revision, 1);
    }

    #[tokio::test(start_paused = true)]
    async fn a_room_ends_a_minute_after_its_last_stream_closes_unless_one_opens_again() {
        let clock = Clock::start();
        let rooms = WatchRooms::new();
        let (id, alices, bobs) = room_of_two(&rooms, &clock);
        drop(alices);
        drop(bobs);

        advance(59).await;
        rooms.tick(clock.now());
        let mut alices = events(&rooms, &id, 1);
        drop(events(&rooms, &id, 2));
        advance(60).await;
        rooms.tick(clock.now());
        assert_eq!(
            rooms.open_rooms(),
            1,
            "alice came back in time, and her stream is open"
        );

        drain(&mut alices);
        drop(alices);
        advance(59).await;
        rooms.tick(clock.now());
        assert_eq!(rooms.open_rooms(), 1);
        advance(1).await;
        rooms.tick(clock.now());
        assert_eq!(rooms.open_rooms(), 0);
        not_found(rooms.view(&id, 1, clock.now()));
    }

    #[tokio::test(start_paused = true)]
    async fn a_room_nobody_opens_a_stream_of_ends_a_minute_after_it_starts() {
        let clock = Clock::start();
        let rooms = WatchRooms::new();
        rooms.start(alice(), new_room(0), clock.now()).unwrap();
        let ticking = tokio::spawn(rooms.clone().tick_every(TICK));
        tokio::time::sleep(Duration::from_millis(59_500)).await;
        assert_eq!(rooms.open_rooms(), 1);
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert_eq!(rooms.open_rooms(), 0);
        ticking.abort();
    }

    #[tokio::test(start_paused = true)]
    async fn closing_all_rooms_ends_every_stream_with_ended() {
        let clock = Clock::start();
        let rooms = WatchRooms::new();
        let (_, mut alices, mut bobs) = room_of_two(&rooms, &clock);
        let other = rooms
            .start(viewer_named(3, "carol"), new_room(0), clock.now())
            .unwrap();
        let mut carols = events(&rooms, &other.id, 3);
        drain(&mut carols);

        rooms.close_all();
        for events in [&mut alices, &mut bobs, &mut carols] {
            assert_eq!(next_event(events), RoomEvent::Ended);
            assert_eq!(ready_event(events), Some(None));
        }
        assert_eq!(rooms.open_rooms(), 0);
        rooms.start(alice(), new_room(0), clock.now()).unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn a_stream_that_falls_behind_gets_the_whole_room_again() {
        let clock = Clock::start();
        let rooms = WatchRooms::new();
        let (id, mut alices, _bobs) = room_of_two(&rooms, &clock);
        for second in 0..(EVENTS_BUFFER as u64 + 5) {
            rooms
                .command(
                    &id,
                    2,
                    RoomCommand::Pause {
                        position_ms: second * 1_000,
                    },
                    clock.now(),
                )
                .unwrap();
        }

        let state = next_state(&mut alices);
        assert_eq!(
            state,
            rooms.view(&id, 1, clock.now()).unwrap().state,
            "the latest state"
        );
        assert_eq!(next_members(&mut alices).len(), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn a_stream_of_an_earlier_membership_never_counts_for_the_next() {
        let clock = Clock::start();
        let rooms = WatchRooms::new();
        let (id, mut alices, bobs) = room_of_two(&rooms, &clock);
        let code = rooms.view(&id, 1, clock.now()).unwrap().code;

        rooms.leave(&id, 2, clock.now()).unwrap();
        rooms.join(bob(), &code, clock.now()).unwrap();
        let mut bobs_again = events(&rooms, &id, 2);
        drain(&mut alices);
        drop(bobs);
        assert_eq!(
            ready_event(&mut alices),
            None,
            "the old stream ends without news"
        );
        assert!(rooms.view(&id, 1, clock.now()).unwrap().members[1].connected);
        drain(&mut bobs_again);
    }
}
