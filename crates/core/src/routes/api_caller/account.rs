//! The account handlers: a user's own account, and the changes they make to it.

use std::{sync::Arc, time::SystemTime};

use axum::{extract::State, http::StatusCode, Json};

use crate::{
    data_models::{
        authentication_model::{
            ChangeEmailRequest, ChangePasswordRequest, ChangeUserNameRequest,
            ConfirmEmailChangeRequest, DeviceSession,
        },
        users_model::UserSummary,
    },
    db::Database,
    error_types::AppErrors,
    models::WithId,
    routes::{
        account_management::{self, ChangeNotice, EmailChangeRequested},
        account_sessions, audit,
        email_helper::Mailer,
    },
};

use super::extractors::{AuthSession, ClientAddress, JsonBody, PathParams};

/// `GET /api/v1/account`: the signed-in user's own account, with their role.
pub async fn get_account(
    AuthSession(session): AuthSession,
    State(db): State<Arc<Database>>,
) -> Result<Json<WithId<UserSummary>>, AppErrors> {
    Ok(Json(
        account_management::own_account(db, session.user_id).await?,
    ))
}

/// `GET /api/v1/account/sessions`: the devices the user is signed in on, this one marked.
pub async fn list_sessions(
    AuthSession(session): AuthSession,
    State(db): State<Arc<Database>>,
) -> Result<Json<Vec<WithId<DeviceSession>>>, AppErrors> {
    Ok(Json(
        account_sessions::own_sessions(db, session.user_id, session.session_id, SystemTime::now())
            .await?,
    ))
}

/// `DELETE /api/v1/account/sessions/{id}`: signs one of the user's devices out.
pub async fn end_device_session(
    AuthSession(session): AuthSession,
    State(db): State<Arc<Database>>,
    client: ClientAddress,
    PathParams(session_id): PathParams<i64>,
) -> Result<StatusCode, AppErrors> {
    account_sessions::end_own_session(db, session.user_id, session_id).await?;
    audit::device_signed_out(session.user_id, session_id, &client);
    Ok(StatusCode::NO_CONTENT)
}

/// `PUT /api/v1/account/password`: ends the user's other sessions; this one stays. A notice goes
/// to the account's address in the background.
pub async fn change_password(
    session: AuthSession,
    State(db): State<Arc<Database>>,
    State(mailer): State<Mailer>,
    client: ClientAddress,
    JsonBody(request): JsonBody<ChangePasswordRequest>,
) -> Result<StatusCode, AppErrors> {
    let AuthSession(session) = session;
    account_management::change_password(
        Arc::clone(&db),
        session.user_id,
        session.session_id,
        request,
        SystemTime::now(),
    )
    .await?;
    audit::password_changed(session.user_id, &client);
    tokio::spawn(account_management::send_change_notice(
        db,
        mailer,
        session.user_id,
        ChangeNotice::PasswordChanged,
    ));
    Ok(StatusCode::NO_CONTENT)
}

/// `PUT /api/v1/account/username`
pub async fn change_username(
    session: AuthSession,
    State(db): State<Arc<Database>>,
    JsonBody(request): JsonBody<ChangeUserNameRequest>,
) -> Result<StatusCode, AppErrors> {
    account_management::change_username(db, session.0.user_id, request).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `PUT /api/v1/account/email`: 202 while a code goes to the new address in the background, or
/// 204 when email is off and the address changed at once.
pub async fn change_email(
    session: AuthSession,
    State(db): State<Arc<Database>>,
    State(mailer): State<Mailer>,
    JsonBody(request): JsonBody<ChangeEmailRequest>,
) -> Result<StatusCode, AppErrors> {
    let user_id = session.0.user_id;
    let now = SystemTime::now();
    let requested =
        account_management::request_email_change(Arc::clone(&db), &mailer, user_id, request, now)
            .await?;
    match requested {
        EmailChangeRequested::Applied => Ok(StatusCode::NO_CONTENT),
        EmailChangeRequested::AwaitsCode { new_email } => {
            tokio::spawn(account_management::send_email_change_code(
                db, mailer, user_id, new_email, now,
            ));
            Ok(StatusCode::ACCEPTED)
        }
    }
}

/// `POST /api/v1/account/email/confirm`: a notice goes to the old address in the background.
pub async fn confirm_email_change(
    session: AuthSession,
    State(db): State<Arc<Database>>,
    State(mailer): State<Mailer>,
    JsonBody(request): JsonBody<ConfirmEmailChangeRequest>,
) -> Result<StatusCode, AppErrors> {
    let user_id = session.0.user_id;
    let change = account_management::confirm_email_change(
        Arc::clone(&db),
        user_id,
        request,
        SystemTime::now(),
    )
    .await?;
    tokio::spawn(account_management::send_change_notice(
        db,
        mailer,
        user_id,
        ChangeNotice::EmailChanged(change),
    ));
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use axum::{
        body::Body,
        http::{Request, StatusCode},
    };

    use std::time::Duration;

    use crate::{
        routes::email_helper::Mailer,
        test_support::{authorized, call, code_in, insert_user, json, TempDatabase},
    };

    use crate::routes::api_routes::core_app;
    use crate::test_support::{
        add_alice_with_password, guarded, log_in_as_alice, logged_in, post_json, sign_in_with,
        with_password,
    };

    #[tokio::test]
    async fn every_user_reads_their_own_account_with_their_role() {
        let temp = TempDatabase::open();
        let member = logged_in(&temp, "bob", "member");
        let admin = logged_in(&temp, "alice", "admin");
        let app = core_app(temp.core_state(Mailer::Disabled));

        for (token, username, role) in [(&member, "bob", "member"), (&admin, "alice", "admin")] {
            let (status, _, body) =
                call(&app, authorized("GET", "/api/v1/account", token, None)).await;
            assert_eq!(status, StatusCode::OK, "{username}");
            let account = json(&body);
            assert_eq!(account["username"], username);
            assert_eq!(account["email"], format!("{username}@example.com"));
            assert_eq!(account["role"], role);
            assert!(account["id"].is_i64());
            assert!(account.get("password_hash").is_none(), "{account}");
            assert!(
                !String::from_utf8_lossy(&body).contains("not-a-hash"),
                "the stored hash never goes out"
            );
        }
    }

    #[tokio::test]
    async fn a_user_lists_their_signed_in_devices_and_signs_one_out_but_never_another_users() {
        let temp = TempDatabase::open();
        logged_in(&temp, "alice", "member");
        with_password(&temp, "alice", "alice's password").await;
        let bob = logged_in(&temp, "bob", "member");
        let app = core_app(temp.core_state(Mailer::Disabled));
        let (_, first) = sign_in_with(&app, "alice", "alice's password").await;
        let (_, second) = sign_in_with(&app, "alice", "alice's password").await;
        let first = first["session_token"].as_str().unwrap().to_string();
        let second = second["session_token"].as_str().unwrap().to_string();
        let list = |token: &str| authorized("GET", "/api/v1/account/sessions", token, None);

        let (status, _, body) = call(&app, list(&first)).await;

        assert_eq!(status, StatusCode::OK);
        let sessions = json(&body);
        let sessions = sessions.as_array().unwrap();
        assert_eq!(sessions.len(), 3, "the two sign-ins and the one before");
        for session in sessions {
            let keys: std::collections::BTreeSet<&str> = session
                .as_object()
                .unwrap()
                .keys()
                .map(String::as_str)
                .collect();
            assert_eq!(
                keys,
                std::collections::BTreeSet::from([
                    "id",
                    "device_name",
                    "platform",
                    "created_at",
                    "last_used_at",
                    "current"
                ]),
                "never a token"
            );
        }
        let current: Vec<&serde_json::Value> = sessions
            .iter()
            .filter(|session| session["current"] == true)
            .collect();
        assert_eq!(current.len(), 1);
        let (_, _, body) = call(&app, list(&second)).await;
        let second_id = json(&body)
            .as_array()
            .unwrap()
            .iter()
            .find(|session| session["current"] == true)
            .unwrap()["id"]
            .as_i64()
            .unwrap();
        assert_ne!(current[0]["id"].as_i64().unwrap(), second_id);
        let end = |token: &str, id: i64| {
            authorized(
                "DELETE",
                &format!("/api/v1/account/sessions/{id}"),
                token,
                None,
            )
        };

        let (status, _, body) = call(&app, end(&bob, second_id)).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(json(&body)["error"], "not_found");
        let (status, _, _) = call(&app, list(&second)).await;
        assert_eq!(status, StatusCode::OK, "bob can't sign alice out");

        let (status, _, _) = call(&app, end(&first, second_id)).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        let (status, _, _) = call(&app, list(&second)).await;
        assert_eq!(
            status,
            StatusCode::UNAUTHORIZED,
            "that device is signed out"
        );
        let (status, _, body) = call(&app, list(&first)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json(&body).as_array().unwrap().len(), 2);
        let (status, _, _) = call(&app, end(&first, second_id)).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "already gone");
    }

    #[tokio::test]
    async fn changing_the_password_over_http() {
        let temp = TempDatabase::open();
        add_alice_with_password(&temp).await;
        let (mailer, sent) = Mailer::capture();
        let app = core_app(temp.core_state(mailer));
        let (_, _, body) = call(&app, log_in_as_alice()).await;
        let this_device = json(&body)["session_token"].as_str().unwrap().to_string();
        let (_, _, body) = call(&app, log_in_as_alice()).await;
        let other_device = json(&body)["session_token"].as_str().unwrap().to_string();

        let refused = serde_json::json!({
            "current_password": "wrong horse battery",
            "new_password": "battery staple horse",
            "new_password_repeat": "battery staple horse",
        });
        let (status, _, _) = call(
            &app,
            authorized(
                "PUT",
                "/api/v1/account/password",
                &this_device,
                Some(refused),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);

        let change = serde_json::json!({
            "current_password": "correct horse battery",
            "new_password": "battery staple horse",
            "new_password_repeat": "battery staple horse",
        });
        let (status, _, body) = call(
            &app,
            authorized(
                "PUT",
                "/api/v1/account/password",
                &this_device,
                Some(change),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert!(body.is_empty());

        // The notice goes out in a background task; give it up to two seconds.
        for _ in 0..200 {
            if !sent.lock().unwrap().is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        {
            let sent = sent.lock().unwrap();
            assert_eq!(
                sent.len(),
                1,
                "a notice for the change, none for the refused one"
            );
            assert_eq!(sent[0].email, "alice@example.com");
            assert_eq!(sent[0].subject, "Your password was changed");
        }

        let (status, _, _) = call(&app, guarded(Some(&format!("Bearer {this_device}")))).await;
        assert_eq!(status, StatusCode::OK, "this session stays");
        let (status, _, _) = call(&app, guarded(Some(&format!("Bearer {other_device}")))).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "the other device's ended");
        let (status, _, _) = call(&app, log_in_as_alice()).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "the old password");
        let with_the_new_password = post_json(
            "/api/v1/auth/login",
            serde_json::json!({
                "username_or_email": "alice",
                "password": "battery staple horse",
                "device_name": "phone",
                "platform": "ios",
            }),
        );
        let (status, _, _) = call(&app, with_the_new_password).await;
        assert_eq!(status, StatusCode::OK, "the new password");
    }

    #[tokio::test]
    async fn changing_the_username_over_http() {
        let temp = TempDatabase::open();
        add_alice_with_password(&temp).await;
        temp.db
            .setup_new_transaction(|conn| Ok(insert_user(conn, "bob")))
            .unwrap();
        let app = core_app(temp.core_state(Mailer::Disabled));
        let (_, _, body) = call(&app, log_in_as_alice()).await;
        let session = json(&body)["session_token"].as_str().unwrap().to_string();
        let rename = |name: &str| {
            authorized(
                "PUT",
                "/api/v1/account/username",
                &session,
                Some(serde_json::json!({ "new_username": name })),
            )
        };

        let (status, _, body) = call(&app, rename("BOB")).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(
            json(&body),
            serde_json::json!({ "error": "username_taken" })
        );
        let (status, _, body) = call(&app, rename("al")).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(
            json(&body),
            serde_json::json!({ "error": "invalid_username" })
        );
        let (status, _, body) = call(&app, rename("alicia")).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert!(body.is_empty());

        let as_alicia = post_json(
            "/api/v1/auth/login",
            serde_json::json!({
                "username_or_email": "alicia",
                "password": "correct horse battery",
                "device_name": "phone",
                "platform": "ios",
            }),
        );
        let (status, _, _) = call(&app, as_alicia).await;
        assert_eq!(status, StatusCode::OK, "the new name logs in");
    }

    fn log_in_as(email: &str) -> Request<Body> {
        post_json(
            "/api/v1/auth/login",
            serde_json::json!({
                "username_or_email": email,
                "password": "correct horse battery",
                "device_name": "phone",
                "platform": "ios",
            }),
        )
    }

    #[tokio::test]
    async fn changing_the_email_over_http() {
        let temp = TempDatabase::open();
        add_alice_with_password(&temp).await;
        let (mailer, sent) = Mailer::capture();
        let app = core_app(temp.core_state(mailer));
        let (_, _, body) = call(&app, log_in_as_alice()).await;
        let session = json(&body)["session_token"].as_str().unwrap().to_string();

        let change = serde_json::json!({
            "new_email": "alice.new@example.com",
            "password": "correct horse battery",
        });
        let (status, _, body) = call(
            &app,
            authorized("PUT", "/api/v1/account/email", &session, Some(change)),
        )
        .await;
        assert_eq!(status, StatusCode::ACCEPTED);
        assert!(body.is_empty());

        // The mail goes out in a background task; give it up to two seconds.
        for _ in 0..200 {
            if !sent.lock().unwrap().is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let code = {
            let sent = sent.lock().unwrap();
            assert_eq!(sent.len(), 1);
            assert_eq!(sent[0].email, "alice.new@example.com");
            code_in(&sent[0])
        };
        let (status, _, body) = call(
            &app,
            authorized(
                "POST",
                "/api/v1/account/email/confirm",
                &session,
                Some(serde_json::json!({ "code": code })),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert!(body.is_empty());

        for _ in 0..200 {
            if sent.lock().unwrap().len() > 1 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        {
            let sent = sent.lock().unwrap();
            assert_eq!(sent.len(), 2);
            assert_eq!(sent[1].email, "alice@example.com", "the old address");
            assert_eq!(sent[1].subject, "Your email address was changed");
            assert!(
                sent[1].body.contains("is now alice.new@example.com."),
                "{}",
                sent[1].body
            );
        }

        let (status, _, _) = call(&app, log_in_as("alice.new@example.com")).await;
        assert_eq!(status, StatusCode::OK, "the new address logs in");
        let (status, _, _) = call(&app, log_in_as("alice@example.com")).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "the old one doesn't");
    }

    #[tokio::test]
    async fn changing_the_email_without_mail_over_http() {
        let temp = TempDatabase::open();
        add_alice_with_password(&temp).await;
        temp.db
            .setup_new_transaction(|conn| Ok(insert_user(conn, "bob")))
            .unwrap();
        let app = core_app(temp.core_state(Mailer::Disabled));
        let (_, _, body) = call(&app, log_in_as_alice()).await;
        let session = json(&body)["session_token"].as_str().unwrap().to_string();
        let change_to = |email: &str| {
            authorized(
                "PUT",
                "/api/v1/account/email",
                &session,
                Some(serde_json::json!({
                    "new_email": email,
                    "password": "correct horse battery",
                })),
            )
        };

        let (status, _, body) = call(&app, change_to("bob@example.com")).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(json(&body), serde_json::json!({ "error": "email_taken" }));
        let (status, _, body) = call(&app, change_to("ALICE@example.com")).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(
            json(&body),
            serde_json::json!({ "error": "email_unchanged" })
        );
        let (status, _, _) = call(&app, change_to("alice.new@example.com")).await;
        assert_eq!(status, StatusCode::NO_CONTENT, "applied at once");

        let (status, _, _) = call(&app, log_in_as("alice.new@example.com")).await;
        assert_eq!(status, StatusCode::OK);
    }
}
