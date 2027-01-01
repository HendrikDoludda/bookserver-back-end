//! The conversions under way, each for one playback: ffmpeg writes ahead of the player into a
//! folder of the conversion's own, starts anew where the player jumps to, and ends with it.
//!
//! What the server takes of ffmpeg's output is also what steers it: nobody reading, the pipe fills
//! and ffmpeg waits, on every system.

use std::{
    collections::{BTreeMap, HashMap},
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
    thread,
    time::{Duration, Instant},
};

use tokio::sync::Notify;
use tracing::warn;
use uuid::Uuid;

use super::{
    command::{Job, PictureAs},
    encoders::Converter,
    fragments::Fragments,
    parts::Parts,
};
use crate::{
    program::{Complaints, Started},
    video_errors::ConversionError,
};
use bookserver_core::child_process::Process;

/// How far ahead of the player ffmpeg gets before it waits, and how near the player comes before
/// it goes on: apart, so it works in stretches.
const AHEAD_MS: i64 = 180_000;
const AHEAD_AGAIN_MS: i64 = 120_000;

/// How much behind the player is kept, for a short jump back.
const BEHIND_MS: i64 = 60_000;

/// How many parts beyond the one being written are waited for; a jump further starts ffmpeg there,
/// which takes it about a second.
const PARTS_WAITED_FOR: usize = 4;

/// How long a conversion nobody asks for keeps ffmpeg and its files; the player's own buffer may
/// hold nearly as much.
pub const ASLEEP_AFTER: Duration = Duration::from_secs(60);

/// How long one is remembered after that, so a player paused overnight goes on.
pub const FORGOTTEN_AFTER: Duration = Duration::from_secs(12 * 60 * 60);

/// How long a request waits for its part, below the time a conversion is left alone for.
const PART_WAIT: Duration = Duration::from_secs(50);

/// How often the above are looked at.
pub const TICK: Duration = Duration::from_secs(5);

/// How many conversions one user may have running, whatever they convert: one for each device.
const MOST_OF_A_USER: usize = 4;

/// The space a drive must have for a conversion to start, and for one to go on.
const ROOM_TO_START: u64 = 3 * 1024 * 1024 * 1024;
const ROOM_TO_GO_ON: u64 = 1024 * 1024 * 1024;

/// How often in a row ffmpeg may end without a part before it isn't started again.
const MOST_FAILURES: u32 = 3;

/// The conversions under way. Its clones are the same.
#[derive(Clone)]
pub struct Conversions(Arc<Shared>);

struct Shared {
    folder: PathBuf,
    converter: Converter,
    free_space: Box<FreeSpace>,
    sessions: Mutex<HashMap<String, Session>>,
    /// The player moved on, or a conversion ended: a thread waiting to read on looks again.
    moved: Condvar,
    /// A part was written, or a run ended: a request waiting for a part looks again.
    written: Notify,
}

type FreeSpace = dyn Fn(&Path) -> io::Result<u64> + Send + Sync;

/// Who converts what.
#[derive(Debug, Clone)]
pub struct Order {
    pub user_id: i64,
    /// The sign-in it is for: a device plays one video at a time, so a new one ends the last.
    pub device: i64,
    pub file_id: i64,
    pub job: Job,
    pub parts: Parts,
}

/// One playback's conversion.
struct Session {
    order: Order,
    started_at: Instant,
    last_asked: Instant,
    /// The part the player asked for last.
    wanted: usize,
    /// What the player reads before any part; the same from every run.
    head: Option<Arc<Vec<u8>>>,
    /// The files of the parts there are.
    written: BTreeMap<usize, PathBuf>,
    run: Option<Run>,
    runs: u64,
    /// Whether the graphics chip reads the file; not once it failed to.
    gpu_reads: bool,
    failures: u32,
}

/// ffmpeg, from one place on.
struct Run {
    number: u64,
    first: usize,
    /// The part being written.
    at: usize,
    /// `None` until ffmpeg has started.
    process: Option<Process>,
    state: RunState,
}

#[derive(Clone, Copy, PartialEq)]
enum RunState {
    Writing,
    /// It reached the film's end.
    Done,
    Failed,
    DriveFull,
}

/// One conversion, for the admin's list.
#[derive(Debug, Clone, PartialEq)]
pub struct Running {
    pub id: String,
    pub user_id: i64,
    pub file_id: i64,
    /// Whether the picture is converted, or only the sound.
    pub picture: bool,
    pub started: Duration,
}

/// A part of a stream.
#[derive(Debug, PartialEq)]
pub enum Part {
    File(PathBuf),
    /// The picture ended before the file's stated length.
    Nothing,
}

impl Session {
    fn converts_picture(&self) -> bool {
        matches!(self.order.job.picture_as, PictureAs::Converted(_))
    }

    /// Whether ffmpeg works, or waits for the player to come nearer.
    fn is_running(&self) -> bool {
        self.run
            .as_ref()
            .is_some_and(|run| run.state == RunState::Writing)
    }

    fn start_of(&self, part: usize) -> i64 {
        self.order.parts.start_of(part).unwrap_or(i64::MAX)
    }

    /// Whether the run under way gets to `part` soon.
    fn is_coming(&self, part: usize) -> bool {
        self.is_running()
            && self
                .run
                .as_ref()
                .is_some_and(|run| (run.at..=run.at + PARTS_WAITED_FOR).contains(&part))
    }
}

impl Conversions {
    /// Conversions by `converter` into `folder`, which holds nothing else: what a server that was
    /// cut off left there is deleted.
    pub fn in_folder(folder: PathBuf, converter: Converter) -> io::Result<Self> {
        Self::with_space(folder, converter, |folder| fs4::available_space(folder))
    }

    fn with_space(
        folder: PathBuf,
        converter: Converter,
        free_space: impl Fn(&Path) -> io::Result<u64> + Send + Sync + 'static,
    ) -> io::Result<Self> {
        match fs::remove_dir_all(&folder) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => fs::create_dir_all(&folder)?,
        }
        Ok(Conversions(Arc::new(Shared {
            folder,
            converter,
            free_space: Box::new(free_space),
            sessions: Mutex::default(),
            moved: Condvar::new(),
            written: Notify::new(),
        })))
    }

    pub fn converter(&self) -> &Converter {
        &self.0.converter
    }

    /// Starts converting `order` and answers the playback's id. At most `pictures_at_once` have
    /// their picture converted at a time.
    pub fn start(&self, order: Order, pictures_at_once: usize) -> Result<String, ConversionError> {
        let id = Uuid::new_v4().to_string();
        let now = Instant::now();
        let mut sessions = self.lock();
        let last: Vec<String> = sessions
            .iter()
            .filter(|(_, session)| session.order.device == order.device)
            .map(|(id, _)| id.clone())
            .collect();
        for id in last {
            self.end(&mut sessions, &id);
        }
        sessions.insert(
            id.clone(),
            Session {
                order,
                started_at: now,
                last_asked: now,
                wanted: 0,
                head: None,
                written: BTreeMap::new(),
                run: None,
                runs: 0,
                gpu_reads: true,
                failures: 0,
            },
        );
        // libmpv reads the beginning before it goes to where the film goes on.
        if let Err(error) = self.run_from(&mut sessions, &id, 0, pictures_at_once) {
            sessions.remove(&id);
            return Err(error);
        }
        Ok(id)
    }

    /// The file the playback `id` of `user_id` converts.
    pub fn file_of(&self, id: &str, user_id: i64) -> Result<i64, ConversionError> {
        let mut sessions = self.lock();
        Ok(of_user(&mut sessions, id, user_id)?.order.file_id)
    }

    /// The playlist of `id`, a playback of `user_id`.
    pub fn playlist(&self, id: &str, user_id: i64) -> Result<String, ConversionError> {
        let mut sessions = self.lock();
        let session = of_user(&mut sessions, id, user_id)?;
        session.last_asked = Instant::now();
        Ok(session.order.parts.playlist())
    }

    /// What a player reads before the parts, once ffmpeg has written it.
    pub async fn head(
        &self,
        id: &str,
        user_id: i64,
        pictures_at_once: usize,
    ) -> Result<Arc<Vec<u8>>, ConversionError> {
        let wanted = {
            let mut sessions = self.lock();
            let session = of_user(&mut sessions, id, user_id)?;
            if let Some(head) = &session.head {
                return Ok(Arc::clone(head));
            }
            session.wanted
        };
        // It is written with the first part.
        self.part(id, user_id, wanted, pictures_at_once).await?;
        let mut sessions = self.lock();
        let session = of_user(&mut sessions, id, user_id)?;
        session.head.clone().ok_or(ConversionError::Failed)
    }

    /// The part `number` of `id`, a playback of `user_id`, once it is written; ffmpeg starts anew
    /// there when it isn't on its way to it.
    pub async fn part(
        &self,
        id: &str,
        user_id: i64,
        number: usize,
        pictures_at_once: usize,
    ) -> Result<Part, ConversionError> {
        let waiting = async {
            let mut may_start = true;
            loop {
                let written = self.0.written.notified();
                tokio::pin!(written);
                // From here on no word is missed, though nobody waits yet.
                written.as_mut().enable();
                if let Some(part) =
                    self.look_for(id, user_id, number, may_start, pictures_at_once)?
                {
                    return Ok(part);
                }
                // Once: of two requests for places far apart, each would stop the other's ffmpeg.
                may_start = false;
                written.await;
            }
        };
        tokio::time::timeout(PART_WAIT, waiting)
            .await
            .unwrap_or(Err(ConversionError::Failed))
    }

    /// The part if it is there, and `None` if it is being written.
    fn look_for(
        &self,
        id: &str,
        user_id: i64,
        number: usize,
        may_start: bool,
        pictures_at_once: usize,
    ) -> Result<Option<Part>, ConversionError> {
        let mut sessions = self.lock();
        let session = of_user(&mut sessions, id, user_id)?;
        if number >= session.order.parts.count() {
            return Err(ConversionError::NotFound);
        }
        if may_start {
            session.last_asked = Instant::now();
            session.wanted = number;
            let behind = session.start_of(number) - BEHIND_MS;
            let parts = session.order.parts.clone();
            let watched = |part: usize| parts.start_of(part + 1).unwrap_or(i64::MAX) <= behind;
            let gone: Vec<PathBuf> = session
                .written
                .extract_if(.., |&part, _| watched(part))
                .map(|(_, path)| path)
                .collect();
            deleted_later(gone);
            self.0.moved.notify_all();
        }
        if let Some(path) = session.written.get(&number) {
            return Ok(Some(Part::File(path.clone())));
        }
        if session.is_coming(number) {
            return Ok(None);
        }
        if let Some(run) = &session.run {
            match run.state {
                RunState::Done if number >= run.first && number >= run.at => {
                    return Ok(Some(Part::Nothing));
                }
                RunState::DriveFull if !may_start => return Err(ConversionError::DriveFull),
                _ => {}
            }
        }
        if !may_start {
            // ffmpeg failed, or another request of this player took it elsewhere.
            return Err(ConversionError::Failed);
        }
        self.run_from(&mut sessions, id, number, pictures_at_once)?;
        Ok(None)
    }

    /// Ends `id`, a playback of `user_id`.
    pub fn stop(&self, id: &str, user_id: i64) -> Result<(), ConversionError> {
        let mut sessions = self.lock();
        of_user(&mut sessions, id, user_id)?;
        self.end(&mut sessions, id);
        Ok(())
    }

    /// Ends `id`, whoever plays it.
    pub fn stop_anyones(&self, id: &str) -> Result<(), ConversionError> {
        let mut sessions = self.lock();
        if !sessions.contains_key(id) {
            return Err(ConversionError::NotFound);
        }
        self.end(&mut sessions, id);
        Ok(())
    }

    /// Ends every conversion, as the server stops or video is switched off; their files are gone
    /// once this returns, as far as they can be.
    pub fn end_all(&self) {
        // Dropped, each stops its ffmpeg.
        let ended = std::mem::take(&mut *self.lock());
        self.0.moved.notify_all();
        self.0.written.notify_waiters();
        for id in ended.into_keys() {
            remove_folder(&self.0.folder.join(id));
        }
    }

    /// The conversions ffmpeg works on, the oldest first.
    pub fn running(&self) -> Vec<Running> {
        let sessions = self.lock();
        let mut running: Vec<Running> = sessions
            .iter()
            .filter(|(_, session)| session.is_running())
            .map(|(id, session)| Running {
                id: id.clone(),
                user_id: session.order.user_id,
                file_id: session.order.file_id,
                picture: session.converts_picture(),
                started: session.started_at.elapsed(),
            })
            .collect();
        running.sort_by_key(|one| std::cmp::Reverse(one.started));
        running
    }

    /// Stops ffmpeg, and deletes the files, where nobody asked for a part since [`ASLEEP_AFTER`];
    /// forgets those nobody came back to.
    pub fn tick(&self, now: Instant) {
        let mut sessions = self.lock();
        let idle = |session: &Session| now.saturating_duration_since(session.last_asked);
        let forgotten: Vec<String> = sessions
            .iter()
            .filter(|(_, session)| idle(session) >= FORGOTTEN_AFTER)
            .map(|(id, _)| id.clone())
            .collect();
        for id in forgotten {
            self.end(&mut sessions, &id);
        }
        for session in sessions.values_mut() {
            if idle(session) >= ASLEEP_AFTER {
                session.run = None;
                session.failures = 0;
                // Not their folder: a player back this moment has ffmpeg write into it again.
                deleted_later(std::mem::take(&mut session.written).into_values().collect());
            }
        }
        self.0.moved.notify_all();
        self.0.written.notify_waiters();
    }

    /// Ticks every [`TICK`], for as long as the server runs.
    pub async fn keep_up(self) {
        let mut ticks = tokio::time::interval(TICK);
        loop {
            ticks.tick().await;
            self.tick(Instant::now());
        }
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<String, Session>> {
        self.0
            .sessions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn end(&self, sessions: &mut HashMap<String, Session>, id: &str) {
        if sessions.remove(id).is_some() {
            removed_later(self.0.folder.join(id));
            self.0.moved.notify_all();
            self.0.written.notify_waiters();
        }
    }

    /// Has ffmpeg convert the playback `id` from its part `first` on, instead of where it is.
    fn run_from(
        &self,
        sessions: &mut HashMap<String, Session>,
        id: &str,
        first: usize,
        pictures_at_once: usize,
    ) -> Result<(), ConversionError> {
        let session = sessions.get(id).ok_or(ConversionError::NotFound)?;
        if session.failures >= MOST_FAILURES {
            return Err(ConversionError::Failed);
        }
        let others = |counts: &dyn Fn(&Session) -> bool| {
            sessions
                .iter()
                .filter(|(other, session)| *other != id && session.is_running() && counts(session))
                .count()
        };
        let user_id = session.order.user_id;
        if others(&|other| other.order.user_id == user_id) >= MOST_OF_A_USER
            || (session.converts_picture()
                && others(&|other| other.converts_picture()) >= pictures_at_once)
        {
            return Err(ConversionError::TooMany);
        }
        // One whose drive can't tell is let through: writing fails soon enough.
        if (self.0.free_space)(&self.0.folder).is_ok_and(|free| free < ROOM_TO_START) {
            return Err(ConversionError::DriveFull);
        }

        let session = sessions.get_mut(id).ok_or(ConversionError::NotFound)?;
        session.runs += 1;
        let number = session.runs;
        // The run before is dropped with this, and its ffmpeg stopped.
        session.run = Some(Run {
            number,
            first,
            at: first,
            process: None,
            state: RunState::Writing,
        });
        let writer = Writer {
            shared: Arc::clone(&self.0),
            folder: self.0.folder.join(id),
            id: id.to_string(),
            number,
        };
        let job = session.order.job.clone();
        let parts = session.order.parts.clone();
        let gpu_reads = session.gpu_reads;
        let started = thread::Builder::new()
            .name("conversion".to_string())
            .spawn(move || writer.write(&job, &parts, first, gpu_reads));
        if let Err(error) = started {
            warn!("A conversion can't be started: {error}");
            session.run = None;
            return Err(ConversionError::Failed);
        }
        self.0.moved.notify_all();
        Ok(())
    }
}

/// The session `id` if it is `user_id`'s: another's is as unknown as none.
fn of_user<'a>(
    sessions: &'a mut HashMap<String, Session>,
    id: &str,
    user_id: i64,
) -> Result<&'a mut Session, ConversionError> {
    sessions
        .get_mut(id)
        .filter(|session| session.order.user_id == user_id)
        .ok_or(ConversionError::NotFound)
}

fn deleted_later(files: Vec<PathBuf>) {
    if !files.is_empty() {
        later(move || {
            for file in files {
                let _ = fs::remove_file(file);
            }
        });
    }
}

fn removed_later(folder: PathBuf) {
    later(move || remove_folder(&folder));
}

/// Runs `work` beside the requests, which never wait for a disk.
fn later(work: impl FnOnce() + Send + 'static) {
    let _ = thread::Builder::new()
        .name("conversion-files".to_string())
        .spawn(work);
}

fn remove_folder(folder: &Path) {
    match fs::remove_dir_all(folder) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => {
            warn!("{folder:?} is left until the server starts again: {error}");
        }
        _ => {}
    }
}

/// The thread that takes one run's output from ffmpeg into files.
struct Writer {
    shared: Arc<Shared>,
    folder: PathBuf,
    id: String,
    number: u64,
}

/// Why a run ended before the film did.
enum Cut {
    /// Nobody wants it any more.
    Left,
    DriveFull,
    Broken(io::Error),
}

impl From<io::Error> for Cut {
    fn from(error: io::Error) -> Self {
        Cut::Broken(error)
    }
}

impl Writer {
    fn write(self, job: &Job, parts: &Parts, first: usize, gpu_reads: bool) {
        let mut gpu_reads = gpu_reads && matches!(job.picture_as, PictureAs::Converted(_));
        let state = loop {
            let mut complaints = None;
            let cut = match self.convert(job, parts, first, gpu_reads, &mut complaints) {
                Ok(()) => break RunState::Done,
                Err(Cut::Left) => break RunState::Failed,
                Err(Cut::DriveFull) => break RunState::DriveFull,
                Err(Cut::Broken(error)) => error,
            };
            // Stopped for another run or with its session, ffmpeg breaks off too.
            let Some(wrote_any) = self.with_run(|_, run| run.at > run.first) else {
                break RunState::Failed;
            };
            let said = complaints
                .as_ref()
                .map(Complaints::text)
                .unwrap_or_default();
            if gpu_reads && !wrote_any {
                // Not every chip reads every film, which shows only now.
                gpu_reads = false;
                self.with_run(|session, _| session.gpu_reads = false);
                continue;
            }
            warn!("The conversion of {:?} broke off: {cut}. {said}", job.path);
            break RunState::Failed;
        };
        self.with_session(|session| {
            let Some(run) = session.run.as_mut().filter(|run| run.number == self.number) else {
                return;
            };
            run.state = state;
            if state == RunState::Failed && run.at == run.first {
                session.failures += 1;
            }
        });
        self.shared.written.notify_waiters();
        if self.with_session(|_| ()).is_none() {
            // It ended while this thread still had a file there, which its clean-up left behind.
            remove_folder(&self.folder);
        }
    }

    /// Converts from the part `first` to the film's end; `complaints` is where ffmpeg says what
    /// went wrong.
    fn convert(
        &self,
        job: &Job,
        parts: &Parts,
        first: usize,
        gpu_reads: bool,
        complaints: &mut Option<Complaints>,
    ) -> Result<(), Cut> {
        fs::create_dir_all(&self.folder)?;
        let arguments = job.arguments(parts.start_of(first).unwrap_or_default(), gpu_reads);
        let Started {
            output,
            complaints: said,
            process,
        } = self.shared.converter.ffmpeg.start(&arguments)?;
        *complaints = Some(said);
        let process = Process::new(process);
        // Held by the run, ffmpeg is stopped with it, whatever this thread waits for.
        self.with_run(|_, run| run.process = Some(process))
            .ok_or(Cut::Left)?;

        let mut fragments = Fragments::read(output)?;
        let head = Arc::new(fragments.head().to_vec());
        self.with_run(|session, _| session.head.get_or_insert(head).len())
            .ok_or(Cut::Left)?;

        let mut writing: Option<Writing> = None;
        loop {
            let fragment = fragments.next_fragment()?;
            let part = fragment
                .as_ref()
                .map(|fragment| parts.part_at(fragment.start_ms));
            // ffmpeg may start at a keyframe before the one it was sent to.
            if part.is_some_and(|part| part < first) {
                continue;
            }
            if let Some(whole) = writing.take_if(|writing| Some(writing.part) != part) {
                self.keep(whole, part)?;
            }
            let (Some(fragment), Some(part)) = (fragment, part) else {
                return Ok(());
            };
            let file = match &mut writing {
                Some(writing) => &mut writing.file,
                None => {
                    self.wait_for_room(parts, part)?;
                    let space = (self.shared.free_space)(&self.folder);
                    if space.is_ok_and(|free| free < ROOM_TO_GO_ON) {
                        return Err(Cut::DriveFull);
                    }
                    let path = self.folder.join(format!("{}-{part}", self.number));
                    &mut writing.insert(Writing::new(part, path)?).file
                }
            };
            fragments.write(&fragment, file)?;
        }
    }

    /// Hands `whole` to whoever asks for it; `next` is the part that follows, `None` at the end.
    fn keep(&self, whole: Writing, next: Option<usize>) -> Result<(), Cut> {
        let (part, path) = whole.done();
        self.with_run(|session, run| {
            run.at = next.unwrap_or(part + 1);
            if let Some(before) = session.written.insert(part, path.clone()) {
                // A run before wrote it too; a player may still be reading that one.
                deleted_later(vec![before]);
            }
            session.failures = 0;
        })
        .ok_or_else(|| {
            let _ = fs::remove_file(&path);
            Cut::Left
        })?;
        self.shared.written.notify_waiters();
        Ok(())
    }

    /// Waits until the player is near enough for `part` to be written.
    fn wait_for_room(&self, parts: &Parts, part: usize) -> Result<(), Cut> {
        let start = parts.start_of(part).unwrap_or_default();
        let mut sessions = self.sessions();
        let mut allowed = AHEAD_MS;
        loop {
            let session = sessions
                .get(&self.id)
                .filter(|session| session.run.as_ref().map(|run| run.number) == Some(self.number))
                .ok_or(Cut::Left)?;
            if start - session.start_of(session.wanted) <= allowed {
                return Ok(());
            }
            allowed = AHEAD_AGAIN_MS;
            sessions = self
                .shared
                .moved
                .wait(sessions)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }

    fn sessions(&self) -> MutexGuard<'_, HashMap<String, Session>> {
        self.shared
            .sessions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn with_session<T>(&self, change: impl FnOnce(&mut Session) -> T) -> Option<T> {
        self.sessions().get_mut(&self.id).map(change)
    }

    /// What `change` makes of the session and this run of it; `None` once it is no longer the
    /// session's.
    fn with_run<T>(&self, change: impl FnOnce(&mut Session, &mut Run) -> T) -> Option<T> {
        self.with_session(|session| {
            let mut run = session.run.take_if(|run| run.number == self.number)?;
            let changed = change(session, &mut run);
            session.run = Some(run);
            Some(changed)
        })?
    }
}

/// A part being written; its file goes with it unless it is done.
struct Writing {
    part: usize,
    path: PathBuf,
    file: fs::File,
    done: bool,
}

impl Writing {
    fn new(part: usize, path: PathBuf) -> io::Result<Self> {
        Ok(Writing {
            part,
            file: fs::File::create(&path)?,
            path,
            done: false,
        })
    }

    fn done(mut self) -> (usize, PathBuf) {
        self.done = true;
        (self.part, self.path.clone())
    }
}

impl Drop for Writing {
    fn drop(&mut self) {
        if !self.done {
            let _ = fs::remove_file(&self.path);
        }
    }
}

/// An ffmpeg that is a thread.
#[cfg(test)]
pub(crate) mod stand_in {
    use std::{io::Write, sync::atomic::AtomicUsize, sync::atomic::Ordering};

    use super::*;
    use crate::{
        conversion::{
            command::{Colours, ConvertedPicture},
            encoders::{Ability, Encoder, ToneMapper},
            fragments::made,
        },
        program::Program,
    };

    /// How long its films are.
    pub(crate) const FILM_MS: i64 = 1_200_000;

    /// More than a pipe holds, so one nobody reads stops it.
    const FRAGMENT_BYTES: usize = 200_000;

    /// What a stand-in was asked, and how far it got.
    #[derive(Clone, Default)]
    pub(crate) struct Asked {
        /// Where each run started, in ms, and whether the graphics chip was to read.
        pub(crate) runs: Arc<Mutex<Vec<(i64, bool)>>>,
        /// How many of its runs still write.
        pub(crate) alive: Arc<AtomicUsize>,
    }

    impl Asked {
        pub(crate) fn starts(&self) -> Vec<i64> {
            self.runs.lock().unwrap().iter().map(|run| run.0).collect()
        }
    }

    /// How a stand-in behaves.
    #[derive(Clone, Copy, PartialEq)]
    pub(crate) enum Manner {
        Works,
        /// It writes nothing at all.
        Fails,
        /// It writes nothing while the graphics chip is to read.
        FailsOnGpu,
        /// It starts a keyframe early, as with a copied picture.
        StartsEarly,
        /// It hangs before its first byte.
        Hangs,
        /// Its picture ends 30 s before the film's stated end.
        EndsEarly,
    }

    /// A converter that writes a fragment for each 6 s of a film of [`FILM_MS`].
    pub(crate) fn converter(manner: Manner) -> (Converter, Asked) {
        let asked = Asked::default();
        let told = asked.clone();
        let ffmpeg = Program::standing_in(move |arguments| {
            let after = |name: &str| {
                let at = arguments.iter().position(|one| one == name)?;
                arguments.get(at + 1)?.to_str()
            };
            let start = after("-ss").map_or(0.0, |second| second.parse::<f64>().unwrap());
            let start = (start * 1000.0).round() as i64;
            let gpu = after("-hwaccel").is_some();
            told.runs.lock().unwrap().push((start, gpu));
            let (read, mut write) = io::pipe()?;
            let alive = Arc::clone(&told.alive);
            alive.fetch_add(1, Ordering::SeqCst);
            thread::spawn(move || {
                let mut write_all = || -> io::Result<()> {
                    match manner {
                        Manner::Fails => return Ok(()),
                        Manner::FailsOnGpu if gpu => return Ok(()),
                        Manner::Hangs => {
                            thread::sleep(Duration::from_secs(3));
                            return Ok(());
                        }
                        _ => write.write_all(&made::head())?,
                    }
                    let first = match manner {
                        Manner::StartsEarly => (start - 2_000).max(0),
                        _ => start,
                    };
                    let end = match manner {
                        Manner::EndsEarly => FILM_MS - 30_000,
                        _ => FILM_MS,
                    };
                    let places = [first].into_iter().chain((start..end).step_by(6_000));
                    for at in places.skip(usize::from(manner != Manner::StartsEarly)) {
                        let data = vec![(at / 6_000) as u8; FRAGMENT_BYTES];
                        write.write_all(&made::fragment(at as u64, &data))?;
                    }
                    Ok(())
                };
                // The server may have left.
                let _ = write_all();
                alive.fetch_sub(1, Ordering::SeqCst);
            });
            Ok(Started {
                output: Box::new(read),
                complaints: Complaints::default(),
                process: None,
            })
        });
        let converter = Converter::with(ffmpeg).able(Ability {
            encoder: Encoder::VideoToolbox,
            tone_mapper: Some(ToneMapper::Swscale),
            dolby_vision: false,
        });
        (converter, asked)
    }

    /// An order of the user and the device `user` for a film of [`FILM_MS`], its picture converted
    /// or only its sound.
    pub(crate) fn order(user: i64, picture: bool) -> Order {
        let ability = converter(Manner::Works).0.ability().unwrap();
        Order {
            user_id: user,
            device: user,
            file_id: 1,
            job: Job {
                path: "/films/a.mkv".into(),
                picture: 0,
                picture_as: match picture {
                    true => PictureAs::Converted(ConvertedPicture {
                        width: 1280,
                        height: 720,
                        bitrate: 4_000_000,
                        colours: Colours::Sdr,
                        interlaced: false,
                        burned: None,
                        ability,
                    }),
                    false => PictureAs::Copied { hevc: false },
                },
                sound: None,
                subtitles: Vec::new(),
            },
            parts: Parts::even(FILM_MS),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::{
        stand_in::{converter, order, Asked, Manner},
        *,
    };
    use bookserver_core::test_support::TempDir;

    const PATIENT: Duration = Duration::from_secs(20);
    const ALICE: i64 = 1;

    struct Made {
        conversions: Conversions,
        asked: Asked,
        /// The bytes left on its drive.
        space: Arc<AtomicU64>,
        dir: TempDir,
    }

    fn conversions(manner: Manner) -> Made {
        let dir = TempDir::new();
        let (converter, asked) = converter(manner);
        let space = Arc::new(AtomicU64::new(u64::MAX));
        let left = Arc::clone(&space);
        let conversions =
            Conversions::with_space(dir.path().join("conversions"), converter, move |_| {
                Ok(left.load(Ordering::SeqCst))
            })
            .unwrap();
        Made {
            conversions,
            asked,
            space,
            dir,
        }
    }

    impl Made {
        fn start(&self, user: i64, picture: bool) -> Result<String, ConversionError> {
            self.conversions.start(order(user, picture), 2)
        }

        async fn part(&self, id: &str, number: usize) -> Result<Part, ConversionError> {
            self.conversions.part(id, ALICE, number, 2).await
        }

        /// The number the stand-in wrote into the part, which is the part's own.
        async fn content(&self, id: &str, number: usize) -> u8 {
            match self.part(id, number).await.unwrap() {
                Part::File(path) => *fs::read(path).unwrap().last().unwrap(),
                Part::Nothing => panic!("the part {number} holds nothing"),
            }
        }

        /// The files of every conversion.
        fn files(&self) -> usize {
            let folders = fs::read_dir(self.dir.path().join("conversions")).unwrap();
            folders
                .filter_map(|folder| fs::read_dir(folder.ok()?.path()).ok())
                .map(Iterator::count)
                .sum()
        }

        fn folders(&self) -> usize {
            fs::read_dir(self.dir.path().join("conversions"))
                .unwrap()
                .count()
        }

        fn alive(&self) -> usize {
            self.asked.alive.load(Ordering::SeqCst)
        }

        fn parts(&self, id: &str) -> Vec<usize> {
            let sessions = self.conversions.lock();
            sessions[id].written.keys().copied().collect()
        }

        /// The parts of `id` there are, once ffmpeg waits with `last` written.
        fn paused_after(&self, id: &str, last: usize) -> Vec<usize> {
            wait_until("it gets that far", || self.parts(id).contains(&last));
            // Time to go further, if it wrongly did.
            thread::sleep(Duration::from_millis(100));
            let parts = self.parts(id);
            assert!(!parts.contains(&(last + 1)));
            parts
        }
    }

    fn wait_until(what: &str, holds: impl Fn() -> bool) {
        let started = Instant::now();
        while !holds() {
            assert!(started.elapsed() < PATIENT, "never: {what}");
            thread::sleep(Duration::from_millis(5));
        }
    }

    #[tokio::test]
    async fn a_film_is_written_from_its_beginning() {
        let made = conversions(Manner::Works);

        let id = made.start(ALICE, true).unwrap();

        assert_eq!(made.content(&id, 0).await, 0);
        assert_eq!(made.content(&id, 1).await, 1);
        assert_eq!(made.asked.starts(), [0]);
        let head = made.conversions.head(&id, ALICE, 2).await.unwrap();
        assert_eq!(*head, crate::conversion::fragments::made::head());
        let playlist = made.conversions.playlist(&id, ALICE).unwrap();
        assert!(playlist.contains("parts/199") && !playlist.contains("parts/200"));
        assert!(matches!(
            made.part(&id, 200).await,
            Err(ConversionError::NotFound)
        ));
    }

    #[tokio::test]
    async fn the_head_waits_for_ffmpeg() {
        let made = conversions(Manner::Works);
        let id = made.start(ALICE, true).unwrap();

        assert!(made.conversions.head(&id, ALICE, 2).await.is_ok());
    }

    #[tokio::test]
    async fn ffmpeg_waits_three_minutes_ahead_and_goes_on_at_two() {
        let made = conversions(Manner::Works);
        let id = made.start(ALICE, true).unwrap();

        assert_eq!(made.paused_after(&id, 30), (0..=30).collect::<Vec<_>>());
        assert_eq!(made.alive(), 1, "it waits, and didn't end");
        // At 54 s, it is still 126 s ahead.
        made.part(&id, 9).await.unwrap();
        made.paused_after(&id, 30);
        made.part(&id, 11).await.unwrap();
        made.paused_after(&id, 41);
        assert_eq!(made.asked.starts(), [0], "one ffmpeg all along");
    }

    #[tokio::test]
    async fn parts_a_minute_behind_the_player_are_deleted() {
        let made = conversions(Manner::Works);
        let id = made.start(ALICE, true).unwrap();
        made.paused_after(&id, 30);

        made.part(&id, 20).await.unwrap();

        let kept = made.paused_after(&id, 50);
        assert_eq!(kept.first(), Some(&10), "the last minute before 120 s");
        // The part being written waits as a file too, or not yet.
        wait_until("the files go", || made.files() <= kept.len() + 1);
    }

    #[tokio::test]
    async fn a_jump_starts_ffmpeg_there_and_a_short_one_waits_for_it() {
        let made = conversions(Manner::Works);
        let id = made.start(ALICE, true).unwrap();
        made.paused_after(&id, 30);

        assert_eq!(made.content(&id, 100).await, 100);
        assert_eq!(made.asked.starts(), [0, 600_000]);
        wait_until("the first ffmpeg ends", || made.alive() == 1);
        // Back to where nothing is any more.
        assert_eq!(made.content(&id, 0).await, 0);
        assert_eq!(made.asked.starts(), [0, 600_000, 0]);
        made.paused_after(&id, 30);
        // Just beyond the last part written, which is the thirtieth.
        assert_eq!(made.content(&id, 33).await, 33);
        assert_eq!(made.asked.starts().len(), 3);
    }

    #[tokio::test]
    async fn what_lies_before_the_part_asked_for_is_dropped() {
        let made = conversions(Manner::StartsEarly);

        let id = made.start(ALICE, false).unwrap();

        // Copied, it is asked for 10 ms later than the part starts.
        assert_eq!(made.content(&id, 100).await, 100);
        assert_eq!(made.paused_after(&id, 130).first(), Some(&100));
    }

    #[tokio::test]
    async fn a_film_the_chip_does_not_read_is_read_without_it_from_then_on() {
        let made = conversions(Manner::FailsOnGpu);
        let id = made.start(ALICE, true).unwrap();

        assert_eq!(made.content(&id, 0).await, 0);
        assert_eq!(made.content(&id, 100).await, 100);

        let runs = made.asked.runs.lock().unwrap().clone();
        assert_eq!(runs, [(0, true), (0, false), (600_000, false)]);
    }

    #[tokio::test]
    async fn a_film_ffmpeg_can_not_convert_is_given_up_on() {
        let made = conversions(Manner::Fails);

        let id = made.start(ALICE, false).unwrap();
        for _ in 0..6 {
            let part = made.part(&id, 0).await;
            assert!(matches!(part, Err(ConversionError::Failed)), "{part:?}");
        }

        assert_eq!(made.asked.starts().len(), MOST_FAILURES as usize);
    }

    #[tokio::test]
    async fn a_picture_that_ends_before_the_film_leaves_empty_parts() {
        let made = conversions(Manner::EndsEarly);
        let id = made.start(ALICE, true).unwrap();

        assert_eq!(made.content(&id, 194).await, 194);
        assert_eq!(made.part(&id, 195).await.unwrap(), Part::Nothing);
        assert_eq!(made.part(&id, 199).await.unwrap(), Part::Nothing);
        assert_eq!(made.asked.starts().len(), 2);
    }

    #[tokio::test]
    async fn one_left_alone_falls_asleep_wakes_up_and_is_forgotten_in_the_end() {
        let made = conversions(Manner::Works);
        let id = made.start(ALICE, true).unwrap();
        made.paused_after(&id, 30);

        made.conversions
            .tick(Instant::now() + ASLEEP_AFTER - Duration::from_secs(5));
        assert_eq!(made.alive(), 1, "not yet");
        made.conversions.tick(Instant::now() + ASLEEP_AFTER);
        wait_until("ffmpeg ends", || made.alive() == 0);
        wait_until("its files go", || made.files() == 0);
        assert!(made.conversions.running().is_empty());

        assert_eq!(made.content(&id, 3).await, 3, "the player is back");
        assert_eq!(made.asked.starts(), [0, 18_000]);

        made.conversions.tick(Instant::now() + FORGOTTEN_AFTER);
        assert!(matches!(
            made.part(&id, 3).await,
            Err(ConversionError::NotFound)
        ));
        wait_until("its folder goes", || made.folders() == 0);
    }

    #[tokio::test]
    async fn stopped_nothing_is_left_of_it() {
        for end in [
            (|made, id| made.conversions.stop(id, ALICE).unwrap()) as fn(&Made, &str),
            |made, id| made.conversions.stop_anyones(id).unwrap(),
            |made, _| made.conversions.end_all(),
        ] {
            let made = conversions(Manner::Works);
            let id = made.start(ALICE, true).unwrap();
            made.part(&id, 2).await.unwrap();

            end(&made, &id);

            wait_until("ffmpeg ends", || made.alive() == 0);
            wait_until("its folder goes", || made.folders() == 0);
            assert!(matches!(
                made.part(&id, 2).await,
                Err(ConversionError::NotFound)
            ));
            assert!(made.conversions.stop(&id, ALICE).is_err());
            assert!(made.conversions.stop_anyones(&id).is_err());
        }
    }

    #[tokio::test]
    async fn a_request_that_waits_ends_with_its_conversion() {
        let made = conversions(Manner::Hangs);
        let id = made.start(ALICE, true).unwrap();
        let conversions = made.conversions.clone();
        let waited = id.clone();
        let waiting =
            tokio::spawn(async move { conversions.part(&waited, ALICE, 0, 2).await.unwrap_err() });
        tokio::time::sleep(Duration::from_millis(100)).await;

        made.conversions.stop(&id, ALICE).unwrap();

        let ended = tokio::time::timeout(Duration::from_secs(2), waiting).await;
        assert!(matches!(ended, Ok(Ok(ConversionError::NotFound))));
    }

    #[tokio::test]
    async fn two_requests_far_apart_do_not_stop_each_others_ffmpeg_again_and_again() {
        let made = conversions(Manner::Works);
        let id = made.start(ALICE, true).unwrap();

        let (one, other) = tokio::join!(made.part(&id, 100), made.part(&id, 190));

        assert!(other.is_ok());
        assert!(one.is_ok() || matches!(one, Err(ConversionError::Failed)));
        assert!(made.asked.starts().len() <= 3);
    }

    #[tokio::test]
    async fn another_users_playback_is_unknown() {
        let made = conversions(Manner::Works);
        let id = made.start(ALICE, true).unwrap();
        let bob = 2;

        let conversions = &made.conversions;
        assert!(conversions.playlist(&id, bob).is_err());
        assert!(conversions.head(&id, bob, 2).await.is_err());
        assert!(conversions.part(&id, bob, 0, 2).await.is_err());
        assert!(conversions.stop(&id, bob).is_err());
        assert!(conversions.file_of(&id, bob).is_err());
        assert_eq!(conversions.file_of(&id, ALICE).unwrap(), 1);
    }

    #[test]
    fn only_as_many_pictures_as_allowed_are_converted_while_sound_is_free() {
        let made = conversions(Manner::Works);
        let first = made.start(1, true).unwrap();
        made.start(2, true).unwrap();

        assert!(matches!(made.start(3, true), Err(ConversionError::TooMany)));
        made.start(4, false).unwrap();
        let pictures: Vec<_> = made
            .conversions
            .running()
            .iter()
            .map(|one| one.picture)
            .collect();
        assert_eq!(pictures, [true, true, false], "the oldest first");

        made.conversions.stop_anyones(&first).unwrap();
        made.start(3, true).unwrap();
    }

    #[test]
    fn a_device_has_one_conversion_and_a_user_four() {
        let made = conversions(Manner::Works);
        let on = |device: i64| Order {
            device,
            ..order(ALICE, false)
        };
        let first = made.conversions.start(on(1), 2).unwrap();
        let again = made.conversions.start(on(1), 2).unwrap();
        assert!(made.conversions.playlist(&first, ALICE).is_err());
        assert!(made.conversions.playlist(&again, ALICE).is_ok());

        for device in 2..=4 {
            made.conversions.start(on(device), 2).unwrap();
        }
        assert!(matches!(
            made.conversions.start(on(5), 2),
            Err(ConversionError::TooMany)
        ));
        made.conversions.start(on(4), 2).unwrap();
        made.start(2, false).unwrap();
    }

    #[tokio::test]
    async fn a_nearly_full_drive_starts_no_conversion_and_stops_one() {
        let made = conversions(Manner::Works);
        made.space.store(ROOM_TO_START - 1, Ordering::SeqCst);
        assert!(matches!(
            made.start(ALICE, true),
            Err(ConversionError::DriveFull)
        ));

        made.space.store(ROOM_TO_START, Ordering::SeqCst);
        let id = made.start(ALICE, true).unwrap();
        made.paused_after(&id, 30);
        made.space.store(ROOM_TO_GO_ON - 1, Ordering::SeqCst);
        assert_eq!(made.content(&id, 30).await, 30, "what is there still plays");
        wait_until("ffmpeg ends", || made.alive() == 0);
        assert!(matches!(
            made.part(&id, 33).await,
            Err(ConversionError::DriveFull)
        ));
    }

    #[test]
    fn what_a_cut_off_server_left_is_deleted_at_the_start() {
        let dir = TempDir::new();
        dir.write("conversions/old/1-7", b"part");
        let folder = dir.path().join("conversions");

        Conversions::in_folder(folder.clone(), converter(Manner::Works).0).unwrap();

        assert_eq!(fs::read_dir(folder).unwrap().count(), 0);
    }
}
