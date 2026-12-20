//! The admin's invites, and the switch that opens sign-up to everyone.

use std::{sync::Arc, time::SystemTime};

use axum::{
    body::Body,
    extract::State,
    http::{Response, StatusCode},
    Json,
};

use crate::{
    data_models::users_model::{OpenInvite, SignUpSettings},
    db::Database,
    error_types::AppErrors,
    routes::invites::{
        create_invite, open_invites, set_sign_up_settings, sign_up_settings, withdraw_invite,
    },
};

use super::{
    extractors::{AdminSession, JsonBody, PathParams},
    helpers::no_store,
};

/// `POST /api/v1/invites`: 201 with a new invite; its code is in this answer only.
pub async fn add_invite(
    AdminSession(admin): AdminSession,
    State(db): State<Arc<Database>>,
) -> Result<Response<Body>, AppErrors> {
    let invite = create_invite(db, admin.user_id, SystemTime::now()).await?;
    Ok(no_store((StatusCode::CREATED, Json(invite))))
}

/// `GET /api/v1/invites`: the invites nobody signed up with yet and still within their time,
/// newest first, without their codes.
pub async fn list_invites(
    _admin: AdminSession,
    State(db): State<Arc<Database>>,
) -> Result<Json<Vec<OpenInvite>>, AppErrors> {
    Ok(Json(open_invites(db, SystemTime::now()).await?))
}

/// `DELETE /api/v1/invites/{id}`: 204; 404 `invite_not_found` once it was used or is gone.
pub async fn remove_invite(
    _admin: AdminSession,
    State(db): State<Arc<Database>>,
    PathParams(invite_id): PathParams<i64>,
) -> Result<StatusCode, AppErrors> {
    withdraw_invite(db, invite_id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /api/v1/settings/sign_up`: `{"open"}`, whether anyone may sign up.
pub async fn get_sign_up_settings(
    _admin: AdminSession,
    State(db): State<Arc<Database>>,
) -> Result<Json<SignUpSettings>, AppErrors> {
    Ok(Json(sign_up_settings(db).await?))
}

/// `PUT /api/v1/settings/sign_up` with `{"open"}`: answers the settings now.
pub async fn replace_sign_up_settings(
    _admin: AdminSession,
    State(db): State<Arc<Database>>,
    JsonBody(settings): JsonBody<SignUpSettings>,
) -> Result<Json<SignUpSettings>, AppErrors> {
    Ok(Json(set_sign_up_settings(db, settings).await?))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;

    use crate::{
        routes::email_helper::Mailer,
        test_support::{authorized, call, json, TempDatabase},
    };

    use crate::routes::api_routes::core_app;
    use crate::test_support::{logged_in, post_json, sign_up_body};

    #[tokio::test]
    async fn an_admin_hands_out_invites_and_opens_or_closes_sign_up() {
        let temp = TempDatabase::open();
        let carol = logged_in(&temp, "carol", "admin");
        let bob = logged_in(&temp, "bob", "member");
        let app = core_app(temp.core_state(Mailer::Disabled));
        let open = serde_json::json!({ "open": true });

        for (method, uri, body) in [
            ("POST", "/api/v1/invites", None),
            ("GET", "/api/v1/invites", None),
            ("DELETE", "/api/v1/invites/1", None),
            ("GET", "/api/v1/settings/sign_up", None),
            ("PUT", "/api/v1/settings/sign_up", Some(open.clone())),
        ] {
            let (status, _, answer) = call(&app, authorized(method, uri, &bob, body)).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{method} {uri}");
            assert_eq!(json(&answer), serde_json::json!({ "error": "forbidden" }));
        }

        let (status, headers, answer) =
            call(&app, authorized("POST", "/api/v1/invites", &carol, None)).await;
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(headers.get("cache-control").unwrap(), "no-store");
        let invite = json(&answer);
        let code = invite["code"].as_str().unwrap().to_string();
        assert_eq!(code.len(), 16);
        let (status, _, answer) =
            call(&app, authorized("GET", "/api/v1/invites", &carol, None)).await;
        assert_eq!(status, StatusCode::OK);
        let listed = json(&answer);
        assert_eq!(listed[0]["id"], invite["id"]);
        assert_eq!(listed[0]["created_by"], "carol");
        assert_eq!(listed[0]["expires_at"], invite["expires_at"]);
        assert_eq!(
            listed[0]["expires_at"].as_i64().unwrap() - listed[0]["created_at"].as_i64().unwrap(),
            7 * 24 * 60 * 60
        );
        assert!(
            !answer.windows(code.len()).any(|w| w == code.as_bytes()),
            "no code in the list"
        );

        let mut dave = sign_up_body("dave", "dave@example.com");
        dave["invite_code"] = code.clone().into();
        let (status, _, _) = call(&app, post_json("/api/v1/auth/register", dave)).await;
        assert_eq!(status, StatusCode::OK);
        let (_, _, answer) = call(&app, authorized("GET", "/api/v1/invites", &carol, None)).await;
        assert_eq!(json(&answer), serde_json::json!([]), "used up");
        let used = format!("/api/v1/invites/{}", invite["id"]);
        let (status, _, answer) = call(&app, authorized("DELETE", &used, &carol, None)).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(
            json(&answer),
            serde_json::json!({ "error": "invite_not_found" })
        );

        let (_, _, answer) = call(&app, authorized("POST", "/api/v1/invites", &carol, None)).await;
        let withdrawn = json(&answer);
        let uri = format!("/api/v1/invites/{}", withdrawn["id"]);
        let (status, _, _) = call(&app, authorized("DELETE", &uri, &carol, None)).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        let mut erin = sign_up_body("erin", "erin@example.com");
        erin["invite_code"] = withdrawn["code"].clone();
        let (status, _, answer) = call(&app, post_json("/api/v1/auth/register", erin)).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(
            json(&answer),
            serde_json::json!({ "error": "invalid_invite" })
        );

        let switch = "/api/v1/settings/sign_up";
        let (status, _, answer) = call(&app, authorized("GET", switch, &carol, None)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json(&answer), serde_json::json!({ "open": false }));
        let (status, _, answer) = call(&app, authorized("PUT", switch, &carol, Some(open))).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json(&answer), serde_json::json!({ "open": true }));
        let (status, _, _) = call(
            &app,
            post_json(
                "/api/v1/auth/register",
                sign_up_body("erin", "erin@example.com"),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "no invite needed while open");
        let (_, _, answer) = call(&app, authorized("GET", switch, &carol, None)).await;
        assert_eq!(json(&answer), serde_json::json!({ "open": true }));
        let unreadable = Some(serde_json::json!({ "open": "yes" }));
        let (status, _, _) = call(&app, authorized("PUT", switch, &carol, unreadable)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }
}
