//! Watching together: rooms that keep their members' players at one place, and each room's event
//! stream.

use std::{
    sync::Arc,
    time::{Duration, SystemTime},
};

use axum::{
    body::Body,
    extract::State,
    http::{HeaderName, Response, StatusCode},
    response::{
        sse::{Event, KeepAlive, Sse},
        IntoResponse,
    },
    Json,
};
use futures::StreamExt;

use crate::{
    data_models::watch_room_model::{NewWatchRoom, RoomCode, RoomCommand},
    routes::watch_rooms::{viewer, Now, RoomEvent, WatchRooms},
};
use bookserver_core::{db::Database, error_types::AppErrors};

use bookserver_core::routes::api_caller::{
    extractors::{AuthSession, JsonBody, PathParams},
    helpers::no_store,
};

/// Well inside the app's 45 s without a byte before it calls the stream dead.
const KEEP_ALIVE: Duration = Duration::from_secs(10);

/// nginx, in front of a server, would otherwise hold the events back to fill its buffer.
const X_ACCEL_BUFFERING: HeaderName = HeaderName::from_static("x-accel-buffering");

/// `POST /api/v1/watch_rooms` with `{"server_id", "server_name", "item", "position_ms"}`: 201 with
/// the new room, the caller its one member; they leave any room they were in.
pub async fn start_watch_room(
    AuthSession(session): AuthSession,
    State(db): State<Arc<Database>>,
    State(rooms): State<WatchRooms>,
    JsonBody(new): JsonBody<NewWatchRoom>,
) -> Result<Response<Body>, AppErrors> {
    let viewer = viewer(db, session.user_id).await?;
    let room = rooms.start(viewer, new, Now::current())?;
    Ok(no_store((StatusCode::CREATED, Json(room))))
}

/// `POST /api/v1/watch_room_memberships` with `{"code"}`: the room joined; 404 `not_found` for a
/// code no open room has, 409 `room_full`, 429 `too_many_room_codes` after too many wrong ones.
pub async fn join_watch_room(
    AuthSession(session): AuthSession,
    State(db): State<Arc<Database>>,
    State(rooms): State<WatchRooms>,
    JsonBody(RoomCode { code }): JsonBody<RoomCode>,
) -> Result<Response<Body>, AppErrors> {
    let viewer = viewer(db, session.user_id).await?;
    Ok(no_store(Json(rooms.join(viewer, &code, Now::current())?)))
}

/// `GET /api/v1/watch_rooms/{id}`: the room with the server's clock, which the app also pings.
pub async fn get_watch_room(
    AuthSession(session): AuthSession,
    State(rooms): State<WatchRooms>,
    PathParams(id): PathParams<String>,
) -> Result<Response<Body>, AppErrors> {
    Ok(no_store(Json(rooms.view(
        &id,
        session.user_id,
        Now::current(),
    )?)))
}

/// `POST /api/v1/watch_rooms/{id}/commands` with `{"action", …}`: the room after it.
pub async fn send_room_command(
    AuthSession(session): AuthSession,
    State(rooms): State<WatchRooms>,
    PathParams(id): PathParams<String>,
    JsonBody(command): JsonBody<RoomCommand>,
) -> Result<Response<Body>, AppErrors> {
    let room = rooms.command(&id, session.user_id, command, Now::current())?;
    Ok(no_store(Json(room)))
}

/// `DELETE /api/v1/watch_rooms/{id}/my_membership`: 204; the room ends with its last member.
pub async fn leave_watch_room(
    AuthSession(session): AuthSession,
    State(rooms): State<WatchRooms>,
    PathParams(id): PathParams<String>,
) -> Result<StatusCode, AppErrors> {
    rooms.leave(&id, session.user_id, Now::current())?;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /api/v1/watch_rooms/{id}/events`: `text/event-stream` of the room's `state`, `members`
/// and `ended`, starting with its state and members. It closes when the caller's session token
/// runs out, so a signed-out or disabled account stops hearing the room.
pub async fn watch_room_events(
    AuthSession(session): AuthSession,
    State(rooms): State<WatchRooms>,
    PathParams(id): PathParams<String>,
) -> Result<Response<Body>, AppErrors> {
    let events = rooms.subscribe(&id, session.user_id)?;
    let left = session
        .session_token_expiration_date
        .duration_since(SystemTime::now())
        .unwrap_or_default();
    let stream = events
        .into_stream()
        .map(sse_event)
        .take_until(tokio::time::sleep(left));
    let sse = Sse::new(stream).keep_alive(KeepAlive::new().interval(KEEP_ALIVE));
    Ok(([(X_ACCEL_BUFFERING, "no")], sse).into_response())
}

fn sse_event(event: RoomEvent) -> Result<Event, axum::Error> {
    match event {
        RoomEvent::State(state) => Event::default().event("state").json_data(state),
        RoomEvent::Members(members) => Event::default().event("members").json_data(members),
        // An event without data is never handed to a browser's EventSource.
        RoomEvent::Ended => Ok(Event::default().event("ended").data("{}")),
    }
}
