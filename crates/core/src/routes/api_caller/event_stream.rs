//! The answer that streams: `text/event-stream`, as every module sends its events.

use std::time::{Duration, SystemTime};

use axum::{
    body::Body,
    http::{HeaderName, Response},
    response::{
        sse::{Event, KeepAlive, Sse},
        IntoResponse,
    },
};
use futures::{Stream, StreamExt};

use crate::models::Sessions;

/// Well inside the app's 45 s without a byte before it calls the stream dead.
const KEEP_ALIVE: Duration = Duration::from_secs(10);

/// nginx, in front of a server, would otherwise hold the events back to fill its buffer.
const X_ACCEL_BUFFERING: HeaderName = HeaderName::from_static("x-accel-buffering");

/// `events` as they come, until they end or `session`'s token runs out: a signed-out or disabled
/// account hears nothing past that.
pub fn event_stream(
    session: &Sessions,
    events: impl Stream<Item = Result<Event, axum::Error>> + Send + 'static,
) -> Response<Body> {
    let left = session
        .session_token_expiration_date
        .duration_since(SystemTime::now())
        .unwrap_or_default();
    let stream = events.take_until(tokio::time::sleep(left));
    let sse = Sse::new(stream).keep_alive(KeepAlive::new().interval(KEEP_ALIVE));
    ([(X_ACCEL_BUFFERING, "no")], sse).into_response()
}
