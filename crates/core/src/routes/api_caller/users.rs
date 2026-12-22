//! The admin's user management.

use std::{sync::Arc, time::SystemTime};

use axum::{
    body::Body,
    extract::State,
    http::{Response, StatusCode},
    Json,
};

use crate::{
    data_models::users_model::{LibraryAccess, UserChanges, UserSummary},
    db::Database,
    error_types::AppErrors,
    models::WithId,
    routes::{
        account_management::{send_change_notice, ChangeNotice},
        audit,
        email_helper::Mailer,
        user_management::{
            all_users, change_user, delete_user, hand_out_reset_code, library_access,
            remove_two_factor, replace_library_access, set_disabled,
        },
    },
};

use super::{
    extractors::{AdminSession, ClientAddress, JsonBody, PathParams},
    helpers::no_store,
};

/// `GET /api/v1/users`
pub async fn list_users(
    _admin: AdminSession,
    State(db): State<Arc<Database>>,
) -> Result<Json<Vec<WithId<UserSummary>>>, AppErrors> {
    Ok(Json(all_users(db).await?))
}

/// `PATCH /api/v1/users/{id}` with `{"role"?, "email_verified"?}`: answers the changed user.
pub async fn update_user(
    _admin: AdminSession,
    State(db): State<Arc<Database>>,
    PathParams(user_id): PathParams<i64>,
    JsonBody(changes): JsonBody<UserChanges>,
) -> Result<Json<WithId<UserSummary>>, AppErrors> {
    Ok(Json(change_user(db, user_id, changes).await?))
}

/// `PUT /api/v1/users/{id}/disabled`: the account is disabled and signed out everywhere; answers
/// it.
pub async fn disable_user(
    AdminSession(admin): AdminSession,
    State(db): State<Arc<Database>>,
    client: ClientAddress,
    PathParams(user_id): PathParams<i64>,
) -> Result<Json<WithId<UserSummary>>, AppErrors> {
    let user = set_disabled(db, admin.user_id, user_id, true, SystemTime::now()).await?;
    audit::account_disabled(admin.user_id, user_id, &client);
    Ok(Json(user))
}

/// `DELETE /api/v1/users/{id}/disabled`: the account works again; answers it.
pub async fn enable_user(
    AdminSession(admin): AdminSession,
    State(db): State<Arc<Database>>,
    PathParams(user_id): PathParams<i64>,
) -> Result<Json<WithId<UserSummary>>, AppErrors> {
    Ok(Json(
        set_disabled(db, admin.user_id, user_id, false, SystemTime::now()).await?,
    ))
}

/// `DELETE /api/v1/users/{id}`: the account is gone, with everything that hangs on it.
pub async fn remove_user(
    AdminSession(admin): AdminSession,
    State(db): State<Arc<Database>>,
    client: ClientAddress,
    PathParams(user_id): PathParams<i64>,
) -> Result<StatusCode, AppErrors> {
    delete_user(db, admin.user_id, user_id).await?;
    audit::account_deleted(admin.user_id, user_id, &client);
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /api/v1/users/{id}/password_reset_code`: a reset code for the admin to hand over, and
/// when it stops working.
pub async fn create_reset_code(
    AdminSession(admin): AdminSession,
    State(db): State<Arc<Database>>,
    PathParams(user_id): PathParams<i64>,
) -> Result<Response<Body>, AppErrors> {
    let code = hand_out_reset_code(db, admin.user_id, user_id, SystemTime::now()).await?;
    Ok(no_store(Json(code)))
}

/// `DELETE /api/v1/users/{id}/two_factor`: two-factor authentication is off; answers the account.
/// When it was on, a notice goes to the account's address in the background.
pub async fn turn_off_two_factor(
    AdminSession(admin): AdminSession,
    State(db): State<Arc<Database>>,
    State(mailer): State<Mailer>,
    client: ClientAddress,
    PathParams(user_id): PathParams<i64>,
) -> Result<Json<WithId<UserSummary>>, AppErrors> {
    let (user, was_on) = remove_two_factor(Arc::clone(&db), admin.user_id, user_id).await?;
    audit::two_factor_removed(admin.user_id, user_id, was_on, &client);
    if was_on {
        tokio::spawn(send_change_notice(
            db,
            mailer,
            user_id,
            ChangeNotice::TwoFactorRemoved,
        ));
    }
    Ok(Json(user))
}

/// `GET /api/v1/users/{id}/library_access`: which libraries the account sees.
pub async fn get_library_access(
    _admin: AdminSession,
    State(db): State<Arc<Database>>,
    PathParams(user_id): PathParams<i64>,
) -> Result<Json<LibraryAccess>, AppErrors> {
    Ok(Json(library_access(db, user_id).await?))
}

/// `PUT /api/v1/users/{id}/library_access` with `{"all", "library_ids"}`: which libraries the
/// account sees from its next request on; answers it as stored.
pub async fn set_library_access(
    AdminSession(admin): AdminSession,
    State(db): State<Arc<Database>>,
    client: ClientAddress,
    PathParams(user_id): PathParams<i64>,
    JsonBody(access): JsonBody<LibraryAccess>,
) -> Result<Json<LibraryAccess>, AppErrors> {
    let stored = replace_library_access(db, user_id, access).await?;
    audit::library_access_changed(
        admin.user_id,
        user_id,
        stored.all,
        stored.library_ids.len(),
        &client,
    );
    Ok(Json(stored))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;

    use std::time::Duration;

    use crate::{
        routes::email_helper::Mailer,
        test_support::{authorized, call, json, unix_now, TempDatabase},
    };

    use crate::routes::api_routes::core_app;
    use crate::test_support::{
        id_of, logged_in, post_json, post_with_bearer, sign_in_with, with_password,
    };

    #[tokio::test]
    async fn a_disabled_account_is_signed_out_at_once_and_can_sign_in_again_once_enabled() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let member = logged_in(&temp, "bob", "member");
        with_password(&temp, "bob", "bob's password").await;
        let bob = id_of(&temp, "bob");
        let app = core_app(temp.core_state(Mailer::Disabled));
        let uri = format!("/api/v1/users/{bob}/disabled");

        let (status, _, body) = call(&app, authorized("PUT", &uri, &admin, None)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json(&body)["disabled"], true);
        assert_eq!(json(&body)["id"], bob);

        let (status, _, _) = call(&app, authorized("GET", "/api/v1/account", &member, None)).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "its session is gone");
        let (status, _, _) = call(
            &app,
            post_with_bearer("/api/v1/auth/refresh", "bob-refresh"),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::UNAUTHORIZED,
            "a refresh answers as for any ended session"
        );
        let (status, body) = sign_in_with(&app, "bob", "bob's password").await;
        assert_eq!(
            (status, body),
            (
                StatusCode::FORBIDDEN,
                serde_json::json!({ "error": "account_disabled" })
            )
        );
        let (status, body) = sign_in_with(&app, "bob", "a wrong password").await;
        assert_eq!(
            (status, body),
            (
                StatusCode::UNAUTHORIZED,
                serde_json::json!({ "error": "incorrect_credentials" })
            )
        );
        let (_, _, body) = call(&app, authorized("GET", "/api/v1/users", &admin, None)).await;
        let listed = json(&body);
        let listed_bob = listed
            .as_array()
            .unwrap()
            .iter()
            .find(|user| user["id"] == bob)
            .unwrap();
        assert_eq!(listed_bob["disabled"], true);

        let (status, _, body) = call(&app, authorized("DELETE", &uri, &admin, None)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json(&body)["disabled"], false);
        let (status, body) = sign_in_with(&app, "bob", "bob's password").await;
        assert_eq!(status, StatusCode::OK);
        assert!(body["session_token"].is_string());
    }

    #[tokio::test]
    async fn only_an_admin_disables_deletes_hands_out_codes_or_turns_off_two_factor_and_never_for_themselves(
    ) {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let member = logged_in(&temp, "bob", "member");
        let (alice, bob) = (id_of(&temp, "alice"), id_of(&temp, "bob"));
        let app = core_app(temp.core_state(Mailer::Disabled));
        let routes = |id: i64| {
            [
                ("PUT", format!("/api/v1/users/{id}/disabled")),
                ("DELETE", format!("/api/v1/users/{id}/disabled")),
                ("DELETE", format!("/api/v1/users/{id}")),
                ("POST", format!("/api/v1/users/{id}/password_reset_code")),
                ("DELETE", format!("/api/v1/users/{id}/two_factor")),
            ]
        };

        for (method, uri) in routes(alice) {
            let (status, _, body) = call(&app, authorized(method, &uri, &member, None)).await;
            assert_eq!(
                (status, json(&body)),
                (
                    StatusCode::FORBIDDEN,
                    serde_json::json!({ "error": "forbidden" })
                ),
                "{method} {uri} as a member"
            );
        }
        for (method, uri) in routes(alice) {
            let (status, _, body) = call(&app, authorized(method, &uri, &admin, None)).await;
            assert_eq!(
                (status, json(&body)),
                (
                    StatusCode::CONFLICT,
                    serde_json::json!({ "error": "own_account" })
                ),
                "{method} {uri} on the admin's own account"
            );
        }
        for (method, uri) in routes(bob + 100) {
            let (status, _, body) = call(&app, authorized(method, &uri, &admin, None)).await;
            assert_eq!(
                (status, json(&body)),
                (
                    StatusCode::NOT_FOUND,
                    serde_json::json!({ "error": "not_found" })
                ),
                "{method} {uri}"
            );
        }
        let (status, _, _) = call(&app, authorized("GET", "/api/v1/account", &admin, None)).await;
        assert_eq!(
            status,
            StatusCode::OK,
            "the admin is still signed in and enabled"
        );
    }

    #[tokio::test]
    async fn a_deleted_account_is_gone_with_its_session() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let member = logged_in(&temp, "bob", "member");
        let bob = id_of(&temp, "bob");
        let app = core_app(temp.core_state(Mailer::Disabled));

        let (status, _, body) = call(
            &app,
            authorized("DELETE", &format!("/api/v1/users/{bob}"), &admin, None),
        )
        .await;

        assert_eq!(status, StatusCode::NO_CONTENT);
        assert!(body.is_empty());
        let (status, _, _) = call(&app, authorized("GET", "/api/v1/account", &member, None)).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        let (_, _, body) = call(&app, authorized("GET", "/api/v1/users", &admin, None)).await;
        assert_eq!(json(&body).as_array().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn a_reset_code_from_an_admin_is_never_cached_and_resets_the_password_without_email() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        logged_in(&temp, "bob", "member");
        with_password(&temp, "bob", "forgotten password").await;
        let bob = id_of(&temp, "bob");
        let app = core_app(temp.core_state(Mailer::Disabled));

        let (status, headers, body) = call(
            &app,
            authorized(
                "POST",
                &format!("/api/v1/users/{bob}/password_reset_code"),
                &admin,
                None,
            ),
        )
        .await;

        assert_eq!(status, StatusCode::OK);
        assert_eq!(headers.get("cache-control").unwrap(), "no-store");
        let answer = json(&body);
        let mut keys: Vec<&String> = answer.as_object().unwrap().keys().collect();
        keys.sort();
        assert_eq!(keys, ["code", "expires_at"]);
        let code = answer["code"].as_str().unwrap().to_string();
        let lasts = answer["expires_at"].as_i64().unwrap() - unix_now();
        assert!(
            (24 * 60 * 60 - 5..=24 * 60 * 60).contains(&lasts),
            "{lasts}"
        );

        let (status, _, _) = call(
            &app,
            post_json(
                "/api/v1/auth/password_reset/confirm",
                serde_json::json!({
                    "email": "bob@example.com",
                    "code": code,
                    "new_password": "a brand new password",
                    "new_password_repeat": "a brand new password",
                }),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let (status, _) = sign_in_with(&app, "bob", "a brand new password").await;
        assert_eq!(status, StatusCode::OK);
        let (status, _) = sign_in_with(&app, "bob", "forgotten password").await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn turning_two_factor_off_signs_its_owner_out_and_tells_them_by_mail_only_when_it_was_on()
    {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let bobs_session = logged_in(&temp, "bob", "member");
        with_password(&temp, "bob", "bob's password").await;
        let bob = id_of(&temp, "bob");
        temp.db
            .setup_new_transaction(move |conn| {
                conn.execute(
                    "INSERT INTO totp (user_id, authentication_secret, confirmed) \
                     VALUES (?1, 'sealed', 1)",
                    [bob],
                )
                .unwrap();
                Ok(())
            })
            .unwrap();
        let (mailer, sent) = Mailer::capture();
        let app = core_app(temp.core_state(mailer));
        let (_, body) = sign_in_with(&app, "bob", "bob's password").await;
        assert!(body["challenge_token"].is_string(), "{body}");
        let uri = format!("/api/v1/users/{bob}/two_factor");

        let (status, _, body) = call(&app, authorized("DELETE", &uri, &admin, None)).await;

        assert_eq!(status, StatusCode::OK);
        assert_eq!(json(&body)["two_factor"], false);
        let (status, _, _) = call(
            &app,
            authorized("GET", "/api/v1/account", &bobs_session, None),
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "bob is signed out");
        // The mail goes out in a background task; give it up to two seconds.
        for _ in 0..200 {
            if !sent.lock().unwrap().is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        {
            let sent = sent.lock().unwrap();
            assert_eq!(sent.len(), 1);
            assert_eq!(sent[0].email, "bob@example.com");
            assert_eq!(sent[0].subject, "Two-factor authentication was turned off");
            assert!(sent[0].body.contains("Hello bob,"), "{}", sent[0].body);
        }
        let (status, body) = sign_in_with(&app, "bob", "bob's password").await;
        assert_eq!(status, StatusCode::OK);
        assert!(body["session_token"].is_string(), "the password alone now");

        let (status, _, _) = call(&app, authorized("DELETE", &uri, &admin, None)).await;
        assert_eq!(status, StatusCode::OK);
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(
            sent.lock().unwrap().len(),
            1,
            "nothing was on the second time"
        );
    }

    #[tokio::test]
    async fn only_an_admin_manages_users_and_a_new_role_counts_at_once() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let member = logged_in(&temp, "bob", "member");
        let app = core_app(temp.core_state(Mailer::Disabled));
        let list_as = |token: &str| authorized("GET", "/api/v1/users", token, None);
        let patch = |id: &str, body: serde_json::Value| {
            authorized("PATCH", &format!("/api/v1/users/{id}"), &admin, Some(body))
        };

        let (status, _, body) = call(&app, list_as(&member)).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(json(&body), serde_json::json!({ "error": "forbidden" }));

        let (status, _, body) = call(&app, list_as(&admin)).await;
        assert_eq!(status, StatusCode::OK);
        let text = String::from_utf8(body.clone()).unwrap();
        assert!(
            !text.contains("password") && !text.contains("not-a-hash"),
            "no password hash, not even its key: {text}"
        );
        let users = json(&body);
        let user = |name: &str| {
            users
                .as_array()
                .unwrap()
                .iter()
                .find(|user| user["username"] == name)
                .unwrap()
                .clone()
        };
        let (alice, bob) = (user("alice"), user("bob"));
        let mut keys: Vec<&String> = bob.as_object().unwrap().keys().collect();
        keys.sort();
        assert_eq!(
            keys,
            [
                "created_at",
                "disabled",
                "email",
                "email_verified",
                "id",
                "last_login",
                "role",
                "two_factor",
                "username"
            ]
        );
        assert_eq!(bob["role"], "member");
        assert_eq!(
            (&bob["disabled"], &bob["two_factor"]),
            (&false.into(), &false.into())
        );
        assert!(bob["created_at"].is_i64());
        let (alice, bob) = (alice["id"].to_string(), bob["id"].to_string());

        let (status, _, body) =
            call(&app, patch(&bob, serde_json::json!({ "role": "admin" }))).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json(&body)["role"], "admin");
        let (status, _, _) = call(&app, list_as(&member)).await;
        assert_eq!(status, StatusCode::OK, "promoted on the very next request");

        let (status, _, body) =
            call(&app, patch(&bob, serde_json::json!({ "role": "member" }))).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json(&body)["role"], "member");
        let (status, _, _) = call(&app, list_as(&member)).await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "demoted on the very next request"
        );

        let (status, _, body) =
            call(&app, patch(&alice, serde_json::json!({ "role": "member" }))).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(json(&body), serde_json::json!({ "error": "last_admin" }));

        for (id, change, expected) in [
            (
                "abc",
                serde_json::json!({ "role": "admin" }),
                StatusCode::BAD_REQUEST,
            ),
            (
                bob.as_str(),
                serde_json::json!({ "role": "owner" }),
                StatusCode::BAD_REQUEST,
            ),
            (bob.as_str(), serde_json::json!({}), StatusCode::BAD_REQUEST),
            (
                bob.as_str(),
                serde_json::json!({ "email_verified": false }),
                StatusCode::BAD_REQUEST,
            ),
            (
                "999",
                serde_json::json!({ "role": "admin" }),
                StatusCode::NOT_FOUND,
            ),
        ] {
            let (status, _, _) = call(&app, patch(id, change.clone())).await;
            assert_eq!(status, expected, "{id} {change}");
        }
    }

    #[tokio::test]
    async fn an_admin_sets_which_libraries_an_account_sees_from_its_next_request_on() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let member = logged_in(&temp, "bob", "member");
        let bob = crate::test_support::id_of(&temp, "bob");
        let [kids, adults] = ["Kids", "Adults"].map(|name| {
            temp.db
                .setup_new_transaction(|conn| {
                    conn.execute(
                        "INSERT INTO library (library_name, library_type) VALUES (?1, 'books')",
                        [name],
                    )
                    .unwrap();
                    Ok(conn.last_insert_rowid())
                })
                .unwrap()
        });
        let app = core_app(temp.core_state(Mailer::Disabled));
        let uri = format!("/api/v1/users/{bob}/library_access");
        let put = |body| authorized("PUT", &uri, &admin, Some(body));

        let (status, _, body) = call(&app, authorized("GET", &uri, &admin, None)).await;
        assert_eq!(status, StatusCode::OK);
        let start = serde_json::json!({ "all": true, "library_ids": [] });
        assert_eq!(json(&body), start);

        let (status, _, _) = call(
            &app,
            put(serde_json::json!({ "all": false, "library_ids": [kids, 999] })),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "an unknown library");
        let (_, _, body) = call(&app, authorized("GET", &uri, &admin, None)).await;
        assert_eq!(json(&body), start, "a refused change changes nothing");

        let (status, _, body) = call(
            &app,
            put(serde_json::json!({ "all": false, "library_ids": [kids, kids] })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            json(&body),
            serde_json::json!({ "all": false, "library_ids": [kids] })
        );
        let listed = |token: String| {
            let app = &app;
            async move {
                let request = authorized("GET", "/api/v1/libraries", &token, None);
                let (_, _, body) = call(app, request).await;
                let ids: Vec<i64> = json(&body)
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|library| library["id"].as_i64().unwrap())
                    .collect();
                ids
            }
        };
        assert_eq!(listed(member.clone()).await, [kids]);
        assert_eq!(listed(admin.clone()).await, [kids, adults]);

        let request = authorized("GET", &uri, &member, None);
        let (status, _, _) = call(&app, request).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "not theirs to read");
        let body = serde_json::json!({ "all": true, "library_ids": [] });
        let request = authorized("PUT", &uri, &member, Some(body.clone()));
        let (status, _, _) = call(&app, request).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "nor to change");
        let unknown = "/api/v1/users/999/library_access";
        for request in [
            authorized("GET", unknown, &admin, None),
            authorized("PUT", unknown, &admin, Some(body)),
        ] {
            assert_eq!(call(&app, request).await.0, StatusCode::NOT_FOUND);
        }
    }

    #[tokio::test]
    async fn a_change_of_an_accounts_libraries_is_logged() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        logged_in(&temp, "bob", "member");
        let bob = crate::test_support::id_of(&temp, "bob");
        let app = core_app(temp.core_state(Mailer::Disabled));
        let request = authorized(
            "PUT",
            &format!("/api/v1/users/{bob}/library_access"),
            &admin,
            Some(serde_json::json!({ "all": false, "library_ids": [] })),
        );
        let (_, logged) = crate::test_support::capture_logs_of(call(&app, request)).await;
        for part in [
            r#"event="library_access_changed""#.to_string(),
            format!("user_id={bob}"),
            "all=false".to_string(),
        ] {
            assert!(logged.contains(&part), "{part} in {logged}");
        }
    }
}
