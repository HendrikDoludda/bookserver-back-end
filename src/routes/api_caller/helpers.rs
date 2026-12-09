use axum::{
    body::Body,
    http::{header, Response, StatusCode},
    response::IntoResponse,
    Json,
};

use crate::{
    data_models::server_model::{ApiVersions, ServerInfo},
    error_types::error_response,
};

use super::extractors::AuthSession;

/// Simple liveness check.
pub async fn ping_server() -> impl IntoResponse {
    (StatusCode::OK, "pong")
}

/// `GET /api/v1/server`, before sign-in too: that a bookserver answers here, the API versions it
/// serves, and to a signed-in caller its release version.
pub async fn server_info(session: Option<AuthSession>) -> Response<Body> {
    // Kept nowhere: a copy would outlive a server update, and the answer differs by caller.
    no_store(Json(ServerInfo {
        name: "bookserver",
        api: ApiVersions::SERVED,
        version: session.map(|_| env!("CARGO_PKG_VERSION")),
    }))
}

/// The answer of every route whose handler isn't built yet — to a logged-in caller only, like
/// the handler that will replace it.
pub async fn not_implemented(_session: AuthSession) -> Response<Body> {
    error_response(StatusCode::NOT_IMPLEMENTED, "not_implemented")
}

/// The router's answer for a path no route matches.
pub async fn not_found() -> Response<Body> {
    error_response(StatusCode::NOT_FOUND, "not_found")
}

/// The router's answer for a path that exists, but not with this method.
pub async fn method_not_allowed() -> Response<Body> {
    error_response(StatusCode::METHOD_NOT_ALLOWED, "method_not_allowed")
}

/// For answers that carry tokens: no client or proxy may keep a copy.
pub(super) fn no_store(body: impl IntoResponse) -> Response<Body> {
    ([(header::CACHE_CONTROL, "no-store")], body).into_response()
}
