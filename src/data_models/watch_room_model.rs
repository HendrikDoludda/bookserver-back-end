//! The bodies of the watch room routes: what a room plays, where it is, who is in it, and the
//! commands its members send.

use serde::{Deserialize, Serialize};

/// What a room plays: a movie or an episode on the room's media server, by that server's own id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomItem {
    pub id: String,
    pub kind: RoomItemKind,
    pub title: String,
    /// An episode's show.
    #[serde(default)]
    pub show_title: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RoomItemKind {
    Movie,
    Episode,
}

/// `POST /watch_rooms`' body: the media server the item is on — its own id, which each member's
/// app matches to a server it is signed in to, and its name for one that isn't — and where the
/// item starts.
#[derive(Debug, Deserialize)]
pub struct NewWatchRoom {
    pub server_id: String,
    pub server_name: String,
    pub item: RoomItem,
    pub position_ms: u64,
}

/// `POST /watch_room_memberships`' body: a room's code, in any case, with spaces or dashes.
#[derive(Debug, Deserialize)]
pub struct RoomCode {
    pub code: String,
}

/// Where a room is. While `playing` and not `waiting`, it is at `position_ms` plus the time since
/// `at_ms`; otherwise at `position_ms`. `revision` rises with every change, and a member's `ready`
/// names the one it is ready for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RoomState {
    pub item: RoomItem,
    pub playing: bool,
    /// Holding its play until every connected member is ready, or the wait runs out.
    pub waiting: bool,
    pub position_ms: u64,
    /// The server's clock, in milliseconds since 1970, when the room was at `position_ms`.
    pub at_ms: u64,
    pub revision: u64,
}

/// A member of a room: `ready` for the room's wait, `connected` while its event stream is open.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RoomMember {
    pub user_id: i64,
    pub username: String,
    pub ready: bool,
    pub connected: bool,
}

/// A room as its members see it, with the server's clock as it answers.
#[derive(Debug, Serialize)]
pub struct RoomView {
    pub id: String,
    pub code: String,
    pub server_id: String,
    pub server_name: String,
    pub state: RoomState,
    pub members: Vec<RoomMember>,
    pub server_time_ms: u64,
}

/// `POST /watch_rooms/{id}/commands`' body, by its `action`: where the sender's player is, or the
/// revision it is ready for.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum RoomCommand {
    Play { position_ms: u64 },
    Pause { position_ms: u64 },
    Seek { position_ms: u64 },
    Item { item: RoomItem, position_ms: u64 },
    Ready { revision: u64 },
}
