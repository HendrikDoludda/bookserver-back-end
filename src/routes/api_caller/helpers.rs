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

#[cfg(test)]
mod tests {
    use axum::{
        body::Body,
        http::{Request, StatusCode},
    };

    use axum::Router;

    use crate::{
        routes::email_helper::Mailer,
        test_support::{add_session, authorized, call, insert_user, json, unix_now, TempDatabase},
    };

    use crate::routes::api_routes::core_app;
    use crate::test_support::{bare, logged_in};

    #[tokio::test]
    async fn the_server_says_what_it_is_to_anyone_and_its_release_only_to_a_signed_in_caller() {
        use crate::data_models::server_model::ApiVersions;

        let temp = TempDatabase::open();
        let user = temp
            .db
            .setup_new_transaction(|conn| Ok(insert_user(conn, "alice")))
            .unwrap();
        add_session(&temp, user, "d1", "live", "live-refresh", unix_now() + 600);
        add_session(
            &temp,
            user,
            "d2",
            "expired",
            "expired-refresh",
            unix_now() - 1,
        );
        let app = core_app(temp.core_state(Mailer::Disabled));
        let served = ApiVersions::SERVED;
        let to_anyone = serde_json::json!({
            "name": "bookserver",
            "api": { "current": served.current, "oldest": served.oldest },
        });

        let mut without_a_session = vec![bare("GET", "/api/v1/server")];
        for token in ["expired", "unknown", "live-refresh"] {
            without_a_session.push(authorized("GET", "/api/v1/server", token, None));
        }
        without_a_session.push(
            Request::get("/api/v1/server")
                .header("authorization", "Basic live")
                .body(Body::empty())
                .unwrap(),
        );
        for request in without_a_session {
            let sent = format!("{:?}", request.headers().get("authorization"));
            let (status, headers, body) = call(&app, request).await;
            assert_eq!(status, StatusCode::OK, "{sent}");
            assert_eq!(json(&body), to_anyone, "{sent}");
            assert_eq!(headers["cache-control"], "no-store", "{sent}");
        }

        let (status, headers, body) =
            call(&app, authorized("GET", "/api/v1/server", "live", None)).await;
        assert_eq!(status, StatusCode::OK);
        let mut signed_in = to_anyone.clone();
        signed_in["version"] = env!("CARGO_PKG_VERSION").into();
        assert_eq!(json(&body), signed_in);
        assert_eq!(headers["cache-control"], "no-store");
    }

    #[tokio::test]
    async fn a_route_not_built_yet_answers_501_json_to_a_logged_in_caller_only() {
        use crate::routes::api_caller::helpers::not_implemented;
        use axum::routing::get;
        let temp = TempDatabase::open();
        let member = logged_in(&temp, "bob", "member");
        let app = Router::new()
            .route("/api/v1/unbuilt", get(not_implemented))
            .with_state(temp.core_state(Mailer::Disabled));

        let (status, _, body) =
            call(&app, authorized("GET", "/api/v1/unbuilt", &member, None)).await;
        assert_eq!(status, StatusCode::NOT_IMPLEMENTED);
        assert_eq!(
            json(&body),
            serde_json::json!({ "error": "not_implemented" })
        );
        let (status, _, _) = call(&app, bare("GET", "/api/v1/unbuilt")).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }
}
