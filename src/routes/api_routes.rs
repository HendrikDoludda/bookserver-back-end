use std::{net::SocketAddr, path::Path};

use axum::{
    routing::{delete, get, patch, post, put},
    Router,
};
use axum_server::Handle;
use tokio::net::TcpListener;
use tracing::info;

use crate::{
    app_state::AppState,
    error_types::RoutingErrors,
    listener::{
        serve, stop_on_signal, Certificate, CERTIFICATE_CHECK_INTERVAL, CONNECTION_TIME_LIMIT,
    },
    routes::admin_web::with_admin_page,
    routes::api_caller::{
        account::{
            change_email, change_password, change_username, confirm_email_change,
            end_device_session, get_account, list_sessions,
        },
        authentication::{
            confirm_password_reset, log_out, refresh_session, request_password_reset,
            resend_verification_code, sign_in, sign_up, verify_email,
        },
        directories::{add_directory, list_directories, remove_directory},
        email::{get_email_settings, remove_email_settings, send_test_mail, set_email_settings},
        helpers::{method_not_allowed, not_found, ping_server, server_info},
        invites::{
            add_invite, get_sign_up_settings, list_invites, remove_invite, replace_sign_up_settings,
        },
        library::{
            add_chapter, add_checkpoint, add_library, add_series_to_library, choose_library_cover,
            choose_series_cover, clear_library_reading_mode, delete_chapter, delete_checkpoint,
            delete_library, delete_series, get_cover, get_current_book, get_libraries,
            get_library_authors, get_library_tags, get_next_book, get_page, get_pages,
            get_progress, get_series, get_series_children, get_series_in_library, get_track,
            get_tracks, list_chapters, list_checkpoints, list_series, merge_series, plan_series,
            planned_series, remove_series_from_library, remove_series_score, request_file,
            reset_library_cover, reset_series_cover, retrieve_metadata, save_progress,
            search_catalog, set_library_reading_mode, set_reading_mode, set_series_score,
            started_books, unplan_series, update_book, update_chapter, update_checkpoint,
            update_library, update_series,
        },
        locales::{
            add_locale, delete_locale_text, get_translations, list_locale_texts, list_locales,
            list_managed_locales, save_locale_text, update_locale,
        },
        metadata::{
            choose_metadata_source, get_metadata_candidates, get_metadata_contact,
            list_metadata_providers, metadata_scan_status, rematch_library_metadata,
            remove_metadata_contact, remove_provider_key, scan_all_metadata, scan_library_metadata,
            set_metadata_contact, set_provider_key,
        },
        scans::{scan_all_directories, scan_directory, scan_status},
        settings::{get_settings, replace_settings},
        totp::{
            disable_totp, finalize_totp_set_up, renew_totp_recovery_codes, sign_in_totp,
            sign_in_totp_with_recovery_code, totp_start_set_up, totp_status,
        },
        uploads::{list_folders, preview_uploads, upload_file},
        users::{
            create_reset_code, disable_user, enable_user, list_users, remove_user,
            turn_off_two_factor, update_user,
        },
        watch_rooms::{
            get_watch_room, join_watch_room, leave_watch_room, send_room_command, start_watch_room,
            watch_room_events,
        },
    },
};

/// Binds to `address` and serves the API, and the admin page in `admin_page` if there is one —
/// over HTTPS only when there is a `certificate`, which is read again once a day — until Ctrl-C
/// or SIGTERM stops it.
pub async fn start_server(
    state: AppState,
    address: SocketAddr,
    admin_page: Option<&Path>,
    certificate: Option<Certificate>,
) -> Result<(), RoutingErrors> {
    let rooms = state.watch_rooms.clone();
    let app = with_admin_page(set_up_routes(), admin_page).with_state(state);

    let listener = TcpListener::bind(address)
        .await
        .and_then(TcpListener::into_std)
        .map_err(RoutingErrors::TcpListenerCreationFailed)?;
    let scheme = if certificate.is_some() {
        "https"
    } else {
        "http"
    };
    info!("Starting server on {scheme}://{address}");

    let tls = certificate.map(|certificate| {
        let config = certificate.config();
        tokio::spawn(certificate.reload_every(CERTIFICATE_CHECK_INTERVAL));
        config
    });
    let handle = Handle::new();
    let stopping = handle.clone();
    tokio::spawn(async move {
        stop_on_signal(stopping).await;
        // An open event stream would hold its connection, and so the stop, for the whole grace.
        rooms.close_all();
    });
    serve(app, listener, tls, handle, CONNECTION_TIME_LIMIT).await?;
    info!("Server stopped");
    Ok(())
}

/// The route table. Everything except `/health` lives under `/api/v1`.
/// Routes mapped to `not_implemented` are placeholders whose handlers don't exist yet.
pub fn set_up_routes() -> Router<AppState> {
    let api = Router::new()
        .route("/libraries", get(get_libraries).post(add_library))
        .route(
            "/libraries/{id}",
            delete(delete_library).patch(update_library),
        )
        .route("/libraries/{id}/series", get(get_series_in_library))
        .route("/libraries/{id}/tags", get(get_library_tags))
        .route("/libraries/{id}/authors", get(get_library_authors))
        .route(
            "/libraries/{id}/series/{series_id}",
            put(add_series_to_library).delete(remove_series_from_library),
        )
        .route(
            "/libraries/{id}/cover",
            put(choose_library_cover).delete(reset_library_cover),
        )
        .route(
            "/libraries/{id}/reading_mode",
            put(set_library_reading_mode).delete(clear_library_reading_mode),
        )
        .route("/libraries/{id}/metadata/scan", post(scan_library_metadata))
        .route(
            "/libraries/{id}/metadata/rematch",
            post(rematch_library_metadata),
        )
        .route("/series", get(list_series))
        .route("/series/planned", get(planned_series))
        .route(
            "/series/{id}",
            get(get_series).patch(update_series).delete(delete_series),
        )
        .route("/series/{id}/books", get(get_series_children))
        .route("/series/{id}/current_book", get(get_current_book))
        .route("/series/{id}/checkpoints", get(list_checkpoints))
        .route("/series/{id}/merges", post(merge_series))
        .route(
            "/series/{id}/cover",
            put(choose_series_cover).delete(reset_series_cover),
        )
        .route("/series/{id}/reading_mode", put(set_reading_mode))
        .route(
            "/series/{id}/planned",
            put(plan_series).delete(unplan_series),
        )
        .route(
            "/series/{id}/my_score",
            put(set_series_score).delete(remove_series_score),
        )
        .route(
            "/series/{id}/metadata/candidates",
            get(get_metadata_candidates),
        )
        .route("/series/{id}/metadata_source", put(choose_metadata_source))
        .route("/books/started", get(started_books))
        .route("/books/{id}", get(retrieve_metadata).patch(update_book))
        .route("/books/{id}/next", get(get_next_book))
        .route("/books/{id}/file", get(request_file))
        .route("/books/{id}/pages", get(get_pages))
        .route("/books/{id}/pages/{number}", get(get_page))
        .route("/books/{id}/tracks", get(get_tracks))
        .route("/books/{id}/tracks/{number}", get(get_track))
        .route(
            "/books/{id}/progress",
            get(get_progress).patch(save_progress),
        )
        .route("/books/{id}/chapters", get(list_chapters).post(add_chapter))
        .route(
            "/chapters/{id}",
            patch(update_chapter).delete(delete_chapter),
        )
        .route("/books/{id}/checkpoints", post(add_checkpoint))
        .route(
            "/checkpoints/{id}",
            patch(update_checkpoint).delete(delete_checkpoint),
        )
        .route("/covers/{kind}/{id}", get(get_cover))
        .route("/scan", post(scan_all_directories))
        .route("/scan/status", get(scan_status))
        .route("/directories", get(list_directories).post(add_directory))
        .route("/directories/{id}", delete(remove_directory))
        .route("/directories/{id}/scan", post(scan_directory))
        .route("/directories/{id}/folders", get(list_folders))
        .route("/directories/{id}/upload_previews", post(preview_uploads))
        .route("/directories/{id}/files/{*path}", put(upload_file))
        .route("/metadata/scan", post(scan_all_metadata))
        .route("/metadata/scan/status", get(metadata_scan_status))
        .route("/metadata/providers", get(list_metadata_providers))
        .route(
            "/metadata/contact",
            get(get_metadata_contact)
                .put(set_metadata_contact)
                .delete(remove_metadata_contact),
        )
        .route(
            "/metadata/providers/{name}/key",
            put(set_provider_key).delete(remove_provider_key),
        )
        .route(
            "/email/settings",
            get(get_email_settings)
                .put(set_email_settings)
                .delete(remove_email_settings),
        )
        .route("/email/test_mails", post(send_test_mail))
        .route("/watch_rooms", post(start_watch_room))
        .route("/watch_rooms/{id}", get(get_watch_room))
        .route("/watch_rooms/{id}/events", get(watch_room_events))
        .route("/watch_rooms/{id}/commands", post(send_room_command))
        .route("/watch_rooms/{id}/my_membership", delete(leave_watch_room))
        .route("/watch_room_memberships", post(join_watch_room))
        .route("/search", get(search_catalog))
        .route("/server", get(server_info))
        .route("/auth/register", post(sign_up))
        .route("/auth/verify_email", post(verify_email))
        .route("/auth/verify_email/resend", post(resend_verification_code))
        .route("/auth/login", post(sign_in))
        .route("/auth/login/totp", post(sign_in_totp))
        .route(
            "/auth/login/recovery_code",
            post(sign_in_totp_with_recovery_code),
        )
        .route("/auth/logout", post(log_out))
        .route("/auth/refresh", post(refresh_session))
        .route("/auth/password_reset", post(request_password_reset))
        .route("/auth/password_reset/confirm", post(confirm_password_reset))
        .route("/account", get(get_account))
        .route("/account/password", put(change_password))
        .route("/account/sessions", get(list_sessions))
        .route("/account/sessions/{id}", delete(end_device_session))
        .route("/account/username", put(change_username))
        .route("/account/email", put(change_email))
        .route("/account/email/confirm", post(confirm_email_change))
        .route("/account/settings", get(get_settings).put(replace_settings))
        .route("/account/totp", get(totp_status).post(totp_start_set_up))
        .route("/account/totp/confirm", post(finalize_totp_set_up))
        .route("/account/totp/disable", post(disable_totp))
        .route(
            "/account/totp/recovery_codes",
            post(renew_totp_recovery_codes),
        )
        .route("/users", get(list_users))
        .route("/users/{id}", patch(update_user).delete(remove_user))
        .route(
            "/users/{id}/disabled",
            put(disable_user).delete(enable_user),
        )
        .route("/users/{id}/password_reset_code", post(create_reset_code))
        .route("/users/{id}/two_factor", delete(turn_off_two_factor))
        .route("/invites", get(list_invites).post(add_invite))
        .route("/invites/{id}", delete(remove_invite))
        .route(
            "/settings/sign_up",
            get(get_sign_up_settings).put(replace_sign_up_settings),
        )
        .route("/locales", get(list_locales).post(add_locale))
        .route("/locales/managed", get(list_managed_locales))
        .route("/locales/{code}", patch(update_locale))
        .route("/locales/{code}/translations", get(get_translations))
        .route("/locales/{code}/texts", get(list_locale_texts))
        .route(
            "/locales/{code}/texts/{namespace}/{name}",
            put(save_locale_text).delete(delete_locale_text),
        );

    Router::new()
        .route("/health", get(ping_server))
        .nest("/api/v1", api)
        .fallback(not_found)
        .method_not_allowed_fallback(method_not_allowed)
}

#[cfg(test)]
mod tests {
    use axum::{
        body::{to_bytes, Body},
        http::{Request, StatusCode},
    };
    use tower::ServiceExt;

    use super::set_up_routes;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    use axum::{extract::FromRef, http::HeaderMap, Router};

    use rusqlite::OptionalExtension;

    use crate::{
        app_state::AppState,
        database_related_scripts::{db_email_settings, db_metadata, db_sign_up_settings},
        metadata::{contact::ContactSource, MetadataProvider, MetadataProviders},
        models::{EmailConfig, SmtpTls},
        routes::{
            auth::{hash_secret, hash_token},
            email_helper::Mailer,
            email_settings::MailSettings,
            rate_limit::{AuthLimits, AUTH_PACE},
        },
        scanner::folder_watch::FolderWatch,
        test_support::{
            capture_logs_of, code_in, encoded_image, insert_texts, insert_user, test_provider_keys,
            unreachable_mailer, unused_port, Chaptered, ProviderStub, Silence, SmtpStub,
            SmtpStubAnswer, TempDatabase, TempDir, TEST_SETUP_CODE,
        },
    };

    #[tokio::test]
    async fn health_answers_pong_through_the_router() {
        let temp = TempDatabase::open();
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));

        let response = app
            .oneshot(Request::get("/health").body(Body::empty()).unwrap())
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        let body = to_bytes(response.into_body(), 1024).await.unwrap();
        assert_eq!(&body[..], b"pong");
    }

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
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));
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

    async fn json_answer(request: Request<Body>) -> (StatusCode, serde_json::Value) {
        let temp = TempDatabase::open();
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));
        let response = app.oneshot(request).await.unwrap();
        let status = response.status();
        let body = to_bytes(response.into_body(), 1024).await.unwrap();
        (status, serde_json::from_slice(&body).unwrap())
    }

    #[tokio::test]
    async fn a_guarded_route_without_a_session_answers_401_json() {
        let (status, body) = json_answer(guarded(None)).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert_eq!(body, serde_json::json!({ "error": "unauthorized" }));
    }

    #[tokio::test]
    async fn a_missing_book_answers_404_json() {
        let temp = TempDatabase::open();
        let member = logged_in(&temp, "bob", "member");
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));

        let (status, _, body) =
            call(&app, authorized("GET", "/api/v1/books/999", &member, None)).await;

        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(json(&body), serde_json::json!({ "error": "not_found" }));
    }

    fn bare(method: &str, uri: &str) -> Request<Body> {
        Request::builder()
            .method(method)
            .uri(uri)
            .body(Body::empty())
            .unwrap()
    }

    /// A new user with this role (`"admin"` or `"member"`) and a live session; answers the
    /// session token.
    fn logged_in(temp: &TempDatabase, username: &str, role: &str) -> String {
        let user = temp
            .db
            .setup_new_transaction(|conn| {
                let user = insert_user(conn, username);
                conn.execute(
                    "UPDATE users SET role = ?1 WHERE id = ?2",
                    rusqlite::params![role, user],
                )
                .unwrap();
                Ok(user)
            })
            .unwrap();
        let token = format!("{username}-session");
        add_session(
            temp,
            user,
            "device",
            &token,
            &format!("{username}-refresh"),
            unix_now() + 600,
        );
        token
    }

    #[tokio::test]
    async fn every_route_answers_on_its_new_path_and_the_old_paths_are_gone() {
        let temp = TempDatabase::open();
        let member = logged_in(&temp, "bob", "member");
        let admin = logged_in(&temp, "alice", "admin");
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));

        for uri in [
            "/api/v1/libraries",
            "/api/v1/libraries/1/series",
            "/api/v1/series/1/books",
        ] {
            let (status, _, body) = call(&app, authorized("GET", uri, &member, None)).await;
            assert_eq!(status, StatusCode::OK, "{uri}");
            assert_eq!(json(&body), serde_json::json!([]), "{uri}");
        }
        for uri in ["/api/v1/books/1", "/api/v1/books/1/file"] {
            let (status, _, body) = call(&app, authorized("GET", uri, &member, None)).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{uri}");
            assert_eq!(
                json(&body),
                serde_json::json!({ "error": "not_found" }),
                "{uri}"
            );
        }

        let library = temp
            .db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "INSERT INTO library (library_name, library_type) VALUES ('books', 'books')",
                    [],
                )
                .unwrap();
                Ok(conn.last_insert_rowid())
            })
            .unwrap();
        let uri = format!("/api/v1/libraries/{library}");
        let (status, _, body) = call(&app, authorized("DELETE", &uri, &admin, None)).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert!(body.is_empty());

        // A GET proves the path exists without starting a scan.
        let (status, _, _) = call(&app, bare("GET", "/api/v1/scan")).await;
        assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);

        for (method, uri) in [
            ("GET", "/api/v1/get_libraries"),
            ("GET", "/api/v1/get_series_from_library/1"),
            ("GET", "/api/v1/get_series_children/1"),
            ("GET", "/api/v1/book_metadata/1"),
            ("GET", "/api/v1/book/1"),
            ("POST", "/api/v1/scan_all_directories"),
            ("POST", "/api/v1/setup_db"),
            ("DELETE", "/api/v1/delete_library/1"),
            ("PUT", "/api/v1/update_entry"),
            ("POST", "/api/v1/insert_entry"),
            ("POST", "/api/v1/scan_metadata"),
            ("GET", "/api/v1/reading_progress/1"),
            ("POST", "/api/v1/scan_directory/1"),
            ("GET", "/api/v1/get_cover/book/1"),
        ] {
            let (status, _, _) = call(&app, bare(method, uri)).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{method} {uri}");
        }
    }

    #[tokio::test]
    async fn a_route_not_built_yet_answers_501_json_to_a_logged_in_caller_only() {
        use crate::routes::api_caller::helpers::not_implemented;
        use axum::routing::get;
        let temp = TempDatabase::open();
        let member = logged_in(&temp, "bob", "member");
        let app = Router::new()
            .route("/api/v1/unbuilt", get(not_implemented))
            .with_state(temp.state(Mailer::Disabled));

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

    #[tokio::test]
    async fn an_unknown_path_answers_404_json_and_a_wrong_method_405_json() {
        let temp = TempDatabase::open();
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));

        for uri in ["/nope", "/api/v1/nope", "/api/v1/books/1/nope"] {
            let (status, _, body) = call(&app, bare("GET", uri)).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{uri}");
            assert_eq!(
                json(&body),
                serde_json::json!({ "error": "not_found" }),
                "{uri}"
            );
        }

        for (method, uri) in [
            ("GET", "/api/v1/scan"),
            ("DELETE", "/health"),
            ("PUT", "/api/v1/auth/login"),
        ] {
            let (status, headers, body) = call(&app, bare(method, uri)).await;
            assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED, "{method} {uri}");
            assert_eq!(
                json(&body),
                serde_json::json!({ "error": "method_not_allowed" }),
                "{method} {uri}"
            );
            assert!(
                headers.contains_key("allow"),
                "a 405 names the allowed methods: {method} {uri}"
            );
        }
    }

    #[tokio::test]
    async fn the_library_and_series_lists_load_what_the_scanner_wrote() {
        let temp = TempDatabase::open();
        let (library, series) = temp
            .db
            .setup_new_transaction(|conn| {
                // Like the scanner: no covers, descriptions or release years.
                conn.execute(
                    "INSERT INTO library (library_name, library_type) VALUES ('/books', 'books')",
                    [],
                )
                .unwrap();
                let library = conn.last_insert_rowid();
                conn.execute("INSERT INTO series (name) VALUES ('the long road')", [])
                    .unwrap();
                let series = conn.last_insert_rowid();
                conn.execute(
                    "INSERT INTO library_elements (library_id, series_id) VALUES (?1, ?2)",
                    [library, series],
                )
                .unwrap();
                Ok((library, series))
            })
            .unwrap();
        let member = logged_in(&temp, "bob", "member");
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));

        let (status, _, body) =
            call(&app, authorized("GET", "/api/v1/libraries", &member, None)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            json(&body),
            serde_json::json!([{
                "id": library,
                "name": "/books",
                "library_type": "books",
                "description": null,
                "is_sensitive": false,
                "adult_metadata": false,
                "metadata_provider": "openlibrary",
                "series_count": 1,
                "book_count": 0,
                "finished_count": 0,
                "reading_mode": null,
            }])
        );

        let uri = format!("/api/v1/libraries/{library}/series");
        let (status, _, body) = call(&app, authorized("GET", &uri, &member, None)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            json(&body),
            serde_json::json!([{
                "id": series,
                "name": "the long road",
                "start_release_year": null,
                "end_release_year": null,
                "book_count": 0,
                "finished_count": 0,
                "score": null,
                "initial": "T",
                "planned": false,
            }]),
            "no description: the series' own answer carries it"
        );
    }

    #[tokio::test]
    async fn the_library_and_series_lists_never_send_a_stored_cover_path() {
        let temp = TempDatabase::open();
        let library = temp
            .db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "INSERT INTO library (library_name, library_type, cover_image) \
                     VALUES ('manga', 'comics', '/srv/covers/manga.jpg')",
                    [],
                )
                .unwrap();
                let library = conn.last_insert_rowid();
                conn.execute(
                    "INSERT INTO series (name, cover_image) VALUES ('berserk', '/srv/covers/b.jpg')",
                    [],
                )
                .unwrap();
                conn.execute(
                    "INSERT INTO library_elements (library_id, series_id) VALUES (?1, ?2)",
                    [library, conn.last_insert_rowid()],
                )
                .unwrap();
                Ok(library)
            })
            .unwrap();
        let member = logged_in(&temp, "bob", "member");
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));

        for uri in [
            "/api/v1/libraries".to_string(),
            format!("/api/v1/libraries/{library}/series"),
        ] {
            let (status, _, body) = call(&app, authorized("GET", &uri, &member, None)).await;
            assert_eq!(status, StatusCode::OK, "{uri}");
            let row = &json(&body)[0];
            assert!(row.get("cover_image").is_none(), "{uri}: {row}");
            assert!(!row.to_string().contains("/srv/covers"), "{uri}: {row}");
        }
    }

    /// A series with plain SQL, as the scanner leaves one; answers its id.
    fn scanned_series(temp: &TempDatabase, name: &str) -> i64 {
        temp.db
            .setup_new_transaction(|conn| {
                conn.execute("INSERT INTO series (name) VALUES (?1)", [name])
                    .unwrap();
                Ok(conn.last_insert_rowid())
            })
            .unwrap()
    }

    #[tokio::test]
    async fn an_admin_creates_a_library_edits_it_and_chooses_its_series() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let berserk = scanned_series(&temp, "berserk");
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));

        let body = serde_json::json!({
            "name": " Favourites ",
            "library_type": "comics",
            "description": "Picked by hand",
        });
        let (status, _, created) = call(
            &app,
            authorized("POST", "/api/v1/libraries", &admin, Some(body)),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let library = json(&created)["id"].as_i64().unwrap();
        assert_eq!(
            json(&created),
            serde_json::json!({
                "id": library,
                "name": "Favourites",
                "library_type": "comics",
                "description": "Picked by hand",
                "is_sensitive": false,
                "adult_metadata": false,
                "metadata_provider": "wikidata",
                "series_count": 0,
            })
        );

        let uri = format!("/api/v1/libraries/{library}");
        let body = serde_json::json!({ "library_type": "books", "description": null });
        let (status, _, changed) = call(&app, authorized("PATCH", &uri, &admin, Some(body))).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            json(&changed),
            serde_json::json!({
                "id": library,
                "name": "Favourites",
                "library_type": "books",
                "description": null,
                "is_sensitive": false,
                "adult_metadata": false,
                "metadata_provider": "openlibrary",
                "series_count": 0,
            })
        );

        let body = serde_json::json!({ "adult_metadata": true });
        let (status, _, changed) = call(&app, authorized("PATCH", &uri, &admin, Some(body))).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json(&changed)["adult_metadata"], true);
        assert_eq!(json(&changed)["library_type"], "books", "nothing else");
        for refused in [
            serde_json::json!({ "adult_metadata": "yes" }),
            serde_json::json!({ "adult_metadata": 1 }),
        ] {
            let (status, _, answer) = call(
                &app,
                authorized("PATCH", &uri, &admin, Some(refused.clone())),
            )
            .await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
            assert_eq!(
                json(&answer),
                serde_json::json!({ "error": "invalid_request" })
            );
        }
        let (_, _, listed) = call(&app, authorized("GET", "/api/v1/libraries", &admin, None)).await;
        assert_eq!(
            json(&listed)[0]["adult_metadata"],
            true,
            "a refused change left it on"
        );

        for (provider, expected, answered) in [
            (
                serde_json::json!("openlibrary"),
                StatusCode::OK,
                "openlibrary",
            ),
            (serde_json::json!(null), StatusCode::OK, "openlibrary"),
            (
                serde_json::json!("anilist"),
                StatusCode::BAD_REQUEST,
                "invalid_metadata_provider",
            ),
            (
                serde_json::json!("goodreads"),
                StatusCode::BAD_REQUEST,
                "invalid_request",
            ),
        ] {
            let body = serde_json::json!({ "metadata_provider": provider });
            let (status, _, answer) =
                call(&app, authorized("PATCH", &uri, &admin, Some(body))).await;
            assert_eq!(status, expected, "{provider}");
            let field = if status == StatusCode::OK {
                "metadata_provider"
            } else {
                "error"
            };
            assert_eq!(json(&answer)[field], answered, "{provider}");
        }

        let membership = format!("/api/v1/libraries/{library}/series/{berserk}");
        for _ in 0..2 {
            let (status, _, body) = call(&app, authorized("PUT", &membership, &admin, None)).await;
            assert_eq!(status, StatusCode::NO_CONTENT);
            assert!(body.is_empty());
        }
        let (status, _, listed) =
            call(&app, authorized("GET", "/api/v1/series", &admin, None)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            json(&listed),
            serde_json::json!([{
                "id": berserk,
                "name": "berserk",
                "description": null,
                "start_release_year": null,
                "end_release_year": null,
                "book_count": 0,
                "folded_name": "berserk",
                "library_ids": [library],
            }])
        );
        let (_, _, in_library) = call(
            &app,
            authorized("GET", &format!("{uri}/series"), &admin, None),
        )
        .await;
        assert_eq!(json(&in_library)[0]["id"], berserk);

        let (status, _, _) = call(&app, authorized("DELETE", &membership, &admin, None)).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        let (_, _, listed) = call(&app, authorized("GET", "/api/v1/series", &admin, None)).await;
        assert_eq!(json(&listed)[0]["library_ids"], serde_json::json!([]));
    }

    #[tokio::test]
    async fn a_library_with_an_unknown_type_a_blank_name_or_no_change_is_refused() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));
        let create =
            |body: serde_json::Value| authorized("POST", "/api/v1/libraries", &admin, Some(body));

        let (status, _, body) = call(
            &app,
            create(serde_json::json!({ "name": "Novels", "library_type": "novels" })),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(
            json(&body),
            serde_json::json!({ "error": "invalid_request" })
        );

        let (status, _, body) = call(
            &app,
            create(serde_json::json!({ "name": "  ", "library_type": "books" })),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(json(&body), serde_json::json!({ "error": "invalid_name" }));

        let (_, _, created) = call(
            &app,
            create(serde_json::json!({ "name": "Manga", "library_type": "comics" })),
        )
        .await;
        let library = json(&created)["id"].as_i64().unwrap();
        let (status, _, body) = call(
            &app,
            authorized(
                "PATCH",
                &format!("/api/v1/libraries/{library}"),
                &admin,
                Some(serde_json::json!({})),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(
            json(&body),
            serde_json::json!({ "error": "invalid_request" })
        );

        for (method, uri) in [
            ("PATCH", format!("/api/v1/libraries/{}", library + 1)),
            ("PUT", format!("/api/v1/libraries/{library}/series/999")),
        ] {
            let body = (method == "PATCH").then(|| serde_json::json!({ "name": "Comics" }));
            let (status, _, answer) = call(&app, authorized(method, &uri, &admin, body)).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{method} {uri}");
            assert_eq!(json(&answer), serde_json::json!({ "error": "not_found" }));
        }
    }

    #[tokio::test]
    async fn only_an_admin_creates_or_changes_libraries_and_lists_every_series() {
        let temp = TempDatabase::open();
        let member = logged_in(&temp, "bob", "member");
        let berserk = scanned_series(&temp, "berserk");
        let library = temp
            .db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "INSERT INTO library (library_name, library_type) VALUES ('manga', 'comics')",
                    [],
                )
                .unwrap();
                Ok(conn.last_insert_rowid())
            })
            .unwrap();
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));
        let membership = format!("/api/v1/libraries/{library}/series/{berserk}");

        for (method, uri, body) in [
            (
                "POST",
                "/api/v1/libraries".to_string(),
                Some(serde_json::json!({ "name": "Mine", "library_type": "books" })),
            ),
            (
                "PATCH",
                format!("/api/v1/libraries/{library}"),
                Some(serde_json::json!({ "name": "Mine" })),
            ),
            ("GET", "/api/v1/series".to_string(), None),
            ("PUT", membership.clone(), None),
            ("DELETE", membership.clone(), None),
            (
                "PATCH",
                format!("/api/v1/series/{berserk}"),
                Some(serde_json::json!({ "name": "Mine" })),
            ),
            ("DELETE", format!("/api/v1/series/{berserk}"), None),
            (
                "POST",
                format!("/api/v1/series/{berserk}/merges"),
                Some(serde_json::json!({ "series_id": berserk + 1 })),
            ),
            (
                "PATCH",
                format!("/api/v1/libraries/{library}"),
                Some(serde_json::json!({ "is_sensitive": true })),
            ),
            (
                "PATCH",
                format!("/api/v1/series/{berserk}"),
                Some(serde_json::json!({ "is_sensitive": true })),
            ),
        ] {
            let (status, _, answer) = call(&app, authorized(method, &uri, &member, body)).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{method} {uri}");
            assert_eq!(json(&answer), serde_json::json!({ "error": "forbidden" }));
        }

        let (names, links): (Vec<String>, i64) = temp
            .db
            .setup_new_transaction(|conn| {
                let names = conn
                    .prepare("SELECT library_name FROM library")
                    .unwrap()
                    .query_map([], |row| row.get(0))
                    .unwrap()
                    .collect::<Result<_, _>>()
                    .unwrap();
                let links = conn
                    .query_row("SELECT COUNT(*) FROM library_elements", [], |row| {
                        row.get(0)
                    })
                    .unwrap();
                Ok((names, links))
            })
            .unwrap();
        assert_eq!(names, ["manga"], "a member creates and renames nothing");
        assert_eq!(links, 0, "a member links nothing");
        let flagged: i64 = temp
            .db
            .setup_new_transaction(|conn| {
                Ok(conn
                    .query_row(
                        "SELECT (SELECT COUNT(*) FROM library WHERE is_sensitive) \
                         + (SELECT COUNT(*) FROM series WHERE is_sensitive)",
                        [],
                        |row| row.get(0),
                    )
                    .unwrap())
            })
            .unwrap();
        assert_eq!(flagged, 0, "a member marks nothing sensitive");
        let series: Vec<String> = temp
            .db
            .setup_new_transaction(|conn| {
                Ok(conn
                    .prepare("SELECT name FROM series")
                    .unwrap()
                    .query_map([], |row| row.get(0))
                    .unwrap()
                    .collect::<Result<_, _>>()
                    .unwrap())
            })
            .unwrap();
        assert_eq!(
            series,
            ["berserk"],
            "a member renames and deletes no series"
        );
    }

    /// A book of `series` with plain SQL, as the scanner writes one.
    fn scanned_book(temp: &TempDatabase, series: i64, file_path: &str) {
        temp.db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "INSERT INTO books (title, author, format, language, tags, file_path, series) \
                     VALUES ('Berserk', 'Unknown Author', 'cbz', 'Unknown', '', ?1, ?2)",
                    rusqlite::params![file_path, series],
                )
                .unwrap();
                Ok(())
            })
            .unwrap();
    }

    #[tokio::test]
    async fn an_admin_edits_a_series_and_deletes_it_only_once_it_has_no_books() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let berserk = scanned_series(&temp, "berserk");
        let monster = scanned_series(&temp, "monster");
        scanned_book(&temp, berserk, "/books/Berserk v01.cbz");
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));
        let berserk_uri = format!("/api/v1/series/{berserk}");
        let monster_uri = format!("/api/v1/series/{monster}");

        let body = serde_json::json!({ "name": "Berserk", "start_release_year": 1989 });
        let (status, _, changed) =
            call(&app, authorized("PATCH", &berserk_uri, &admin, Some(body))).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            json(&changed),
            serde_json::json!({
                "id": berserk,
                "name": "Berserk",
                "description": null,
                "start_release_year": 1989,
                "end_release_year": null,
                "book_count": 1,
            })
        );

        let body = serde_json::json!({ "end_release_year": 1980 });
        let (status, _, answer) =
            call(&app, authorized("PATCH", &berserk_uri, &admin, Some(body))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(
            json(&answer),
            serde_json::json!({ "error": "invalid_release_years" })
        );

        let (status, _, answer) =
            call(&app, authorized("DELETE", &berserk_uri, &admin, None)).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(
            json(&answer),
            serde_json::json!({ "error": "series_not_empty" })
        );

        let (status, _, answer) =
            call(&app, authorized("DELETE", &monster_uri, &admin, None)).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert!(answer.is_empty());
        let (status, _, answer) =
            call(&app, authorized("DELETE", &monster_uri, &admin, None)).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(json(&answer), serde_json::json!({ "error": "not_found" }));
    }

    #[tokio::test]
    async fn an_admin_edits_a_book_and_the_answers_show_what_was_set_by_hand() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let member = logged_in(&temp, "bob", "member");
        let berserk = scanned_series(&temp, "berserk");
        scanned_book(&temp, berserk, "/books/Berserk v01.cbz");
        let book: i64 = temp
            .db
            .setup_new_transaction(|conn| {
                Ok(conn
                    .query_row("SELECT id FROM books", [], |row| row.get(0))
                    .unwrap())
            })
            .unwrap();
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));
        let uri = format!("/api/v1/books/{book}");

        let body = serde_json::json!({
            "authors": ["Kentaro Miura", "Miura, Kentaro"],
            "tags": ["Dark Fantasy"],
            "volume_number": 1,
        });
        let (status, _, changed) = call(&app, authorized("PATCH", &uri, &admin, Some(body))).await;
        assert_eq!(status, StatusCode::OK);
        let (_, _, shown) = call(&app, authorized("GET", &uri, &member, None)).await;
        assert_eq!(
            json(&changed),
            json(&shown),
            "a change answers the book as GET does"
        );
        assert_eq!(json(&shown)["author"], "Kentaro Miura, Miura Kentaro");
        assert_eq!(json(&shown)["tags"], serde_json::json!(["Dark Fantasy"]));
        assert_eq!(
            json(&shown)["hand_edited"],
            serde_json::json!(["authors", "tags", "volume_number"])
        );

        let body = serde_json::json!({ "authors": null });
        let (status, _, changed) = call(&app, authorized("PATCH", &uri, &admin, Some(body))).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json(&changed)["author"], "Unknown Author");
        assert_eq!(
            json(&changed)["hand_edited"],
            serde_json::json!(["tags", "volume_number"])
        );

        let series_uri = format!("/api/v1/series/{berserk}");
        let body = serde_json::json!({ "description": "Dark fantasy" });
        let (status, _, _) = call(&app, authorized("PATCH", &series_uri, &admin, Some(body))).await;
        assert_eq!(status, StatusCode::OK);
        let (_, _, series) = call(&app, authorized("GET", &series_uri, &member, None)).await;
        assert_eq!(
            json(&series)["hand_edited"],
            serde_json::json!(["description"])
        );

        let too_long = "x".repeat(501);
        for (uri, body, status, key) in [
            (
                uri.clone(),
                serde_json::json!({}),
                StatusCode::BAD_REQUEST,
                "invalid_request",
            ),
            (
                uri.clone(),
                serde_json::json!({ "volume_number": 1.5 }),
                StatusCode::BAD_REQUEST,
                "invalid_request",
            ),
            (
                uri.clone(),
                serde_json::json!({ "volume_number": -1 }),
                StatusCode::BAD_REQUEST,
                "invalid_book_details",
            ),
            (
                uri.clone(),
                serde_json::json!({ "display_title": too_long }),
                StatusCode::BAD_REQUEST,
                "invalid_book_details",
            ),
            (
                format!("/api/v1/books/{}", book + 100),
                serde_json::json!({ "tags": ["Seinen"] }),
                StatusCode::NOT_FOUND,
                "not_found",
            ),
        ] {
            let (answered, _, answer) =
                call(&app, authorized("PATCH", &uri, &admin, Some(body.clone()))).await;
            assert_eq!(answered, status, "{body}");
            assert_eq!(json(&answer), serde_json::json!({ "error": key }), "{body}");
        }

        let body = serde_json::json!({ "tags": ["Seinen"] });
        let (status, _, answer) = call(&app, authorized("PATCH", &uri, &member, Some(body))).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(json(&answer), serde_json::json!({ "error": "forbidden" }));

        let (_, _, shown) = call(&app, authorized("GET", &uri, &member, None)).await;
        assert_eq!(json(&shown)["tags"], serde_json::json!(["Dark Fantasy"]));
        assert_eq!(
            json(&shown)["volume_number"],
            1,
            "a refused change stores nothing"
        );
    }

    #[tokio::test]
    async fn a_description_past_10_000_characters_answers_400_for_a_library_and_a_series() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let berserk = scanned_series(&temp, "berserk");
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));
        let body = serde_json::json!({ "name": "Manga", "library_type": "manga" });
        let (status, _, created) = call(
            &app,
            authorized("POST", "/api/v1/libraries", &admin, Some(body)),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let library = json(&created)["id"].as_i64().unwrap();
        let too_long = "x".repeat(10_001);

        for (method, uri, body) in [
            (
                "POST",
                "/api/v1/libraries".to_string(),
                serde_json::json!({ "name": "Comics", "library_type": "comics", "description": too_long }),
            ),
            (
                "PATCH",
                format!("/api/v1/libraries/{library}"),
                serde_json::json!({ "description": too_long }),
            ),
            (
                "PATCH",
                format!("/api/v1/series/{berserk}"),
                serde_json::json!({ "description": too_long }),
            ),
        ] {
            let (status, _, answer) =
                call(&app, authorized(method, &uri, &admin, Some(body))).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{method} {uri}");
            assert_eq!(
                json(&answer),
                serde_json::json!({ "error": "invalid_description" }),
                "{method} {uri}"
            );
        }
    }

    #[tokio::test]
    async fn a_search_answers_the_series_and_the_books_it_found_as_their_lists_send_them() {
        let temp = TempDatabase::open();
        let (berserk, goblet) = temp
            .db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "INSERT INTO library (library_name, library_type) VALUES ('Shelf', 'books')",
                    [],
                )
                .unwrap();
                let shelf = conn.last_insert_rowid();
                let series = |name: &str| {
                    conn.execute("INSERT INTO series (name) VALUES (?1)", [name])
                        .unwrap();
                    let id = conn.last_insert_rowid();
                    conn.execute(
                        "INSERT INTO library_elements (library_id, series_id) VALUES (?1, ?2)",
                        [shelf, id],
                    )
                    .unwrap();
                    id
                };
                let berserk = series("Berserk");
                let potter = series("Harry Potter");
                conn.execute(
                    "INSERT INTO books (title, author, format, language, tags, file_path, series, \
                     volume_number) VALUES ('Berserk', 'Kentaro Miura', 'cbz', 'ja', '', \
                     '/b1.cbz', ?1, 1)",
                    [berserk],
                )
                .unwrap();
                conn.execute(
                    "INSERT INTO books (title, display_title, author, format, language, tags, \
                     file_path, series, volume_number) VALUES ('Harry Potter', \
                     'Harry Potter and the Goblet of Fire', 'J. K. Rowling', 'epub', 'en', '', \
                     '/hp4.epub', ?1, 4)",
                    [potter],
                )
                .unwrap();
                Ok((berserk, conn.last_insert_rowid()))
            })
            .unwrap();
        let member = logged_in(&temp, "bob", "member");
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));

        let (status, _, body) = call(
            &app,
            authorized("GET", "/api/v1/search?query=%20miura%20", &member, None),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            json(&body),
            serde_json::json!({
                "series": [{
                    "id": berserk,
                    "name": "Berserk",
                    "start_release_year": null,
                    "end_release_year": null,
                    "book_count": 1,
                    "finished_count": 0,
                    "score": null,
                    "initial": "B",
                    "planned": false,
                    "library_ids": [1],
                }],
                "books": [],
            })
        );

        let (_, _, body) = call(
            &app,
            authorized("GET", "/api/v1/search?query=goblet", &member, None),
        )
        .await;
        let answer = json(&body);
        assert_eq!(answer["series"], serde_json::json!([]));
        assert_eq!(answer["books"][0]["id"], goblet);
        assert_eq!(answer["books"][0]["series_name"], "Harry Potter");
        assert_eq!(
            answer["books"][0]["display_title"],
            "Harry Potter and the Goblet of Fire"
        );
        assert_eq!(
            answer["books"][0]["progress"],
            serde_json::json!({ "position": null, "total": null, "finished": false })
        );
    }

    #[tokio::test]
    async fn a_search_without_a_query_or_with_one_of_no_or_too_many_characters_answers_400() {
        let temp = TempDatabase::open();
        let member = logged_in(&temp, "bob", "member");
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));
        let too_long = format!("/api/v1/search?query={}", "x".repeat(201));

        for uri in [
            "/api/v1/search",
            "/api/v1/search?query=",
            "/api/v1/search?query=%20%20",
            too_long.as_str(),
        ] {
            let (status, _, body) = call(&app, authorized("GET", uri, &member, None)).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{uri}");
            assert_eq!(
                json(&body),
                serde_json::json!({ "error": "invalid_request" }),
                "{uri}"
            );
        }
        let (status, _, body) = call(
            &app,
            authorized("GET", "/api/v1/search?query=%3F%21", &member, None),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::OK,
            "signs alone are a search that finds nothing"
        );
        assert_eq!(
            json(&body),
            serde_json::json!({ "series": [], "books": [] })
        );
    }

    #[tokio::test]
    async fn an_admin_merges_a_series_into_another_over_http() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let kept = scanned_series(&temp, "Hellboy BPRD");
        let merged = scanned_series(&temp, "hellboybprd");
        scanned_book(&temp, kept, "/books/upper/v10.cbz");
        scanned_book(&temp, merged, "/books/lower/v10.cbz");
        scanned_book(&temp, merged, "/books/lower/v11.cbz");
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));
        let merges = format!("/api/v1/series/{kept}/merges");

        let body = serde_json::json!({ "series_id": merged });
        let (status, _, answer) = call(&app, authorized("POST", &merges, &admin, Some(body))).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            json(&answer),
            serde_json::json!({
                "id": kept,
                "name": "Hellboy BPRD",
                "description": null,
                "start_release_year": null,
                "end_release_year": null,
                "book_count": 3,
            })
        );
        let (_, _, listed) = call(&app, authorized("GET", "/api/v1/series", &admin, None)).await;
        let ids: Vec<i64> = json(&listed)
            .as_array()
            .unwrap()
            .iter()
            .map(|one| one["id"].as_i64().unwrap())
            .collect();
        assert_eq!(ids, [kept], "the merged series is gone");

        for (body, status, key) in [
            (
                serde_json::json!({ "series_id": kept }),
                StatusCode::BAD_REQUEST,
                "invalid_request",
            ),
            (
                serde_json::json!({ "series_id": merged }),
                StatusCode::NOT_FOUND,
                "not_found",
            ),
            (
                serde_json::json!({}),
                StatusCode::BAD_REQUEST,
                "invalid_request",
            ),
        ] {
            let (answered, _, answer) = call(
                &app,
                authorized("POST", &merges, &admin, Some(body.clone())),
            )
            .await;
            assert_eq!(answered, status, "{body}");
            assert_eq!(json(&answer), serde_json::json!({ "error": key }), "{body}");
        }
    }

    #[tokio::test]
    async fn each_user_saves_and_reads_back_their_own_progress_over_http() {
        let temp = TempDatabase::open();
        let bob = logged_in(&temp, "bob", "member");
        let carol = logged_in(&temp, "carol", "member");
        let berserk = scanned_series(&temp, "Berserk");
        scanned_book(&temp, berserk, "/books/Berserk v01.cbz");
        let book: i64 = temp
            .db
            .setup_new_transaction(|conn| {
                Ok(conn
                    .query_row("SELECT id FROM books", [], |row| row.get(0))
                    .unwrap())
            })
            .unwrap();
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));
        let uri = format!("/api/v1/books/{book}/progress");
        let unread = serde_json::json!({ "position": null, "total": null, "finished": false });

        let (status, _, answer) = call(&app, authorized("GET", &uri, &bob, None)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json(&answer), unread);

        let body = serde_json::json!({ "position": 4, "total": 200 });
        let (status, _, answer) = call(&app, authorized("PATCH", &uri, &bob, Some(body))).await;
        assert_eq!(status, StatusCode::OK);
        let read = serde_json::json!({ "position": 4, "total": 200, "finished": false });
        assert_eq!(json(&answer), read);
        let (_, _, answer) = call(&app, authorized("GET", &uri, &bob, None)).await;
        assert_eq!(json(&answer), read);

        let body = serde_json::json!({ "finished": true });
        let (_, _, answer) = call(&app, authorized("PATCH", &uri, &bob, Some(body))).await;
        assert_eq!(
            json(&answer),
            serde_json::json!({ "position": 4, "total": 200, "finished": true })
        );

        let (_, _, answer) = call(&app, authorized("GET", &uri, &carol, None)).await;
        assert_eq!(json(&answer), unread, "bob's progress is his own");

        for body in [
            serde_json::json!({}),
            serde_json::json!({ "position": 4 }),
            serde_json::json!({ "position": 200, "total": 200 }),
            serde_json::json!({ "position": null, "total": null }),
            serde_json::json!({ "position": "4", "total": 200 }),
        ] {
            let (status, _, answer) =
                call(&app, authorized("PATCH", &uri, &bob, Some(body.clone()))).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
            assert_eq!(
                json(&answer),
                serde_json::json!({ "error": "invalid_request" }),
                "{body}"
            );
        }
        let unknown = format!("/api/v1/books/{}/progress", book + 1);
        let body = serde_json::json!({ "finished": true });
        for (method, body) in [("GET", None), ("PATCH", Some(body))] {
            let (status, _, answer) = call(&app, authorized(method, &unknown, &bob, body)).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{method}");
            assert_eq!(json(&answer), serde_json::json!({ "error": "not_found" }));
        }
    }

    #[tokio::test]
    async fn a_place_sent_with_when_it_was_reached_replaces_only_an_older_one_over_http() {
        let temp = TempDatabase::open();
        let bob = logged_in(&temp, "bob", "member");
        let berserk = scanned_series(&temp, "Berserk");
        scanned_book(&temp, berserk, "/books/Berserk v01.cbz");
        let book: i64 = temp
            .db
            .setup_new_transaction(|conn| {
                Ok(conn
                    .query_row("SELECT id FROM books", [], |row| row.get(0))
                    .unwrap())
            })
            .unwrap();
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));
        let uri = format!("/api/v1/books/{book}/progress");
        let patch = |body: serde_json::Value| {
            let app = app.clone();
            let request = authorized("PATCH", &uri, &bob, Some(body));
            async move { call(&app, request).await }
        };

        let (status, _, _) = patch(serde_json::json!({ "position": 4, "total": 200 })).await;
        assert_eq!(status, StatusCode::OK);

        // 2001, before the place just stored.
        let older = serde_json::json!({
            "position": 9, "total": 200, "finished": true, "read_at": 1_000_000_000
        });
        let (status, _, answer) = patch(older).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            json(&answer),
            serde_json::json!({ "position": 4, "total": 200, "finished": false }),
            "the place read later stays, and is the answer"
        );

        let ahead = serde_json::json!({ "position": 9, "total": 200, "read_at": i64::MAX });
        let (status, _, answer) = patch(ahead).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            json(&answer),
            serde_json::json!({ "position": 9, "total": 200, "finished": false })
        );

        for body in [
            serde_json::json!({ "finished": true, "read_at": 1_000_000_000 }),
            serde_json::json!({ "position": 1, "total": 200, "read_at": 0 }),
            serde_json::json!({ "position": 1, "total": 200, "read_at": "yesterday" }),
            serde_json::json!({ "position": 1, "total": 200, "read_at": 1.5 }),
        ] {
            let (status, _, answer) = patch(body.clone()).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
            assert_eq!(
                json(&answer),
                serde_json::json!({ "error": "invalid_request" }),
                "{body}"
            );
        }
    }

    #[tokio::test]
    async fn deleting_a_library_only_unlinks_its_series_and_keeps_their_books() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let berserk = scanned_series(&temp, "berserk");
        scanned_book(&temp, berserk, "/books/Berserk v01.cbz");
        let library = temp
            .db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "INSERT INTO library (library_name, library_type) VALUES ('manga', 'comics')",
                    [],
                )
                .unwrap();
                let library = conn.last_insert_rowid();
                conn.execute(
                    "INSERT INTO library_elements (library_id, series_id) VALUES (?1, ?2)",
                    [library, berserk],
                )
                .unwrap();
                Ok(library)
            })
            .unwrap();
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));

        let uri = format!("/api/v1/libraries/{library}");
        let (status, _, _) = call(&app, authorized("DELETE", &uri, &admin, None)).await;
        assert_eq!(status, StatusCode::NO_CONTENT);

        let (_, _, listed) = call(&app, authorized("GET", "/api/v1/series", &admin, None)).await;
        assert_eq!(json(&listed)[0]["id"], berserk);
        assert_eq!(json(&listed)[0]["book_count"], 1, "its book stays");
        assert_eq!(json(&listed)[0]["library_ids"], serde_json::json!([]));
    }

    #[tokio::test]
    async fn every_user_reads_their_own_account_with_their_role() {
        let temp = TempDatabase::open();
        let member = logged_in(&temp, "bob", "member");
        let admin = logged_in(&temp, "alice", "admin");
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));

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
    async fn deleting_a_library_no_one_has_answers_404_json() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));

        let (status, _, body) = call(
            &app,
            authorized("DELETE", "/api/v1/libraries/999", &admin, None),
        )
        .await;

        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(json(&body), serde_json::json!({ "error": "not_found" }));
    }

    /// `path` canonical, as a directory stores it.
    fn canonical(path: &std::path::Path) -> String {
        std::fs::canonicalize(path)
            .unwrap()
            .to_string_lossy()
            .into_owned()
    }

    #[tokio::test]
    async fn an_admin_adds_a_folder_lists_it_and_removes_it_over_http() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let files = TempDir::new();
        let file = files.write("Manga/Berserk v01.cbz", b"cbz");
        let berserk = scanned_series(&temp, "Berserk");
        scanned_book(&temp, berserk, &file.to_string_lossy());
        let mut state = temp.state(Mailer::Disabled);
        // No worker: the scan adding the folder asks for would otherwise move the fixture's book
        // into a series of its own while the test reads the library.
        state.scans = crate::scanner::scan_jobs::ScanJobs::without_worker();
        state.watch = FolderWatch::start(state.scans.clone(), []);
        let watch = state.watch.clone();
        let app = set_up_routes().with_state(state);
        let folder = files.path().join("Manga");

        let body = serde_json::json!({
            "path": folder.to_string_lossy(),
            "create_library": true,
            "library_type": "comics",
        });
        let (status, _, added) = call(
            &app,
            authorized("POST", "/api/v1/directories", &admin, Some(body)),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let directory = json(&added)["id"].as_i64().unwrap();
        let library = json(&added)["library_id"].as_i64().unwrap();
        let expected = serde_json::json!([{
            "id": directory,
            "path": canonical(&folder),
            "library_id": library,
            "scanned": true,
            "watching": true,
        }]);
        assert_eq!(json(&added), expected[0]);

        let (status, _, listed) =
            call(&app, authorized("GET", "/api/v1/directories", &admin, None)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json(&listed), expected);
        let (_, _, libraries) =
            call(&app, authorized("GET", "/api/v1/libraries", &admin, None)).await;
        assert_eq!(
            json(&libraries),
            serde_json::json!([{
                "id": library,
                "name": "Manga",
                "library_type": "comics",
                "description": null,
                "is_sensitive": false,
                "adult_metadata": false,
                "metadata_provider": "wikidata",
                "series_count": 1,
                "book_count": 1,
                "finished_count": 0,
                "reading_mode": null,
            }]),
            "the stored book's series joined the folder's library"
        );

        let uri = format!("/api/v1/directories/{directory}");
        let (status, _, body) = call(&app, authorized("DELETE", &uri, &admin, None)).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert!(body.is_empty());
        assert!(!watch.watching(directory));
        let (_, _, listed) =
            call(&app, authorized("GET", "/api/v1/directories", &admin, None)).await;
        assert_eq!(json(&listed), serde_json::json!([]));
        let (_, _, series) = call(&app, authorized("GET", "/api/v1/series", &admin, None)).await;
        assert_eq!(
            json(&series),
            serde_json::json!([]),
            "its book left, and its emptied series with it"
        );
        assert!(file.exists(), "the file stays");

        let (status, _, body) = call(&app, authorized("DELETE", &uri, &admin, None)).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(json(&body), serde_json::json!({ "error": "not_found" }));
    }

    #[tokio::test]
    async fn adding_a_folder_answers_its_refusals_as_json() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let files = TempDir::new();
        files.write("Manga/Berserk v01.cbz", b"cbz");
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));
        let path = |relative: &str| files.path().join(relative).to_string_lossy().into_owned();
        let (status, _, _) = call(
            &app,
            authorized(
                "POST",
                "/api/v1/directories",
                &admin,
                Some(serde_json::json!({ "path": path("Manga"), "create_library": false })),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);

        for (body, expected_status, key) in [
            (
                serde_json::json!({ "path": path("Missing"), "create_library": false }),
                StatusCode::BAD_REQUEST,
                "directory_not_found",
            ),
            (
                serde_json::json!({ "path": path("Manga/"), "create_library": false }),
                StatusCode::CONFLICT,
                "directory_taken",
            ),
            (
                serde_json::json!({ "path": path(""), "create_library": false }),
                StatusCode::CONFLICT,
                "directory_overlaps",
            ),
            (
                serde_json::json!({ "path": path("Manga"), "create_library": true }),
                StatusCode::BAD_REQUEST,
                "invalid_request",
            ),
            (
                serde_json::json!({ "path": path("Manga") }),
                StatusCode::BAD_REQUEST,
                "invalid_request",
            ),
            (
                serde_json::json!({
                    "path": path("Manga"),
                    "create_library": true,
                    "library_type": "comics",
                    "library_name": " ",
                }),
                StatusCode::BAD_REQUEST,
                "invalid_name",
            ),
        ] {
            let label = body.to_string();
            let (status, _, answer) = call(
                &app,
                authorized("POST", "/api/v1/directories", &admin, Some(body)),
            )
            .await;
            assert_eq!(status, expected_status, "{label}");
            assert_eq!(
                json(&answer),
                serde_json::json!({ "error": key }),
                "{label}"
            );
        }
    }

    #[tokio::test]
    async fn only_an_admin_adds_lists_or_removes_folders() {
        let temp = TempDatabase::open();
        let member = logged_in(&temp, "bob", "member");
        let files = TempDir::new();
        files.write("Manga/Berserk v01.cbz", b"cbz");
        let directory = temp
            .db
            .setup_new_transaction(|conn| {
                conn.execute("INSERT INTO directories (path) VALUES ('/books')", [])
                    .unwrap();
                Ok(conn.last_insert_rowid())
            })
            .unwrap();
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));

        for (method, uri, body) in [
            ("GET", "/api/v1/directories".to_string(), None),
            (
                "POST",
                "/api/v1/directories".to_string(),
                Some(serde_json::json!({
                    "path": files.path().join("Manga").to_string_lossy(),
                    "create_library": false,
                })),
            ),
            ("DELETE", format!("/api/v1/directories/{directory}"), None),
        ] {
            let (status, _, answer) = call(&app, authorized(method, &uri, &member, body)).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{method} {uri}");
            assert_eq!(json(&answer), serde_json::json!({ "error": "forbidden" }));
        }
        let paths: Vec<String> = temp
            .db
            .setup_new_transaction(|conn| {
                Ok(conn
                    .prepare("SELECT path FROM directories")
                    .unwrap()
                    .query_map([], |row| row.get(0))
                    .unwrap()
                    .collect::<Result<_, _>>()
                    .unwrap())
            })
            .unwrap();
        assert_eq!(paths, ["/books"], "a member adds and removes nothing");
    }

    /// A directory row for `folder`, canonical as adding it stores it; answers its id.
    fn added_directory(temp: &TempDatabase, folder: &std::path::Path) -> i64 {
        temp.db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "INSERT INTO directories (path) VALUES (?1)",
                    [canonical(folder)],
                )
                .unwrap();
                Ok(conn.last_insert_rowid())
            })
            .unwrap()
    }

    #[tokio::test]
    async fn an_admin_browses_a_directory_s_folders_in_natural_order() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let member = logged_in(&temp, "bob", "member");
        let files = TempDir::new();
        for name in [
            "Berserk/Vol 10/001.jpg",
            "Berserk/Vol 2/001.jpg",
            "Berserk/.hidden/001.jpg",
            "Dune/Dune.epub",
            "Saga v01.cbz",
        ] {
            files.write(name, b"file");
        }
        let directory = added_directory(&temp, files.path());
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));
        let folders = |query: &str| format!("/api/v1/directories/{directory}/folders{query}");

        for (query, expected) in [
            ("", serde_json::json!(["Berserk", "Dune"])),
            ("?path=berserk", serde_json::json!(["Vol 2", "Vol 10"])),
            ("?path=Berserk%2FVol%202", serde_json::json!([])),
        ] {
            let (status, _, body) =
                call(&app, authorized("GET", &folders(query), &admin, None)).await;
            assert_eq!(status, StatusCode::OK, "{query}");
            assert_eq!(json(&body), expected, "{query}");
        }
        for (uri, expected_status, key) in [
            (
                folders("?path=Vagabond"),
                StatusCode::NOT_FOUND,
                "not_found",
            ),
            (
                folders("?path=.."),
                StatusCode::BAD_REQUEST,
                "invalid_folder_name",
            ),
            (
                folders("?path=Saga%20v01.cbz"),
                StatusCode::CONFLICT,
                "not_a_folder",
            ),
            (
                format!("/api/v1/directories/{}/folders", directory + 1),
                StatusCode::NOT_FOUND,
                "not_found",
            ),
        ] {
            let (status, _, body) = call(&app, authorized("GET", &uri, &admin, None)).await;
            assert_eq!(status, expected_status, "{uri}");
            assert_eq!(json(&body), serde_json::json!({ "error": key }), "{uri}");
        }
        let (status, _, body) = call(&app, authorized("GET", &folders(""), &member, None)).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(json(&body), serde_json::json!({ "error": "forbidden" }));
    }

    #[tokio::test]
    async fn an_admin_previews_uploads_and_each_file_answers_on_its_own() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let member = logged_in(&temp, "bob", "member");
        let files = TempDir::new();
        let stored = files.write("Berserk/Berserk v01.cbz", b"cbz");
        let directory = added_directory(&temp, files.path());
        let berserk = temp
            .db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "INSERT INTO series (name, match_key) VALUES ('Berserk (Dark Horse)', 'berserk')",
                    [],
                )
                .unwrap();
                let series = conn.last_insert_rowid();
                conn.execute(
                    "INSERT INTO books (title, author, format, language, tags, file_path, series, \
                     directory_id) VALUES ('Berserk', 'Unknown Author', 'cbz', 'Unknown', '', ?1, ?2, ?3)",
                    rusqlite::params![canonical(&stored), series, directory],
                )
                .unwrap();
                Ok(series)
            })
            .unwrap();
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));
        let uri = format!("/api/v1/directories/{directory}/upload_previews");
        let preview = |folder: &str, names: serde_json::Value| {
            Some(serde_json::json!({ "folder": folder, "names": names }))
        };

        let (status, _, answer) = call(
            &app,
            authorized(
                "POST",
                &uri,
                &admin,
                preview(
                    "Berserk",
                    serde_json::json!(["Berserk v02 c10.5.cbz", "berserk V01.CBZ", "001.jpg"]),
                ),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let answer = json(&answer);
        assert!(answer["room"].is_u64(), "{answer}");
        assert_eq!(answer["folder"], "Berserk");
        assert_eq!(answer["new_folders"], serde_json::json!([]));
        assert_eq!(
            answer["files"],
            serde_json::json!([
                {
                    "name": "Berserk v02 c10.5.cbz",
                    "kind": "book",
                    "title": "Berserk",
                    "series": { "id": berserk, "name": "Berserk (Dark Horse)" },
                    "volume": 2,
                    "chapter": 10.5,
                },
                { "name": "berserk V01.CBZ", "problem": "file_taken" },
                { "name": "001.jpg", "problem": "folder_holds_books" },
            ])
        );

        let (status, _, answer) = call(
            &app,
            authorized(
                "POST",
                &uri,
                &admin,
                preview("Vinland Saga", serde_json::json!(["v01.cbz"])),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let answer = json(&answer);
        assert_eq!(answer["folder"], "Vinland Saga");
        assert_eq!(answer["new_folders"], serde_json::json!(["Vinland Saga"]));
        assert_eq!(
            answer["files"],
            serde_json::json!([{
                "name": "v01.cbz",
                "kind": "book",
                "title": "Vinland Saga",
                "series": null,
                "volume": 1,
                "chapter": null,
            }])
        );
        assert!(
            !files.path().join("Vinland Saga").exists(),
            "a preview makes no folder"
        );

        let (status, _, answer) = call(
            &app,
            authorized(
                "POST",
                &uri,
                &admin,
                preview("berserk/Extras", serde_json::json!([])),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let answer = json(&answer);
        assert_eq!(answer["folder"], "Berserk/Extras", "as the disk spells it");
        assert_eq!(answer["new_folders"], serde_json::json!(["Extras"]));
        assert_eq!(answer["files"], serde_json::json!([]));

        let too_many = serde_json::json!(vec!["v01.cbz"; 501]);
        for (uri, body, expected_status, key) in [
            (
                uri.clone(),
                preview("..", serde_json::json!([])),
                StatusCode::BAD_REQUEST,
                "invalid_folder_name",
            ),
            (
                uri.clone(),
                preview("", too_many),
                StatusCode::BAD_REQUEST,
                "invalid_request",
            ),
            (
                uri.clone(),
                Some(serde_json::json!({ "folder": "Berserk" })),
                StatusCode::BAD_REQUEST,
                "invalid_request",
            ),
            (
                format!("/api/v1/directories/{}/upload_previews", directory + 1),
                preview("", serde_json::json!([])),
                StatusCode::NOT_FOUND,
                "not_found",
            ),
        ] {
            let (status, _, answer) = call(&app, authorized("POST", &uri, &admin, body)).await;
            assert_eq!(status, expected_status, "{key}");
            assert_eq!(json(&answer), serde_json::json!({ "error": key }));
        }
        let (status, _, answer) = call(
            &app,
            authorized(
                "POST",
                &uri,
                &member,
                preview("", serde_json::json!(["v01.cbz"])),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(json(&answer), serde_json::json!({ "error": "forbidden" }));
    }

    /// A `PUT` of an upload's `body` by the session `token`, announcing `length` when given.
    fn upload_request(uri: &str, token: &str, length: Option<&str>, body: Body) -> Request<Body> {
        let mut request = Request::put(uri).header("authorization", format!("Bearer {token}"));
        if let Some(length) = length {
            request = request.header("content-length", length);
        }
        request.body(body).unwrap()
    }

    /// `bytes` as a body arriving in pieces of 64 KiB, as a network delivers it.
    fn arriving(bytes: &[u8]) -> Body {
        let pieces: Vec<Result<axum::body::Bytes, std::io::Error>> = bytes
            .chunks(64 * 1024)
            .map(|piece| Ok(axum::body::Bytes::copy_from_slice(piece)))
            .collect();
        Body::from_stream(futures::stream::iter(pieces))
    }

    /// A body that brings nothing until its sender sends: an upload held under way.
    fn held_body() -> (
        futures::channel::mpsc::UnboundedSender<Result<axum::body::Bytes, std::io::Error>>,
        Body,
    ) {
        let (sender, receiver) = futures::channel::mpsc::unbounded();
        (sender, Body::from_stream(receiver))
    }

    fn staging_files_in(folder: &std::path::Path) -> usize {
        std::fs::read_dir(folder)
            .map(|entries| {
                entries
                    .flatten()
                    .filter(|entry| {
                        entry
                            .file_name()
                            .to_string_lossy()
                            .starts_with(crate::routes::uploads::STAGING_PREFIX)
                    })
                    .count()
            })
            .unwrap_or(0)
    }

    fn upload_notes(temp: &TempDatabase) -> Vec<String> {
        temp.db
            .read_now(|conn| {
                Ok(
                    crate::database_related_scripts::db_upload_staging::noted_before(
                        conn,
                        i64::MAX,
                    )?,
                )
            })
            .unwrap()
    }

    /// Every path inside `folder`, in order.
    fn everything_under(folder: &std::path::Path) -> Vec<std::path::PathBuf> {
        walkdir::WalkDir::new(folder)
            .sort_by_file_name()
            .into_iter()
            .flatten()
            .map(|entry| entry.into_path())
            .collect()
    }

    /// Waits up to 10 s for `condition`, which the work under way makes true.
    async fn until(condition: impl Fn() -> bool) {
        for _ in 0..1000 {
            if condition() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("not within 10 s");
    }

    #[tokio::test]
    async fn an_admin_previews_and_uploads_media_files_where_the_server_does_not_scan() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let files = TempDir::new();
        files.write("Other (2001)/Other (2001).mkv", b"mkv");
        let directory = temp
            .db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "INSERT INTO directories (path, scanned) VALUES (?1, 0)",
                    [canonical(files.path())],
                )
                .unwrap();
                Ok(conn.last_insert_rowid())
            })
            .unwrap();
        let root = std::fs::canonicalize(files.path()).unwrap();
        let mut state = temp.state(Mailer::Disabled);
        state.scans = crate::scanner::scan_jobs::ScanJobs::without_worker();
        let app = set_up_routes().with_state(state.clone());

        let (status, _, answer) = call(
            &app,
            authorized(
                "POST",
                &format!("/api/v1/directories/{directory}/upload_previews"),
                &admin,
                Some(serde_json::json!({
                    "folder": "Berserk (1997)",
                    "names": ["Berserk (1997).mkv", "Berserk v01.cbz"],
                })),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            json(&answer)["files"],
            serde_json::json!([
                {
                    "name": "Berserk (1997).mkv",
                    "kind": "media",
                    "title": "Berserk (1997).mkv",
                    "series": null,
                    "volume": null,
                    "chapter": null,
                },
                { "name": "Berserk v01.cbz", "problem": "not_a_media_file" },
            ])
        );

        let (status, _, answer) = call(
            &app,
            upload_request(
                &format!(
                    "/api/v1/directories/{directory}/files/Berserk%20(1997)/Berserk%20(1997).en.srt"
                ),
                &admin,
                Some("8"),
                arriving(b"subtitle"),
            ),
        )
        .await;

        assert_eq!(status, StatusCode::CREATED, "{}", json(&answer));
        assert_eq!(
            json(&answer),
            serde_json::json!({ "path": "Berserk (1997)/Berserk (1997).en.srt" })
        );
        assert_eq!(
            std::fs::read(root.join("Berserk (1997)/Berserk (1997).en.srt")).unwrap(),
            b"subtitle"
        );
        assert!(state.scans.status().pending.is_none(), "no scan queued");
    }

    #[tokio::test]
    async fn an_admin_uploads_a_file_into_the_folder_typed_and_its_folder_is_queued_for_a_scan() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let files = TempDir::new();
        files.write("Berserk/Berserk v01.cbz", b"cbz");
        let directory = added_directory(&temp, files.path());
        let root = std::fs::canonicalize(files.path()).unwrap();
        let mut state = temp.state(Mailer::Disabled);
        state.scans = crate::scanner::scan_jobs::ScanJobs::without_worker();
        let app = set_up_routes().with_state(state.clone());
        // Three pieces of 1 MiB and a few bytes more.
        let bytes: Vec<u8> = (0..3 * 1024 * 1024 + 17)
            .map(|at| (at % 251) as u8)
            .collect();

        let (status, _, answer) = call(
            &app,
            upload_request(
                &format!("/api/v1/directories/{directory}/files/berserk/Extras/Berserk%20v02.cbz"),
                &admin,
                Some(&bytes.len().to_string()),
                arriving(&bytes),
            ),
        )
        .await;

        assert_eq!(status, StatusCode::CREATED, "{}", json(&answer));
        assert_eq!(
            json(&answer),
            serde_json::json!({ "path": "Berserk/Extras/Berserk v02.cbz" }),
            "as the disk spells the folder typed `berserk`"
        );
        assert_eq!(
            std::fs::read(root.join("Berserk/Extras/Berserk v02.cbz")).unwrap(),
            bytes
        );
        assert_eq!(staging_files_in(&root.join("Berserk/Extras")), 0);
        assert!(upload_notes(&temp).is_empty());
        let pending = state.scans.status().pending.expect("a scan waits");
        assert_eq!(
            pending.scope,
            crate::data_models::scan_model::ScanScope::folder(root.join("Berserk/Extras"))
        );
        assert_eq!(
            pending.triggers,
            std::collections::BTreeSet::from([
                crate::data_models::scan_model::ScanTrigger::Watcher
            ])
        );

        let (status, _, answer) = call(
            &app,
            upload_request(
                &format!("/api/v1/directories/{directory}/files/Saga%20v01.cbz"),
                &admin,
                Some("3"),
                Body::from("cbz"),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(json(&answer), serde_json::json!({ "path": "Saga v01.cbz" }));
        assert_eq!(std::fs::read(root.join("Saga v01.cbz")).unwrap(), b"cbz");
    }

    #[tokio::test]
    async fn an_upload_is_refused_before_a_byte_of_it_is_read_and_leaves_nothing() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let member = logged_in(&temp, "bob", "member");
        let files = TempDir::new();
        files.write("Berserk/berserk v01.cbz", b"old");
        files.write("Dune/v01/001.jpg", b"page");
        let directory = added_directory(&temp, files.path());
        let root = std::fs::canonicalize(files.path()).unwrap();
        let before = everything_under(&root);
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));
        let read = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let unread = || {
            let read = std::sync::Arc::clone(&read);
            Body::from_stream(futures::stream::once(async move {
                read.store(true, std::sync::atomic::Ordering::SeqCst);
                Ok::<_, std::io::Error>(axum::body::Bytes::from_static(b"cbz"))
            }))
        };
        let huge = (u64::MAX / 2).to_string();

        for (directory, path, token, length, encoding, expected_status, key) in [
            (
                directory,
                "Berserk/Berserk%20V01.CBZ",
                &admin,
                Some("3"),
                None,
                StatusCode::CONFLICT,
                "file_taken",
            ),
            (
                directory,
                "Berserk/Berserk%20v02.cbz",
                &admin,
                None,
                None,
                StatusCode::LENGTH_REQUIRED,
                "length_required",
            ),
            (
                directory,
                "Berserk/Berserk%20v02.cbz",
                &admin,
                Some("0"),
                None,
                StatusCode::BAD_REQUEST,
                "empty_file",
            ),
            (
                directory,
                "Berserk/Berserk%20v02.cbz",
                &admin,
                Some("3"),
                Some("gzip"),
                StatusCode::BAD_REQUEST,
                "invalid_request",
            ),
            (
                directory,
                "New/Berserk%20v02.cbz",
                &admin,
                Some(huge.as_str()),
                None,
                StatusCode::INSUFFICIENT_STORAGE,
                "insufficient_storage",
            ),
            (
                directory,
                "001.jpg",
                &admin,
                Some("3"),
                None,
                StatusCode::BAD_REQUEST,
                "pages_in_root",
            ),
            (
                directory,
                "Berserk/001.jpg",
                &admin,
                Some("3"),
                None,
                StatusCode::CONFLICT,
                "folder_holds_books",
            ),
            (
                directory,
                "Dune/v01/Dune%20v01.cbz",
                &admin,
                Some("3"),
                None,
                StatusCode::CONFLICT,
                "folder_holds_pages",
            ),
            (
                directory,
                "Berserk/berserk%20v01.cbz/Berserk%20v02.cbz",
                &admin,
                Some("3"),
                None,
                StatusCode::CONFLICT,
                "not_a_folder",
            ),
            (
                directory,
                "Berserk/%2E%2E/Saga%20v01.cbz",
                &admin,
                Some("3"),
                None,
                StatusCode::BAD_REQUEST,
                "invalid_folder_name",
            ),
            (
                directory,
                "Berserk/.Berserk%20v02.cbz",
                &admin,
                Some("3"),
                None,
                StatusCode::BAD_REQUEST,
                "invalid_file_name",
            ),
            (
                directory,
                "New/Berserk%20v02.cbr",
                &admin,
                Some("3"),
                None,
                StatusCode::BAD_REQUEST,
                "unsupported_file_type",
            ),
            (
                directory + 1000,
                "Saga%20v01.cbz",
                &admin,
                Some("3"),
                None,
                StatusCode::NOT_FOUND,
                "not_found",
            ),
            (
                directory,
                "Saga%20v01.cbz",
                &member,
                Some("3"),
                None,
                StatusCode::FORBIDDEN,
                "forbidden",
            ),
        ] {
            let mut request = upload_request(
                &format!("/api/v1/directories/{directory}/files/{path}"),
                token,
                length,
                unread(),
            );
            if let Some(encoding) = encoding {
                request
                    .headers_mut()
                    .insert("content-encoding", encoding.parse().unwrap());
            }
            let (status, _, answer) = call(&app, request).await;
            assert_eq!(status, expected_status, "{path}");
            assert_eq!(json(&answer), serde_json::json!({ "error": key }), "{path}");
        }
        assert!(
            !read.load(std::sync::atomic::Ordering::SeqCst),
            "no refusal read a byte"
        );
        assert_eq!(everything_under(&root), before, "nor left anything behind");
        assert_eq!(
            std::fs::read(root.join("Berserk/berserk v01.cbz")).unwrap(),
            b"old"
        );
        assert!(upload_notes(&temp).is_empty());
    }

    #[tokio::test]
    async fn an_upload_that_breaks_off_runs_short_or_runs_long_leaves_nothing_behind() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let files = TempDir::new();
        files.write("Berserk/Berserk v01.cbz", b"cbz");
        let directory = added_directory(&temp, files.path());
        let root = std::fs::canonicalize(files.path()).unwrap();
        let before = everything_under(&root);
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));
        let uri = format!("/api/v1/directories/{directory}/files/New/Deeper/Saga%20v01.cbz");
        let broken = Body::from_stream(futures::stream::iter([
            Ok(axum::body::Bytes::from_static(b"half")),
            Err(std::io::Error::other("the client left")),
        ]));

        for (length, body) in [
            ("100", broken),
            ("100", Body::from("half")),
            ("4", Body::from("a whole lot more")),
        ] {
            let (status, _, answer) =
                call(&app, upload_request(&uri, &admin, Some(length), body)).await;
            assert_eq!(status, StatusCode::BAD_REQUEST);
            assert_eq!(
                json(&answer),
                serde_json::json!({ "error": "upload_incomplete" })
            );
            assert_eq!(
                everything_under(&root),
                before,
                "no file, no staging file and no folder made"
            );
            assert!(upload_notes(&temp).is_empty());
        }
    }

    #[tokio::test]
    async fn uploads_racing_for_one_name_or_one_folder_store_one_and_refuse_the_other() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let files = TempDir::new();
        files.write("Berserk/Berserk v01.cbz", b"cbz");
        let directory = added_directory(&temp, files.path());
        let root = std::fs::canonicalize(files.path()).unwrap();
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));

        for (folder, names, refusals) in [
            (
                "Saga",
                ["Saga%20v01.cbz", "Saga%20v01.cbz"],
                ["file_taken", "file_taken"],
            ),
            (
                "Dune/v02",
                ["001.jpg", "Dune%20v02.cbz"],
                ["folder_holds_books", "folder_holds_pages"],
            ),
        ] {
            let mut senders = Vec::new();
            let mut calls = Vec::new();
            for name in names {
                let (sender, body) = held_body();
                senders.push(sender);
                let request = upload_request(
                    &format!("/api/v1/directories/{directory}/files/{folder}/{name}"),
                    &admin,
                    Some("3"),
                    body,
                );
                let app = app.clone();
                calls.push(tokio::spawn(async move { call(&app, request).await }));
            }
            // Both checked and staged before either is placed.
            until(|| staging_files_in(&root.join(folder)) == 2).await;
            for sender in senders {
                sender
                    .unbounded_send(Ok(axum::body::Bytes::from_static(b"cbz")))
                    .unwrap();
            }

            let mut outcomes = Vec::new();
            for call in calls {
                let (status, _, answer) = call.await.unwrap();
                outcomes.push((status, json(&answer)));
            }
            outcomes.sort_by_key(|(status, _)| *status);
            assert_eq!(outcomes[0].0, StatusCode::CREATED, "{folder}: {outcomes:?}");
            assert_eq!(
                outcomes[1].0,
                StatusCode::CONFLICT,
                "{folder}: {outcomes:?}"
            );
            assert!(
                refusals
                    .iter()
                    .any(|key| outcomes[1].1 == serde_json::json!({ "error": key })),
                "{folder}: {outcomes:?}"
            );
            assert_eq!(staging_files_in(&root.join(folder)), 0);
            assert_eq!(
                std::fs::read_dir(root.join(folder)).unwrap().count(),
                1,
                "{folder}: one file, in a folder still there"
            );
        }
        assert!(upload_notes(&temp).is_empty());
    }

    #[tokio::test]
    async fn an_upload_whose_directory_is_removed_meanwhile_answers_404_and_keeps_nothing() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let files = TempDir::new();
        files.write("Berserk/Berserk v01.cbz", b"cbz");
        let directory = added_directory(&temp, files.path());
        let root = std::fs::canonicalize(files.path()).unwrap();
        let before = everything_under(&root);
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));
        let (sender, body) = held_body();
        let request = upload_request(
            &format!("/api/v1/directories/{directory}/files/Saga/Saga%20v01.cbz"),
            &admin,
            Some("3"),
            body,
        );
        let upload = {
            let app = app.clone();
            tokio::spawn(async move { call(&app, request).await })
        };
        until(|| staging_files_in(&root.join("Saga")) == 1).await;

        temp.db
            .setup_new_transaction(|conn| {
                conn.execute("DELETE FROM directories WHERE id = ?1", [directory])
                    .unwrap();
                Ok(())
            })
            .unwrap();
        sender
            .unbounded_send(Ok(axum::body::Bytes::from_static(b"cbz")))
            .unwrap();
        // The body ends with its sender, as a request's ends after its last byte.
        drop(sender);
        let (status, _, answer) = upload.await.unwrap();

        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(json(&answer), serde_json::json!({ "error": "not_found" }));
        assert_eq!(everything_under(&root), before);
        assert!(upload_notes(&temp).is_empty());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn an_uploaded_file_gets_the_permissions_of_a_copied_one() {
        use std::os::unix::fs::PermissionsExt;
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let files = TempDir::new();
        let copied = files.write("copied.txt", b"copied");
        let directory = added_directory(&temp, files.path());
        let root = std::fs::canonicalize(files.path()).unwrap();
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));

        let (status, _, _) = call(
            &app,
            upload_request(
                &format!("/api/v1/directories/{directory}/files/Saga%20v01.cbz"),
                &admin,
                Some("3"),
                Body::from("cbz"),
            ),
        )
        .await;

        assert_eq!(status, StatusCode::CREATED);
        let mode =
            |path: &std::path::Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(
            mode(&root.join("Saga v01.cbz")),
            mode(&copied),
            "0666 less the umask, as other accounts and file shares read it"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn an_upload_into_a_folder_the_server_may_not_write_to_is_refused() {
        use std::os::unix::fs::PermissionsExt;
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let files = TempDir::new();
        files.write("Berserk/Berserk v01.cbz", b"cbz");
        let directory = added_directory(&temp, files.path());
        let root = std::fs::canonicalize(files.path()).unwrap();
        let berserk = root.join("Berserk");
        std::fs::set_permissions(&berserk, std::fs::Permissions::from_mode(0o555)).unwrap();
        if std::fs::write(berserk.join("probe"), b"").is_ok() {
            // Running as root, which writes anywhere.
            std::fs::set_permissions(&berserk, std::fs::Permissions::from_mode(0o755)).unwrap();
            return;
        }
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));

        for path in [
            "Berserk/Berserk%20v02.cbz",
            "Berserk/Extras/Berserk%20v02.cbz",
        ] {
            let (status, _, answer) = call(
                &app,
                upload_request(
                    &format!("/api/v1/directories/{directory}/files/{path}"),
                    &admin,
                    Some("3"),
                    Body::from("cbz"),
                ),
            )
            .await;
            assert_eq!(status, StatusCode::CONFLICT, "{path}");
            assert_eq!(
                json(&answer),
                serde_json::json!({ "error": "folder_not_writable" })
            );
        }
        assert!(upload_notes(&temp).is_empty());
        std::fs::set_permissions(&berserk, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[tokio::test]
    async fn the_library_and_series_lists_count_their_series_and_books() {
        let temp = TempDatabase::open();
        let (manga, empty) = temp
            .db
            .setup_new_transaction(|conn| {
                let library = |name: &str| {
                    conn.execute(
                        "INSERT INTO library (library_name, library_type) VALUES (?1, 'books')",
                        [name],
                    )
                    .unwrap();
                    conn.last_insert_rowid()
                };
                let (manga, empty) = (library("/manga"), library("/empty"));
                for (name, books) in [("alpha", 2), ("beta", 1), ("gamma", 0)] {
                    conn.execute("INSERT INTO series (name) VALUES (?1)", [name])
                        .unwrap();
                    let series = conn.last_insert_rowid();
                    conn.execute(
                        "INSERT INTO library_elements (library_id, series_id) VALUES (?1, ?2)",
                        [manga, series],
                    )
                    .unwrap();
                    for volume in 1..=books {
                        conn.execute(
                            "INSERT INTO books (title, author, format, language, tags, \
                             file_path, volume_number, series) \
                             VALUES (?1, 'Unknown Author', 'cbz', 'Unknown', '', ?2, ?3, ?4)",
                            rusqlite::params![
                                name,
                                format!("/manga/{name} v{volume}.cbz"),
                                volume,
                                series
                            ],
                        )
                        .unwrap();
                    }
                }
                Ok((manga, empty))
            })
            .unwrap();
        let member = logged_in(&temp, "bob", "member");
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));
        let pairs = |body: &[u8], key: &str, count: &str| -> Vec<(serde_json::Value, i64)> {
            json(body)
                .as_array()
                .unwrap()
                .iter()
                .map(|row| (row[key].clone(), row[count].as_i64().unwrap()))
                .collect()
        };

        let (status, _, body) =
            call(&app, authorized("GET", "/api/v1/libraries", &member, None)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            pairs(&body, "id", "series_count"),
            [(manga.into(), 3), (empty.into(), 0)]
        );

        let uri = format!("/api/v1/libraries/{manga}/series");
        let (status, _, body) = call(&app, authorized("GET", &uri, &member, None)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            pairs(&body, "name", "book_count"),
            [("alpha".into(), 2), ("beta".into(), 1), ("gamma".into(), 0)]
        );
    }

    /// One field of each row of the list `uri` answers with 200.
    async fn field_of_each(
        app: &Router,
        uri: &str,
        token: &str,
        field: &str,
    ) -> Vec<serde_json::Value> {
        let (status, _, body) = call(app, authorized("GET", uri, token, None)).await;
        assert_eq!(status, StatusCode::OK, "{uri}");
        json(&body)
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row[field].clone())
            .collect()
    }

    #[tokio::test]
    async fn a_library_s_series_sort_by_folded_name_or_newest_book_and_come_in_pages() {
        let temp = TempDatabase::open();
        let library = temp
            .db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "INSERT INTO library (library_name, library_type) VALUES ('/manga', 'books')",
                    [],
                )
                .unwrap();
                let library = conn.last_insert_rowid();
                for name in ["Zelda", "Über Alles", "apfel", "20th Century Boys", "Empty"] {
                    conn.execute("INSERT INTO series (name) VALUES (?1)", [name])
                        .unwrap();
                    conn.execute(
                        "INSERT INTO library_elements (library_id, series_id) VALUES (?1, ?2)",
                        [library, conn.last_insert_rowid()],
                    )
                    .unwrap();
                }
                // Added in this order, so "Über Alles" holds the newest book.
                for name in ["apfel", "Zelda", "20th Century Boys", "Über Alles"] {
                    conn.execute(
                        "INSERT INTO books (title, author, format, language, tags, file_path, \
                         series) VALUES (?1, 'Unknown Author', 'cbz', 'Unknown', '', ?2, \
                         (SELECT id FROM series WHERE name = ?1))",
                        rusqlite::params![name, format!("/manga/{name}.cbz")],
                    )
                    .unwrap();
                }
                Ok(library)
            })
            .unwrap();
        let member = logged_in(&temp, "bob", "member");
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));
        let uri = |query: &str| format!("/api/v1/libraries/{library}/series{query}");
        let names = |query| {
            let uri = uri(query);
            let (app, member) = (app.clone(), member.clone());
            async move { field_of_each(&app, &uri, &member, "name").await }
        };

        let by_name = ["20th Century Boys", "apfel", "Empty", "Über Alles", "Zelda"];
        assert_eq!(names("").await, by_name);
        assert_eq!(names("?sort=name").await, by_name);
        assert_eq!(
            field_of_each(&app, &uri(""), &member, "initial").await,
            ["#", "A", "E", "U", "Z"]
        );
        assert_eq!(
            names("?sort=added").await,
            ["Über Alles", "20th Century Boys", "Zelda", "apfel", "Empty"]
        );
        assert_eq!(
            names("?sort=added&limit=2&offset=1").await,
            ["20th Century Boys", "Zelda"]
        );
        assert_eq!(names("?limit=2").await, ["20th Century Boys", "apfel"]);
        assert_eq!(names("?offset=4").await, ["Zelda"]);
        assert!(names("?offset=9").await.is_empty());
    }

    #[tokio::test]
    async fn a_library_s_series_sort_by_year_books_or_score_either_way_the_gaps_last() {
        let temp = TempDatabase::open();
        let library = temp
            .db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "INSERT INTO library (library_name, library_type) VALUES ('/manga', 'manga')",
                    [],
                )
                .unwrap();
                let library = conn.last_insert_rowid();
                // Name, first year, number of books, score.
                for (name, year, books, score) in [
                    ("Monster", Some(1994), 3, Some(88)),
                    ("Berserk", Some(1989), 1, None),
                    ("Pluto", None, 2, Some(84)),
                    ("Akira", Some(1982), 0, Some(88)),
                ] {
                    conn.execute(
                        "INSERT INTO series (name, start_release_year) VALUES (?1, ?2)",
                        rusqlite::params![name, year],
                    )
                    .unwrap();
                    let series = conn.last_insert_rowid();
                    conn.execute(
                        "INSERT INTO library_elements (library_id, series_id) VALUES (?1, ?2)",
                        [library, series],
                    )
                    .unwrap();
                    for volume in 1..=books {
                        conn.execute(
                            "INSERT INTO books (title, author, format, language, tags, \
                             file_path, volume_number, series) \
                             VALUES (?1, 'Unknown Author', 'cbz', 'Unknown', '', ?2, ?3, ?4)",
                            rusqlite::params![
                                name,
                                format!("/manga/{name} {volume}.cbz"),
                                volume,
                                series
                            ],
                        )
                        .unwrap();
                    }
                    if let Some(score) = score {
                        conn.execute(
                            "INSERT INTO series_metadata_sources (series_id, provider, \
                             external_id, matched_by, matched_at, score) \
                             VALUES (?1, 'anilist', ?2, 'auto', 1700000000, ?3)",
                            rusqlite::params![series, format!("{series}"), score],
                        )
                        .unwrap();
                    }
                }
                Ok(library)
            })
            .unwrap();
        let member = logged_in(&temp, "bob", "member");
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));
        let names = |query: &str| {
            let uri = format!("/api/v1/libraries/{library}/series{query}");
            let (app, member) = (app.clone(), member.clone());
            async move { field_of_each(&app, &uri, &member, "name").await }
        };

        for (query, expected) in [
            ("?sort=year", ["Monster", "Berserk", "Akira", "Pluto"]),
            (
                "?sort=year&direction=desc",
                ["Monster", "Berserk", "Akira", "Pluto"],
            ),
            (
                "?sort=year&direction=asc",
                ["Akira", "Berserk", "Monster", "Pluto"],
            ),
            ("?sort=books", ["Monster", "Pluto", "Berserk", "Akira"]),
            (
                "?sort=books&direction=asc",
                ["Akira", "Berserk", "Pluto", "Monster"],
            ),
            ("?sort=score", ["Akira", "Monster", "Pluto", "Berserk"]),
            (
                "?sort=score&direction=asc",
                ["Pluto", "Akira", "Monster", "Berserk"],
            ),
            ("?direction=desc", ["Pluto", "Monster", "Berserk", "Akira"]),
            (
                "?sort=name&direction=asc",
                ["Akira", "Berserk", "Monster", "Pluto"],
            ),
            ("?sort=added", ["Pluto", "Berserk", "Monster", "Akira"]),
            (
                "?sort=added&direction=asc",
                ["Monster", "Berserk", "Pluto", "Akira"],
            ),
        ] {
            assert_eq!(names(query).await, expected, "{query}");
        }
        assert_eq!(
            names("?sort=score&direction=asc&limit=2&offset=1").await,
            ["Akira", "Monster"]
        );
    }

    #[tokio::test]
    async fn a_library_s_series_sort_by_their_newest_file_either_way_the_undated_last() {
        let temp = TempDatabase::open();
        let library = temp
            .db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "INSERT INTO library (library_name, library_type) VALUES ('/manga', 'manga')",
                    [],
                )
                .unwrap();
                let library = conn.last_insert_rowid();
                // Each series with its books' modification times; Akira and Monster tie on their
                // newest, Dorohedoro has an undated book beside a dated one.
                for (name, times) in [
                    ("Monster", vec![Some(1_700_000_000), Some(1_700_000_500)]),
                    ("Berserk", vec![Some(1_600_000_000)]),
                    ("Pluto", vec![None]),
                    ("Akira", vec![Some(1_700_000_500)]),
                    ("Dorohedoro", vec![None, Some(1_650_000_000)]),
                    ("Empty", vec![]),
                ] {
                    conn.execute("INSERT INTO series (name) VALUES (?1)", [name])
                        .unwrap();
                    let series = conn.last_insert_rowid();
                    conn.execute(
                        "INSERT INTO library_elements (library_id, series_id) VALUES (?1, ?2)",
                        [library, series],
                    )
                    .unwrap();
                    for (volume, time) in times.into_iter().enumerate() {
                        conn.execute(
                            "INSERT INTO books (title, author, format, language, tags, \
                             file_path, volume_number, series, last_modified) \
                             VALUES (?1, 'Unknown Author', 'cbz', 'Unknown', '', ?2, ?3, ?4, ?5)",
                            rusqlite::params![
                                name,
                                format!("/manga/{name} {volume}.cbz"),
                                volume as i64,
                                series,
                                time
                            ],
                        )
                        .unwrap();
                    }
                }
                Ok(library)
            })
            .unwrap();
        let member = logged_in(&temp, "bob", "member");
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));
        let names = |query: &str| {
            let uri = format!("/api/v1/libraries/{library}/series{query}");
            let (app, member) = (app.clone(), member.clone());
            async move { field_of_each(&app, &uri, &member, "name").await }
        };

        let newest_first = [
            "Akira",
            "Monster",
            "Dorohedoro",
            "Berserk",
            "Empty",
            "Pluto",
        ];
        assert_eq!(names("?sort=modified").await, newest_first);
        assert_eq!(names("?sort=modified&direction=desc").await, newest_first);
        assert_eq!(
            names("?sort=modified&direction=asc").await,
            [
                "Berserk",
                "Dorohedoro",
                "Akira",
                "Monster",
                "Empty",
                "Pluto"
            ]
        );
        assert_eq!(
            names("?sort=modified&limit=2&offset=1").await,
            ["Monster", "Dorohedoro"]
        );
    }

    #[tokio::test]
    async fn a_series_books_sort_by_reading_order_title_or_newest_and_come_in_pages() {
        let temp = TempDatabase::open();
        let (series, [arger, zelda, berserk]) = temp
            .db
            .setup_new_transaction(|conn| {
                conn.execute("INSERT INTO series (name) VALUES ('mixed')", [])
                    .unwrap();
                let series = conn.last_insert_rowid();
                let book = |title: &str, volume: i64| {
                    conn.execute(
                        "INSERT INTO books (title, author, format, language, tags, file_path, \
                         volume_number, series) \
                         VALUES (?1, 'Unknown Author', 'cbz', 'Unknown', '', ?2, ?3, ?4)",
                        rusqlite::params![title, format!("/books/{title}.cbz"), volume, series],
                    )
                    .unwrap();
                    conn.last_insert_rowid()
                };
                // Added in this order; the reading order goes by volume.
                Ok((
                    series,
                    [book("Ärger", 2), book("Zelda", 1), book("Berserk", 3)],
                ))
            })
            .unwrap();
        let member = logged_in(&temp, "bob", "member");
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));
        let uri = |query: &str| format!("/api/v1/series/{series}/books{query}");
        let ids = |query| {
            let uri = uri(query);
            let (app, member) = (app.clone(), member.clone());
            async move { field_of_each(&app, &uri, &member, "id").await }
        };

        assert_eq!(ids("").await, [zelda, arger, berserk]);
        assert_eq!(ids("?sort=reading_order").await, [zelda, arger, berserk]);
        assert_eq!(ids("?sort=title").await, [arger, berserk, zelda]);
        assert_eq!(ids("?sort=added").await, [berserk, zelda, arger]);
        assert_eq!(ids("?sort=title&limit=1&offset=1").await, [berserk]);

        assert_eq!(ids("?direction=asc").await, [zelda, arger, berserk]);
        assert_eq!(ids("?direction=desc").await, [berserk, arger, zelda]);
        assert_eq!(
            ids("?sort=title&direction=desc").await,
            [zelda, berserk, arger]
        );
        assert_eq!(
            ids("?sort=added&direction=asc").await,
            [arger, zelda, berserk]
        );
        assert_eq!(
            ids("?sort=added&direction=desc").await,
            [berserk, zelda, arger]
        );
        assert_eq!(ids("?direction=desc&limit=1&offset=1").await, [arger]);
    }

    #[tokio::test]
    async fn a_series_books_sort_by_their_file_s_time_either_way_the_undated_last() {
        let temp = TempDatabase::open();
        let (series, [arger, zelda, berserk, dune, akira]) = temp
            .db
            .setup_new_transaction(|conn| {
                conn.execute("INSERT INTO series (name) VALUES ('mixed')", [])
                    .unwrap();
                let series = conn.last_insert_rowid();
                let book = |title: &str, volume: i64, modified: Option<i64>| {
                    conn.execute(
                        "INSERT INTO books (title, author, format, language, tags, file_path, \
                         volume_number, series, last_modified) \
                         VALUES (?1, 'Unknown Author', 'cbz', 'Unknown', '', ?2, ?3, ?4, ?5)",
                        rusqlite::params![
                            title,
                            format!("/books/{title}.cbz"),
                            volume,
                            series,
                            modified
                        ],
                    )
                    .unwrap();
                    conn.last_insert_rowid()
                };
                // Ärger and Zelda share a time, Dune and Akira have none; the reading order goes
                // by volume.
                Ok((
                    series,
                    [
                        book("Ärger", 2, Some(1_700_000_000)),
                        book("Zelda", 1, Some(1_700_000_000)),
                        book("Berserk", 3, Some(1_600_000_000)),
                        book("Dune", 4, None),
                        book("Akira", 5, None),
                    ],
                ))
            })
            .unwrap();
        let member = logged_in(&temp, "bob", "member");
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));
        let ids = |query: &str| {
            let uri = format!("/api/v1/series/{series}/books{query}");
            let (app, member) = (app.clone(), member.clone());
            async move { field_of_each(&app, &uri, &member, "id").await }
        };

        let newest_first = [zelda, arger, berserk, dune, akira];
        assert_eq!(ids("?sort=modified").await, newest_first);
        assert_eq!(ids("?sort=modified&direction=desc").await, newest_first);
        assert_eq!(
            ids("?sort=modified&direction=asc").await,
            [berserk, zelda, arger, dune, akira]
        );
        assert_eq!(
            ids("?sort=modified&limit=2&offset=1").await,
            [arger, berserk]
        );
    }

    #[tokio::test]
    async fn a_book_s_next_is_what_its_series_lists_after_it_with_the_caller_s_progress() {
        let temp = TempDatabase::open();
        let (series, [c1_5, extra, v2, c1, v1], loose) = temp
            .db
            .setup_new_transaction(|conn| {
                conn.execute("INSERT INTO series (name) VALUES ('mixed')", [])
                    .unwrap();
                let series = conn.last_insert_rowid();
                let book = |title: &str,
                            volume: Option<i64>,
                            chapter: Option<f64>,
                            series: Option<i64>| {
                    conn.execute(
                        "INSERT INTO books (title, author, format, language, tags, file_path, \
                         volume_number, chapter_number, series) \
                         VALUES (?1, 'Unknown Author', 'cbz', 'Unknown', '', ?2, ?3, ?4, ?5)",
                        rusqlite::params![
                            title,
                            format!("/books/{title}.cbz"),
                            volume,
                            chapter,
                            series
                        ],
                    )
                    .unwrap();
                    conn.last_insert_rowid()
                };
                // Added out of reading order: the volumes, then the chapters without one, then a
                // book with neither.
                let books = [
                    book("Mixed c1.5", None, Some(1.5), Some(series)),
                    book("Extra", None, None, Some(series)),
                    book("Mixed v2", Some(2), None, Some(series)),
                    book("Mixed c1", None, Some(1.0), Some(series)),
                    book("Mixed v1", Some(1), None, Some(series)),
                ];
                Ok((series, books, book("Loose", Some(1), None, None)))
            })
            .unwrap();
        let alice = logged_in(&temp, "alice", "admin");
        let bob = logged_in(&temp, "bob", "member");
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));
        for (token, position) in [(&alice, 9), (&bob, 3)] {
            let uri = format!("/api/v1/books/{v2}/progress");
            let body = serde_json::json!({ "position": position, "total": 10 });
            let (status, _, _) = call(&app, authorized("PATCH", &uri, token, Some(body))).await;
            assert_eq!(status, StatusCode::OK);
        }
        let next = |book: i64, token: &str| {
            let uri = format!("/api/v1/books/{book}/next");
            let (app, token) = (app.clone(), token.to_string());
            async move {
                let (status, _, body) = call(&app, authorized("GET", &uri, &token, None)).await;
                assert_eq!(status, StatusCode::OK, "{uri}");
                json(&body)
            }
        };

        for token in [&alice, &bob] {
            let uri = format!("/api/v1/series/{series}/books");
            let (_, _, body) = call(&app, authorized("GET", &uri, token, None)).await;
            let listed = json(&body).as_array().unwrap().clone();
            let ids: Vec<_> = listed.iter().map(|book| book["id"].clone()).collect();
            assert_eq!(ids, [v1, v2, c1, c1_5, extra]);
            for pair in listed.windows(2) {
                let book = pair[0]["id"].as_i64().unwrap();
                assert_eq!(next(book, token).await, pair[1], "after {book}");
            }
            assert_eq!(next(extra, token).await, serde_json::Value::Null);
        }
        assert_eq!(next(v1, &bob).await["progress"]["position"], 3);
        assert_eq!(next(v1, &alice).await["progress"]["position"], 9);
        assert_eq!(next(loose, &bob).await, serde_json::Value::Null);

        let unknown = format!("/api/v1/books/{}/next", loose + 1);
        let (status, _, body) = call(&app, authorized("GET", &unknown, &bob, None)).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(json(&body), serde_json::json!({ "error": "not_found" }));
    }

    #[tokio::test]
    async fn a_series_current_book_is_the_one_the_caller_is_on_with_their_progress() {
        let temp = TempDatabase::open();
        let (series, empty, [v1, v2, v3]) = temp
            .db
            .setup_new_transaction(|conn| {
                conn.execute("INSERT INTO series (name) VALUES ('Berserk')", [])
                    .unwrap();
                let series = conn.last_insert_rowid();
                conn.execute("INSERT INTO series (name) VALUES ('Empty')", [])
                    .unwrap();
                let empty = conn.last_insert_rowid();
                let book = |volume: i64| {
                    conn.execute(
                        "INSERT INTO books (title, author, format, language, tags, file_path, \
                         volume_number, series) \
                         VALUES ('Berserk', 'Unknown Author', 'cbz', 'Unknown', '', ?1, ?2, ?3)",
                        rusqlite::params![format!("/books/Berserk v{volume}.cbz"), volume, series],
                    )
                    .unwrap();
                    conn.last_insert_rowid()
                };
                // Added out of reading order.
                let v3 = book(3);
                let v1 = book(1);
                let v2 = book(2);
                Ok((series, empty, [v1, v2, v3]))
            })
            .unwrap();
        let alice = logged_in(&temp, "alice", "member");
        let bob = logged_in(&temp, "bob", "member");
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));
        let current = |series: i64, token: &str| {
            let uri = format!("/api/v1/series/{series}/current_book");
            let (app, token) = (app.clone(), token.to_string());
            async move {
                let (status, _, body) = call(&app, authorized("GET", &uri, &token, None)).await;
                assert_eq!(status, StatusCode::OK, "{uri}");
                json(&body)
            }
        };
        let progress = |book: i64, token: &str, change: serde_json::Value| {
            let uri = format!("/api/v1/books/{book}/progress");
            let (app, token) = (app.clone(), token.to_string());
            async move {
                let (status, _, _) =
                    call(&app, authorized("PATCH", &uri, &token, Some(change))).await;
                assert_eq!(status, StatusCode::OK);
            }
        };

        let on = current(series, &alice).await;
        assert_eq!(on["id"], v1, "never read");
        assert_eq!(
            on["progress"],
            serde_json::json!({ "position": null, "total": null, "finished": false })
        );

        progress(v1, &bob, serde_json::json!({ "finished": true })).await;
        assert_eq!(
            current(series, &bob).await["id"],
            v2,
            "marked by hand alone"
        );
        assert_eq!(
            current(series, &alice).await["id"],
            v1,
            "another user's place"
        );

        let place = |position: i64, read_at: i64| serde_json::json!({ "position": position, "total": 10, "read_at": read_at });
        progress(v1, &alice, place(4, 1_000)).await;
        let on = current(series, &alice).await;
        assert_eq!(
            (&on["id"], &on["progress"]["position"]),
            (&v1.into(), &4.into())
        );

        let mut finished = place(9, 1_100);
        finished["finished"] = true.into();
        progress(v1, &alice, finished).await;
        assert_eq!(current(series, &alice).await["id"], v2, "just finished one");

        progress(v2, &alice, serde_json::json!({ "finished": true })).await;
        assert_eq!(
            current(series, &alice).await["id"],
            v3,
            "past one marked by hand"
        );

        let mut finished = place(9, 1_200);
        finished["finished"] = true.into();
        progress(v3, &alice, finished).await;
        let on = current(series, &alice).await;
        assert_eq!(on["id"], v1, "all finished");
        assert_eq!(on["progress"]["finished"], true);

        assert_eq!(current(empty, &alice).await, serde_json::Value::Null);
        let unknown = format!("/api/v1/series/{}/current_book", empty + 1);
        let (status, _, body) = call(&app, authorized("GET", &unknown, &alice, None)).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(json(&body), serde_json::json!({ "error": "not_found" }));
    }

    #[tokio::test]
    async fn a_browse_list_refuses_an_order_a_filter_or_a_page_it_does_not_know() {
        let temp = TempDatabase::open();
        let member = logged_in(&temp, "bob", "member");
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));

        for uri in [
            "/api/v1/libraries/1/series?sort=volume",
            "/api/v1/libraries/1/series?sort=Name",
            "/api/v1/libraries/1/series?sort=",
            "/api/v1/libraries/1/series?limit=0",
            "/api/v1/libraries/1/series?limit=501",
            "/api/v1/libraries/1/series?limit=-1",
            "/api/v1/libraries/1/series?offset=first",
            "/api/v1/libraries/1/series?limit=1&limit=2",
            "/api/v1/libraries/1/series?finished=maybe",
            "/api/v1/libraries/1/series?finished=1",
            "/api/v1/libraries/1/series?tag=a&tag=b",
            "/api/v1/libraries/1/series?direction=up",
            "/api/v1/libraries/1/series?direction=Desc",
            "/api/v1/libraries/1/series?direction=",
            "/api/v1/libraries/1/series?sort=year&direction=asc&direction=desc",
            "/api/v1/libraries/1/series?sort=last_modified",
            "/api/v1/series/1/books?sort=name",
            "/api/v1/series/1/books?sort=Modified",
            "/api/v1/series/1/books?limit=0",
            "/api/v1/series/1/books?finished=yes",
            "/api/v1/series/1/books?direction=down",
            "/api/v1/series/1/books?sort=added&direction=ASC",
        ] {
            let (status, _, body) = call(&app, authorized("GET", uri, &member, None)).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{uri}");
            assert_eq!(
                json(&body),
                serde_json::json!({ "error": "invalid_request" }),
                "{uri}"
            );
        }

        let unsigned = Request::get("/api/v1/libraries/1/series?sort=volume")
            .body(Body::empty())
            .unwrap();
        let (status, _, _) = call(&app, unsigned).await;
        assert_eq!(
            status,
            StatusCode::UNAUTHORIZED,
            "the session is checked first"
        );
    }

    #[tokio::test]
    async fn a_library_s_series_filter_by_what_the_user_finished_by_tag_and_by_author() {
        let temp = TempDatabase::open();
        let (library, [berserk_1, berserk_2, _monster, pluto, _haikyu]) = temp
            .db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "INSERT INTO library (library_name, library_type) VALUES ('/manga', 'books')",
                    [],
                )
                .unwrap();
                let library = conn.last_insert_rowid();
                for name in ["Berserk", "Monster", "Pluto", "Haikyu", "Empty"] {
                    conn.execute("INSERT INTO series (name) VALUES (?1)", [name])
                        .unwrap();
                    conn.execute(
                        "INSERT INTO library_elements (library_id, series_id) VALUES (?1, ?2)",
                        [library, conn.last_insert_rowid()],
                    )
                    .unwrap();
                }
                let book = |series: &str, volume: i64, author: &str, tags: &str| {
                    conn.execute(
                        "INSERT INTO books (title, author, format, language, tags, file_path, \
                         volume_number, series) VALUES (?1, ?2, 'cbz', 'Unknown', ?3, ?4, ?5, \
                         (SELECT id FROM series WHERE name = ?1))",
                        rusqlite::params![
                            series,
                            author,
                            tags,
                            format!("/manga/{series} v{volume}.cbz"),
                            volume
                        ],
                    )
                    .unwrap();
                    conn.last_insert_rowid()
                };
                let books = [
                    book("Berserk", 1, "Kentarou Miura", "Action,Dark Fantasy"),
                    book("Berserk", 2, "Kentarou Miura", "Action,Dark Fantasy"),
                    book("Monster", 1, "Naoki Urasawa", "Mystery"),
                    book(
                        "Pluto",
                        1,
                        "Naoki Urasawa, Takashi Nagasaki",
                        "Mystery,Sci-Fi",
                    ),
                    book("Haikyu", 1, "Unknown Author", "Action Comedy,Sports"),
                ];
                Ok((library, books))
            })
            .unwrap();
        let alice = logged_in(&temp, "alice", "member");
        let bob = logged_in(&temp, "bob", "member");
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));
        for book in [berserk_1, berserk_2, pluto] {
            let uri = format!("/api/v1/books/{book}/progress");
            let body = serde_json::json!({ "finished": true });
            let (status, _, _) = call(&app, authorized("PATCH", &uri, &alice, Some(body))).await;
            assert_eq!(status, StatusCode::OK);
        }
        let names = |query: &str, token: &str| {
            let uri = format!("/api/v1/libraries/{library}/series{query}");
            let (app, token) = (app.clone(), token.to_string());
            async move { field_of_each(&app, &uri, &token, "name").await }
        };

        assert_eq!(names("?finished=true", &alice).await, ["Berserk", "Pluto"]);
        assert_eq!(
            names("?finished=false", &alice).await,
            ["Empty", "Haikyu", "Monster"]
        );
        assert!(
            names("?finished=true", &bob).await.is_empty(),
            "what alice finished isn't bob's"
        );
        assert_eq!(names("?finished=false", &bob).await.len(), 5);

        assert_eq!(
            names("?tag=action", &bob).await,
            ["Berserk"],
            "a whole tag, in any case"
        );
        assert_eq!(names("?tag=Dark%20Fantasy", &bob).await, ["Berserk"]);
        assert_eq!(names("?tag=MYSTERY", &bob).await, ["Monster", "Pluto"]);
        assert_eq!(
            names("?tag=", &bob).await.len(),
            5,
            "an empty tag is no filter"
        );

        assert_eq!(
            names("?author=naoki%20urasawa", &bob).await,
            ["Monster", "Pluto"]
        );
        assert_eq!(names("?author=Takashi%20Nagasaki", &bob).await, ["Pluto"]);
        assert!(names("?author=Unknown%20Author", &bob).await.is_empty());

        assert_eq!(
            names("?finished=false&tag=mystery", &alice).await,
            ["Monster"]
        );
        assert_eq!(
            names("?tag=mystery&author=takashi%20nagasaki", &bob).await,
            ["Pluto"]
        );
        assert_eq!(
            names("?tag=mystery&sort=added&limit=1", &bob).await,
            ["Pluto"]
        );
    }

    #[tokio::test]
    async fn a_series_books_filter_by_what_the_user_finished() {
        let temp = TempDatabase::open();
        let (series, [first, second, third]) = temp
            .db
            .setup_new_transaction(|conn| {
                conn.execute("INSERT INTO series (name) VALUES ('Berserk')", [])
                    .unwrap();
                let series = conn.last_insert_rowid();
                let book = |volume: i64| {
                    conn.execute(
                        "INSERT INTO books (title, author, format, language, tags, file_path, \
                         volume_number, series) \
                         VALUES ('Berserk', 'Unknown Author', 'cbz', 'Unknown', '', ?1, ?2, ?3)",
                        rusqlite::params![format!("/manga/Berserk v{volume}.cbz"), volume, series],
                    )
                    .unwrap();
                    conn.last_insert_rowid()
                };
                Ok((series, [book(1), book(2), book(3)]))
            })
            .unwrap();
        let alice = logged_in(&temp, "alice", "member");
        let bob = logged_in(&temp, "bob", "member");
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));
        let uri = format!("/api/v1/books/{second}/progress");
        let body = serde_json::json!({ "finished": true });
        let (status, _, _) = call(&app, authorized("PATCH", &uri, &alice, Some(body))).await;
        assert_eq!(status, StatusCode::OK);
        let ids = |query: &str, token: &str| {
            let uri = format!("/api/v1/series/{series}/books{query}");
            let (app, token) = (app.clone(), token.to_string());
            async move { field_of_each(&app, &uri, &token, "id").await }
        };

        assert_eq!(ids("?finished=true", &alice).await, [second]);
        assert_eq!(ids("?finished=false", &alice).await, [first, third]);
        assert!(ids("?finished=true", &bob).await.is_empty());
        assert_eq!(
            ids("?finished=false&sort=added&limit=1", &alice).await,
            [third]
        );
    }

    #[tokio::test]
    async fn a_library_s_tags_and_authors_come_once_each_in_folded_order() {
        let temp = TempDatabase::open();
        let (manga, other) = temp
            .db
            .setup_new_transaction(|conn| {
                let library = |name: &str| {
                    conn.execute(
                        "INSERT INTO library (library_name, library_type) VALUES (?1, 'books')",
                        [name],
                    )
                    .unwrap();
                    conn.last_insert_rowid()
                };
                let (manga, other) = (library("/manga"), library("/other"));
                let book = |library: i64, series: &str, author: &str, tags: &str| {
                    conn.execute("INSERT INTO series (name) VALUES (?1)", [series])
                        .unwrap();
                    let series_id = conn.last_insert_rowid();
                    conn.execute(
                        "INSERT INTO library_elements (library_id, series_id) VALUES (?1, ?2)",
                        [library, series_id],
                    )
                    .unwrap();
                    conn.execute(
                        "INSERT INTO books (title, author, format, language, tags, file_path, \
                         series) VALUES (?1, ?2, 'cbz', 'Unknown', ?3, ?4, ?5)",
                        rusqlite::params![
                            series,
                            author,
                            tags,
                            format!("/books/{series}.cbz"),
                            series_id
                        ],
                    )
                    .unwrap();
                };
                book(manga, "Berserk", "Kentarou Miura", "Action,Dark Fantasy");
                book(
                    manga,
                    "Pluto",
                    "Naoki Urasawa, Takashi Nagasaki",
                    "action,Drama",
                );
                book(manga, "Monster", "naoki urasawa", "Ästhetik");
                book(manga, "Haikyu", "Unknown Author", "");
                book(manga, "La Parenthèse", "Élodie Durand", "");
                book(other, "Emma", "Jane Austen", "Romance");
                Ok((manga, other))
            })
            .unwrap();
        let member = logged_in(&temp, "bob", "member");
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));
        let answer = |path: String| {
            let (app, member) = (app.clone(), member.clone());
            async move {
                let (status, _, body) = call(&app, authorized("GET", &path, &member, None)).await;
                assert_eq!(status, StatusCode::OK, "{path}");
                json(&body)
            }
        };

        assert_eq!(
            answer(format!("/api/v1/libraries/{manga}/tags")).await,
            serde_json::json!(["Action", "Ästhetik", "Dark Fantasy", "Drama"])
        );
        assert_eq!(
            answer(format!("/api/v1/libraries/{manga}/authors")).await,
            serde_json::json!([
                "Élodie Durand",
                "Kentarou Miura",
                "Naoki Urasawa",
                "Takashi Nagasaki"
            ])
        );
        assert_eq!(
            answer(format!("/api/v1/libraries/{other}/tags")).await,
            serde_json::json!(["Romance"])
        );
        assert_eq!(
            answer(format!("/api/v1/libraries/{other}/authors")).await,
            serde_json::json!(["Jane Austen"])
        );
        let unknown = other + 100;
        assert_eq!(
            answer(format!("/api/v1/libraries/{unknown}/tags")).await,
            serde_json::json!([])
        );

        let unsigned = Request::get(format!("/api/v1/libraries/{manga}/authors"))
            .body(Body::empty())
            .unwrap();
        let (status, _, _) = call(&app, unsigned).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn a_series_answers_with_its_score_and_its_books_authors_and_tags_in_reading_order() {
        let temp = TempDatabase::open();
        let (series, [first, second]) = temp
            .db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "INSERT INTO series (name, description, start_release_year, \
                     end_release_year) VALUES ('Pluto', 'A robot detective.', 2003, 2009)",
                    [],
                )
                .unwrap();
                let series = conn.last_insert_rowid();
                let book = |volume: i64, author: &str, tags: &str| {
                    conn.execute(
                        "INSERT INTO books (title, author, format, language, tags, file_path, \
                         volume_number, series) VALUES ('Pluto', ?1, 'cbz', 'Unknown', ?2, ?3, \
                         ?4, ?5)",
                        rusqlite::params![
                            author,
                            tags,
                            format!("/manga/Pluto v{volume}.cbz"),
                            volume,
                            series
                        ],
                    )
                    .unwrap();
                    conn.last_insert_rowid()
                };
                // Stored last to first, so the reading order differs from the order of the rows.
                book(3, "Unknown Author", "sci-fi,Drama");
                let second = book(2, "naoki urasawa", "Mystery");
                let first = book(1, "Naoki Urasawa, Takashi Nagasaki", "Sci-Fi,Mystery");
                conn.execute(
                    "INSERT INTO series_metadata_sources (series_id, provider, external_id, \
                     matched_by, matched_at, score) \
                     VALUES (?1, 'anilist', '30001', 'auto', 1700000000, 87)",
                    [series],
                )
                .unwrap();
                Ok((series, [first, second]))
            })
            .unwrap();
        let alice = logged_in(&temp, "alice", "member");
        let bob = logged_in(&temp, "bob", "member");
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));
        for book in [first, second] {
            let uri = format!("/api/v1/books/{book}/progress");
            let body = serde_json::json!({ "finished": true });
            let (status, _, _) = call(&app, authorized("PATCH", &uri, &alice, Some(body))).await;
            assert_eq!(status, StatusCode::OK);
        }
        let uri = format!("/api/v1/series/{series}");

        let (status, _, body) = call(&app, authorized("GET", &uri, &alice, None)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            json(&body),
            serde_json::json!({
                "id": series,
                "name": "Pluto",
                "description": "A robot detective.",
                "start_release_year": 2003,
                "end_release_year": 2009,
                "book_count": 3,
                "finished_count": 2,
                "metadata_provider": "anilist",
                "score": 87,
                "my_score": null,
                "average_score": null,
                "score_count": 0,
                "authors": ["Naoki Urasawa", "Takashi Nagasaki"],
                "tags": ["Sci-Fi", "Mystery", "Drama"],
                "hand_edited": [],
                "is_sensitive": false,
                "library_sensitive": false,
                "planned": false,
                "initial": "P",
                "folded_name": "pluto",
            })
        );

        let (_, _, body) = call(&app, authorized("GET", &uri, &bob, None)).await;
        assert_eq!(
            json(&body)["finished_count"],
            0,
            "what alice finished isn't bob's"
        );
    }

    #[tokio::test]
    async fn a_series_answer_files_its_name_by_the_letter_and_folded_name_the_lists_use() {
        let temp = TempDatabase::open();
        let (library, [elan, boys]) = temp
            .db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "INSERT INTO library (library_name, library_type) VALUES ('/manga', 'books')",
                    [],
                )
                .unwrap();
                let library = conn.last_insert_rowid();
                let series = |name: &str| {
                    conn.execute("INSERT INTO series (name) VALUES (?1)", [name])
                        .unwrap();
                    let series = conn.last_insert_rowid();
                    conn.execute(
                        "INSERT INTO library_elements (library_id, series_id) VALUES (?1, ?2)",
                        [library, series],
                    )
                    .unwrap();
                    series
                };
                Ok((library, [series("Élan"), series("20th Century Boys")]))
            })
            .unwrap();
        let admin = logged_in(&temp, "alice", "admin");
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));
        let get = |uri: String| {
            let (app, admin) = (app.clone(), admin.clone());
            async move {
                let (status, _, body) = call(&app, authorized("GET", &uri, &admin, None)).await;
                assert_eq!(status, StatusCode::OK, "{uri}");
                json(&body)
            }
        };
        let in_library = get(format!("/api/v1/libraries/{library}/series")).await;
        let in_every = get("/api/v1/series".to_string()).await;
        let listed = |list: &serde_json::Value, id: i64, field: &str| {
            list.as_array()
                .unwrap()
                .iter()
                .find(|one| one["id"] == id)
                .unwrap()[field]
                .clone()
        };

        for (series, initial, folded_name) in
            [(elan, "E", "elan"), (boys, "#", "20th century boys")]
        {
            let answer = get(format!("/api/v1/series/{series}")).await;
            assert_eq!(answer["initial"], initial);
            assert_eq!(answer["folded_name"], folded_name);
            assert_eq!(
                answer["initial"],
                listed(&in_library, series, "initial"),
                "as a library's series list files it"
            );
            assert_eq!(
                answer["folded_name"],
                listed(&in_every, series, "folded_name"),
                "as the list of every series folds it"
            );
        }
    }

    #[tokio::test]
    async fn a_series_without_books_or_a_match_answers_empty_and_an_unknown_one_404() {
        let temp = TempDatabase::open();
        let series = temp
            .db
            .setup_new_transaction(|conn| {
                conn.execute("INSERT INTO series (name) VALUES ('Empty')", [])
                    .unwrap();
                Ok(conn.last_insert_rowid())
            })
            .unwrap();
        let member = logged_in(&temp, "bob", "member");
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));

        let uri = format!("/api/v1/series/{series}");
        let (status, _, body) = call(&app, authorized("GET", &uri, &member, None)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            json(&body),
            serde_json::json!({
                "id": series,
                "name": "Empty",
                "description": null,
                "start_release_year": null,
                "end_release_year": null,
                "book_count": 0,
                "finished_count": 0,
                "metadata_provider": null,
                "score": null,
                "my_score": null,
                "average_score": null,
                "score_count": 0,
                "authors": [],
                "tags": [],
                "hand_edited": [],
                "is_sensitive": false,
                "library_sensitive": false,
                "planned": false,
                "initial": "E",
                "folded_name": "empty",
            })
        );

        let unknown = format!("/api/v1/series/{}", series + 100);
        let (status, _, body) = call(&app, authorized("GET", &unknown, &member, None)).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(json(&body), serde_json::json!({ "error": "not_found" }));

        let unsigned = Request::get(&uri).body(Body::empty()).unwrap();
        let (status, _, _) = call(&app, unsigned).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn the_books_of_a_series_load_what_the_scanner_wrote() {
        let temp = TempDatabase::open();
        let (series, book) = temp
            .db
            .setup_new_transaction(|conn| {
                conn.execute("INSERT INTO series (name) VALUES ('the long road')", [])
                    .unwrap();
                let series = conn.last_insert_rowid();
                // Like the scanner: no tags, no language, and a file time it couldn't read.
                conn.execute(
                    "INSERT INTO books (title, author, format, language, tags, file_path, \
                     volume_number, series) \
                     VALUES ('The Long Road', 'Unknown Author', 'cbz', 'Unknown', '', \
                     '/books/The Long Road v01.cbz', 1, ?1)",
                    [series],
                )
                .unwrap();
                Ok((series, conn.last_insert_rowid()))
            })
            .unwrap();
        let member = logged_in(&temp, "bob", "member");
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));

        let uri = format!("/api/v1/series/{series}/books");
        let (status, _, body) = call(&app, authorized("GET", &uri, &member, None)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            json(&body),
            serde_json::json!([{
                "id": book,
                "title": "The Long Road",
                "display_title": null,
                "author": "Unknown Author",
                "narrator": null,
                "format": "cbz",
                "tags": [],
                "has_description": false,
                "language": null,
                "page_count": null,
                "word_count": null,
                "duration_ms": null,
                "series": series,
                "volume_number": 1,
                "chapter_number": null,
                "page_number": null,
                "last_modified": null,
                "file_size": null,
                "progress": { "position": null, "total": null, "finished": false },
            }])
        );
    }

    #[tokio::test]
    async fn a_books_answer_carries_no_server_path_or_hash() {
        let temp = TempDatabase::open();
        let book = temp
            .db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "INSERT INTO books (title, author, format, language, cover_image, \
                     description, tags, file_path, page_count, volume_number, chapter_number, \
                     file_hash, last_modified, file_size, display_title, details_version, \
                     word_count, hand_edited) \
                     VALUES ('A Quiet Sea', 'R. Writer', 'epub', 'de', \
                     './cover_images/abc123.jpg', 'Twelve chapters', 'sea,quiet', \
                     '/Users/someone/books/A Quiet Sea v03 c12.epub', 240, 3, 12, 'abc123', \
                     1700000000, 1048576, 'A Quiet Sea, Book Three: The Tide', 1, 81250, \
                     'tags,authors')",
                    [],
                )
                .unwrap();
                Ok(conn.last_insert_rowid())
            })
            .unwrap();
        let member = logged_in(&temp, "bob", "member");
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));

        let uri = format!("/api/v1/books/{book}");
        let (status, _, body) = call(&app, authorized("GET", &uri, &member, None)).await;

        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            json(&body),
            serde_json::json!({
                "title": "A Quiet Sea",
                "display_title": "A Quiet Sea, Book Three: The Tide",
                "author": "R. Writer",
                "narrator": null,
                "format": "epub",
                "tags": ["sea", "quiet"],
                "has_description": true,
                "file_name": "A Quiet Sea v03 c12.epub",
                "description": "Twelve chapters",
                "hand_edited": ["authors", "tags"],
                "language": "de",
                "page_count": 240,
                "word_count": 81250,
                "duration_ms": null,
                "series": null,
                "volume_number": 3,
                "chapter_number": 12,
                "page_number": null,
                "last_modified": 1700000000,
                "file_size": 1048576,
                "reading_mode": "ltr",
                "progress": { "position": null, "total": null, "finished": false },
            })
        );
        let text = String::from_utf8_lossy(&body);
        assert!(!text.contains("/Users/someone"), "{text}");
    }

    #[tokio::test]
    async fn the_libraries_count_their_books_and_the_callers_finished_ones() {
        let temp = TempDatabase::open();
        let alice = logged_in(&temp, "alice", "member");
        let bob = logged_in(&temp, "bob", "member");
        let library = temp
            .db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "INSERT INTO library (library_name, library_type) VALUES ('Manga', 'comics')",
                    [],
                )
                .unwrap();
                let library = conn.last_insert_rowid();
                conn.execute("INSERT INTO series (name) VALUES ('Berserk')", [])
                    .unwrap();
                let series = conn.last_insert_rowid();
                conn.execute(
                    "INSERT INTO library_elements (library_id, series_id) VALUES (?1, ?2)",
                    [library, series],
                )
                .unwrap();
                let mut books = Vec::new();
                for volume in 1..=3 {
                    conn.execute(
                        "INSERT INTO books (title, author, format, language, tags, file_path, \
                         volume_number, series) \
                         VALUES ('Berserk', 'Kentaro Miura', 'cbz', 'ja', '', ?1, ?2, ?3)",
                        rusqlite::params![format!("/books/Berserk v{volume}.cbz"), volume, series],
                    )
                    .unwrap();
                    books.push(conn.last_insert_rowid());
                }
                let alice_id: i64 = conn
                    .query_row("SELECT id FROM users WHERE username = 'alice'", [], |row| {
                        row.get(0)
                    })
                    .unwrap();
                conn.execute(
                    "INSERT INTO reading_progress (user_id, book_id, finished) \
                     VALUES (?1, ?2, 1), (?1, ?3, 1)",
                    [alice_id, books[0], books[1]],
                )
                .unwrap();
                Ok(library)
            })
            .unwrap();
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));

        for (token, finished) in [(&alice, 2), (&bob, 0)] {
            let (_, _, body) =
                call(&app, authorized("GET", "/api/v1/libraries", token, None)).await;
            let listed = &json(&body)[0];
            assert_eq!(listed["id"], library);
            assert_eq!(
                (&listed["book_count"], &listed["finished_count"]),
                (&3.into(), &finished.into())
            );
        }
    }

    #[tokio::test]
    async fn an_audio_book_is_listed_and_answered_with_its_length_and_narrator() {
        let temp = TempDatabase::open();
        let alice = logged_in(&temp, "alice", "member");
        let (series, book) = temp
            .db
            .setup_new_transaction(|conn| {
                conn.execute("INSERT INTO series (name) VALUES ('Dune')", [])
                    .unwrap();
                let series = conn.last_insert_rowid();
                conn.execute(
                    "INSERT INTO books (title, author, format, language, tags, file_path, \
                     series, duration_ms, narrator) \
                     VALUES ('Dune', 'Frank Herbert', 'audio_folder', 'Unknown', '', \
                     '/books/Dune', ?1, 1440806, 'Scott Brick, Simon Vance')",
                    [series],
                )
                .unwrap();
                let book = conn.last_insert_rowid();
                conn.execute(
                    "INSERT INTO reading_progress \
                     (user_id, book_id, position, total, finished, last_read_at) \
                     SELECT id, ?1, 60000, 1440806, 0, 100 FROM users WHERE username = 'alice'",
                    [book],
                )
                .unwrap();
                Ok((series, book))
            })
            .unwrap();
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));
        let get = |uri: String| authorized("GET", &uri, &alice, None);

        let (_, _, one) = call(&app, get(format!("/api/v1/books/{book}"))).await;
        let (_, _, of_series) = call(&app, get(format!("/api/v1/series/{series}/books"))).await;
        let (_, _, started) = call(&app, get("/api/v1/books/started".to_string())).await;

        for answer in [
            json(&one),
            json(&of_series)[0].clone(),
            json(&started)[0].clone(),
        ] {
            assert_eq!(answer["format"], "audio_folder", "{answer}");
            assert_eq!(answer["duration_ms"], 1_440_806, "{answer}");
            assert_eq!(answer["narrator"], "Scott Brick, Simon Vance", "{answer}");
        }
    }

    #[tokio::test]
    async fn the_started_books_are_the_callers_latest_first_with_their_series() {
        let temp = TempDatabase::open();
        let alice = logged_in(&temp, "alice", "member");
        let bob = logged_in(&temp, "bob", "member");
        let (series_book, loose_book) = temp
            .db
            .setup_new_transaction(|conn| {
                conn.execute("INSERT INTO series (name) VALUES ('Berserk')", [])
                    .unwrap();
                let series = conn.last_insert_rowid();
                let book = |path: &str, series: Option<i64>| {
                    conn.execute(
                        "INSERT INTO books (title, author, format, language, tags, file_path, \
                         volume_number, series) \
                         VALUES ('Berserk', 'Kentaro Miura', 'cbz', 'ja', '', ?1, 3, ?2)",
                        rusqlite::params![path, series],
                    )
                    .unwrap();
                    conn.last_insert_rowid()
                };
                let series_book = book("/books/Berserk v03.cbz", Some(series));
                let loose_book = book("/books/Loose.cbz", None);
                conn.execute(
                    "UPDATE books SET description = 'Guts returns.' WHERE id = ?1",
                    [series_book],
                )
                .unwrap();
                let alice_id: i64 = conn
                    .query_row("SELECT id FROM users WHERE username = 'alice'", [], |row| {
                        row.get(0)
                    })
                    .unwrap();
                conn.execute(
                    "INSERT INTO reading_progress \
                     (user_id, book_id, position, total, finished, last_read_at) \
                     VALUES (?1, ?2, 3, 10, 0, 100), (?1, ?3, 7, 20, 0, 200)",
                    [alice_id, series_book, loose_book],
                )
                .unwrap();
                Ok((series_book, loose_book))
            })
            .unwrap();
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));

        let (status, _, body) = call(
            &app,
            authorized("GET", "/api/v1/books/started", &alice, None),
        )
        .await;

        assert_eq!(status, StatusCode::OK, "`started` is no book id");
        let listed: Vec<_> = json(&body)
            .as_array()
            .unwrap()
            .iter()
            .map(|book| {
                (
                    book["id"].clone(),
                    book["series_name"].clone(),
                    book["volume_number"].clone(),
                    book["progress"].clone(),
                    book["has_description"].clone(),
                    book.get("description").is_some(),
                )
            })
            .collect();
        assert_eq!(
            listed,
            [
                (
                    loose_book.into(),
                    serde_json::Value::Null,
                    3.into(),
                    serde_json::json!({ "position": 7, "total": 20, "finished": false }),
                    false.into(),
                    false,
                ),
                (
                    series_book.into(),
                    "Berserk".into(),
                    3.into(),
                    serde_json::json!({ "position": 3, "total": 10, "finished": false }),
                    true.into(),
                    false,
                ),
            ],
            "the most recently read first; a list says whether a book is described, never how"
        );
        let (_, _, body) = call(&app, authorized("GET", "/api/v1/books/started", &bob, None)).await;
        assert_eq!(json(&body), serde_json::json!([]));
    }

    #[tokio::test]
    async fn a_member_plans_a_series_finds_it_planned_everywhere_and_takes_it_off() {
        let temp = TempDatabase::open();
        let alice = logged_in(&temp, "alice", "member");
        let bob = logged_in(&temp, "bob", "member");
        let (library, berserk) = temp
            .db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "INSERT INTO library (library_name, library_type) VALUES ('Manga', 'manga')",
                    [],
                )
                .unwrap();
                let library = conn.last_insert_rowid();
                conn.execute("INSERT INTO series (name) VALUES ('Berserk')", [])
                    .unwrap();
                let berserk = conn.last_insert_rowid();
                conn.execute(
                    "INSERT INTO library_elements (library_id, series_id) VALUES (?1, ?2)",
                    [library, berserk],
                )
                .unwrap();
                Ok((library, berserk))
            })
            .unwrap();
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));
        let planned_uri = format!("/api/v1/series/{berserk}/planned");
        let list_uri = format!("/api/v1/libraries/{library}/series");
        let series_uri = format!("/api/v1/series/{berserk}");
        let planned_flags = |app: &Router, token: &str| {
            let (app, token) = (app.clone(), token.to_string());
            let (list_uri, series_uri) = (list_uri.clone(), series_uri.clone());
            async move {
                let (_, _, list) = call(&app, authorized("GET", &list_uri, &token, None)).await;
                let (_, _, one) = call(&app, authorized("GET", &series_uri, &token, None)).await;
                (
                    json(&list)[0]["planned"].clone(),
                    json(&one)["planned"].clone(),
                )
            }
        };

        for _ in 0..2 {
            let (status, _, body) = call(&app, authorized("PUT", &planned_uri, &alice, None)).await;
            assert_eq!(status, StatusCode::NO_CONTENT, "twice is fine");
            assert!(body.is_empty());
        }

        let (status, _, body) = call(
            &app,
            authorized("GET", "/api/v1/series/planned", &alice, None),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "`planned` is no series id");
        assert_eq!(
            json(&body),
            serde_json::json!([{
                "id": berserk,
                "name": "Berserk",
                "start_release_year": null,
                "end_release_year": null,
                "book_count": 0,
                "finished_count": 0,
                "score": null,
                "initial": "B",
                "planned": true,
                "library_ids": [library],
            }]),
            "listed once, as a search finds a series"
        );
        assert_eq!(
            planned_flags(&app, &alice).await,
            (true.into(), true.into())
        );

        let (_, _, body) = call(
            &app,
            authorized("GET", "/api/v1/series/planned", &bob, None),
        )
        .await;
        assert_eq!(
            json(&body),
            serde_json::json!([]),
            "alice's plan isn't bob's"
        );
        assert_eq!(
            planned_flags(&app, &bob).await,
            (false.into(), false.into())
        );

        for _ in 0..2 {
            let (status, _, body) =
                call(&app, authorized("DELETE", &planned_uri, &alice, None)).await;
            assert_eq!(status, StatusCode::NO_CONTENT, "twice is fine");
            assert!(body.is_empty());
        }
        let (_, _, body) = call(
            &app,
            authorized("GET", "/api/v1/series/planned", &alice, None),
        )
        .await;
        assert_eq!(json(&body), serde_json::json!([]));
        assert_eq!(
            planned_flags(&app, &alice).await,
            (false.into(), false.into())
        );
    }

    #[tokio::test]
    async fn planning_a_series_that_does_not_exist_answers_404_either_way() {
        let temp = TempDatabase::open();
        let member = logged_in(&temp, "bob", "member");
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));

        for method in ["PUT", "DELETE"] {
            let (status, _, body) = call(
                &app,
                authorized(method, "/api/v1/series/999/planned", &member, None),
            )
            .await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{method}");
            assert_eq!(
                json(&body),
                serde_json::json!({ "error": "not_found" }),
                "{method}"
            );
        }
    }

    #[tokio::test]
    async fn members_score_a_series_each_sees_their_own_score_and_the_average_and_sorts_by_theirs()
    {
        let temp = TempDatabase::open();
        let alice = logged_in(&temp, "alice", "member");
        let bob = logged_in(&temp, "bob", "member");
        let (library, [berserk, monster, _pluto]) = temp
            .db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "INSERT INTO library (library_name, library_type) VALUES ('Manga', 'manga')",
                    [],
                )
                .unwrap();
                let library = conn.last_insert_rowid();
                let series = |name: &str| {
                    conn.execute("INSERT INTO series (name) VALUES (?1)", [name])
                        .unwrap();
                    let id = conn.last_insert_rowid();
                    conn.execute(
                        "INSERT INTO library_elements (library_id, series_id) VALUES (?1, ?2)",
                        [library, id],
                    )
                    .unwrap();
                    id
                };
                Ok((
                    library,
                    [series("Berserk"), series("Monster"), series("Pluto")],
                ))
            })
            .unwrap();
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));
        let score_uri = |series: i64| format!("/api/v1/series/{series}/my_score");
        let scored = |series: i64, token: &str, score: i64| {
            let (app, uri, token) = (app.clone(), score_uri(series), token.to_string());
            async move {
                let body = serde_json::json!({ "score": score });
                let (status, _, body) =
                    call(&app, authorized("PUT", &uri, &token, Some(body))).await;
                assert_eq!(status, StatusCode::OK, "{uri} {score}");
                json(&body)
            }
        };
        let scores = |my: Option<i64>, average: Option<f64>, count: i64| serde_json::json!({ "my_score": my, "average_score": average, "score_count": count });

        assert_eq!(
            scored(berserk, &alice, 8).await,
            scores(Some(8), Some(8.0), 1)
        );
        assert_eq!(
            scored(berserk, &bob, 6).await,
            scores(Some(6), Some(7.0), 2)
        );
        assert_eq!(
            scored(berserk, &bob, 7).await,
            scores(Some(7), Some(7.5), 2),
            "a second score replaces the first"
        );
        let details = |token: &str| {
            let (app, uri, token) = (
                app.clone(),
                format!("/api/v1/series/{berserk}"),
                token.to_string(),
            );
            async move {
                let (_, _, body) = call(&app, authorized("GET", &uri, &token, None)).await;
                let body = json(&body);
                scores(
                    body["my_score"].as_i64(),
                    body["average_score"].as_f64(),
                    body["score_count"].as_i64().unwrap(),
                )
            }
        };
        assert_eq!(details(&alice).await, scores(Some(8), Some(7.5), 2));
        assert_eq!(details(&bob).await, scores(Some(7), Some(7.5), 2));

        scored(monster, &alice, 3).await;
        let names = |query: &str, token: &str| {
            let uri = format!("/api/v1/libraries/{library}/series{query}");
            let (app, token) = (app.clone(), token.to_string());
            async move { field_of_each(&app, &uri, &token, "name").await }
        };
        for (query, token, expected) in [
            ("?sort=my_score", &alice, ["Berserk", "Monster", "Pluto"]),
            (
                "?sort=my_score&direction=asc",
                &alice,
                ["Monster", "Berserk", "Pluto"],
            ),
            ("?sort=my_score", &bob, ["Berserk", "Monster", "Pluto"]),
            (
                "?sort=my_score&direction=asc",
                &bob,
                ["Berserk", "Monster", "Pluto"],
            ),
        ] {
            assert_eq!(names(query, token).await, expected, "{query}");
        }

        for _ in 0..2 {
            let (status, _, body) = call(
                &app,
                authorized("DELETE", &score_uri(berserk), &alice, None),
            )
            .await;
            assert_eq!(status, StatusCode::OK, "twice is fine");
            assert_eq!(json(&body), scores(None, Some(7.0), 1), "bob's score stays");
        }
        assert_eq!(details(&alice).await, scores(None, Some(7.0), 1));
        assert_eq!(
            names("?sort=my_score&direction=asc", &alice).await,
            ["Monster", "Berserk", "Pluto"],
            "unscored again: by name among the unscored"
        );
    }

    #[tokio::test]
    async fn a_score_outside_1_to_10_or_for_a_series_that_does_not_exist_is_refused() {
        let temp = TempDatabase::open();
        let member = logged_in(&temp, "bob", "member");
        let series = temp
            .db
            .setup_new_transaction(|conn| {
                conn.execute("INSERT INTO series (name) VALUES ('Berserk')", [])
                    .unwrap();
                Ok(conn.last_insert_rowid())
            })
            .unwrap();
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));
        let uri = format!("/api/v1/series/{series}/my_score");

        for (body, key) in [
            (serde_json::json!({ "score": 0 }), "invalid_score"),
            (serde_json::json!({ "score": 11 }), "invalid_score"),
            (serde_json::json!({ "score": -1 }), "invalid_score"),
            (serde_json::json!({ "score": 7.5 }), "invalid_request"),
            (serde_json::json!({ "score": "7" }), "invalid_request"),
            (serde_json::json!({ "score": null }), "invalid_request"),
            (serde_json::json!({}), "invalid_request"),
        ] {
            let (status, _, answer) =
                call(&app, authorized("PUT", &uri, &member, Some(body.clone()))).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
            assert_eq!(json(&answer), serde_json::json!({ "error": key }), "{body}");
        }
        let (_, _, answer) = call(
            &app,
            authorized("GET", &format!("/api/v1/series/{series}"), &member, None),
        )
        .await;
        assert_eq!(json(&answer)["score_count"], 0, "nothing was stored");

        let unknown = format!("/api/v1/series/{}/my_score", series + 100);
        for (method, body) in [
            ("PUT", Some(serde_json::json!({ "score": 5 }))),
            ("DELETE", None),
        ] {
            let (status, _, answer) = call(&app, authorized(method, &unknown, &member, body)).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{method}");
            assert_eq!(
                json(&answer),
                serde_json::json!({ "error": "not_found" }),
                "{method}"
            );
        }
        let (status, _, answer) = call(
            &app,
            authorized(
                "PUT",
                &unknown,
                &member,
                Some(serde_json::json!({ "score": 11 })),
            ),
        )
        .await;
        assert_eq!(
            (status, json(&answer)),
            (
                StatusCode::BAD_REQUEST,
                serde_json::json!({ "error": "invalid_score" })
            ),
            "the score is checked before the series is looked up"
        );
    }

    #[tokio::test]
    async fn the_lists_and_a_book_carry_the_callers_own_progress() {
        let temp = TempDatabase::open();
        let alice = logged_in(&temp, "alice", "member");
        let bob = logged_in(&temp, "bob", "member");
        let (library, series, first, second) = temp
            .db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "INSERT INTO library (library_name, library_type) VALUES ('Manga', 'comics')",
                    [],
                )
                .unwrap();
                let library = conn.last_insert_rowid();
                conn.execute("INSERT INTO series (name) VALUES ('Berserk')", [])
                    .unwrap();
                let series = conn.last_insert_rowid();
                conn.execute(
                    "INSERT INTO library_elements (library_id, series_id) VALUES (?1, ?2)",
                    [library, series],
                )
                .unwrap();
                let mut books = Vec::new();
                for volume in 1..=2 {
                    conn.execute(
                        "INSERT INTO books (title, author, format, language, tags, file_path, \
                         volume_number, series) \
                         VALUES ('Berserk', 'Kentaro Miura', 'cbz', 'ja', '', ?1, ?2, ?3)",
                        rusqlite::params![format!("/books/Berserk v{volume}.cbz"), volume, series],
                    )
                    .unwrap();
                    books.push(conn.last_insert_rowid());
                }
                let alice_id: i64 = conn
                    .query_row("SELECT id FROM users WHERE username = 'alice'", [], |row| {
                        row.get(0)
                    })
                    .unwrap();
                conn.execute(
                    "INSERT INTO reading_progress (user_id, book_id, position, total, finished) \
                     VALUES (?1, ?2, 9, 10, 1), (?1, ?3, 3, 10, 0)",
                    [alice_id, books[0], books[1]],
                )
                .unwrap();
                Ok((library, series, books[0], books[1]))
            })
            .unwrap();
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));
        let finished = serde_json::json!({ "position": 9, "total": 10, "finished": true });
        let started = serde_json::json!({ "position": 3, "total": 10, "finished": false });
        let unread = serde_json::json!({ "position": null, "total": null, "finished": false });

        let series_list = format!("/api/v1/libraries/{library}/series");
        let books = format!("/api/v1/series/{series}/books");
        for (token, finished_count, progress) in [
            (&alice, 1, [finished.clone(), started.clone()]),
            (&bob, 0, [unread.clone(), unread.clone()]),
        ] {
            let (_, _, body) = call(&app, authorized("GET", &series_list, token, None)).await;
            assert_eq!(json(&body)[0]["finished_count"], finished_count);
            let (_, _, body) = call(&app, authorized("GET", &books, token, None)).await;
            let listed: Vec<_> = json(&body)
                .as_array()
                .unwrap()
                .iter()
                .map(|book| (book["id"].clone(), book["progress"].clone()))
                .collect();
            assert_eq!(
                listed,
                [
                    (first.into(), progress[0].clone()),
                    (second.into(), progress[1].clone())
                ]
            );
        }
        let (_, _, body) = call(
            &app,
            authorized("GET", &format!("/api/v1/books/{second}"), &alice, None),
        )
        .await;
        assert_eq!(json(&body)["progress"], started);
    }

    #[tokio::test]
    async fn a_book_opens_in_the_callers_mode_for_its_series_over_http() {
        let temp = TempDatabase::open();
        let (series, manga, scan) = temp
            .db
            .setup_new_transaction(|conn| {
                conn.execute("INSERT INTO series (name) VALUES ('berserk')", [])
                    .unwrap();
                let series = conn.last_insert_rowid();
                let book = |format: &str, path: &str, direction: Option<&str>| {
                    conn.execute(
                        "INSERT INTO books (title, author, format, language, tags, file_path, \
                         series, reading_direction) \
                         VALUES ('Berserk', 'Kentaro Miura', ?1, 'ja', '', ?2, ?3, ?4)",
                        rusqlite::params![format, path, series, direction],
                    )
                    .unwrap();
                    conn.last_insert_rowid()
                };
                let manga = book("cbz", "/manga/Berserk v01.cbz", Some("rtl"));
                let scan = book("pdf", "/manga/Berserk v02.pdf", None);
                Ok((series, manga, scan))
            })
            .unwrap();
        let alice = logged_in(&temp, "alice", "member");
        let bob = logged_in(&temp, "bob", "member");
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));
        let mode_of = |book: i64, token: &str| {
            authorized("GET", &format!("/api/v1/books/{book}"), token, None)
        };
        let choose = |series: i64, body: serde_json::Value| {
            authorized(
                "PUT",
                &format!("/api/v1/series/{series}/reading_mode"),
                &alice,
                Some(body),
            )
        };
        async fn mode(app: &Router, request: Request<Body>) -> serde_json::Value {
            let (status, _, body) = call(app, request).await;
            assert_eq!(status, StatusCode::OK);
            json(&body)["reading_mode"].clone()
        }

        assert_eq!(
            mode(&app, mode_of(manga, &alice)).await,
            "rtl",
            "the file's"
        );
        assert_eq!(
            mode(&app, mode_of(scan, &alice)).await,
            "continuous",
            "a PDF's"
        );

        let (status, _, body) =
            call(&app, choose(series, serde_json::json!({ "mode": "ltr" }))).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json(&body), serde_json::json!({ "mode": "ltr" }));
        assert_eq!(mode(&app, mode_of(manga, &alice)).await, "ltr");
        assert_eq!(
            mode(&app, mode_of(scan, &alice)).await,
            "ltr",
            "the whole series"
        );
        assert_eq!(mode(&app, mode_of(manga, &bob)).await, "rtl", "bob's own");

        for (body, key) in [
            (
                serde_json::json!({ "mode": "sideways" }),
                "invalid_reading_mode",
            ),
            (serde_json::json!({ "mode": "RTL" }), "invalid_reading_mode"),
            (serde_json::json!({ "mode": "" }), "invalid_reading_mode"),
            (serde_json::json!({ "mode": 3 }), "invalid_request"),
            (serde_json::json!({}), "invalid_request"),
        ] {
            let (status, _, answer) = call(&app, choose(series, body.clone())).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
            assert_eq!(json(&answer), serde_json::json!({ "error": key }), "{body}");
        }
        let (status, _, answer) = call(
            &app,
            choose(series + 1, serde_json::json!({ "mode": "rtl" })),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(json(&answer), serde_json::json!({ "error": "not_found" }));
        assert_eq!(mode(&app, mode_of(manga, &alice)).await, "ltr", "unchanged");
    }

    #[tokio::test]
    async fn a_member_gives_a_library_a_mode_its_series_open_in_over_http() {
        let temp = TempDatabase::open();
        let (library, series, scan) = temp
            .db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "INSERT INTO library (library_name, library_type) VALUES ('Manga', 'manga')",
                    [],
                )
                .unwrap();
                let library = conn.last_insert_rowid();
                conn.execute("INSERT INTO series (name) VALUES ('berserk')", [])
                    .unwrap();
                let series = conn.last_insert_rowid();
                conn.execute(
                    "INSERT INTO library_elements (library_id, series_id) VALUES (?1, ?2)",
                    [library, series],
                )
                .unwrap();
                conn.execute(
                    "INSERT INTO books (title, author, format, language, tags, file_path, series) \
                     VALUES ('Berserk', 'Kentaro Miura', 'pdf', 'ja', '', '/manga/v01.pdf', ?1)",
                    [series],
                )
                .unwrap();
                Ok((library, series, conn.last_insert_rowid()))
            })
            .unwrap();
        let alice = logged_in(&temp, "alice", "member");
        let bob = logged_in(&temp, "bob", "member");
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));
        let uri = format!("/api/v1/libraries/{library}/reading_mode");
        let book = format!("/api/v1/books/{scan}");
        async fn field(app: &Router, request: Request<Body>, name: &str) -> serde_json::Value {
            let (status, _, body) = call(app, request).await;
            assert_eq!(status, StatusCode::OK);
            json(&body)[name].clone()
        }
        let opens_in = |token: &str| authorized("GET", &book, token, None);
        let libraries = |token: &str| authorized("GET", "/api/v1/libraries", token, None);

        assert_eq!(
            field(&app, opens_in(&alice), "reading_mode").await,
            "rtl",
            "a PDF in a manga library"
        );
        let (_, _, listed) = call(&app, libraries(&alice)).await;
        assert_eq!(json(&listed)[0]["id"], library);
        assert_eq!(json(&listed)[0]["reading_mode"], serde_json::Value::Null);

        let continuous = serde_json::json!({ "mode": "continuous" });
        let (status, _, body) = call(
            &app,
            authorized("PUT", &uri, &alice, Some(continuous.clone())),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json(&body), continuous);
        assert_eq!(
            field(&app, opens_in(&alice), "reading_mode").await,
            "continuous"
        );
        assert_eq!(field(&app, opens_in(&bob), "reading_mode").await, "rtl");
        let (_, _, listed) = call(&app, libraries(&alice)).await;
        assert_eq!(json(&listed)[0]["reading_mode"], "continuous");
        let (_, _, listed) = call(&app, libraries(&bob)).await;
        assert_eq!(json(&listed)[0]["id"], library);
        assert_eq!(
            json(&listed)[0]["reading_mode"],
            serde_json::Value::Null,
            "bob's own"
        );

        for _ in 0..2 {
            let (status, _, body) = call(&app, authorized("DELETE", &uri, &alice, None)).await;
            assert_eq!(status, StatusCode::NO_CONTENT);
            assert!(body.is_empty());
        }
        assert_eq!(field(&app, opens_in(&alice), "reading_mode").await, "rtl");

        let (status, _, answer) = call(
            &app,
            authorized(
                "PUT",
                &uri,
                &alice,
                Some(serde_json::json!({ "mode": "sideways" })),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(
            json(&answer),
            serde_json::json!({ "error": "invalid_reading_mode" })
        );
        let missing = format!("/api/v1/libraries/{}/reading_mode", library + 1);
        for request in [
            authorized("PUT", &missing, &alice, Some(continuous.clone())),
            authorized("DELETE", &missing, &alice, None),
        ] {
            let (status, _, answer) = call(&app, request).await;
            assert_eq!(status, StatusCode::NOT_FOUND);
            assert_eq!(json(&answer), serde_json::json!({ "error": "not_found" }));
        }

        call(&app, authorized("PUT", &uri, &alice, Some(continuous))).await;
        call(
            &app,
            authorized(
                "PUT",
                &format!("/api/v1/series/{series}/reading_mode"),
                &alice,
                Some(serde_json::json!({ "mode": "ltr" })),
            ),
        )
        .await;
        assert_eq!(
            field(&app, opens_in(&alice), "reading_mode").await,
            "ltr",
            "the series' own beats the library's"
        );
    }

    #[tokio::test]
    async fn the_series_and_book_lists_answer_in_reading_order() {
        let temp = TempDatabase::open();
        // Inserted against the expected order, so the id order would be the wrong one.
        let (library, alpha) = temp
            .db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "INSERT INTO library (library_name, library_type) VALUES ('/books', 'books')",
                    [],
                )
                .unwrap();
                let library = conn.last_insert_rowid();
                let mut series = Vec::new();
                for name in ["zeta", "alpha"] {
                    conn.execute("INSERT INTO series (name) VALUES (?1)", [name])
                        .unwrap();
                    let id = conn.last_insert_rowid();
                    conn.execute(
                        "INSERT INTO library_elements (library_id, series_id) VALUES (?1, ?2)",
                        [library, id],
                    )
                    .unwrap();
                    series.push(id);
                }
                let alpha = series[1];
                for volume in [2, 1] {
                    conn.execute(
                        "INSERT INTO books (title, author, format, language, tags, file_path, \
                         volume_number, series) \
                         VALUES ('Alpha', 'Unknown Author', 'cbz', 'Unknown', '', ?1, ?2, ?3)",
                        rusqlite::params![format!("/books/Alpha v{volume}.cbz"), volume, alpha],
                    )
                    .unwrap();
                }
                Ok((library, alpha))
            })
            .unwrap();
        let member = logged_in(&temp, "bob", "member");
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));
        let field = |body: &[u8], name: &str| -> Vec<serde_json::Value> {
            json(body)
                .as_array()
                .unwrap()
                .iter()
                .map(|row| row[name].clone())
                .collect()
        };

        let uri = format!("/api/v1/libraries/{library}/series");
        let (status, _, body) = call(&app, authorized("GET", &uri, &member, None)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(field(&body, "name"), ["alpha", "zeta"]);

        let uri = format!("/api/v1/series/{alpha}/books");
        let (status, _, body) = call(&app, authorized("GET", &uri, &member, None)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(field(&body, "volume_number"), [1, 2]);
    }

    #[tokio::test]
    async fn a_cover_comes_from_its_own_row_or_else_from_the_first_book_in_reading_order() {
        let temp = TempDatabase::open();
        // Each file holds its own name, so a body shows which cover was served. Rows name a file
        // in the cover folder.
        let cover = |name: &str| {
            temp.covers.write(name, name.as_bytes());
            name.to_string()
        };
        let [extra, two, three, zeta_own, zeta_book, library_own] = [
            "extra.png",
            "two.png",
            "three.png",
            "zeta-own.png",
            "zeta-book.png",
            "library-own.png",
        ]
        .map(cover);
        let (volume_three, beta, zeta, library, own_library) = temp
            .db
            .setup_new_transaction(move |conn| {
                let add = |sql: &str, params: &[&dyn rusqlite::ToSql]| {
                    conn.execute(sql, params).unwrap();
                    conn.last_insert_rowid()
                };
                let series = |name: &str, cover: Option<&str>| {
                    add(
                        "INSERT INTO series (name, cover_image) VALUES (?1, ?2)",
                        &[&name, &cover],
                    )
                };
                let book = |series: i64, volume: Option<i64>, cover: Option<&str>| {
                    add(
                        "INSERT INTO books (title, author, format, language, tags, file_path, \
                         volume_number, series, cover_image) \
                         VALUES ('Book', 'Unknown Author', 'cbz', 'Unknown', '', ?1, ?2, ?3, ?4)",
                        &[&uuid::Uuid::new_v4().to_string(), &volume, &series, &cover],
                    )
                };
                let library = |cover: Option<&str>| {
                    add(
                        "INSERT INTO library (library_name, library_type, cover_image) \
                         VALUES ('books', 'books', ?1)",
                        &[&cover],
                    )
                };
                let link = |library: i64, series: i64| {
                    add(
                        "INSERT INTO library_elements (library_id, series_id) VALUES (?1, ?2)",
                        &[&library, &series],
                    );
                };

                // Beta's lowest id has a cover but no volume, and its volume 1 has no cover.
                let beta = series("Beta", None);
                book(beta, None, Some(extra.as_str()));
                book(beta, Some(1), None);
                let volume_three = book(beta, Some(3), Some(three.as_str()));
                book(beta, Some(2), Some(two.as_str()));
                let zeta = series("zeta", Some(zeta_own.as_str()));
                book(zeta, Some(1), Some(zeta_book.as_str()));
                let alpha = series("alpha", None);

                // "alpha" comes first by name but has no cover at all.
                let library_id = library(None);
                for series in [zeta, beta, alpha] {
                    link(library_id, series);
                }
                let own_library = library(Some(library_own.as_str()));
                link(own_library, zeta);
                Ok((volume_three, beta, zeta, library_id, own_library))
            })
            .unwrap();
        let member = logged_in(&temp, "bob", "member");
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));

        for (uri, expected) in [
            (format!("/api/v1/covers/book/{volume_three}"), "three.png"),
            (format!("/api/v1/covers/series/{beta}"), "two.png"),
            (format!("/api/v1/covers/series/{zeta}"), "zeta-own.png"),
            (format!("/api/v1/covers/library/{library}"), "two.png"),
            (
                format!("/api/v1/covers/library/{own_library}"),
                "library-own.png",
            ),
        ] {
            let (status, headers, body) = call(&app, authorized("GET", &uri, &member, None)).await;
            assert_eq!(status, StatusCode::OK, "{uri}");
            assert_eq!(headers["content-type"], "image/png", "{uri}");
            assert_eq!(body, expected.as_bytes(), "{uri}");
        }
    }

    #[tokio::test]
    async fn a_cover_that_is_not_there_answers_404_json_and_an_unknown_kind_400_json() {
        let temp = TempDatabase::open();
        // A name in the cover folder whose file isn't there.
        let gone = "gone.png".to_string();
        let (coverless_book, gone_book, empty_series, empty_library) = temp
            .db
            .setup_new_transaction(move |conn| {
                let add = |sql: &str, params: &[&dyn rusqlite::ToSql]| {
                    conn.execute(sql, params).unwrap();
                    conn.last_insert_rowid()
                };
                let book = |cover: Option<&str>| {
                    add(
                        "INSERT INTO books (title, author, format, language, tags, file_path, \
                         cover_image) \
                         VALUES ('Book', 'Unknown Author', 'cbz', 'Unknown', '', ?1, ?2)",
                        &[&uuid::Uuid::new_v4().to_string(), &cover],
                    )
                };
                let coverless_book = book(None);
                let gone_book = book(Some(gone.as_str()));
                let empty_series = add("INSERT INTO series (name) VALUES ('empty')", &[]);
                let empty_library = add(
                    "INSERT INTO library (library_name, library_type) VALUES ('empty', 'books')",
                    &[],
                );
                add(
                    "INSERT INTO library_elements (library_id, series_id) VALUES (?1, ?2)",
                    &[&empty_library, &empty_series],
                );
                Ok((coverless_book, gone_book, empty_series, empty_library))
            })
            .unwrap();
        let member = logged_in(&temp, "bob", "member");
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));

        for uri in [
            format!("/api/v1/covers/book/{coverless_book}"),
            format!("/api/v1/covers/book/{gone_book}"),
            "/api/v1/covers/book/999".to_string(),
            format!("/api/v1/covers/series/{empty_series}"),
            "/api/v1/covers/series/999".to_string(),
            format!("/api/v1/covers/library/{empty_library}"),
            "/api/v1/covers/library/999".to_string(),
        ] {
            let (status, _, body) = call(&app, authorized("GET", &uri, &member, None)).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{uri}");
            assert_eq!(
                json(&body),
                serde_json::json!({ "error": "not_found" }),
                "{uri}"
            );
        }

        for uri in [
            "/api/v1/covers/author/1",
            "/api/v1/covers/Book/1",
            "/api/v1/covers/book/abc",
        ] {
            let (status, _, body) = call(&app, authorized("GET", uri, &member, None)).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{uri}");
            assert_eq!(
                json(&body),
                serde_json::json!({ "error": "invalid_request" }),
                "{uri}"
            );
        }
    }

    /// A series in a library, with two volumes covered by `first.png` and `second.png`; each file
    /// holds its own name. Answers the series', the second volume's and the library's ids.
    fn covered_series(temp: &TempDatabase) -> (i64, i64, i64) {
        for name in ["first.png", "second.png"] {
            temp.covers.write(name, name.as_bytes());
        }
        temp.db
            .setup_new_transaction(|conn| {
                conn.execute("INSERT INTO series (name) VALUES ('berserk')", [])
                    .unwrap();
                let series = conn.last_insert_rowid();
                for (volume, cover) in [(1, "first.png"), (2, "second.png")] {
                    conn.execute(
                        "INSERT INTO books (title, author, format, language, tags, file_path, \
                         volume_number, series, cover_image) \
                         VALUES ('Berserk', 'Kentaro Miura', 'cbz', 'ja', '', ?1, ?2, ?3, ?4)",
                        rusqlite::params![
                            format!("/books/Berserk v{volume}.cbz"),
                            volume,
                            series,
                            cover
                        ],
                    )
                    .unwrap();
                }
                let second = conn.last_insert_rowid();
                conn.execute(
                    "INSERT INTO library (library_name, library_type) VALUES ('manga', 'comics')",
                    [],
                )
                .unwrap();
                let library = conn.last_insert_rowid();
                conn.execute(
                    "INSERT INTO library_elements (library_id, series_id) VALUES (?1, ?2)",
                    [library, series],
                )
                .unwrap();
                Ok((series, second, library))
            })
            .unwrap()
    }

    /// The body of the cover that `GET uri` serves.
    async fn served_cover(app: &Router, token: &str, uri: &str) -> Vec<u8> {
        let (status, _, body) = call(app, authorized("GET", uri, token, None)).await;
        assert_eq!(status, StatusCode::OK, "{uri}");
        body
    }

    #[tokio::test]
    async fn an_admin_chooses_covers_and_the_cover_route_serves_them_until_they_are_deleted() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let (series, second, library) = covered_series(&temp);
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));
        let series_cover = format!("/api/v1/series/{series}/cover");
        let library_cover = format!("/api/v1/libraries/{library}/cover");
        let shown_for_series = format!("/api/v1/covers/series/{series}");
        let shown_for_library = format!("/api/v1/covers/library/{library}");

        for (uri, body) in [
            (&series_cover, serde_json::json!({ "book_id": second })),
            (&library_cover, serde_json::json!({ "series_id": series })),
        ] {
            let (status, _, answer) = call(&app, authorized("PUT", uri, &admin, Some(body))).await;
            assert_eq!(status, StatusCode::NO_CONTENT, "{uri}");
            assert!(answer.is_empty(), "{uri}");
        }
        assert_eq!(
            served_cover(&app, &admin, &shown_for_series).await,
            b"second.png"
        );
        assert_eq!(
            served_cover(&app, &admin, &shown_for_library).await,
            b"second.png"
        );

        let (status, _, _) = call(&app, authorized("DELETE", &series_cover, &admin, None)).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert_eq!(
            served_cover(&app, &admin, &shown_for_series).await,
            b"first.png",
            "the first volume's again"
        );
        assert_eq!(
            served_cover(&app, &admin, &shown_for_library).await,
            b"second.png",
            "the library keeps the picture it was given"
        );

        let (status, _, _) = call(&app, authorized("DELETE", &library_cover, &admin, None)).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert_eq!(
            served_cover(&app, &admin, &shown_for_library).await,
            b"first.png",
            "its series' again"
        );
    }

    #[tokio::test]
    async fn a_cover_choice_answers_400_or_404_json_and_only_an_admin_makes_one() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let member = logged_in(&temp, "bob", "member");
        let (series, second, library) = covered_series(&temp);
        let monster = scanned_series(&temp, "monster");
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));
        let series_cover = format!("/api/v1/series/{series}/cover");
        let library_cover = format!("/api/v1/libraries/{library}/cover");

        for (method, uri, body, status, key) in [
            // A book no series has, a body without `book_id`, a series the library doesn't hold.
            (
                "PUT",
                series_cover.clone(),
                Some(serde_json::json!({ "book_id": second + 100 })),
                StatusCode::BAD_REQUEST,
                "invalid_request",
            ),
            (
                "PUT",
                series_cover.clone(),
                Some(serde_json::json!({ "series_id": series })),
                StatusCode::BAD_REQUEST,
                "invalid_request",
            ),
            (
                "PUT",
                library_cover.clone(),
                Some(serde_json::json!({ "series_id": monster })),
                StatusCode::BAD_REQUEST,
                "invalid_request",
            ),
            (
                "PUT",
                "/api/v1/series/999/cover".to_string(),
                Some(serde_json::json!({ "book_id": second })),
                StatusCode::NOT_FOUND,
                "not_found",
            ),
            (
                "DELETE",
                "/api/v1/series/999/cover".to_string(),
                None,
                StatusCode::NOT_FOUND,
                "not_found",
            ),
            (
                "PUT",
                "/api/v1/libraries/999/cover".to_string(),
                Some(serde_json::json!({ "series_id": series })),
                StatusCode::NOT_FOUND,
                "not_found",
            ),
            (
                "DELETE",
                "/api/v1/libraries/999/cover".to_string(),
                None,
                StatusCode::NOT_FOUND,
                "not_found",
            ),
        ] {
            let (answered, _, answer) = call(&app, authorized(method, &uri, &admin, body)).await;
            assert_eq!(answered, status, "{method} {uri}");
            assert_eq!(
                json(&answer),
                serde_json::json!({ "error": key }),
                "{method} {uri}"
            );
        }

        for (method, uri, body) in [
            (
                "PUT",
                &series_cover,
                Some(serde_json::json!({ "book_id": second })),
            ),
            ("DELETE", &series_cover, None),
            (
                "PUT",
                &library_cover,
                Some(serde_json::json!({ "series_id": series })),
            ),
            ("DELETE", &library_cover, None),
        ] {
            let (status, _, answer) = call(&app, authorized(method, uri, &member, body)).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{method} {uri}");
            assert_eq!(json(&answer), serde_json::json!({ "error": "forbidden" }));
        }

        let stored: (Option<String>, Option<String>) = temp
            .db
            .setup_new_transaction(|conn| {
                Ok(conn
                    .query_row(
                        "SELECT (SELECT cover_image FROM series WHERE id = ?1), \
                         (SELECT cover_image FROM library WHERE id = ?2)",
                        [series, library],
                        |row| Ok((row.get(0)?, row.get(1)?)),
                    )
                    .unwrap())
            })
            .unwrap();
        assert_eq!(stored, (None, None), "nothing refused was stored");
    }

    #[tokio::test]
    async fn a_books_file_streams_and_a_folder_or_a_file_gone_answers_404_json() {
        let temp = TempDatabase::open();
        let files = TempDir::new();
        let path = |relative: &str| files.path().join(relative).to_string_lossy().into_owned();
        files.write("A Quiet Sea.pdf", b"%PDF-1.7 tiny");
        files.write("The Long Road/001.png", b"page");
        let (pdf, folder, gone) = (
            path("A Quiet Sea.pdf"),
            path("The Long Road"),
            path("Gone.pdf"),
        );
        let books = files.path().to_path_buf();
        let (pdf_book, folder_book, gone_book) = temp
            .db
            .setup_new_transaction(move |conn| {
                let directory = insert_directory_row(conn, &books);
                Ok((
                    insert_book_file(conn, directory, "pdf", &pdf),
                    insert_book_file(conn, directory, "image_comic", &folder),
                    insert_book_file(conn, directory, "pdf", &gone),
                ))
            })
            .unwrap();
        let member = logged_in(&temp, "bob", "member");
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));

        let uri = format!("/api/v1/books/{pdf_book}/file");
        let (status, headers, body) = call(&app, authorized("GET", &uri, &member, None)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(headers["content-type"], "application/pdf");
        assert_eq!(body, b"%PDF-1.7 tiny");

        // An image-folder book's stored path is its folder.
        for book in [folder_book, gone_book] {
            let uri = format!("/api/v1/books/{book}/file");
            let (status, _, body) = call(&app, authorized("GET", &uri, &member, None)).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{uri}");
            assert_eq!(
                json(&body),
                serde_json::json!({ "error": "not_found" }),
                "{uri}"
            );
        }
    }

    /// A directory row for `folder`, written with plain SQL; answers its id.
    fn insert_directory_row(conn: &rusqlite::Connection, folder: &std::path::Path) -> i64 {
        conn.execute(
            "INSERT INTO directories (path) VALUES (?1)",
            [folder.to_string_lossy()],
        )
        .unwrap();
        conn.last_insert_rowid()
    }

    /// A book of `format` at `file_path` in `directory`, written with plain SQL; answers its id.
    fn insert_book_file(
        conn: &rusqlite::Connection,
        directory: impl Into<Option<i64>>,
        format: &str,
        file_path: &str,
    ) -> i64 {
        conn.execute(
            "INSERT INTO books (title, author, format, language, tags, file_path, directory_id) \
             VALUES ('Book', 'Unknown Author', ?1, 'Unknown', '', ?2, ?3)",
            rusqlite::params![format, file_path, directory.into()],
        )
        .unwrap();
        conn.last_insert_rowid()
    }

    #[tokio::test]
    async fn the_pages_of_an_image_folder_and_a_cbz_are_listed_and_served_in_natural_order() {
        let temp = TempDatabase::open();
        let files = TempDir::new();
        for (name, contents) in [("10.png", "ten"), ("2.png", "two"), ("1.png", "one")] {
            files.write(&format!("The Long Road/{name}"), contents.as_bytes());
        }
        let cbz = files.write_cbz(
            "A Quiet Sea.cbz",
            &[("p10.webp", b"ten"), ("p2.jpg", b"two")],
        );
        let folder = files.path().join("The Long Road");
        let (folder, cbz) = (
            folder.to_string_lossy().into_owned(),
            cbz.to_string_lossy().into_owned(),
        );
        let books = files.path().to_path_buf();
        let (folder_book, cbz_book) = temp
            .db
            .setup_new_transaction(move |conn| {
                let directory = insert_directory_row(conn, &books);
                Ok((
                    insert_book_file(conn, directory, "image_comic", &folder),
                    insert_book_file(conn, directory, "cbz", &cbz),
                ))
            })
            .unwrap();
        let member = logged_in(&temp, "bob", "member");
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));

        for (book, count) in [(folder_book, 3), (cbz_book, 2)] {
            let uri = format!("/api/v1/books/{book}/pages");
            let (status, _, body) = call(&app, authorized("GET", &uri, &member, None)).await;
            assert_eq!(status, StatusCode::OK, "{uri}");
            // The pages hold words, not images, so none has a size.
            let numbers: Vec<serde_json::Value> = (1..=count)
                .map(
                    |number| serde_json::json!({ "number": number, "width": null, "height": null }),
                )
                .collect();
            assert_eq!(json(&body), serde_json::Value::Array(numbers), "{uri}");
        }

        for (book, number, content_type, contents) in [
            (folder_book, 1, "image/png", "one"),
            (folder_book, 3, "image/png", "ten"),
            (cbz_book, 1, "image/jpeg", "two"),
            (cbz_book, 2, "image/webp", "ten"),
        ] {
            let uri = format!("/api/v1/books/{book}/pages/{number}");
            let (status, headers, body) = call(&app, authorized("GET", &uri, &member, None)).await;
            assert_eq!(status, StatusCode::OK, "{uri}");
            assert_eq!(headers["content-type"], content_type, "{uri}");
            assert_eq!(body, contents.as_bytes(), "{uri}");
        }
    }

    #[tokio::test]
    async fn a_books_page_list_carries_each_pages_size_and_null_where_none_can_be_read() {
        let temp = TempDatabase::open();
        let files = TempDir::new();
        let jpeg = encoded_image(image::ImageFormat::Jpeg, 120, 180);
        let png = encoded_image(image::ImageFormat::Png, 180, 120);
        files.write("The Long Road/1.jpg", &jpeg);
        files.write("The Long Road/2.png", &png);
        let cbz = files.write_cbz(
            "A Quiet Sea.cbz",
            &[("1.png", &png), ("2.jpg", b"broken"), ("3.jpg", &jpeg)],
        );
        let folder = files.path().join("The Long Road");
        let (folder, cbz) = (
            folder.to_string_lossy().into_owned(),
            cbz.to_string_lossy().into_owned(),
        );
        let books = files.path().to_path_buf();
        let (folder_book, cbz_book) = temp
            .db
            .setup_new_transaction(move |conn| {
                let directory = insert_directory_row(conn, &books);
                Ok((
                    insert_book_file(conn, directory, "image_comic", &folder),
                    insert_book_file(conn, directory, "cbz", &cbz),
                ))
            })
            .unwrap();
        let member = logged_in(&temp, "bob", "member");
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));

        for (book, expected) in [
            (
                folder_book,
                serde_json::json!([
                    { "number": 1, "width": 120, "height": 180 },
                    { "number": 2, "width": 180, "height": 120 },
                ]),
            ),
            (
                cbz_book,
                serde_json::json!([
                    { "number": 1, "width": 180, "height": 120 },
                    { "number": 2, "width": null, "height": null },
                    { "number": 3, "width": 120, "height": 180 },
                ]),
            ),
        ] {
            let uri = format!("/api/v1/books/{book}/pages");
            let (status, _, body) = call(&app, authorized("GET", &uri, &member, None)).await;
            assert_eq!(status, StatusCode::OK, "{uri}");
            assert_eq!(json(&body), expected, "{uri}");
        }
    }

    #[tokio::test]
    async fn a_page_that_is_not_there_answers_404_json_and_a_broken_archive_500_json() {
        let temp = TempDatabase::open();
        let files = TempDir::new();
        let path = |relative: &str| files.path().join(relative).to_string_lossy().into_owned();
        files.write("The Long Road/1.png", b"one");
        files.write("A Quiet Sea.pdf", b"%PDF-1.7");
        files.write("Broken.cbz", b"Rar! renamed to cbz");
        let (folder, pdf, broken, gone) = (
            path("The Long Road"),
            path("A Quiet Sea.pdf"),
            path("Broken.cbz"),
            path("Gone"),
        );
        let books = files.path().to_path_buf();
        let (folder_book, pdf_book, broken_book, gone_book) = temp
            .db
            .setup_new_transaction(move |conn| {
                let directory = insert_directory_row(conn, &books);
                Ok((
                    insert_book_file(conn, directory, "image_comic", &folder),
                    insert_book_file(conn, directory, "pdf", &pdf),
                    insert_book_file(conn, directory, "cbz", &broken),
                    insert_book_file(conn, directory, "image_comic", &gone),
                ))
            })
            .unwrap();
        let member = logged_in(&temp, "bob", "member");
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));
        let answer = |status: StatusCode, key: &str| (status, serde_json::json!({ "error": key }));

        let cases = [
            (
                format!("/api/v1/books/{folder_book}/pages/0"),
                answer(StatusCode::NOT_FOUND, "not_found"),
            ),
            (
                format!("/api/v1/books/{folder_book}/pages/2"),
                answer(StatusCode::NOT_FOUND, "not_found"),
            ),
            (
                format!("/api/v1/books/{pdf_book}/pages"),
                answer(StatusCode::NOT_FOUND, "not_found"),
            ),
            (
                format!("/api/v1/books/{pdf_book}/pages/1"),
                answer(StatusCode::NOT_FOUND, "not_found"),
            ),
            (
                format!("/api/v1/books/{gone_book}/pages"),
                answer(StatusCode::NOT_FOUND, "not_found"),
            ),
            (
                "/api/v1/books/999/pages".to_string(),
                answer(StatusCode::NOT_FOUND, "not_found"),
            ),
            (
                "/api/v1/books/999/pages/1".to_string(),
                answer(StatusCode::NOT_FOUND, "not_found"),
            ),
            (
                format!("/api/v1/books/{folder_book}/pages/abc"),
                answer(StatusCode::BAD_REQUEST, "invalid_request"),
            ),
            (
                format!("/api/v1/books/{folder_book}/pages/-1"),
                answer(StatusCode::BAD_REQUEST, "invalid_request"),
            ),
            (
                format!("/api/v1/books/{broken_book}/pages"),
                answer(StatusCode::INTERNAL_SERVER_ERROR, "internal_error"),
            ),
            (
                format!("/api/v1/books/{broken_book}/pages/1"),
                answer(StatusCode::INTERNAL_SERVER_ERROR, "internal_error"),
            ),
        ];
        for (uri, (expected_status, expected_body)) in cases {
            let (status, _, body) = call(&app, authorized("GET", &uri, &member, None)).await;
            assert_eq!(status, expected_status, "{uri}");
            assert_eq!(json(&body), expected_body, "{uri}");
        }
    }

    #[tokio::test]
    async fn an_audio_books_tracks_are_listed_and_each_served_as_its_audio_media_type() {
        let temp = TempDatabase::open();
        let files = TempDir::new();
        files.write("Dune/CD1/01 Opening.mp3", Silence::Mp3.bytes());
        files.write("Dune/CD2/01 Arrakis.flac", Silence::Flac.bytes());
        let m4b = files.write("Hyperion.m4b", Chaptered::M4b.bytes());
        let (folder, m4b) = (
            files.path().join("Dune").to_string_lossy().into_owned(),
            m4b.to_string_lossy().into_owned(),
        );
        let books = files.path().to_path_buf();
        let (folder_book, m4b_book) = temp
            .db
            .setup_new_transaction(move |conn| {
                let directory = insert_directory_row(conn, &books);
                Ok((
                    insert_book_file(conn, directory, "audio_folder", &folder),
                    insert_book_file(conn, directory, "audio", &m4b),
                ))
            })
            .unwrap();
        let member = logged_in(&temp, "bob", "member");
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));
        let get = |uri: String| authorized("GET", &uri, &member, None);
        // A lossy codec's length runs to its last whole frame, past its seconds of sound.
        let lasts = |listed: &serde_json::Value, seconds: u64| {
            listed
                .as_u64()
                .is_some_and(|ms| (seconds * 1000..=seconds * 1000 + 200).contains(&ms))
        };

        let (status, _, body) =
            call(&app, get(format!("/api/v1/books/{folder_book}/tracks"))).await;
        assert_eq!(status, StatusCode::OK);
        let listing = json(&body);
        assert_eq!(listing["tracks"][0]["number"], 1);
        assert_eq!(listing["tracks"][0]["file_name"], "CD1/01 Opening.mp3");
        assert!(lasts(&listing["tracks"][0]["duration_ms"], 1), "{listing}");
        assert_eq!(
            listing["tracks"][1],
            serde_json::json!({ "number": 2, "file_name": "CD2/01 Arrakis.flac", "duration_ms": 1000 })
        );
        assert_eq!(listing["tracks"].as_array().unwrap().len(), 2);
        assert_eq!(
            listing["chapters"],
            serde_json::json!([
                { "track": 1, "start_ms": 0, "name": null },
                { "track": 2, "start_ms": 0, "name": null },
            ])
        );

        let (status, _, body) = call(&app, get(format!("/api/v1/books/{m4b_book}/tracks"))).await;
        assert_eq!(status, StatusCode::OK);
        let listing = json(&body);
        assert_eq!(listing["tracks"][0]["file_name"], "Hyperion.m4b");
        assert!(lasts(&listing["tracks"][0]["duration_ms"], 3), "{listing}");
        assert_eq!(
            listing["chapters"],
            serde_json::json!([
                { "track": 1, "start_ms": 0, "name": "Opening" },
                { "track": 1, "start_ms": 1000, "name": "Arrakis" },
                { "track": 1, "start_ms": 2000, "name": "Dune" },
            ])
        );

        for (uri, content_type, contents) in [
            (
                format!("/api/v1/books/{folder_book}/tracks/1"),
                "audio/mpeg",
                Silence::Mp3.bytes(),
            ),
            (
                format!("/api/v1/books/{m4b_book}/tracks/1"),
                "audio/mp4",
                Chaptered::M4b.bytes(),
            ),
            (
                format!("/api/v1/books/{m4b_book}/file"),
                "audio/mp4",
                Chaptered::M4b.bytes(),
            ),
        ] {
            let (status, headers, body) = call(&app, get(uri.clone())).await;
            assert_eq!(status, StatusCode::OK, "{uri}");
            assert_eq!(headers["content-type"], content_type, "{uri}");
            assert_eq!(body, contents, "{uri}");
        }
        let mut ranged = get(format!("/api/v1/books/{folder_book}/tracks/2"));
        ranged
            .headers_mut()
            .insert("range", "bytes=0-3".parse().unwrap());
        let (status, headers, body) = call(&app, ranged).await;
        assert_eq!(status, StatusCode::PARTIAL_CONTENT);
        assert_eq!(headers["content-type"], "audio/flac");
        assert_eq!(body, b"fLaC");
    }

    #[tokio::test]
    async fn a_track_that_is_not_there_answers_404_json() {
        let temp = TempDatabase::open();
        let files = TempDir::new();
        let path = |relative: &str| files.path().join(relative).to_string_lossy().into_owned();
        files.write("Dune/1.flac", Silence::Flac.bytes());
        let deleted = files.write("Dune/2.flac", Silence::Flac.bytes());
        files.write("A Quiet Sea.epub", b"not audio");
        let (folder, epub, gone) = (path("Dune"), path("A Quiet Sea.epub"), path("Gone"));
        let books = files.path().to_path_buf();
        let (folder_book, epub_book, gone_book) = temp
            .db
            .setup_new_transaction(move |conn| {
                let directory = insert_directory_row(conn, &books);
                Ok((
                    insert_book_file(conn, directory, "audio_folder", &folder),
                    insert_book_file(conn, directory, "epub", &epub),
                    insert_book_file(conn, directory, "audio_folder", &gone),
                ))
            })
            .unwrap();
        let member = logged_in(&temp, "bob", "member");
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));
        let not_found = (
            StatusCode::NOT_FOUND,
            serde_json::json!({ "error": "not_found" }),
        );
        let invalid = (
            StatusCode::BAD_REQUEST,
            serde_json::json!({ "error": "invalid_request" }),
        );

        let cases = [
            (format!("/api/v1/books/{folder_book}/tracks/0"), &not_found),
            (format!("/api/v1/books/{folder_book}/tracks/3"), &not_found),
            (format!("/api/v1/books/{epub_book}/tracks"), &not_found),
            (format!("/api/v1/books/{epub_book}/tracks/1"), &not_found),
            (format!("/api/v1/books/{gone_book}/tracks"), &not_found),
            (format!("/api/v1/books/{gone_book}/tracks/1"), &not_found),
            ("/api/v1/books/999/tracks".to_string(), &not_found),
            ("/api/v1/books/999/tracks/1".to_string(), &not_found),
            (format!("/api/v1/books/{folder_book}/tracks/abc"), &invalid),
            (format!("/api/v1/books/{folder_book}/tracks/-1"), &invalid),
        ];
        for (uri, (expected_status, expected_body)) in cases {
            let (status, _, body) = call(&app, authorized("GET", &uri, &member, None)).await;
            assert_eq!(status, *expected_status, "{uri}");
            assert_eq!(json(&body), *expected_body, "{uri}");
        }

        std::fs::remove_file(deleted).unwrap();
        let uri = format!("/api/v1/books/{folder_book}/tracks");
        let (status, _, body) = call(&app, authorized("GET", &uri, &member, None)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json(&body)["tracks"].as_array().unwrap().len(), 1);
        let uri = format!("/api/v1/books/{folder_book}/tracks/2");
        let (status, _, body) = call(&app, authorized("GET", &uri, &member, None)).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(json(&body), not_found.1);
    }

    #[tokio::test]
    async fn a_file_outside_where_the_server_serves_from_answers_404_json_on_every_route() {
        let temp = TempDatabase::open();
        let files = TempDir::new();
        let path = |relative: &str| files.path().join(relative).to_string_lossy().into_owned();
        files.write_cbz("books/Unplaced.cbz", &[("1.png", b"page")]);
        files.write_cbz("elsewhere/Secret.cbz", &[("1.png", b"secret page")]);
        files.write("elsewhere/secret.png", b"secret cover");
        // A cover name that climbs out of the cover folder into `files`.
        let climbing = format!(
            "../{}/elsewhere/secret.png",
            files.path().file_name().unwrap().to_string_lossy()
        );
        let (books, unplaced, outside) = (
            files.path().join("books"),
            path("books/Unplaced.cbz"),
            path("elsewhere/Secret.cbz"),
        );
        let (unplaced_book, outside_book) = temp
            .db
            .setup_new_transaction(move |conn| {
                let directory = insert_directory_row(conn, &books);
                let outside_book = insert_book_file(conn, directory, "cbz", &outside);
                conn.execute(
                    "UPDATE books SET cover_image = ?1 WHERE id = ?2",
                    rusqlite::params![climbing, outside_book],
                )
                .unwrap();
                Ok((insert_book_file(conn, None, "cbz", &unplaced), outside_book))
            })
            .unwrap();
        let member = logged_in(&temp, "bob", "member");
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));

        let mut uris = vec![format!("/api/v1/covers/book/{outside_book}")];
        for book in [unplaced_book, outside_book] {
            for route in ["file", "pages", "pages/1", "tracks", "tracks/1"] {
                uris.push(format!("/api/v1/books/{book}/{route}"));
            }
        }
        for uri in uris {
            let (status, _, body) = call(&app, authorized("GET", &uri, &member, None)).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{uri}");
            assert_eq!(
                json(&body),
                serde_json::json!({ "error": "not_found" }),
                "{uri}"
            );
        }
    }

    #[tokio::test]
    async fn a_body_that_cannot_be_read_answers_400_json() {
        let temp = TempDatabase::open();
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));
        let login = |content_type: Option<&str>, body: &str| {
            let mut request = Request::post("/api/v1/auth/login");
            if let Some(content_type) = content_type {
                request = request.header("content-type", content_type);
            }
            request.body(Body::from(body.to_string())).unwrap()
        };
        let json_type = Some("application/json");

        for (label, request) in [
            (
                "malformed JSON",
                login(json_type, r#"{"username_or_email":"#),
            ),
            ("an empty body", login(json_type, "")),
            (
                "a missing field",
                login(json_type, r#"{"username_or_email":"alice"}"#),
            ),
            (
                "a wrong field type",
                login(
                    json_type,
                    r#"{"username_or_email":"alice","password":123456,"device_name":"phone","platform":"ios"}"#,
                ),
            ),
            (
                "no content type",
                login(
                    None,
                    r#"{"username_or_email":"alice","password":"correct horse battery","device_name":"phone","platform":"ios"}"#,
                ),
            ),
        ] {
            let (status, _, body) = call(&app, request).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{label}");
            // Exactly the key: the parse error, which can quote the sent value, stays out.
            assert_eq!(
                json(&body),
                serde_json::json!({ "error": "invalid_request" }),
                "{label}"
            );
        }
    }

    #[tokio::test]
    async fn a_guarded_route_reads_its_body_only_after_the_session() {
        let temp = TempDatabase::open();
        let user = temp
            .db
            .setup_new_transaction(|conn| Ok(insert_user(conn, "alice")))
            .unwrap();
        add_session(
            &temp,
            user,
            "d1",
            "session-1",
            "refresh-1",
            unix_now() + 600,
        );
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));
        let broken_body = |token: Option<&str>| {
            let mut request = Request::post("/api/v1/account/totp/confirm")
                .header("content-type", "application/json");
            if let Some(token) = token {
                request = request.header("authorization", format!("Bearer {token}"));
            }
            request.body(Body::from(r#"{"code":"#)).unwrap()
        };

        let (status, _, _) = call(&app, broken_body(None)).await;
        assert_eq!(
            status,
            StatusCode::UNAUTHORIZED,
            "no session, no body reading"
        );

        let (status, _, body) = call(&app, broken_body(Some("session-1"))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(
            json(&body),
            serde_json::json!({ "error": "invalid_request" })
        );
    }

    #[tokio::test]
    async fn an_id_that_is_not_a_number_answers_400_json() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));

        for (method, uri) in [
            ("GET", "/api/v1/books/abc"),
            ("GET", "/api/v1/books/abc/file"),
            ("GET", "/api/v1/libraries/abc/series"),
            ("GET", "/api/v1/series/abc/books"),
            ("DELETE", "/api/v1/libraries/abc"),
            ("GET", "/api/v1/books/99999999999999999999"),
        ] {
            let (status, _, body) = call(&app, authorized(method, uri, &admin, None)).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{method} {uri}");
            assert_eq!(
                json(&body),
                serde_json::json!({ "error": "invalid_request" }),
                "{method} {uri}"
            );
        }
    }

    fn post_json(uri: &str, body: serde_json::Value) -> Request<Body> {
        Request::post(uri)
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap()
    }

    #[tokio::test]
    async fn a_reset_request_without_email_configured_answers_503() {
        let (status, body) = json_answer(post_json(
            "/api/v1/auth/password_reset",
            serde_json::json!({ "email": "alice@example.com" }),
        ))
        .await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(body, serde_json::json!({ "error": "email_not_configured" }));
    }

    #[tokio::test]
    async fn known_and_unknown_addresses_get_the_same_answer_and_only_one_mail_goes_out() {
        let temp = TempDatabase::open();
        temp.db
            .setup_new_transaction(|conn| Ok(insert_user(conn, "alice")))
            .unwrap();
        let (mailer, sent) = Mailer::capture();
        let app = set_up_routes().with_state(temp.state(mailer));

        let mut answers = Vec::new();
        for email in ["alice@example.com", "nobody@example.com"] {
            let response = app
                .clone()
                .oneshot(post_json(
                    "/api/v1/auth/password_reset",
                    serde_json::json!({ "email": email }),
                ))
                .await
                .unwrap();
            let status = response.status();
            let body = to_bytes(response.into_body(), 1024).await.unwrap();
            answers.push((status, body));
        }
        assert_eq!(answers[0].0, StatusCode::ACCEPTED);
        assert_eq!(answers[0], answers[1], "the two answers must be identical");

        // The mail goes out in a background task; give it up to two seconds.
        for _ in 0..200 {
            if !sent.lock().unwrap().is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let sent = sent.lock().unwrap();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].email, "alice@example.com");
    }

    #[tokio::test]
    async fn too_many_logins_answer_429_with_retry_after() {
        let temp = TempDatabase::open();
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));
        let wrong_login = || {
            post_json(
                "/api/v1/auth/login",
                serde_json::json!({
                    "username_or_email": "nobody",
                    "password": "wrong password 123",
                    "device_name": "phone",
                    "platform": "ios",
                }),
            )
        };
        for _ in 0..10 {
            let (status, _, _) = call(&app, wrong_login()).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED);
        }

        let (status, headers, body) = call(&app, wrong_login()).await;

        assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(
            json(&body),
            serde_json::json!({ "error": "too_many_attempts" })
        );
        let seconds: u64 = headers["retry-after"].to_str().unwrap().parse().unwrap();
        assert!(
            (890..=900).contains(&seconds),
            "about the 15-minute window: {seconds}"
        );
    }

    #[tokio::test]
    async fn a_reset_with_a_bad_code_answers_400_json() {
        let (status, body) = json_answer(post_json(
            "/api/v1/auth/password_reset/confirm",
            serde_json::json!({
                "email": "nobody@example.com",
                "code": "ABCD2345",
                "new_password": "new password 456",
                "new_password_repeat": "new password 456",
            }),
        ))
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(
            body,
            serde_json::json!({ "error": "invalid_or_expired_code" })
        );
    }

    fn unix_now() -> i64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64
    }

    fn add_session(
        temp: &TempDatabase,
        user_id: i64,
        device: &str,
        session_token: &str,
        refresh_token: &str,
        session_expires_at: i64,
    ) {
        let device = device.to_string();
        let session_hash = hash_token(session_token);
        let refresh_hash = hash_token(refresh_token);
        temp.db
            .setup_new_transaction(move |conn| {
                conn.execute(
                    "INSERT INTO sessions (user_id, device_id, device_name, platform, \
                     refresh_token_hashed, refresh_token_valid_until, session_token_hashed, \
                     session_token_valid_until, last_used_at) \
                     VALUES (?1, ?2, 'phone', 'ios', ?3, ?4, ?5, ?6, 0)",
                    rusqlite::params![
                        user_id,
                        device,
                        refresh_hash,
                        session_expires_at + 3600,
                        session_hash,
                        session_expires_at
                    ],
                )
                .unwrap();
                Ok(())
            })
            .unwrap();
    }

    async fn call(app: &Router, request: Request<Body>) -> (StatusCode, HeaderMap, Vec<u8>) {
        let response = app.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let headers = response.headers().clone();
        let body = to_bytes(response.into_body(), 4096).await.unwrap().to_vec();
        (status, headers, body)
    }

    /// `call` for an answer longer than its 4 KB, such as a whole language's texts.
    async fn call_long(app: &Router, request: Request<Body>) -> (StatusCode, Vec<u8>) {
        let response = app.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        (status, body.to_vec())
    }

    /// A request to a route behind `AuthSession` that answers 200 for any live session.
    fn guarded(authorization: Option<&str>) -> Request<Body> {
        let mut request = Request::get("/api/v1/account/totp");
        if let Some(value) = authorization {
            request = request.header("authorization", value);
        }
        request.body(Body::empty()).unwrap()
    }

    fn post_with_bearer(uri: &str, token: &str) -> Request<Body> {
        Request::post(uri)
            .header("authorization", format!("Bearer {token}"))
            .body(Body::empty())
            .unwrap()
    }

    #[tokio::test]
    async fn logging_in_over_http_returns_tokens_that_open_guarded_routes() {
        let temp = TempDatabase::open();
        let hash = hash_secret("correct horse battery".to_string())
            .await
            .unwrap();
        temp.db
            .setup_new_transaction(move |conn| {
                conn.execute(
                    "INSERT INTO users (username, password_hash, email, email_verified) \
                     VALUES ('alice', ?1, 'alice@example.com', 1)",
                    [hash],
                )
                .unwrap();
                Ok(())
            })
            .unwrap();
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));

        let (status, headers, body) = call(
            &app,
            post_json(
                "/api/v1/auth/login",
                serde_json::json!({
                    "username_or_email": "alice",
                    "password": "correct horse battery",
                    "device_name": "phone",
                    "platform": "ios",
                }),
            ),
        )
        .await;

        assert_eq!(status, StatusCode::OK);
        assert_eq!(headers.get("cache-control").unwrap(), "no-store");
        let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(body["status"], "ok");
        assert!(body["session_expires_at"].is_i64());
        assert!(body["refresh_token"].is_string());
        assert!(body["device_id"].is_string());

        let session_token = body["session_token"].as_str().unwrap();
        let (status, _, _) = call(&app, guarded(Some(&format!("Bearer {session_token}")))).await;
        assert_eq!(status, StatusCode::OK);
    }

    #[tokio::test]
    async fn a_guarded_route_accepts_only_a_live_bearer_session_token() {
        let temp = TempDatabase::open();
        let user = temp
            .db
            .setup_new_transaction(|conn| Ok(insert_user(conn, "alice")))
            .unwrap();
        add_session(
            &temp,
            user,
            "d1",
            "live-token",
            "live-refresh",
            unix_now() + 600,
        );
        add_session(
            &temp,
            user,
            "d2",
            "old-token",
            "old-refresh",
            unix_now() - 1,
        );
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));

        for accepted in ["Bearer live-token", "bearer live-token"] {
            let (status, _, _) = call(&app, guarded(Some(accepted))).await;
            assert_eq!(status, StatusCode::OK, "{accepted}");
        }

        let mut refusals = Vec::new();
        for refused in [
            None,
            Some("Basic live-token"),
            Some("Bearer "),
            Some("Bearer unknown"),
            Some("Bearer old-token"),
            Some("Bearer live-refresh"),
        ] {
            let (status, _, body) = call(&app, guarded(refused)).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "{refused:?}");
            refusals.push(body);
        }
        assert!(
            refusals.windows(2).all(|pair| pair[0] == pair[1]),
            "every refusal must look the same"
        );
    }

    #[tokio::test]
    async fn refresh_and_logout_over_http() {
        let temp = TempDatabase::open();
        let user = temp
            .db
            .setup_new_transaction(|conn| Ok(insert_user(conn, "alice")))
            .unwrap();
        add_session(
            &temp,
            user,
            "d1",
            "session-1",
            "refresh-1",
            unix_now() + 600,
        );
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));

        let (status, _, _) =
            call(&app, post_with_bearer("/api/v1/auth/refresh", "session-1")).await;
        assert_eq!(
            status,
            StatusCode::UNAUTHORIZED,
            "a session token is not a refresh token"
        );

        let (status, headers, body) =
            call(&app, post_with_bearer("/api/v1/auth/refresh", "refresh-1")).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(headers.get("cache-control").unwrap(), "no-store");
        let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
        let new_session = body["session_token"].as_str().unwrap().to_string();
        let new_refresh = body["refresh_token"].as_str().unwrap().to_string();
        assert_eq!(body["device_id"], "d1");

        let (status, _, _) = call(&app, guarded(Some(&format!("Bearer {new_session}")))).await;
        assert_eq!(status, StatusCode::OK);

        let (status, _, _) =
            call(&app, post_with_bearer("/api/v1/auth/logout", &new_refresh)).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        let (status, _, _) = call(&app, guarded(Some(&format!("Bearer {new_session}")))).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "logged out");

        let without_token = Request::post("/api/v1/auth/logout")
            .body(Body::empty())
            .unwrap();
        let (status, _, _) = call(&app, without_token).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
    }

    /// A sign-up body that carries the setup code; only the first account needs it.
    fn sign_up_body(username: &str, email: &str) -> serde_json::Value {
        serde_json::json!({
            "email": email,
            "username": username,
            "password": "correct horse battery",
            "password_repeat": "correct horse battery",
            "device_name": "phone",
            "platform": "ios",
            "setup_code": TEST_SETUP_CODE,
        })
    }

    fn json(body: &[u8]) -> serde_json::Value {
        serde_json::from_slice(body).unwrap()
    }

    /// Opens sign-up to everyone, as it was before invites.
    fn open_sign_up(temp: &TempDatabase) {
        temp.db
            .setup_new_transaction(|conn| Ok(db_sign_up_settings::set_open(conn, true)?))
            .unwrap();
    }

    #[tokio::test]
    async fn a_first_sign_up_without_the_setup_code_answers_403_json() {
        let mut body = sign_up_body("alice", "alice@example.com");
        body.as_object_mut().unwrap().remove("setup_code");

        let (status, body) = json_answer(post_json("/api/v1/auth/register", body)).await;

        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(body, serde_json::json!({ "error": "invalid_setup_code" }));
    }

    #[tokio::test]
    async fn a_sign_up_over_http_stores_its_language_and_refuses_one_not_offered() {
        let temp = TempDatabase::open();
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));
        let mut body = sign_up_body("alice", "alice@example.com");

        body["locale"] = serde_json::json!("fr");
        let (status, _, answer) =
            call(&app, post_json("/api/v1/auth/register", body.clone())).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(
            json(&answer),
            serde_json::json!({ "error": "invalid_locale" })
        );

        body["locale"] = serde_json::json!("de");
        let (status, _, answer) = call(&app, post_json("/api/v1/auth/register", body)).await;
        assert_eq!(status, StatusCode::OK);
        let token = json(&answer)["session_token"].as_str().unwrap().to_string();
        let (status, _, settings) = call(
            &app,
            authorized("GET", "/api/v1/account/settings", &token, None),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json(&settings), serde_json::json!({ "locale": "de" }));
    }

    #[tokio::test]
    async fn signing_up_and_verifying_over_http() {
        let temp = TempDatabase::open();
        let (mailer, sent) = Mailer::capture();
        let app = set_up_routes().with_state(temp.state(mailer));
        let register = |username: &str| {
            post_json(
                "/api/v1/auth/register",
                sign_up_body(username, &format!("{username}@example.com")),
            )
        };

        let (status, headers, body) = call(&app, register("alice")).await;
        assert_eq!(
            status,
            StatusCode::OK,
            "the first account is verified on the spot"
        );
        assert_eq!(headers.get("cache-control").unwrap(), "no-store");
        assert_eq!(json(&body)["status"], "ok");
        let alice = json(&body)["session_token"].as_str().unwrap().to_string();

        let (status, _, body) = call(&app, register("bob")).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(
            json(&body),
            serde_json::json!({ "error": "invite_required" })
        );
        let (_, _, invite) = call(&app, authorized("POST", "/api/v1/invites", &alice, None)).await;
        let mut invited = sign_up_body("bob", "bob@example.com");
        invited["invite_code"] = json(&invite)["code"].clone();
        let (status, _, body) = call(&app, post_json("/api/v1/auth/register", invited)).await;
        assert_eq!(status, StatusCode::ACCEPTED);
        assert_eq!(
            json(&body),
            serde_json::json!({ "verification_required": true })
        );
        let code = code_in(&sent.lock().unwrap()[0]);

        let (status, headers, body) = call(
            &app,
            post_json(
                "/api/v1/auth/verify_email",
                serde_json::json!({
                    "username_or_email": "bob",
                    "password": "correct horse battery",
                    "code": code,
                    "device_name": "phone",
                    "platform": "ios",
                }),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(headers.get("cache-control").unwrap(), "no-store");
        let session_token = json(&body)["session_token"].as_str().unwrap().to_string();
        let (status, _, _) = call(&app, guarded(Some(&format!("Bearer {session_token}")))).await;
        assert_eq!(status, StatusCode::OK);
    }

    #[tokio::test]
    async fn a_role_or_verified_flag_in_a_sign_up_body_is_ignored() {
        let temp = TempDatabase::open();
        temp.db
            .setup_new_transaction(|conn| Ok(insert_user(conn, "alice")))
            .unwrap();
        open_sign_up(&temp);
        let (mailer, _sent) = Mailer::capture();
        let app = set_up_routes().with_state(temp.state(mailer));
        let mut body = sign_up_body("bob", "bob@example.com");
        body["role"] = "admin".into();
        body["email_verified"] = true.into();

        let (status, _, _) = call(&app, post_json("/api/v1/auth/register", body)).await;

        assert_eq!(status, StatusCode::ACCEPTED);
        let stored: (String, bool) = temp
            .db
            .setup_new_transaction(|conn| {
                Ok(conn
                    .query_row(
                        "SELECT role, email_verified FROM users WHERE username = 'bob'",
                        [],
                        |row| Ok((row.get(0)?, row.get(1)?)),
                    )
                    .unwrap())
            })
            .unwrap();
        assert_eq!(stored, ("member".to_string(), false));
    }

    #[tokio::test]
    async fn sign_up_errors_answer_json() {
        let temp = TempDatabase::open();
        temp.db
            .setup_new_transaction(|conn| Ok(insert_user(conn, "alice")))
            .unwrap();
        open_sign_up(&temp);
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));

        let cases = [
            (
                sign_up_body("bob", "ALICE@example.com"),
                StatusCode::CONFLICT,
                "email_taken",
            ),
            (
                sign_up_body("Alice", "bob@example.com"),
                StatusCode::CONFLICT,
                "username_taken",
            ),
            (
                sign_up_body("bob", "bob@example.com\r\nDATA"),
                StatusCode::BAD_REQUEST,
                "invalid_email",
            ),
            (
                sign_up_body("bo", "bob@example.com"),
                StatusCode::BAD_REQUEST,
                "invalid_username",
            ),
        ];
        for (body, expected_status, expected_key) in cases {
            let (status, _, body) = call(&app, post_json("/api/v1/auth/register", body)).await;
            assert_eq!(status, expected_status, "{expected_key}");
            assert_eq!(json(&body), serde_json::json!({ "error": expected_key }));
        }
    }

    #[tokio::test]
    async fn a_resend_answers_the_same_for_every_name_and_mails_only_an_unverified_account() {
        let temp = TempDatabase::open();
        temp.db
            .setup_new_transaction(|conn| Ok(insert_user(conn, "bob")))
            .unwrap();
        let (mailer, sent) = Mailer::capture();
        let app = set_up_routes().with_state(temp.state(mailer));

        let mut answers = Vec::new();
        for name in ["bob", "nobody"] {
            let (status, _, body) = call(
                &app,
                post_json(
                    "/api/v1/auth/verify_email/resend",
                    serde_json::json!({ "username_or_email": name }),
                ),
            )
            .await;
            answers.push((status, body));
        }
        assert_eq!(answers[0].0, StatusCode::ACCEPTED);
        assert_eq!(answers[0], answers[1], "the two answers must be identical");

        // The mail goes out in a background task; give it up to two seconds.
        for _ in 0..200 {
            if !sent.lock().unwrap().is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let sent = sent.lock().unwrap();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].email, "bob@example.com");
    }

    /// A request with `Authorization: Bearer <token>` and, if given, a JSON body.
    fn authorized(
        method: &str,
        uri: &str,
        token: &str,
        body: Option<serde_json::Value>,
    ) -> Request<Body> {
        let request = Request::builder()
            .method(method)
            .uri(uri)
            .header("authorization", format!("Bearer {token}"));
        match body {
            Some(body) => request
                .header("content-type", "application/json")
                .body(Body::from(body.to_string())),
            None => request.body(Body::empty()),
        }
        .unwrap()
    }

    /// Every route except `/health`, `GET /api/v1/server`, the public `/api/v1/auth/…` routes and
    /// the catalog's reads (`GET /api/v1/locales`, `GET /api/v1/locales/{code}/translations`). A
    /// route added to the table belongs here too, so this test proves it can't be reached without
    /// a login.
    const GUARDED_ROUTES: &[(&str, &str)] = &[
        ("GET", "/api/v1/libraries"),
        ("POST", "/api/v1/libraries"),
        ("PATCH", "/api/v1/libraries/1"),
        ("DELETE", "/api/v1/libraries/1"),
        ("GET", "/api/v1/libraries/1/series"),
        ("PUT", "/api/v1/libraries/1/series/1"),
        ("DELETE", "/api/v1/libraries/1/series/1"),
        ("PUT", "/api/v1/libraries/1/cover"),
        ("DELETE", "/api/v1/libraries/1/cover"),
        ("PUT", "/api/v1/libraries/1/reading_mode"),
        ("DELETE", "/api/v1/libraries/1/reading_mode"),
        ("POST", "/api/v1/libraries/1/metadata/scan"),
        ("POST", "/api/v1/libraries/1/metadata/rematch"),
        ("GET", "/api/v1/series"),
        ("PATCH", "/api/v1/series/1"),
        ("DELETE", "/api/v1/series/1"),
        ("GET", "/api/v1/series/1/books"),
        ("GET", "/api/v1/series/1/current_book"),
        ("POST", "/api/v1/series/1/merges"),
        ("PUT", "/api/v1/series/1/cover"),
        ("DELETE", "/api/v1/series/1/cover"),
        ("PUT", "/api/v1/series/1/reading_mode"),
        ("GET", "/api/v1/series/planned"),
        ("PUT", "/api/v1/series/1/planned"),
        ("DELETE", "/api/v1/series/1/planned"),
        ("PUT", "/api/v1/series/1/my_score"),
        ("DELETE", "/api/v1/series/1/my_score"),
        ("GET", "/api/v1/series/1/metadata/candidates"),
        ("PUT", "/api/v1/series/1/metadata_source"),
        ("GET", "/api/v1/books/started"),
        ("GET", "/api/v1/books/1"),
        ("PATCH", "/api/v1/books/1"),
        ("GET", "/api/v1/books/1/next"),
        ("GET", "/api/v1/books/1/file"),
        ("GET", "/api/v1/books/1/pages"),
        ("GET", "/api/v1/books/1/pages/1"),
        ("GET", "/api/v1/books/1/tracks"),
        ("GET", "/api/v1/books/1/tracks/1"),
        ("GET", "/api/v1/books/1/progress"),
        ("PATCH", "/api/v1/books/1/progress"),
        ("GET", "/api/v1/books/1/chapters"),
        ("POST", "/api/v1/books/1/chapters"),
        ("PATCH", "/api/v1/chapters/1"),
        ("DELETE", "/api/v1/chapters/1"),
        ("GET", "/api/v1/series/1/checkpoints"),
        ("POST", "/api/v1/books/1/checkpoints"),
        ("PATCH", "/api/v1/checkpoints/1"),
        ("DELETE", "/api/v1/checkpoints/1"),
        ("GET", "/api/v1/covers/book/1"),
        ("POST", "/api/v1/scan"),
        ("GET", "/api/v1/scan/status"),
        ("GET", "/api/v1/directories"),
        ("POST", "/api/v1/directories"),
        ("DELETE", "/api/v1/directories/1"),
        ("POST", "/api/v1/directories/1/scan"),
        ("GET", "/api/v1/directories/1/folders"),
        ("POST", "/api/v1/directories/1/upload_previews"),
        (
            "PUT",
            "/api/v1/directories/1/files/Berserk/Berserk%20v01.cbz",
        ),
        ("POST", "/api/v1/metadata/scan"),
        ("GET", "/api/v1/metadata/scan/status"),
        ("GET", "/api/v1/metadata/providers"),
        ("GET", "/api/v1/metadata/contact"),
        ("PUT", "/api/v1/metadata/contact"),
        ("DELETE", "/api/v1/metadata/contact"),
        ("PUT", "/api/v1/metadata/providers/metron/key"),
        ("DELETE", "/api/v1/metadata/providers/metron/key"),
        ("GET", "/api/v1/email/settings"),
        ("PUT", "/api/v1/email/settings"),
        ("DELETE", "/api/v1/email/settings"),
        ("POST", "/api/v1/email/test_mails"),
        ("GET", "/api/v1/search"),
        ("GET", "/api/v1/account"),
        ("PUT", "/api/v1/account/password"),
        ("GET", "/api/v1/account/sessions"),
        ("DELETE", "/api/v1/account/sessions/1"),
        ("PUT", "/api/v1/account/username"),
        ("PUT", "/api/v1/account/email"),
        ("POST", "/api/v1/account/email/confirm"),
        ("GET", "/api/v1/account/settings"),
        ("PUT", "/api/v1/account/settings"),
        ("GET", "/api/v1/account/totp"),
        ("POST", "/api/v1/account/totp"),
        ("POST", "/api/v1/account/totp/confirm"),
        ("POST", "/api/v1/account/totp/disable"),
        ("POST", "/api/v1/account/totp/recovery_codes"),
        ("GET", "/api/v1/users"),
        ("PATCH", "/api/v1/users/1"),
        ("DELETE", "/api/v1/users/1"),
        ("PUT", "/api/v1/users/1/disabled"),
        ("DELETE", "/api/v1/users/1/disabled"),
        ("POST", "/api/v1/users/1/password_reset_code"),
        ("DELETE", "/api/v1/users/1/two_factor"),
        ("GET", "/api/v1/invites"),
        ("POST", "/api/v1/invites"),
        ("DELETE", "/api/v1/invites/1"),
        ("GET", "/api/v1/settings/sign_up"),
        ("PUT", "/api/v1/settings/sign_up"),
        ("POST", "/api/v1/locales"),
        ("GET", "/api/v1/locales/managed"),
        ("PATCH", "/api/v1/locales/de"),
        ("GET", "/api/v1/locales/de/texts"),
        ("PUT", "/api/v1/locales/de/texts/browse/title"),
        ("DELETE", "/api/v1/locales/de/texts/browse/title"),
        ("POST", "/api/v1/watch_rooms"),
        ("GET", "/api/v1/watch_rooms/1"),
        ("GET", "/api/v1/watch_rooms/1/events"),
        ("POST", "/api/v1/watch_rooms/1/commands"),
        ("DELETE", "/api/v1/watch_rooms/1/my_membership"),
        ("POST", "/api/v1/watch_room_memberships"),
    ];

    #[tokio::test]
    async fn the_catalog_needs_no_session_and_ignores_a_dead_one() {
        let temp = TempDatabase::open();
        temp.db
            .setup_new_transaction(|conn| {
                insert_texts(
                    conn,
                    "frontend",
                    "test",
                    "title",
                    &[("en", "Title"), ("de", "Titel")],
                );
                Ok(())
            })
            .unwrap();
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));

        for token in [None, Some("not-a-session")] {
            let request = |uri: &str| match token {
                Some(token) => authorized("GET", uri, token, None),
                None => bare("GET", uri),
            };

            let (status, _, body) = call(&app, request("/api/v1/locales")).await;
            assert_eq!(status, StatusCode::OK, "{token:?}");
            assert_eq!(
                json(&body),
                serde_json::json!([
                    {"code": "en", "display_name": "English", "icon": null, "is_default": true},
                    {"code": "de", "display_name": "Deutsch", "icon": null, "is_default": false},
                ])
            );

            let uri = "/api/v1/locales/de/translations?sections=test";
            let (status, _, body) = call(&app, request(uri)).await;
            assert_eq!(status, StatusCode::OK, "{token:?}");
            assert_eq!(
                json(&body),
                serde_json::json!({ "test": { "title": "Titel" } })
            );
        }
    }

    #[tokio::test]
    async fn a_language_the_server_doesnt_offer_answers_404_json() {
        let temp = TempDatabase::open();
        temp.db
            .setup_new_transaction(|conn| {
                conn.execute("UPDATE locales SET enabled = FALSE WHERE code = 'de'", [])
                    .unwrap();
                Ok(())
            })
            .unwrap();
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));

        for uri in [
            "/api/v1/locales/fr/translations",
            "/api/v1/locales/de/translations",
        ] {
            let (status, _, body) = call(&app, bare("GET", uri)).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{uri}");
            assert_eq!(
                json(&body),
                serde_json::json!({ "error": "not_found" }),
                "{uri}"
            );
        }
    }

    #[tokio::test]
    async fn a_catalog_query_the_server_cant_read_answers_400_json() {
        let (status, body) = json_answer(bare(
            "GET",
            "/api/v1/locales/en/translations?sections=errors&sections=email",
        ))
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(body, serde_json::json!({ "error": "invalid_request" }));
    }

    fn catalog_request(uri: &str, if_none_match: Option<&str>) -> Request<Body> {
        let mut request = Request::get(uri);
        if let Some(tags) = if_none_match {
            request = request.header("if-none-match", tags);
        }
        request.body(Body::empty()).unwrap()
    }

    async fn etag_of_answer(app: &Router, uri: &str) -> String {
        let (status, headers, _) = call(app, catalog_request(uri, None)).await;
        assert_eq!(status, StatusCode::OK, "{uri}");
        headers["etag"].to_str().unwrap().to_string()
    }

    /// Several keys in two namespaces, so a map that iterated in a random order would show up as
    /// a changing ETag; `test.untranslated` has no German text.
    fn add_catalog_fixture(temp: &TempDatabase) {
        temp.db
            .setup_new_transaction(|conn| {
                for name in ["title", "subtitle", "body", "footer"] {
                    let german = format!("{name} auf Deutsch");
                    insert_texts(
                        conn,
                        "frontend",
                        "test",
                        name,
                        &[("en", name), ("de", german.as_str())],
                    );
                }
                insert_texts(
                    conn,
                    "frontend",
                    "test",
                    "untranslated",
                    &[("en", "Only English")],
                );
                insert_texts(conn, "frontend", "other", "a", &[("en", "A")]);
                Ok(())
            })
            .unwrap();
    }

    #[tokio::test]
    async fn the_catalog_answers_304_to_an_app_that_has_its_etag() {
        let temp = TempDatabase::open();
        add_catalog_fixture(&temp);
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));
        let uri = "/api/v1/locales/de/translations?sections=test,other";

        let (status, headers, body) = call(&app, catalog_request(uri, None)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(headers["content-type"], "application/json");
        assert_eq!(headers["cache-control"], "no-cache");
        assert_eq!(json(&body)["test"]["title"], "title auf Deutsch");
        let etag = headers["etag"].to_str().unwrap().to_string();
        assert_eq!(
            etag_of_answer(&app, uri).await,
            etag,
            "the same texts give the same ETag"
        );

        let weak = format!("W/{etag}");
        let listed = format!("\"stale\", {etag}");
        for tags in [etag.as_str(), weak.as_str(), listed.as_str(), "*"] {
            let (status, headers, body) = call(&app, catalog_request(uri, Some(tags))).await;
            assert_eq!(status, StatusCode::NOT_MODIFIED, "{tags}");
            assert_eq!(headers["etag"], etag.as_str(), "{tags}");
            assert_eq!(headers["cache-control"], "no-cache", "{tags}");
            assert!(body.is_empty(), "{tags}");
        }

        let (status, _, body) = call(&app, catalog_request(uri, Some("\"stale\""))).await;
        assert_eq!(status, StatusCode::OK, "another tag gets the texts");
        assert_eq!(json(&body)["other"]["a"], "A");
    }

    #[tokio::test]
    async fn the_etag_changes_exactly_when_the_answer_does() {
        let temp = TempDatabase::open();
        add_catalog_fixture(&temp);
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));
        let change = |sql: &str| {
            temp.db
                .setup_new_transaction(|conn| {
                    conn.execute(sql, []).unwrap();
                    Ok(())
                })
                .unwrap();
        };
        let german = "/api/v1/locales/de/translations?sections=test";

        let first = etag_of_answer(&app, german).await;
        change("UPDATE translations SET value = 'Changed' WHERE value = 'Only English'");
        let after_english_edit = etag_of_answer(&app, german).await;
        assert_ne!(
            after_english_edit, first,
            "German shows this English text as its fallback"
        );

        change("UPDATE translations SET value = 'Neu' WHERE value = 'title auf Deutsch'");
        assert_ne!(etag_of_answer(&app, german).await, after_english_edit);
        change("UPDATE translations SET value = 'title auf Deutsch' WHERE value = 'Neu'");
        assert_eq!(
            etag_of_answer(&app, german).await,
            after_english_edit,
            "the same texts again give the same ETag again"
        );

        let both = "/api/v1/locales/de/translations?sections=test,other";
        assert_ne!(
            etag_of_answer(&app, both).await,
            etag_of_answer(&app, german).await,
            "another selection is another answer"
        );
    }

    #[tokio::test]
    async fn only_an_admin_manages_languages_and_their_texts() {
        let temp = TempDatabase::open();
        let member = logged_in(&temp, "bob", "member");
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));
        let text = serde_json::json!({ "text": "Verfasser" });

        for (method, uri, body) in [
            (
                "POST",
                "/api/v1/locales",
                Some(serde_json::json!({ "code": "pl", "display_name": "Polski" })),
            ),
            ("GET", "/api/v1/locales/managed", None),
            (
                "PATCH",
                "/api/v1/locales/de",
                Some(serde_json::json!({ "enabled": false })),
            ),
            ("GET", "/api/v1/locales/de/texts", None),
            ("PUT", "/api/v1/locales/de/texts/browse/author", Some(text)),
            ("DELETE", "/api/v1/locales/de/texts/browse/author", None),
        ] {
            let (status, _, answer) = call(&app, authorized(method, uri, &member, body)).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{method} {uri}");
            assert_eq!(json(&answer), serde_json::json!({ "error": "forbidden" }));
        }
        let (_, _, answer) = call(&app, bare("GET", "/api/v1/locales")).await;
        let codes: Vec<String> = json(&answer)
            .as_array()
            .unwrap()
            .iter()
            .map(|locale| locale["code"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(
            codes,
            ["en", "de"],
            "no language added, German still offered"
        );
        let (_, answer) = call_long(&app, bare("GET", "/api/v1/locales/de/translations")).await;
        assert_eq!(json(&answer)["browse"]["author"], "Autor");
    }

    #[tokio::test]
    async fn an_admin_adds_a_language_translates_it_and_offers_it() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));
        let send = |method: &'static str, uri: &'static str, body: Option<serde_json::Value>| {
            call(&app, authorized(method, uri, &admin, body))
        };

        let (status, _, answer) = send(
            "POST",
            "/api/v1/locales",
            Some(serde_json::json!({ "code": "pl", "display_name": "Polski", "icon": "🇵🇱" })),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let total = json(&answer)["total"].clone();
        assert!(total.as_i64().unwrap() > 100, "{total}");
        assert_eq!(
            json(&answer),
            serde_json::json!({
                "code": "pl",
                "display_name": "Polski",
                "icon": "🇵🇱",
                "is_default": false,
                "enabled": false,
                "sort_order": 3,
                "translated": 0,
                "total": total,
            })
        );
        let (status, _, answer) = send(
            "POST",
            "/api/v1/locales",
            Some(serde_json::json!({ "code": "pl", "display_name": "Polski" })),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(
            json(&answer),
            serde_json::json!({ "error": "language_taken" })
        );

        let (status, _, answer) = send(
            "PUT",
            "/api/v1/locales/pl/texts/browse/book_count.few",
            Some(serde_json::json!({ "text": "{count} książki" })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            json(&answer),
            serde_json::json!({
                "namespace": "browse",
                "name": "book_count.few",
                "english": null,
                "hint": null,
                "text": "{count} książki",
            })
        );
        let (status, _, answer) = send(
            "PUT",
            "/api/v1/locales/pl/texts/browse/author",
            Some(serde_json::json!({ "text": "Autor" })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json(&answer)["text"], "Autor");

        let (status, _, answer) = send(
            "PATCH",
            "/api/v1/locales/pl",
            Some(serde_json::json!({ "enabled": true, "icon": null })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json(&answer)["enabled"], true);
        assert_eq!(json(&answer)["icon"], serde_json::Value::Null);
        assert_eq!(json(&answer)["display_name"], "Polski");
        assert_eq!(
            json(&answer)["translated"],
            1,
            "the author; few has no English"
        );

        let (_, _, answer) = call(&app, bare("GET", "/api/v1/locales")).await;
        assert_eq!(json(&answer)[2]["code"], "pl");
        let (_, answer) = call_long(&app, bare("GET", "/api/v1/locales/pl/translations")).await;
        assert_eq!(json(&answer)["browse"]["book_count.few"], "{count} książki");
        assert_eq!(json(&answer)["browse"]["author"], "Autor");
        assert_eq!(json(&answer)["browse"]["book_count.other"], "{count} books");

        let (status, _, answer) = send("GET", "/api/v1/locales/managed", None).await;
        assert_eq!(status, StatusCode::OK);
        let codes: Vec<String> = json(&answer)
            .as_array()
            .unwrap()
            .iter()
            .map(|locale| locale["code"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(codes, ["en", "de", "pl"]);

        let (status, answer) = call_long(
            &app,
            authorized("GET", "/api/v1/locales/pl/texts", &admin, None),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let few = json(&answer)
            .as_array()
            .unwrap()
            .iter()
            .find(|text| text["name"] == "book_count.few")
            .cloned()
            .unwrap();
        assert_eq!(few["text"], "{count} książki");

        let (status, _, answer) = send(
            "DELETE",
            "/api/v1/locales/pl/texts/browse/book_count.few",
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json(&answer)["text"], serde_json::Value::Null);
        let (status, _, answer) =
            send("DELETE", "/api/v1/locales/de/texts/browse/author", None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json(&answer)["text"], "Autor", "German's shipped text");
    }

    #[tokio::test]
    async fn the_editor_s_refusals_answer_their_own_status_and_key() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));
        let text = |text: &str| Some(serde_json::json!({ "text": text }));

        for (method, uri, body, status, key) in [
            (
                "POST",
                "/api/v1/locales",
                Some(serde_json::json!({ "code": "Polish", "display_name": "Polski" })),
                StatusCode::BAD_REQUEST,
                "invalid_language_code",
            ),
            (
                "POST",
                "/api/v1/locales",
                Some(serde_json::json!({ "code": "pl", "display_name": " " })),
                StatusCode::BAD_REQUEST,
                "invalid_name",
            ),
            (
                "POST",
                "/api/v1/locales",
                Some(serde_json::json!({ "code": "pl", "display_name": "Polski", "icon": "" })),
                StatusCode::BAD_REQUEST,
                "invalid_icon",
            ),
            (
                "PATCH",
                "/api/v1/locales/en",
                Some(serde_json::json!({ "enabled": false })),
                StatusCode::CONFLICT,
                "default_language_disabled",
            ),
            (
                "PATCH",
                "/api/v1/locales/de",
                Some(serde_json::json!({ "is_default": false })),
                StatusCode::BAD_REQUEST,
                "invalid_request",
            ),
            (
                "PATCH",
                "/api/v1/locales/de",
                Some(serde_json::json!({ "icon": 5 })),
                StatusCode::BAD_REQUEST,
                "invalid_request",
            ),
            (
                "PATCH",
                "/api/v1/locales/pl",
                Some(serde_json::json!({ "enabled": true })),
                StatusCode::NOT_FOUND,
                "not_found",
            ),
            (
                "GET",
                "/api/v1/locales/pl/texts",
                None,
                StatusCode::NOT_FOUND,
                "not_found",
            ),
            (
                "PUT",
                "/api/v1/locales/en/texts/browse/author",
                text("Writer"),
                StatusCode::CONFLICT,
                "source_language_read_only",
            ),
            (
                "PUT",
                "/api/v1/locales/de/texts/browse/book_count.one",
                text("ein Buch"),
                StatusCode::BAD_REQUEST,
                "placeholder_mismatch",
            ),
            (
                "PUT",
                "/api/v1/locales/de/texts/browse/nope",
                text("Nein"),
                StatusCode::NOT_FOUND,
                "not_found",
            ),
            (
                "DELETE",
                "/api/v1/locales/de/texts/browse/nope",
                None,
                StatusCode::NOT_FOUND,
                "not_found",
            ),
            (
                "PUT",
                "/api/v1/locales/de/texts/browse/author",
                text(" "),
                StatusCode::BAD_REQUEST,
                "invalid_request",
            ),
            (
                "PUT",
                "/api/v1/locales/de/texts/browse",
                text("Autor"),
                StatusCode::NOT_FOUND,
                "not_found",
            ),
        ] {
            let (answered, _, answer) = call(&app, authorized(method, uri, &admin, body)).await;
            assert_eq!(answered, status, "{method} {uri}");
            assert_eq!(
                json(&answer),
                serde_json::json!({ "error": key }),
                "{method} {uri}"
            );
        }
    }

    #[tokio::test]
    async fn every_route_but_health_and_auth_needs_a_session() {
        let temp = TempDatabase::open();
        let user = temp
            .db
            .setup_new_transaction(|conn| Ok(insert_user(conn, "alice")))
            .unwrap();
        add_session(
            &temp,
            user,
            "d1",
            "expired",
            "expired-refresh",
            unix_now() - 1,
        );
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));

        for &(method, uri) in GUARDED_ROUTES {
            for token in [None, Some("expired")] {
                let request = match token {
                    Some(token) => authorized(method, uri, token, None),
                    None => bare(method, uri),
                };
                let (status, _, body) = call(&app, request).await;
                assert_eq!(status, StatusCode::UNAUTHORIZED, "{method} {uri} {token:?}");
                assert_eq!(
                    json(&body),
                    serde_json::json!({ "error": "unauthorized" }),
                    "{method} {uri}"
                );
            }
        }
    }

    /// A book of `format` with `page_count` pages, with plain SQL; answers its id.
    fn measured_book(
        temp: &TempDatabase,
        file_path: &str,
        format: &str,
        pages: Option<i64>,
    ) -> i64 {
        temp.db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "INSERT INTO books (title, author, format, language, tags, file_path, \
                     page_count) VALUES ('Scan', 'Unknown Author', ?1, 'Unknown', '', ?2, ?3)",
                    rusqlite::params![format, file_path, pages],
                )
                .unwrap();
                Ok(conn.last_insert_rowid())
            })
            .unwrap()
    }

    #[tokio::test]
    async fn an_admin_adds_changes_and_removes_a_books_chapters_and_every_user_reads_them() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let member = logged_in(&temp, "bob", "member");
        let scan = measured_book(&temp, "/books/scan.pdf", "pdf", Some(20));
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));
        let chapters = format!("/api/v1/books/{scan}/chapters");

        let (status, _, body) = call(
            &app,
            authorized(
                "POST",
                &chapters,
                &admin,
                Some(serde_json::json!({ "name": "  Prologue ", "page": 0 })),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let prologue = json(&body)["id"].as_i64().unwrap();
        assert_eq!(
            json(&body),
            serde_json::json!({ "id": prologue, "book_id": scan, "name": "Prologue", "page": 0 })
        );
        let (_, _, body) = call(
            &app,
            authorized(
                "POST",
                &chapters,
                &admin,
                Some(serde_json::json!({ "name": "Chapter 1", "page": 4 })),
            ),
        )
        .await;
        let first = json(&body)["id"].as_i64().unwrap();

        let (status, _, body) = call(&app, authorized("GET", &chapters, &member, None)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            json(&body),
            serde_json::json!([
                { "id": prologue, "book_id": scan, "name": "Prologue", "page": 0 },
                { "id": first, "book_id": scan, "name": "Chapter 1", "page": 4 },
            ])
        );

        let (status, _, body) = call(
            &app,
            authorized(
                "PATCH",
                &format!("/api/v1/chapters/{first}"),
                &admin,
                Some(serde_json::json!({ "page": 19 })),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            json(&body),
            serde_json::json!({ "id": first, "book_id": scan, "name": "Chapter 1", "page": 19 })
        );

        let (status, _, body) = call(
            &app,
            authorized(
                "DELETE",
                &format!("/api/v1/chapters/{prologue}"),
                &admin,
                None,
            ),
        )
        .await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert!(body.is_empty());
        let (_, _, body) = call(&app, authorized("GET", &chapters, &member, None)).await;
        assert_eq!(
            json(&body),
            serde_json::json!([{ "id": first, "book_id": scan, "name": "Chapter 1", "page": 19 }])
        );
    }

    #[tokio::test]
    async fn an_admin_marks_a_series_arcs_and_every_user_reads_them_as_its_timeline() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let member = logged_in(&temp, "bob", "member");
        let first = measured_book(&temp, "/books/b1.cbz", "cbz", Some(200));
        let second = measured_book(&temp, "/books/b2.epub", "epub", None);
        let series = temp
            .db
            .setup_new_transaction(|conn| {
                conn.execute("INSERT INTO series (name) VALUES ('Berserk')", [])
                    .unwrap();
                let series = conn.last_insert_rowid();
                for (book, volume) in [(first, 1), (second, 2)] {
                    conn.execute(
                        "UPDATE books SET series = ?1, volume_number = ?2 WHERE id = ?3",
                        rusqlite::params![series, volume, book],
                    )
                    .unwrap();
                }
                Ok(series)
            })
            .unwrap();
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));
        let add = |book: i64, body: serde_json::Value| {
            authorized(
                "POST",
                &format!("/api/v1/books/{book}/checkpoints"),
                &admin,
                Some(body),
            )
        };

        let (status, _, body) = call(
            &app,
            add(
                second,
                serde_json::json!({ "name": "Golden Age", "position": 40, "total": 400 }),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let arc = json(&body)["id"].as_i64().unwrap();
        assert_eq!(
            json(&body),
            serde_json::json!({
                "id": arc, "book_id": second, "position": 40, "total": 400,
                "name": "Golden Age", "description": null, "parent_id": null,
            })
        );
        let (status, _, body) = call(
            &app,
            add(
                first,
                serde_json::json!({
                    "name": "Prologue", "description": "Before the Hawks",
                    "position": 3, "parent_id": arc,
                }),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let sub_arc = json(&body)["id"].as_i64().unwrap();
        for (book, body, key) in [
            (
                second,
                serde_json::json!({ "name": "Eclipse", "position": 40 }),
                "invalid_checkpoint_position",
            ),
            (
                first,
                serde_json::json!({ "name": "Eclipse", "position": 3, "parent_id": sub_arc }),
                "invalid_checkpoint_parent",
            ),
            (
                first,
                serde_json::json!({ "name": "Eclipse", "position": 3, "description": "a".repeat(301) }),
                "invalid_checkpoint_description",
            ),
        ] {
            let (status, _, answer) = call(&app, add(book, body)).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{key}");
            assert_eq!(json(&answer), serde_json::json!({ "error": key }));
        }

        let timeline = format!("/api/v1/series/{series}/checkpoints");
        let (status, _, body) = call(&app, authorized("GET", &timeline, &member, None)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            json(&body)
                .as_array()
                .unwrap()
                .iter()
                .map(|checkpoint| (checkpoint["id"].as_i64(), checkpoint["parent_id"].as_i64()))
                .collect::<Vec<_>>(),
            [(Some(sub_arc), Some(arc)), (Some(arc), None)],
            "volume 1's sub-arc first: the series' order, not the arcs'"
        );
        let checkpoint = format!("/api/v1/checkpoints/{sub_arc}");
        let mine = serde_json::json!({ "name": "Mine", "position": 0 });
        for (method, uri, body) in [
            (
                "POST",
                format!("/api/v1/books/{first}/checkpoints"),
                Some(mine.clone()),
            ),
            ("PATCH", checkpoint.clone(), Some(mine)),
            ("DELETE", checkpoint.clone(), None),
        ] {
            let (status, _, _) = call(&app, authorized(method, &uri, &member, body)).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "a member's {method}");
        }

        let (status, _, body) = call(
            &app,
            authorized(
                "PATCH",
                &checkpoint,
                &admin,
                Some(
                    serde_json::json!({ "description": null, "parent_id": null, "position": 150 }),
                ),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            json(&body),
            serde_json::json!({
                "id": sub_arc, "book_id": first, "position": 150, "total": null,
                "name": "Prologue", "description": null, "parent_id": null,
            })
        );
        let (status, _, _) = call(
            &app,
            authorized(
                "PATCH",
                &checkpoint,
                &admin,
                Some(serde_json::json!({ "parent_id": arc })),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK);

        let (status, _, body) = call(
            &app,
            authorized(
                "DELETE",
                &format!("/api/v1/checkpoints/{arc}"),
                &admin,
                None,
            ),
        )
        .await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert!(body.is_empty());
        let (_, _, body) = call(&app, authorized("GET", &timeline, &member, None)).await;
        assert_eq!(
            json(&body),
            serde_json::json!([]),
            "the arc took its sub-arc along"
        );
        let (status, _, _) = call(
            &app,
            authorized("GET", "/api/v1/series/999/checkpoints", &member, None),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn a_member_reads_a_books_chapters_but_adds_changes_and_removes_none() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let member = logged_in(&temp, "bob", "member");
        let scan = measured_book(&temp, "/books/scan.pdf", "pdf", Some(20));
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));
        let chapters = format!("/api/v1/books/{scan}/chapters");
        let (_, _, body) = call(
            &app,
            authorized(
                "POST",
                &chapters,
                &admin,
                Some(serde_json::json!({ "name": "Prologue", "page": 0 })),
            ),
        )
        .await;
        let prologue = json(&body)["id"].as_i64().unwrap();
        let chapter = format!("/api/v1/chapters/{prologue}");

        for (method, uri, body) in [
            (
                "POST",
                chapters.as_str(),
                Some(serde_json::json!({ "name": "Mine", "page": 1 })),
            ),
            (
                "PATCH",
                chapter.as_str(),
                Some(serde_json::json!({ "name": "Mine" })),
            ),
            ("DELETE", chapter.as_str(), None),
        ] {
            let (status, _, answer) = call(&app, authorized(method, uri, &member, body)).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{method} {uri}");
            assert_eq!(json(&answer), serde_json::json!({ "error": "forbidden" }));
        }

        let (status, _, body) = call(&app, authorized("GET", &chapters, &member, None)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            json(&body),
            serde_json::json!([{ "id": prologue, "book_id": scan, "name": "Prologue", "page": 0 }]),
            "unchanged"
        );
    }

    #[tokio::test]
    async fn a_chapter_without_a_fitting_name_or_page_answers_400_and_one_of_nothing_404() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let scan = measured_book(&temp, "/books/scan.pdf", "pdf", Some(20));
        let flowing = measured_book(&temp, "/books/novel.epub", "epub", None);
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));
        let chapters = format!("/api/v1/books/{scan}/chapters");
        let (_, _, body) = call(
            &app,
            authorized(
                "POST",
                &chapters,
                &admin,
                Some(serde_json::json!({ "name": "Prologue", "page": 19 })),
            ),
        )
        .await;
        let chapter = format!("/api/v1/chapters/{}", json(&body)["id"]);
        let flowing_chapters = format!("/api/v1/books/{flowing}/chapters");
        let long_name = "a".repeat(201);

        for (method, uri, body, key) in [
            (
                "POST",
                chapters.as_str(),
                serde_json::json!({ "name": " ", "page": 0 }),
                "invalid_name",
            ),
            (
                "POST",
                chapters.as_str(),
                serde_json::json!({ "name": long_name, "page": 0 }),
                "invalid_name",
            ),
            (
                "POST",
                chapters.as_str(),
                serde_json::json!({ "name": "Past the end", "page": 20 }),
                "invalid_chapter_page",
            ),
            (
                "POST",
                chapters.as_str(),
                serde_json::json!({ "name": "Before the start", "page": -1 }),
                "invalid_chapter_page",
            ),
            (
                "POST",
                flowing_chapters.as_str(),
                serde_json::json!({ "name": "Flowing", "page": 0 }),
                "invalid_chapter_page",
            ),
            (
                "POST",
                chapters.as_str(),
                serde_json::json!({ "name": "No page" }),
                "invalid_request",
            ),
            (
                "POST",
                chapters.as_str(),
                serde_json::json!({ "name": "Half a page", "page": 2.5 }),
                "invalid_request",
            ),
            (
                "PATCH",
                chapter.as_str(),
                serde_json::json!({}),
                "invalid_request",
            ),
            (
                "PATCH",
                chapter.as_str(),
                serde_json::json!({ "page": 20 }),
                "invalid_chapter_page",
            ),
            (
                "PATCH",
                chapter.as_str(),
                serde_json::json!({ "name": "" }),
                "invalid_name",
            ),
        ] {
            let (status, _, answer) =
                call(&app, authorized(method, uri, &admin, Some(body.clone()))).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{method} {uri} {body}");
            assert_eq!(json(&answer), serde_json::json!({ "error": key }), "{body}");
        }

        for (method, uri, body) in [
            ("GET", "/api/v1/books/999/chapters", None),
            (
                "POST",
                "/api/v1/books/999/chapters",
                Some(serde_json::json!({ "name": "Nowhere", "page": 0 })),
            ),
            (
                "PATCH",
                "/api/v1/chapters/999",
                Some(serde_json::json!({ "name": "Nowhere" })),
            ),
            ("DELETE", "/api/v1/chapters/999", None),
        ] {
            let (status, _, answer) = call(&app, authorized(method, uri, &admin, body)).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{method} {uri}");
            assert_eq!(json(&answer), serde_json::json!({ "error": "not_found" }));
        }

        let (_, _, body) = call(&app, authorized("GET", &chapters, &admin, None)).await;
        assert_eq!(
            json(&body).as_array().map(Vec::len),
            Some(1),
            "only the first chapter"
        );
        assert_eq!(json(&body)[0]["page"], 19, "and as it was added");
    }

    #[tokio::test]
    async fn only_an_admin_scans_or_deletes_a_library() {
        let temp = TempDatabase::open();
        let member = logged_in(&temp, "bob", "member");
        let admin = logged_in(&temp, "alice", "admin");
        let library = temp
            .db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "INSERT INTO library (library_name, library_type) VALUES ('books', 'books')",
                    [],
                )
                .unwrap();
                Ok(conn.last_insert_rowid())
            })
            .unwrap();
        let state = temp.state(Mailer::Disabled);
        let scans = state.scans.clone();
        let app = set_up_routes().with_state(state);
        let delete = format!("/api/v1/libraries/{library}");
        let libraries = |temp: &TempDatabase| -> i64 {
            temp.db
                .setup_new_transaction(|conn| {
                    Ok(conn
                        .query_row("SELECT COUNT(*) FROM library", [], |row| row.get(0))
                        .unwrap())
                })
                .unwrap()
        };

        for (method, uri) in [
            ("POST", "/api/v1/scan"),
            ("GET", "/api/v1/scan/status"),
            ("POST", "/api/v1/directories/1/scan"),
            ("DELETE", delete.as_str()),
        ] {
            let (status, _, body) = call(&app, authorized(method, uri, &member, None)).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{method} {uri}");
            assert_eq!(json(&body), serde_json::json!({ "error": "forbidden" }));
        }
        assert_eq!(libraries(&temp), 1, "a member deletes nothing");

        let folder = TempDir::new();
        folder.write("Berserk v01.cbz", b"not an archive");
        let gone = TempDir::new();
        let gone_directory = temp
            .db
            .setup_new_transaction(|conn| {
                for path in [folder.path(), gone.path()] {
                    conn.execute(
                        "INSERT INTO directories (path) VALUES (?1)",
                        [path.to_string_lossy()],
                    )
                    .unwrap();
                }
                Ok(conn.last_insert_rowid())
            })
            .unwrap();
        let (status, _, body) = call(&app, authorized("POST", "/api/v1/scan", &admin, None)).await;
        assert_eq!(status, StatusCode::ACCEPTED);
        assert_eq!(
            json(&body),
            serde_json::json!({
                "state": "idle",
                "current": null,
                "pending": { "scope": "all", "triggers": ["request"] },
                "last": null,
            }),
            "answered while the scan still waits"
        );

        scans.idle().await;
        let (status, _, body) =
            call(&app, authorized("GET", "/api/v1/scan/status", &admin, None)).await;
        assert_eq!(status, StatusCode::OK);
        let status = json(&body);
        assert_eq!(
            (&status["state"], &status["current"], &status["pending"]),
            (
                &serde_json::json!("idle"),
                &serde_json::Value::Null,
                &serde_json::Value::Null
            )
        );
        let last = &status["last"];
        for (field, expected) in [
            ("scope", serde_json::json!("all")),
            ("triggers", serde_json::json!(["request"])),
            ("outcome", serde_json::json!("completed")),
            ("added", serde_json::json!(1)),
            ("unchanged", serde_json::json!(0)),
            ("failure_count", serde_json::json!(1)),
            (
                "failures",
                serde_json::json!([{
                    "directory_id": gone_directory,
                    "relative_path": "",
                    "error_key": "directory_missing"
                }]),
            ),
        ] {
            assert_eq!(last[field], expected, "{field}");
        }
        assert!(last["finished_at"].as_i64() >= last["started_at"].as_i64());
        let measures = &last["measures"];
        for step in ["walk_ms", "hash_ms", "details_ms", "store_ms"] {
            assert!(measures[step].is_u64(), "{step}: {measures}");
        }
        assert_eq!(measures["bytes_hashed"], 14, "the whole file, once");
        let slowest = &measures["slowest"];
        assert_eq!(slowest.as_array().map(Vec::len), Some(1), "{slowest}");
        assert_eq!(
            (
                &slowest[0]["relative_path"],
                &slowest[0]["format"],
                &slowest[0]["size"]
            ),
            (
                &serde_json::json!("Berserk v01.cbz"),
                &serde_json::json!("cbz"),
                &serde_json::json!(14)
            )
        );
        assert!(slowest[0]["directory_id"].is_i64() && slowest[0]["ms"].is_u64());
        assert_eq!(libraries(&temp), 1, "a scan makes no library");

        let (status, _, _) = call(&app, authorized("DELETE", &delete, &admin, None)).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert_eq!(libraries(&temp), 0);
    }

    #[tokio::test]
    async fn a_scan_asked_for_while_another_waits_answers_409_json() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let directory = temp
            .db
            .setup_new_transaction(|conn| {
                conn.execute("INSERT INTO directories (path) VALUES ('/books')", [])
                    .unwrap();
                Ok(conn.last_insert_rowid())
            })
            .unwrap();
        // No worker, so the first scan waits for as long as the test runs.
        let mut state = temp.state(Mailer::Disabled);
        state.scans = crate::scanner::scan_jobs::ScanJobs::without_worker();
        let app = set_up_routes().with_state(state);
        let one_folder = format!("/api/v1/directories/{directory}/scan");
        let waiting = serde_json::json!({
            "scope": { "folders": ["/books"] },
            "triggers": ["request"],
        });

        let (status, _, body) = call(&app, authorized("POST", &one_folder, &admin, None)).await;
        assert_eq!(status, StatusCode::ACCEPTED);
        assert_eq!(json(&body)["pending"], waiting);

        for uri in ["/api/v1/scan", one_folder.as_str()] {
            let (status, _, body) = call(&app, authorized("POST", uri, &admin, None)).await;
            assert_eq!(status, StatusCode::CONFLICT, "{uri}");
            assert_eq!(
                json(&body),
                serde_json::json!({ "error": "scan_in_progress" }),
                "{uri}"
            );
        }
        let (status, _, body) = call(
            &app,
            authorized("POST", "/api/v1/directories/999/scan", &admin, None),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(json(&body), serde_json::json!({ "error": "not_found" }));
        let (_, _, body) = call(&app, authorized("GET", "/api/v1/scan/status", &admin, None)).await;
        assert_eq!(json(&body)["pending"], waiting, "still the one scan");
    }

    #[tokio::test]
    async fn a_folder_added_unscanned_is_neither_watched_nor_scanned_and_its_scan_is_refused() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let files = TempDir::new();
        files.write_cbz("Media/Berserk v01.cbz", &[("001.jpg", b"not a picture")]);
        // No worker: a scan queued would wait in the status for as long as the test runs.
        let mut state = temp.state(Mailer::Disabled);
        state.scans = crate::scanner::scan_jobs::ScanJobs::without_worker();
        state.watch = FolderWatch::start(state.scans.clone(), []);
        let watch = state.watch.clone();
        let app = set_up_routes().with_state(state);
        let folder = files.path().join("Media");

        let with_library = serde_json::json!({
            "path": folder.to_string_lossy(),
            "scanned": false,
            "create_library": true,
            "library_type": "comics",
        });
        let (status, _, body) = call(
            &app,
            authorized("POST", "/api/v1/directories", &admin, Some(with_library)),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(
            json(&body),
            serde_json::json!({ "error": "invalid_request" })
        );

        let body = serde_json::json!({
            "path": folder.to_string_lossy(),
            "scanned": false,
            "create_library": false,
        });
        let (status, _, added) = call(
            &app,
            authorized("POST", "/api/v1/directories", &admin, Some(body)),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let directory = json(&added)["id"].as_i64().unwrap();
        assert_eq!(
            json(&added),
            serde_json::json!({
                "id": directory,
                "path": canonical(&folder),
                "library_id": null,
                "scanned": false,
                "watching": false,
            })
        );
        assert!(!watch.watching(directory));
        let (_, _, status) =
            call(&app, authorized("GET", "/api/v1/scan/status", &admin, None)).await;
        assert_eq!(
            json(&status)["pending"],
            serde_json::Value::Null,
            "no scan queued"
        );

        let uri = format!("/api/v1/directories/{directory}/scan");
        let (status, _, body) = call(&app, authorized("POST", &uri, &admin, None)).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(
            json(&body),
            serde_json::json!({ "error": "directory_not_scanned" })
        );
        let (_, _, status) =
            call(&app, authorized("GET", "/api/v1/scan/status", &admin, None)).await;
        assert_eq!(json(&status)["pending"], serde_json::Value::Null);
    }

    #[tokio::test]
    async fn an_added_folder_is_scanned_by_itself() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let files = TempDir::new();
        files.write_cbz("Manga/Berserk v01.cbz", &[("001.jpg", b"not a picture")]);
        let state = temp.state(Mailer::Disabled);
        let scans = state.scans.clone();
        let app = set_up_routes().with_state(state);
        let body = serde_json::json!({
            "path": files.path().join("Manga").to_string_lossy(),
            "create_library": true,
            "library_type": "comics",
        });

        let (status, _, added) = call(
            &app,
            authorized("POST", "/api/v1/directories", &admin, Some(body)),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(
            json(&added)["watching"],
            false,
            "nothing watches in this state"
        );
        scans.idle().await;

        let (_, _, libraries) =
            call(&app, authorized("GET", "/api/v1/libraries", &admin, None)).await;
        assert_eq!(json(&libraries)[0]["series_count"], 1, "its book's series");
        let (_, _, status) =
            call(&app, authorized("GET", "/api/v1/scan/status", &admin, None)).await;
        let last = &json(&status)["last"];
        assert_eq!(
            (&last["scope"], &last["triggers"], &last["added"]),
            (
                &serde_json::json!({ "folders": [json(&added)["path"]] }),
                &serde_json::json!(["directory_added"]),
                &serde_json::json!(1)
            )
        );
    }

    /// The id of the account `username`.
    fn id_of(temp: &TempDatabase, username: &str) -> i64 {
        let username = username.to_string();
        temp.db
            .read_now(move |conn| {
                Ok(conn
                    .query_row(
                        "SELECT id FROM users WHERE username = ?1",
                        [username],
                        |row| row.get(0),
                    )
                    .unwrap())
            })
            .unwrap()
    }

    /// Gives `username` the password `password` and a verified email, so they can log in.
    async fn with_password(temp: &TempDatabase, username: &str, password: &str) {
        let hash = crate::routes::auth::hash_secret(password.to_string())
            .await
            .unwrap();
        let username = username.to_string();
        temp.db
            .setup_new_transaction(move |conn| {
                conn.execute(
                    "UPDATE users SET password_hash = ?1, email_verified = 1 WHERE username = ?2",
                    rusqlite::params![hash, username],
                )
                .unwrap();
                Ok(())
            })
            .unwrap();
    }

    async fn sign_in_with(
        app: &Router,
        username: &str,
        password: &str,
    ) -> (StatusCode, serde_json::Value) {
        let (status, _, body) = call(
            app,
            post_json(
                "/api/v1/auth/login",
                serde_json::json!({
                    "username_or_email": username,
                    "password": password,
                    "device_name": "phone",
                    "platform": "ios",
                }),
            ),
        )
        .await;
        (status, json(&body))
    }

    #[tokio::test]
    async fn a_user_lists_their_signed_in_devices_and_signs_one_out_but_never_another_users() {
        let temp = TempDatabase::open();
        logged_in(&temp, "alice", "member");
        with_password(&temp, "alice", "alice's password").await;
        let bob = logged_in(&temp, "bob", "member");
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));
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
    async fn a_disabled_account_is_signed_out_at_once_and_can_sign_in_again_once_enabled() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let member = logged_in(&temp, "bob", "member");
        with_password(&temp, "bob", "bob's password").await;
        let bob = id_of(&temp, "bob");
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));
        let uri = format!("/api/v1/users/{bob}/disabled");

        let (status, _, body) = call(&app, authorized("PUT", &uri, &admin, None)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json(&body)["disabled"], true);
        assert_eq!(json(&body)["id"], bob);

        let (status, _, _) =
            call(&app, authorized("GET", "/api/v1/libraries", &member, None)).await;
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
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));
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
        let (status, _, _) = call(&app, authorized("GET", "/api/v1/libraries", &admin, None)).await;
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
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));

        let (status, _, body) = call(
            &app,
            authorized("DELETE", &format!("/api/v1/users/{bob}"), &admin, None),
        )
        .await;

        assert_eq!(status, StatusCode::NO_CONTENT);
        assert!(body.is_empty());
        let (status, _, _) =
            call(&app, authorized("GET", "/api/v1/libraries", &member, None)).await;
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
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));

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
        let app = set_up_routes().with_state(temp.state(mailer));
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
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));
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
    async fn the_code_steps_need_a_live_challenge() {
        let temp = TempDatabase::open();
        let user = temp
            .db
            .setup_new_transaction(|conn| Ok(insert_user(conn, "alice")))
            .unwrap();
        add_session(
            &temp,
            user,
            "d1",
            "session-1",
            "refresh-1",
            unix_now() + 600,
        );
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));
        let body = serde_json::json!({ "code": "123456" });

        for uri in [
            "/api/v1/auth/login/totp",
            "/api/v1/auth/login/recovery_code",
        ] {
            for token in [None, Some("unknown"), Some("session-1")] {
                let request = match token {
                    Some(token) => authorized("POST", uri, token, Some(body.clone())),
                    None => post_json(uri, body.clone()),
                };
                let (status, _, answer) = call(&app, request).await;
                assert_eq!(status, StatusCode::UNAUTHORIZED, "{uri} {token:?}");
                assert_eq!(
                    json(&answer),
                    serde_json::json!({ "error": "unauthorized" })
                );
            }
        }
    }

    async fn add_alice_with_password(temp: &TempDatabase) {
        let hash = hash_secret("correct horse battery".to_string())
            .await
            .unwrap();
        temp.db
            .setup_new_transaction(move |conn| {
                conn.execute(
                    "INSERT INTO users (username, password_hash, email, email_verified) \
                     VALUES ('alice', ?1, 'alice@example.com', 1)",
                    [hash],
                )
                .unwrap();
                Ok(())
            })
            .unwrap();
    }

    fn log_in_as_alice() -> Request<Body> {
        post_json(
            "/api/v1/auth/login",
            serde_json::json!({
                "username_or_email": "alice",
                "password": "correct horse battery",
                "device_name": "phone",
                "platform": "ios",
            }),
        )
    }

    /// Switches 2FA on over HTTP; answers the authenticator app and the recovery codes.
    async fn enroll_over_http(app: &Router, session: &str) -> (totp_rs::Totp, Vec<String>) {
        let (_, _, body) = call(
            app,
            authorized("POST", "/api/v1/account/totp", session, None),
        )
        .await;
        let authenticator = totp_rs::Builder::new()
            .with_secret(
                totp_rs::Secret::try_from_base32(json(&body)["secret_base32"].as_str().unwrap())
                    .unwrap(),
            )
            .build()
            .unwrap();
        let confirmation = serde_json::json!({
            "code": authenticator.generate_current().to_string(),
            "password": "correct horse battery",
        });
        let (status, _, body) = call(
            app,
            authorized(
                "POST",
                "/api/v1/account/totp/confirm",
                session,
                Some(confirmation),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let codes = serde_json::from_value(json(&body)["recovery_codes"].clone()).unwrap();
        (authenticator, codes)
    }

    /// Logs Alice in with her password; answers the challenge token of the code step.
    async fn challenge_token(app: &Router) -> String {
        let (status, _, body) = call(app, log_in_as_alice()).await;
        assert_eq!(status, StatusCode::OK);
        let body = json(&body);
        assert_eq!(body["status"], "totp_required");
        body["challenge_token"].as_str().unwrap().to_string()
    }

    #[tokio::test]
    async fn logging_in_with_2fa_and_turning_it_off_over_http() {
        let temp = TempDatabase::open();
        add_alice_with_password(&temp).await;
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));
        let (_, _, body) = call(&app, log_in_as_alice()).await;
        let setup_session = json(&body)["session_token"].as_str().unwrap().to_string();
        let (authenticator, recovery_codes) = enroll_over_http(&app, &setup_session).await;

        let challenge = challenge_token(&app).await;
        let (status, _, _) = call(&app, guarded(Some(&format!("Bearer {challenge}")))).await;
        assert_eq!(
            status,
            StatusCode::UNAUTHORIZED,
            "a challenge token is no session"
        );
        // The confirm above used the current time step, so this sends the next one; the check
        // accepts one step of clock drift.
        let next_step = authenticator.generate(unix_now() as u64 + 30).to_string();
        let (status, headers, body) = call(
            &app,
            authorized(
                "POST",
                "/api/v1/auth/login/totp",
                &challenge,
                Some(serde_json::json!({ "code": next_step })),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(headers.get("cache-control").unwrap(), "no-store");
        assert_eq!(json(&body)["status"], "ok");
        let session = json(&body)["session_token"].as_str().unwrap().to_string();
        let (status, _, _) = call(&app, guarded(Some(&format!("Bearer {session}")))).await;
        assert_eq!(status, StatusCode::OK);

        let challenge = challenge_token(&app).await;
        let (status, headers, body) = call(
            &app,
            authorized(
                "POST",
                "/api/v1/auth/login/recovery_code",
                &challenge,
                Some(serde_json::json!({ "code": recovery_codes[0] })),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(headers.get("cache-control").unwrap(), "no-store");
        assert_eq!(json(&body)["status"], "ok");

        let turn_off = serde_json::json!({
            "password": "correct horse battery",
            "code": recovery_codes[1],
        });
        let (status, _, _) = call(
            &app,
            authorized(
                "POST",
                "/api/v1/account/totp/disable",
                &session,
                Some(turn_off),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        let (status, _, _) = call(&app, guarded(Some(&format!("Bearer {session}")))).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "every session ended");
        let (_, _, body) = call(&app, log_in_as_alice()).await;
        assert_eq!(json(&body)["status"], "ok", "no code step any more");
    }

    #[tokio::test]
    async fn renewing_the_recovery_codes_over_http() {
        let temp = TempDatabase::open();
        add_alice_with_password(&temp).await;
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));
        let (_, _, body) = call(&app, log_in_as_alice()).await;
        let session = json(&body)["session_token"].as_str().unwrap().to_string();
        let (authenticator, old_codes) = enroll_over_http(&app, &session).await;

        // The confirm used the current time step, so this sends the next one.
        let renewal = serde_json::json!({
            "password": "correct horse battery",
            "code": authenticator.generate(unix_now() as u64 + 30).to_string(),
        });
        let (status, headers, body) = call(
            &app,
            authorized(
                "POST",
                "/api/v1/account/totp/recovery_codes",
                &session,
                Some(renewal),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(headers.get("cache-control").unwrap(), "no-store");
        let new_codes: Vec<String> =
            serde_json::from_value(json(&body)["recovery_codes"].clone()).unwrap();
        assert_eq!(new_codes.len(), 10);

        let challenge = challenge_token(&app).await;
        let with_code = |code: &str| {
            authorized(
                "POST",
                "/api/v1/auth/login/recovery_code",
                &challenge,
                Some(serde_json::json!({ "code": code })),
            )
        };
        let (status, _, body) = call(&app, with_code(&old_codes[0])).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "an old code");
        assert_eq!(
            json(&body),
            serde_json::json!({ "error": "invalid_or_expired_code" })
        );
        let (status, _, body) = call(&app, with_code(&new_codes[0])).await;
        assert_eq!(status, StatusCode::OK, "a new code");
        assert_eq!(json(&body)["status"], "ok");
    }

    #[tokio::test]
    async fn changing_the_password_over_http() {
        let temp = TempDatabase::open();
        add_alice_with_password(&temp).await;
        let (mailer, sent) = Mailer::capture();
        let app = set_up_routes().with_state(temp.state(mailer));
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
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));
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
        let app = set_up_routes().with_state(temp.state(mailer));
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
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));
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

    #[tokio::test]
    async fn reading_and_replacing_the_settings_over_http() {
        let temp = TempDatabase::open();
        let alice = logged_in(&temp, "alice", "member");
        let bob = logged_in(&temp, "bob", "member");
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));
        let read_as = |token: &str| authorized("GET", "/api/v1/account/settings", token, None);
        let replace = |settings: serde_json::Value| {
            authorized("PUT", "/api/v1/account/settings", &alice, Some(settings))
        };

        let (status, _, body) = call(&app, read_as(&alice)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            json(&body),
            serde_json::json!({ "locale": null }),
            "the defaults"
        );

        let (status, _, body) = call(&app, replace(serde_json::json!({ "locale": "de" }))).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json(&body), serde_json::json!({ "locale": "de" }));
        let (_, _, body) = call(&app, read_as(&alice)).await;
        assert_eq!(json(&body), serde_json::json!({ "locale": "de" }));
        let (_, _, body) = call(&app, read_as(&bob)).await;
        assert_eq!(
            json(&body),
            serde_json::json!({ "locale": null }),
            "bob's own"
        );

        for (settings, key) in [
            (serde_json::json!({ "locale": "pt-BR" }), "invalid_locale"),
            (serde_json::json!({ "locale": "german" }), "invalid_locale"),
            (serde_json::json!({ "locale": "" }), "invalid_locale"),
            (serde_json::json!({ "locale": 49 }), "invalid_request"),
        ] {
            let (status, _, body) = call(&app, replace(settings.clone())).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{settings}");
            assert_eq!(
                json(&body),
                serde_json::json!({ "error": key }),
                "{settings}"
            );
        }
        let (_, _, body) = call(&app, read_as(&alice)).await;
        assert_eq!(
            json(&body),
            serde_json::json!({ "locale": "de" }),
            "unchanged"
        );

        let (status, _, body) = call(&app, replace(serde_json::json!({ "locale": null }))).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json(&body), serde_json::json!({ "locale": null }));
        let (_, _, body) = call(&app, read_as(&alice)).await;
        assert_eq!(json(&body), serde_json::json!({ "locale": null }), "reset");
    }

    #[tokio::test]
    async fn setting_up_2fa_over_http() {
        let temp = TempDatabase::open();
        add_alice_with_password(&temp).await;
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));
        let log_in = log_in_as_alice;
        let (_, _, body) = call(&app, log_in()).await;
        let session = json(&body)["session_token"].as_str().unwrap().to_string();
        let (_, _, body) = call(&app, log_in()).await;
        let other_device = json(&body)["session_token"].as_str().unwrap().to_string();
        let status_of_2fa = || authorized("GET", "/api/v1/account/totp", &session, None);

        let (status, _, body) = call(&app, status_of_2fa()).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            json(&body),
            serde_json::json!({ "enabled": false, "recovery_codes_left": 0 })
        );

        let (status, headers, body) = call(
            &app,
            authorized("POST", "/api/v1/account/totp", &session, None),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(headers.get("cache-control").unwrap(), "no-store");
        let setup = json(&body);
        assert!(setup["otpauth_url"]
            .as_str()
            .unwrap()
            .starts_with("otpauth://totp/Bookserver:alice?secret="));
        let authenticator = totp_rs::Builder::new()
            .with_secret(
                totp_rs::Secret::try_from_base32(setup["secret_base32"].as_str().unwrap()).unwrap(),
            )
            .build()
            .unwrap();

        let confirmation = serde_json::json!({
            "code": authenticator.generate_current().to_string(),
            "password": "correct horse battery",
        });
        let (status, headers, body) = call(
            &app,
            authorized(
                "POST",
                "/api/v1/account/totp/confirm",
                &session,
                Some(confirmation),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(headers.get("cache-control").unwrap(), "no-store");
        assert_eq!(json(&body)["recovery_codes"].as_array().unwrap().len(), 10);

        let (status, _, _) = call(&app, guarded(Some(&format!("Bearer {other_device}")))).await;
        assert_eq!(
            status,
            StatusCode::UNAUTHORIZED,
            "the other device's session ended"
        );
        let (_, _, body) = call(&app, status_of_2fa()).await;
        assert_eq!(
            json(&body),
            serde_json::json!({ "enabled": true, "recovery_codes_left": 10 })
        );
        let (status, _, body) = call(&app, log_in()).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json(&body)["status"], "totp_required");
    }

    #[tokio::test]
    async fn a_resend_without_email_configured_answers_503() {
        let (status, body) = json_answer(post_json(
            "/api/v1/auth/verify_email/resend",
            serde_json::json!({ "username_or_email": "bob" }),
        ))
        .await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(body, serde_json::json!({ "error": "email_not_configured" }));
    }

    /// Shaped like AniList's answer to a search for Berserk, trimmed to two entries.
    const ANILIST_SEARCH: &str = r#"{"data":{"Page":{"media":[
      {"id":30002,"title":{"romaji":"Berserk","english":"Berserk","native":"ベルセルク"},
       "startDate":{"year":1989},"endDate":{"year":null},
       "description":"His name is Guts.<br>\n<br>\n(Source: Dark Horse)",
       "coverImage":{"extraLarge":"https://s4.anilist.co/file/anilistcdn/media/manga/cover/large/bx30002.jpg"},
       "genres":["Action"],"tags":[],
       "staff":{"edges":[{"role":"Story & Art","node":{"name":{"full":"Kentarou Miura"}}}]}},
      {"id":36408,"title":{"romaji":"BERSERK THE PROTOTYPE","english":"Berserk: The Prototype"},
       "startDate":{"year":1988},"endDate":{"year":1988}}
    ]}}}"#;

    /// Router state on `temp` whose metadata providers are `stub`.
    fn asking(temp: &TempDatabase, stub: &ProviderStub) -> AppState {
        AppState {
            metadata: MetadataProviders::at(&stub.url, Duration::from_secs(5)),
            ..temp.state(Mailer::Disabled)
        }
    }

    /// A series named `name` in a new library of `library_type`, flagged sensitive or not.
    fn series_in_library(
        temp: &TempDatabase,
        name: &str,
        library_type: &str,
        sensitive: bool,
    ) -> i64 {
        temp.db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "INSERT INTO library (library_name, library_type) VALUES (?1, ?1)",
                    [library_type],
                )
                .unwrap();
                let library = conn.last_insert_rowid();
                conn.execute(
                    "INSERT INTO series (name, match_key, is_sensitive) VALUES (?1, lower(?1), ?2)",
                    rusqlite::params![name, sensitive],
                )
                .unwrap();
                let series = conn.last_insert_rowid();
                conn.execute(
                    "INSERT INTO library_elements (library_id, series_id) VALUES (?1, ?2)",
                    [library, series],
                )
                .unwrap();
                Ok(series)
            })
            .unwrap()
    }

    #[tokio::test]
    async fn a_series_marked_sensitive_by_itself_or_its_library_says_which_and_is_never_looked_up()
    {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let member = logged_in(&temp, "bob", "member");
        let berserk = series_in_library(&temp, "Berserk", "manga", false);
        let library: i64 = temp
            .db
            .setup_new_transaction(|conn| {
                Ok(conn
                    .query_row(
                        "SELECT library_id FROM library_elements WHERE series_id = ?1",
                        [berserk],
                        |row| row.get(0),
                    )
                    .unwrap())
            })
            .unwrap();
        let stub = ProviderStub::answering(StatusCode::OK, &[], ANILIST_SEARCH).await;
        let app = set_up_routes().with_state(asking(&temp, &stub));
        let series_uri = format!("/api/v1/series/{berserk}");
        let library_uri = format!("/api/v1/libraries/{library}");
        let candidates = format!("/api/v1/series/{berserk}/metadata/candidates");
        let mark = |uri: &str, on: bool| {
            authorized(
                "PATCH",
                uri,
                &admin,
                Some(serde_json::json!({ "is_sensitive": on })),
            )
        };
        let shown = || authorized("GET", &series_uri, &member, None);
        let flags = |body: &[u8]| {
            let body = json(body);
            (
                body["is_sensitive"].clone(),
                body["library_sensitive"].clone(),
            )
        };

        let (status, _, changed) = call(&app, mark(&library_uri, true)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json(&changed)["is_sensitive"], true);
        assert_eq!(
            json(&changed)["adult_metadata"],
            false,
            "a different switch"
        );
        let (_, _, body) = call(&app, shown()).await;
        assert_eq!(
            flags(&body),
            (false.into(), true.into()),
            "sensitive through its library alone"
        );
        let (status, _, refusal) = call(&app, authorized("GET", &candidates, &admin, None)).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(
            json(&refusal),
            serde_json::json!({ "error": "sensitive_item" })
        );

        let (status, _, _) = call(&app, mark(&series_uri, true)).await;
        assert_eq!(status, StatusCode::OK);
        let (status, _, _) = call(&app, mark(&library_uri, false)).await;
        assert_eq!(status, StatusCode::OK);
        let (_, _, body) = call(&app, shown()).await;
        assert_eq!(flags(&body), (true.into(), false.into()), "by its own flag");
        let (status, _, _) = call(&app, authorized("GET", &candidates, &admin, None)).await;
        assert_eq!(status, StatusCode::CONFLICT);

        let (status, _, _) = call(&app, mark(&series_uri, false)).await;
        assert_eq!(status, StatusCode::OK);
        let (_, _, body) = call(&app, shown()).await;
        assert_eq!(flags(&body), (false.into(), false.into()));
        let (status, _, _) = call(&app, authorized("GET", &candidates, &admin, None)).await;
        assert_eq!(status, StatusCode::OK, "open again, so it is looked up");
        assert_eq!(
            stub.seen().len(),
            1,
            "only the open series' lookup reached the provider"
        );

        for (uri, body) in [
            (&series_uri, serde_json::json!({ "is_sensitive": "yes" })),
            (&library_uri, serde_json::json!({ "is_sensitive": 1 })),
        ] {
            let (status, _, answer) =
                call(&app, authorized("PATCH", uri, &admin, Some(body.clone()))).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
            assert_eq!(
                json(&answer),
                serde_json::json!({ "error": "invalid_request" })
            );
        }
    }

    #[tokio::test]
    async fn an_admin_gets_the_candidates_for_a_series_name_or_their_own_query() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let berserk = series_in_library(&temp, "Berserk", "manga", false);
        let stub = ProviderStub::answering(StatusCode::OK, &[], ANILIST_SEARCH).await;
        let app = set_up_routes().with_state(on_anilists_image_host(&temp, &stub));
        let uri = format!("/api/v1/series/{berserk}/metadata/candidates");

        let (status, _, body) = call(&app, authorized("GET", &uri, &admin, None)).await;

        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            json(&body),
            serde_json::json!({
                "provider": "anilist",
                "providers": ["anilist", "mangadex", "mangaupdates", "comicvine", "wikidata"],
                "query": "Berserk",
                "candidates": [
                    {
                        "external_id": "30002",
                        "title": "Berserk",
                        "alternative_titles": ["ベルセルク"],
                        "start_year": 1989,
                        "end_year": null,
                        "description": "His name is Guts.\n\n(Source: Dark Horse)",
                        "cover_url": "https://s4.anilist.co/file/anilistcdn/media/manga/cover/large/bx30002.jpg",
                        "authors": ["Kentarou Miura"],
                        "tags": ["Action"],
                        "score": null,
                        "exact_match": true,
                    },
                    {
                        "external_id": "36408",
                        "title": "Berserk: The Prototype",
                        "alternative_titles": ["BERSERK THE PROTOTYPE"],
                        "start_year": 1988,
                        "end_year": 1988,
                        "description": null,
                        "cover_url": null,
                        "authors": [],
                        "tags": [],
                        "score": null,
                        "exact_match": false,
                    },
                ],
            })
        );
        assert_eq!(stub.requests()[0]["variables"]["search"], "Berserk");

        let (status, _, again) = call(&app, authorized("GET", &uri, &admin, None)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(again, body);
        assert_eq!(stub.requests().len(), 1, "the second came from the cache");

        let own = format!("{uri}?query=%20berserk%20THE%20prototype%20");
        let (status, _, body) = call(&app, authorized("GET", &own, &admin, None)).await;
        assert_eq!(status, StatusCode::OK);
        let body = json(&body);
        assert_eq!(body["query"], "berserk THE prototype", "trimmed");
        let exact: Vec<bool> = body["candidates"]
            .as_array()
            .unwrap()
            .iter()
            .map(|candidate| candidate["exact_match"].as_bool().unwrap())
            .collect();
        assert_eq!(exact, [false, true], "by an alternative title");
        assert_eq!(
            stub.requests()[1]["variables"]["search"],
            "berserk THE prototype"
        );

        let loose = format!("{uri}?query=Berserk%20-%20The%20Prototype");
        let (status, _, body) = call(&app, authorized("GET", &loose, &admin, None)).await;
        assert_eq!(status, StatusCode::OK);
        let exact: Vec<bool> = json(&body)["candidates"]
            .as_array()
            .unwrap()
            .iter()
            .map(|candidate| candidate["exact_match"].as_bool().unwrap())
            .collect();
        assert_eq!(exact, [false, true], "but for its punctuation");
        assert_eq!(
            stub.requests()[2]["variables"]["search"],
            "Berserk - The Prototype",
            "sent as typed"
        );
    }

    /// Router state on `temp` whose metadata providers are `stub`, with AniList's own image host:
    /// only for lookups, which never fetch a cover, so the real host is never asked.
    fn on_anilists_image_host(temp: &TempDatabase, stub: &ProviderStub) -> AppState {
        AppState {
            metadata: MetadataProviders::at_with_covers(
                &stub.url,
                "https://s4.anilist.co",
                Duration::from_secs(5),
            ),
            ..temp.state(Mailer::Disabled)
        }
    }

    #[tokio::test]
    async fn a_library_switched_to_mangadex_is_looked_up_there_and_its_covers_never_reach_the_app()
    {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let berserk = series_in_library(&temp, "Berserk", "manga", false);
        let manga = library_holding(&temp, berserk);
        let stub = ProviderStub::answering(
            StatusCode::OK,
            &[],
            r#"{"data":[{"id":"801513ba-a712-498c-8f57-cae55b38cc92","type":"manga",
              "attributes":{"title":{"ja-ro":"Berserk"},"contentRating":"erotica"},
              "relationships":[{"type":"cover_art","attributes":{"fileName":"cover.jpg"}}]}]}"#,
        )
        .await;
        // MangaDex's own image host: the cover would be fetched from there, were it confirmed.
        let app = set_up_routes().with_state(AppState {
            metadata: MetadataProviders::at_with_covers(
                &stub.url,
                "https://uploads.mangadex.org",
                Duration::from_secs(5),
            ),
            ..temp.state(Mailer::Disabled)
        });

        let body = serde_json::json!({ "metadata_provider": "mangadex" });
        let uri = format!("/api/v1/libraries/{manga}");
        let (status, _, changed) = call(&app, authorized("PATCH", &uri, &admin, Some(body))).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json(&changed)["metadata_provider"], "mangadex");

        let uri = format!("/api/v1/series/{berserk}/metadata/candidates");
        let (status, _, body) = call(&app, authorized("GET", &uri, &admin, None)).await;

        assert_eq!(status, StatusCode::OK);
        let found = json(&body);
        assert_eq!(found["provider"], "mangadex");
        assert_eq!(
            found["providers"],
            serde_json::json!([
                "mangadex",
                "anilist",
                "mangaupdates",
                "comicvine",
                "wikidata"
            ])
        );
        assert_eq!(found["candidates"][0]["title"], "Berserk");
        assert_eq!(found["candidates"][0]["exact_match"], true);
        assert_eq!(
            found["candidates"][0]["cover_url"],
            serde_json::Value::Null,
            "on its image host, but the app may not load it"
        );
        assert!(stub.seen()[0].uri.starts_with("/manga?title=Berserk"));
    }

    #[tokio::test]
    async fn a_candidate_is_sent_with_its_cover_address_only_when_it_lies_on_the_image_host() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let berserk = series_in_library(&temp, "Berserk", "manga", false);
        let entry = |id: u32, cover_url: &str| {
            format!(
                r#"{{"id":{id},"title":{{"romaji":"Berserk"}},"coverImage":{{"extraLarge":"{cover_url}"}}}}"#
            )
        };
        let answer = format!(
            r#"{{"data":{{"Page":{{"media":[{},{},{},{}]}}}}}}"#,
            entry(1, "https://s4.anilist.co/file/cover/bx1.jpg"),
            entry(2, "https://tracker.example/pixel.jpg"),
            entry(3, "http://s4.anilist.co/file/cover/bx3.jpg"),
            entry(4, "http://192.168.1.1/admin"),
        );
        let stub = ProviderStub::answering(StatusCode::OK, &[], &answer).await;
        let app = set_up_routes().with_state(on_anilists_image_host(&temp, &stub));

        let (status, _, body) = call(
            &app,
            authorized(
                "GET",
                &format!("/api/v1/series/{berserk}/metadata/candidates"),
                &admin,
                None,
            ),
        )
        .await;

        assert_eq!(status, StatusCode::OK);
        let covers: Vec<serde_json::Value> = json(&body)["candidates"]
            .as_array()
            .unwrap()
            .iter()
            .map(|candidate| candidate["cover_url"].clone())
            .collect();
        assert_eq!(
            covers,
            [
                serde_json::json!("https://s4.anilist.co/file/cover/bx1.jpg"),
                serde_json::Value::Null,
                serde_json::Value::Null,
                serde_json::Value::Null,
            ]
        );
    }

    #[tokio::test]
    async fn only_an_admin_looks_up_a_series_that_may_go_online_with_a_query_that_fits() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let member = logged_in(&temp, "bob", "member");
        let berserk = series_in_library(&temp, "Berserk", "manga", false);
        let private = series_in_library(&temp, "Tax forms", "manga", true);
        let novel = series_in_library(&temp, "Dune", "documents", false);
        let stub = ProviderStub::answering(StatusCode::OK, &[], ANILIST_SEARCH).await;
        let app = set_up_routes().with_state(asking(&temp, &stub));
        let candidates = |series: i64, query: &str| {
            format!("/api/v1/series/{series}/metadata/candidates{query}")
        };
        let too_long = format!("?query={}", "x".repeat(201));

        for (token, uri, expected_status, expected_key) in [
            (
                &member,
                candidates(berserk, ""),
                StatusCode::FORBIDDEN,
                "forbidden",
            ),
            (
                &admin,
                candidates(novel + 1, ""),
                StatusCode::NOT_FOUND,
                "not_found",
            ),
            (
                &admin,
                candidates(private, ""),
                StatusCode::CONFLICT,
                "sensitive_item",
            ),
            (
                &admin,
                candidates(private, "?query=Berserk"),
                StatusCode::CONFLICT,
                "sensitive_item",
            ),
            (
                &admin,
                candidates(novel, ""),
                StatusCode::CONFLICT,
                "no_metadata_provider",
            ),
            (
                &admin,
                candidates(berserk, "?query="),
                StatusCode::BAD_REQUEST,
                "invalid_query",
            ),
            (
                &admin,
                candidates(berserk, "?query=%20%20"),
                StatusCode::BAD_REQUEST,
                "invalid_query",
            ),
            (
                &admin,
                candidates(berserk, &too_long),
                StatusCode::BAD_REQUEST,
                "invalid_query",
            ),
        ] {
            let (status, _, body) = call(&app, authorized("GET", &uri, token, None)).await;
            assert_eq!(status, expected_status, "{uri}");
            assert_eq!(
                json(&body),
                serde_json::json!({ "error": expected_key }),
                "{uri}"
            );
        }
        assert!(
            stub.requests().is_empty(),
            "none of them reached the provider"
        );
    }

    #[tokio::test]
    async fn a_busy_provider_answers_503_with_retry_after_and_a_failing_one_502() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let berserk = series_in_library(&temp, "Berserk", "manga", false);
        let uri = format!("/api/v1/series/{berserk}/metadata/candidates");

        let busy = ProviderStub::answering(
            StatusCode::TOO_MANY_REQUESTS,
            &[("retry-after", "30")],
            r#"{"data":null}"#,
        )
        .await;
        let app = set_up_routes().with_state(asking(&temp, &busy));
        let (status, headers, body) = call(&app, authorized("GET", &uri, &admin, None)).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(headers["retry-after"], "30");
        assert_eq!(
            json(&body),
            serde_json::json!({ "error": "provider_rate_limited" })
        );

        let failing = ProviderStub::answering(StatusCode::INTERNAL_SERVER_ERROR, &[], "{}").await;
        let app = set_up_routes().with_state(asking(&temp, &failing));
        let (status, headers, body) = call(&app, authorized("GET", &uri, &admin, None)).await;
        assert_eq!(status, StatusCode::BAD_GATEWAY);
        assert!(!headers.contains_key("retry-after"));
        assert_eq!(
            json(&body),
            serde_json::json!({ "error": "provider_unavailable" })
        );
    }

    /// Shaped like AniList's answer for the entry 30002, trimmed.
    const ANILIST_ENTRY: &str = r#"{"data":{"Media":
      {"id":30002,"title":{"romaji":"Berserk","english":"Berserk"},
       "startDate":{"year":1989},"endDate":{"year":null},
       "description":"His name is Guts.<br>\n(Source: Dark Horse)",
       "genres":["Action","Drama"],
       "tags":[{"name":"Seinen","rank":95,"isMediaSpoiler":false,"isGeneralSpoiler":false,"isAdult":false}],
       "staff":{"edges":[{"role":"Story & Art","node":{"name":{"full":"Kentarou Miura"}}}]}}}}"#;

    fn add_book(temp: &TempDatabase, series: i64, title: &str) -> i64 {
        temp.db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "INSERT INTO books (title, author, format, language, tags, file_path, series) \
                     VALUES (?1, 'Unknown Author', 'cbz', 'Unknown', '', ?2, ?3)",
                    rusqlite::params![title, format!("/manga/{title}.cbz"), series],
                )
                .unwrap();
                Ok(conn.last_insert_rowid())
            })
            .unwrap()
    }

    /// Every recorded match: series, provider, external id, and who matched it.
    fn metadata_sources(temp: &TempDatabase) -> Vec<(i64, String, String, String)> {
        temp.db
            .read_now(|conn| {
                Ok(conn
                    .prepare(
                        "SELECT series_id, provider, external_id, matched_by \
                         FROM series_metadata_sources ORDER BY series_id",
                    )
                    .unwrap()
                    .query_map([], |row| {
                        Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
                    })
                    .unwrap()
                    .collect::<Result<_, _>>()
                    .unwrap())
            })
            .unwrap()
    }

    #[tokio::test]
    async fn an_admin_confirms_an_entry_and_the_series_and_its_books_take_its_details() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let berserk = series_in_library(&temp, "My Berserk", "manga", false);
        let volume = add_book(&temp, berserk, "Vol 1");
        let stub = ProviderStub::answering(StatusCode::OK, &[], ANILIST_ENTRY).await;
        let app = set_up_routes().with_state(asking(&temp, &stub));
        let uri = format!("/api/v1/series/{berserk}/metadata_source");
        let body = serde_json::json!({ "external_id": "30002" });

        let (status, _, answer) = call(&app, authorized("PUT", &uri, &admin, Some(body))).await;

        assert_eq!(status, StatusCode::NO_CONTENT);
        assert!(answer.is_empty());
        assert_eq!(
            stub.requests()[0]["variables"],
            serde_json::json!({ "id": 30002, "isAdult": false })
        );
        let (_, _, listed) = call(&app, authorized("GET", "/api/v1/series", &admin, None)).await;
        let listed = &json(&listed)[0];
        assert_eq!(listed["name"], "My Berserk", "the admin's name stays");
        assert_eq!(
            listed["description"],
            "His name is Guts.\n(Source: Dark Horse)"
        );
        assert_eq!(listed["start_release_year"], 1989);
        assert_eq!(listed["end_release_year"], serde_json::Value::Null);
        let (author, tags): (String, String) = temp
            .db
            .read_now(|conn| {
                Ok(conn
                    .query_row(
                        "SELECT author, tags FROM books WHERE id = ?1",
                        [volume],
                        |row| Ok((row.get(0)?, row.get(1)?)),
                    )
                    .unwrap())
            })
            .unwrap();
        assert_eq!(author, "Kentarou Miura");
        assert_eq!(tags, "Action,Drama,Seinen");
        assert_eq!(
            metadata_sources(&temp),
            [(
                berserk,
                "anilist".to_string(),
                "30002".to_string(),
                "admin".to_string()
            )]
        );
    }

    /// `ANILIST_ENTRY` with a cover at `cover_url`.
    fn entry_with_cover(cover_url: &str) -> String {
        ANILIST_ENTRY.replacen(
            r#""genres""#,
            &format!(r#""coverImage":{{"extraLarge":"{cover_url}"}},"genres""#),
            1,
        )
    }

    #[tokio::test]
    async fn a_confirmed_entry_brings_its_cover_from_the_image_host_and_the_series_shows_it() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let berserk = series_in_library(&temp, "My Berserk", "manga", false);
        let png = encoded_image(image::ImageFormat::Png, 2, 3);
        let images = ProviderStub::answering(StatusCode::OK, &[], &png).await;
        let entry = entry_with_cover(&format!("{}/bx30002.png", images.url));
        let api = ProviderStub::answering(StatusCode::OK, &[], &entry).await;
        let app = set_up_routes().with_state(AppState {
            metadata: MetadataProviders::at_with_covers(
                &api.url,
                &images.url,
                Duration::from_secs(5),
            ),
            ..temp.state(Mailer::Disabled)
        });
        let body = serde_json::json!({ "external_id": "30002" });

        let (status, _, _) = call(
            &app,
            authorized(
                "PUT",
                &format!("/api/v1/series/{berserk}/metadata_source"),
                &admin,
                Some(body),
            ),
        )
        .await;

        assert_eq!(status, StatusCode::NO_CONTENT);
        assert_eq!(images.requests().len(), 1);
        let cover = format!("/api/v1/covers/series/{berserk}");
        let (status, _, shown) = call(&app, authorized("GET", &cover, &admin, None)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(shown, png);
    }

    #[tokio::test]
    async fn a_confirm_fetches_no_cover_for_a_series_whose_cover_is_set_by_hand() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let berserk = series_in_library(&temp, "My Berserk", "manga", false);
        let volume: i64 = temp
            .db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "INSERT INTO books (title, author, format, language, tags, file_path, \
                     series, cover_image) VALUES ('My Berserk', 'Unknown Author', 'cbz', 'ja', \
                     '', '/manga/My Berserk v01.cbz', ?1, 'volume.png')",
                    [berserk],
                )
                .unwrap();
                Ok(conn.last_insert_rowid())
            })
            .unwrap();
        let png = encoded_image(image::ImageFormat::Png, 2, 3);
        let images = ProviderStub::answering(StatusCode::OK, &[], &png).await;
        let entry = entry_with_cover(&format!("{}/bx30002.png", images.url));
        let api = ProviderStub::answering(StatusCode::OK, &[], &entry).await;
        let app = set_up_routes().with_state(AppState {
            metadata: MetadataProviders::at_with_covers(
                &api.url,
                &images.url,
                Duration::from_secs(5),
            ),
            ..temp.state(Mailer::Disabled)
        });
        let cover = format!("/api/v1/series/{berserk}/cover");
        let body = serde_json::json!({ "book_id": volume });
        let (status, _, _) = call(&app, authorized("PUT", &cover, &admin, Some(body))).await;
        assert_eq!(status, StatusCode::NO_CONTENT);

        let body = serde_json::json!({ "external_id": "30002" });
        let source = format!("/api/v1/series/{berserk}/metadata_source");
        let (status, _, _) = call(&app, authorized("PUT", &source, &admin, Some(body))).await;

        assert_eq!(status, StatusCode::NO_CONTENT);
        assert!(images.requests().is_empty(), "no cover was fetched");
        let (_, _, series) = call(
            &app,
            authorized("GET", &format!("/api/v1/series/{berserk}"), &admin, None),
        )
        .await;
        assert_eq!(json(&series)["hand_edited"], serde_json::json!(["cover"]));
        assert_eq!(
            json(&series)["description"],
            "His name is Guts.\n(Source: Dark Horse)",
            "the rest of the entry is merged"
        );
        let stored: Option<String> = temp
            .db
            .setup_new_transaction(|conn| {
                Ok(conn
                    .query_row(
                        "SELECT cover_image FROM series WHERE id = ?1",
                        [berserk],
                        |row| row.get(0),
                    )
                    .unwrap())
            })
            .unwrap();
        assert_eq!(stored.as_deref(), Some("volume.png"));
    }

    #[tokio::test]
    async fn an_entry_whose_cover_lies_off_the_image_host_is_merged_without_it() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let berserk = series_in_library(&temp, "My Berserk", "manga", false);
        // AniList's real host: off the stand-in's, so it is never asked.
        let entry = entry_with_cover("https://s4.anilist.co/file/anilistcdn/bx30002.png");
        let api = ProviderStub::answering(StatusCode::OK, &[], &entry).await;
        let app = set_up_routes().with_state(asking(&temp, &api));
        let body = serde_json::json!({ "external_id": "30002" });

        let (status, _, _) = call(
            &app,
            authorized(
                "PUT",
                &format!("/api/v1/series/{berserk}/metadata_source"),
                &admin,
                Some(body),
            ),
        )
        .await;

        assert_eq!(status, StatusCode::NO_CONTENT);
        assert_eq!(api.requests().len(), 1, "only the entry was asked for");
        let (_, _, listed) = call(&app, authorized("GET", "/api/v1/series", &admin, None)).await;
        assert_eq!(
            json(&listed)[0]["description"],
            "His name is Guts.\n(Source: Dark Horse)"
        );
        let cover = format!("/api/v1/covers/series/{berserk}");
        let (status, _, _) = call(&app, authorized("GET", &cover, &admin, None)).await;
        assert_eq!(
            status,
            StatusCode::NOT_FOUND,
            "the series still shows no cover"
        );
    }

    #[tokio::test]
    async fn a_confirm_that_cannot_be_made_changes_nothing() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let member = logged_in(&temp, "bob", "member");
        let berserk = series_in_library(&temp, "Berserk", "manga", false);
        let private = series_in_library(&temp, "Tax forms", "manga", true);
        let stub = ProviderStub::answering(StatusCode::OK, &[], ANILIST_ENTRY).await;
        let app = set_up_routes().with_state(asking(&temp, &stub));
        let source = |series: i64| format!("/api/v1/series/{series}/metadata_source");
        let entry = serde_json::json!({ "external_id": "30002" });

        for (token, uri, body, expected_status, expected_key) in [
            (
                &member,
                source(berserk),
                entry.clone(),
                StatusCode::FORBIDDEN,
                "forbidden",
            ),
            (
                &admin,
                source(private + 1),
                entry.clone(),
                StatusCode::NOT_FOUND,
                "not_found",
            ),
            (
                &admin,
                source(private),
                entry.clone(),
                StatusCode::CONFLICT,
                "sensitive_item",
            ),
            (
                &admin,
                source(berserk),
                serde_json::json!({}),
                StatusCode::BAD_REQUEST,
                "invalid_request",
            ),
            (
                &admin,
                source(berserk),
                serde_json::json!({ "external_id": "abc" }),
                StatusCode::BAD_REQUEST,
                "invalid_external_id",
            ),
        ] {
            let (status, _, answer) =
                call(&app, authorized("PUT", &uri, token, Some(body.clone()))).await;
            assert_eq!(status, expected_status, "{uri} {body}");
            assert_eq!(
                json(&answer),
                serde_json::json!({ "error": expected_key }),
                "{uri} {body}"
            );
        }
        assert!(
            stub.requests().is_empty(),
            "none of them reached the provider"
        );

        let missing = ProviderStub::answering(
            StatusCode::NOT_FOUND,
            &[],
            r#"{"errors":[{"message":"Not Found.","status":404}],"data":{"Media":null}}"#,
        )
        .await;
        let app = set_up_routes().with_state(asking(&temp, &missing));
        let (status, _, answer) = call(
            &app,
            authorized("PUT", &source(berserk), &admin, Some(entry)),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(
            json(&answer),
            serde_json::json!({ "error": "candidate_not_found" })
        );

        assert!(metadata_sources(&temp).is_empty());
        let (_, _, listed) = call(&app, authorized("GET", "/api/v1/series", &admin, None)).await;
        for series in json(&listed).as_array().unwrap() {
            assert_eq!(series["description"], serde_json::Value::Null, "{series}");
        }
    }

    /// The library `series` is in.
    fn library_holding(temp: &TempDatabase, series: i64) -> i64 {
        temp.db
            .read_now(move |conn| {
                Ok(conn
                    .query_row(
                        "SELECT library_id FROM library_elements WHERE series_id = ?1",
                        [series],
                        |row| row.get(0),
                    )
                    .unwrap())
            })
            .unwrap()
    }

    #[tokio::test]
    async fn an_admins_library_pass_runs_in_the_background_and_the_status_shows_how_it_ended() {
        let temp = TempDatabase::open();
        let berserk = series_in_library(&temp, "Berserk", "manga", false);
        let manga = library_holding(&temp, berserk);
        let stub = ProviderStub::answering(StatusCode::OK, &[], ANILIST_SEARCH).await;
        let admin = logged_in(&temp, "alice", "admin");
        let state = asking(&temp, &stub);
        let jobs = state.metadata_jobs.clone();
        let app = set_up_routes().with_state(state);
        let status_uri = "/api/v1/metadata/scan/status";

        let (status, _, body) = call(
            &app,
            authorized(
                "POST",
                &format!("/api/v1/libraries/{manga}/metadata/scan"),
                &admin,
                None,
            ),
        )
        .await;

        assert_eq!(status, StatusCode::ACCEPTED);
        let shown = json(&body);
        assert_eq!(
            shown["current"]["scope"],
            serde_json::json!({ "library": manga })
        );
        assert_eq!(shown["current"]["mode"], "fill_gaps");
        assert_eq!(shown["last"], serde_json::Value::Null);
        jobs.idle().await;
        let (status, _, body) = call(&app, authorized("GET", status_uri, &admin, None)).await;
        assert_eq!(status, StatusCode::OK);
        let answer = json(&body);
        assert_eq!(answer["current"], serde_json::Value::Null);
        let mut last = answer["last"].clone();
        let times = last.as_object_mut().unwrap();
        let started = times.remove("started_at").unwrap().as_i64().unwrap();
        let finished = times.remove("finished_at").unwrap().as_i64().unwrap();
        assert!(finished >= started);
        assert_eq!(
            last,
            serde_json::json!({
                "scope": { "library": manga },
                "mode": "fill_gaps",
                "outcome": "completed",
                "series": 1,
                "matched": 1,
                "unmatched": 0,
                "sensitive": 0,
                "no_provider": 0,
                "key_missing": 0,
                "failed": 0,
            })
        );
        assert_eq!(
            metadata_sources(&temp),
            [(
                berserk,
                "anilist".to_string(),
                "30002".to_string(),
                "auto".to_string()
            )]
        );
    }

    #[tokio::test]
    async fn an_admins_library_rematch_replaces_an_automatic_match_and_the_status_names_its_mode() {
        let temp = TempDatabase::open();
        let berserk = series_in_library(&temp, "Berserk", "manga", false);
        let manga = library_holding(&temp, berserk);
        temp.db
            .setup_new_transaction(move |conn| {
                conn.execute(
                    "INSERT INTO series_metadata_sources \
                     (series_id, provider, external_id, matched_by, matched_at) \
                     VALUES (?1, 'anilist', '36408', 'auto', 1)",
                    [berserk],
                )
                .unwrap();
                Ok(())
            })
            .unwrap();
        let stub = ProviderStub::answering(StatusCode::OK, &[], ANILIST_SEARCH).await;
        let admin = logged_in(&temp, "alice", "admin");
        let state = asking(&temp, &stub);
        let jobs = state.metadata_jobs.clone();
        let app = set_up_routes().with_state(state);

        let (status, _, body) = call(
            &app,
            authorized(
                "POST",
                &format!("/api/v1/libraries/{manga}/metadata/rematch"),
                &admin,
                None,
            ),
        )
        .await;

        assert_eq!(status, StatusCode::ACCEPTED);
        let shown = json(&body);
        assert_eq!(
            shown["current"]["scope"],
            serde_json::json!({ "library": manga })
        );
        assert_eq!(shown["current"]["mode"], "rematch");
        jobs.idle().await;
        let (_, _, body) = call(
            &app,
            authorized("GET", "/api/v1/metadata/scan/status", &admin, None),
        )
        .await;
        let last = json(&body)["last"].clone();
        assert_eq!(last["mode"], "rematch");
        assert_eq!(
            (&last["series"], &last["matched"]),
            (&serde_json::json!(1), &serde_json::json!(1))
        );
        assert_eq!(
            metadata_sources(&temp),
            [(
                berserk,
                "anilist".to_string(),
                "30002".to_string(),
                "auto".to_string()
            )],
            "the single exact match replaced the one it had"
        );
    }

    #[tokio::test]
    async fn a_bulk_pass_is_refused_while_one_runs() {
        let temp = TempDatabase::open();
        let berserk = series_in_library(&temp, "Berserk", "manga", false);
        let manga = library_holding(&temp, berserk);
        let silent = ProviderStub::silent().await;
        let admin = logged_in(&temp, "alice", "admin");
        // The pass waits on the silent provider for longer than the test runs.
        let app = set_up_routes().with_state(AppState {
            metadata: MetadataProviders::at(&silent.url, Duration::from_secs(60)),
            ..temp.state(Mailer::Disabled)
        });
        let post = |uri: &str| authorized("POST", uri, &admin, None);

        let (status, _, body) = call(&app, post("/api/v1/metadata/scan")).await;

        assert_eq!(status, StatusCode::ACCEPTED);
        assert_eq!(json(&body)["current"]["scope"], "all");
        for uri in [
            "/api/v1/metadata/scan".to_string(),
            format!("/api/v1/libraries/{manga}/metadata/scan"),
            format!("/api/v1/libraries/{manga}/metadata/rematch"),
        ] {
            let (status, _, body) = call(&app, post(&uri)).await;
            assert_eq!(status, StatusCode::CONFLICT, "{uri}");
            assert_eq!(
                json(&body),
                serde_json::json!({ "error": "metadata_scan_in_progress" }),
                "{uri}"
            );
        }
        let (_, _, body) = call(
            &app,
            authorized("GET", "/api/v1/metadata/scan/status", &admin, None),
        )
        .await;
        assert_eq!(json(&body)["current"]["scope"], "all");
    }

    #[tokio::test]
    async fn an_admin_lists_every_provider_with_the_library_types_it_describes() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let member = logged_in(&temp, "bob", "member");
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));
        let uri = "/api/v1/metadata/providers";

        let (status, _, body) = call(&app, authorized("GET", uri, &member, None)).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(json(&body), serde_json::json!({ "error": "forbidden" }));

        let (status, _, body) = call(&app, authorized("GET", uri, &admin, None)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            json(&body),
            serde_json::json!([
                { "name": "anilist", "library_types": ["manga"], "needs_key": false, "key_set": false },
                { "name": "mangadex", "library_types": ["manga"], "needs_key": false, "key_set": false },
                { "name": "mangaupdates", "library_types": ["manga"], "needs_key": false, "key_set": false },
                { "name": "metron", "library_types": ["comics"], "needs_key": true, "key_set": false },
                { "name": "comicvine", "library_types": ["comics", "manga"], "needs_key": true, "key_set": false },
                { "name": "openlibrary", "library_types": ["books", "audiobooks"], "needs_key": false, "key_set": false },
                {
                    "name": "wikidata",
                    "library_types": ["books", "audiobooks", "comics", "manga"],
                    "needs_key": false,
                    "key_set": false
                },
            ])
        );
    }

    /// The sealed key stored for `provider`, if any.
    fn sealed_key(temp: &TempDatabase, provider: &'static str) -> Option<String> {
        temp.db
            .read_now(move |conn| {
                Ok(conn
                    .query_row(
                        "SELECT sealed_key FROM metadata_provider_keys WHERE provider = ?1",
                        [provider],
                        |row| row.get(0),
                    )
                    .optional()
                    .unwrap())
            })
            .unwrap()
    }

    /// Whether the providers list says `provider`'s key is set.
    async fn key_set(app: &Router, admin: &str, provider: &str) -> bool {
        let (_, _, body) = call(
            app,
            authorized("GET", "/api/v1/metadata/providers", admin, None),
        )
        .await;
        json(&body)
            .as_array()
            .unwrap()
            .iter()
            .find(|summary| summary["name"] == provider)
            .unwrap()["key_set"]
            .as_bool()
            .unwrap()
    }

    #[tokio::test]
    async fn an_admin_sets_replaces_and_removes_a_providers_key_which_is_stored_sealed_and_never_shown(
    ) {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let member = logged_in(&temp, "bob", "member");
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));
        let uri = "/api/v1/metadata/providers/metron/key";
        let body = |key: &str| Some(serde_json::json!({ "key": key }));

        let (status, _, _) = call(&app, authorized("PUT", uri, &member, body("m-token"))).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(sealed_key(&temp, "metron"), None);

        let ((status, _, answer), logs) = capture_logs_of(call(
            &app,
            authorized("PUT", uri, &admin, body("  m-token  ")),
        ))
        .await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert!(answer.is_empty());
        assert!(logs.contains("metron has a new key"), "{logs}");
        assert!(!logs.contains("m-token"), "{logs}");
        let sealed = sealed_key(&temp, "metron").unwrap();
        assert!(!sealed.contains("m-token"));
        let opened = test_provider_keys()
            .open(MetadataProvider::Metron, &sealed)
            .unwrap();
        assert_eq!(opened.as_str(), "m-token", "trimmed");
        assert!(key_set(&app, &admin, "metron").await);
        assert!(!key_set(&app, &admin, "comicvine").await);

        let (status, _, _) = call(&app, authorized("PUT", uri, &admin, body("second"))).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        let opened = test_provider_keys()
            .open(
                MetadataProvider::Metron,
                &sealed_key(&temp, "metron").unwrap(),
            )
            .unwrap();
        assert_eq!(opened.as_str(), "second");

        let (status, _, _) = call(&app, authorized("DELETE", uri, &member, None)).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        for _ in 0..2 {
            let (status, _, _) = call(&app, authorized("DELETE", uri, &admin, None)).await;
            assert_eq!(status, StatusCode::NO_CONTENT, "also with no key left");
        }
        assert_eq!(sealed_key(&temp, "metron"), None);
        assert!(!key_set(&app, &admin, "metron").await);
    }

    #[tokio::test]
    async fn a_key_is_refused_for_a_provider_that_takes_none_and_when_it_cannot_be_one() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));
        let key = |provider: &str| format!("/api/v1/metadata/providers/{provider}/key");
        let body = |key: &str| Some(serde_json::json!({ "key": key }));

        for provider in ["anilist", "wikidata", "goodreads", "Metron"] {
            for (method, sent) in [("PUT", body("a-key")), ("DELETE", None)] {
                let (status, _, answer) =
                    call(&app, authorized(method, &key(provider), &admin, sent)).await;
                assert_eq!(status, StatusCode::NOT_FOUND, "{method} {provider}");
                assert_eq!(json(&answer), serde_json::json!({ "error": "not_found" }));
            }
        }
        let too_long = "k".repeat(201);
        for refused in ["", "   ", too_long.as_str(), "schlüssel"] {
            let (status, _, answer) = call(
                &app,
                authorized("PUT", &key("comicvine"), &admin, body(refused)),
            )
            .await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{refused:?}");
            assert_eq!(
                json(&answer),
                serde_json::json!({ "error": "invalid_provider_key" })
            );
        }
        let (status, _, _) = call(
            &app,
            authorized(
                "PUT",
                &key("comicvine"),
                &admin,
                Some(serde_json::json!({ "token": "a-key" })),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(sealed_key(&temp, "comicvine"), None);
    }

    /// The contact the app set, as the database keeps it.
    fn stored_contact(temp: &TempDatabase) -> Option<String> {
        temp.db
            .read_now(|conn| Ok(db_metadata::stored_contact(conn)?))
            .unwrap()
    }

    /// What `GET /api/v1/metadata/contact` answers.
    async fn contact_shown(app: &Router, admin: &str) -> serde_json::Value {
        let (status, _, body) = call(
            app,
            authorized("GET", "/api/v1/metadata/contact", admin, None),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        json(&body)
    }

    #[tokio::test]
    async fn an_admin_sets_and_removes_the_metadata_contact_which_reaches_the_providers_at_once_and_is_never_logged(
    ) {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let member = logged_in(&temp, "bob", "member");
        let state = temp.state(Mailer::Disabled);
        let providers = state.metadata.clone();
        let app = set_up_routes().with_state(state);
        let uri = "/api/v1/metadata/contact";
        let body = |contact: &str| Some(serde_json::json!({ "contact": contact }));

        for (method, sent) in [
            ("GET", None),
            ("PUT", body("bob@example.org")),
            ("DELETE", None),
        ] {
            let (status, _, _) = call(&app, authorized(method, uri, &member, sent)).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{method}");
        }
        assert_eq!(stored_contact(&temp), None);
        assert_eq!(
            contact_shown(&app, &admin).await,
            serde_json::json!({ "contact": null, "from": null })
        );

        let ((status, _, answer), logs) = capture_logs_of(call(
            &app,
            authorized("PUT", uri, &admin, body("  alice@example.org  ")),
        ))
        .await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert!(answer.is_empty());
        assert!(
            logs.contains("The metadata contact was set in the app"),
            "{logs}"
        );
        assert!(!logs.contains("alice@example.org"), "{logs}");
        assert_eq!(stored_contact(&temp).as_deref(), Some("alice@example.org"));
        assert_eq!(
            providers.contact().current(),
            Some(("alice@example.org".to_string(), ContactSource::App)),
            "the providers name it from the next request on"
        );
        assert_eq!(
            contact_shown(&app, &admin).await,
            serde_json::json!({ "contact": "alice@example.org", "from": "app" })
        );

        let (status, _, _) = call(
            &app,
            authorized("PUT", uri, &admin, body("https://example.org/alice")),
        )
        .await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert_eq!(
            stored_contact(&temp).as_deref(),
            Some("https://example.org/alice")
        );

        for _ in 0..2 {
            let (status, _, _) = call(&app, authorized("DELETE", uri, &admin, None)).await;
            assert_eq!(status, StatusCode::NO_CONTENT, "also with none left");
        }
        assert_eq!(stored_contact(&temp), None);
        assert_eq!(providers.contact().current(), None);
        assert_eq!(
            contact_shown(&app, &admin).await,
            serde_json::json!({ "contact": null, "from": null })
        );
    }

    #[tokio::test]
    async fn the_start_up_settings_contact_counts_while_the_app_has_none() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let nowhere = format!("http://127.0.0.1:{}", unused_port());
        let app = set_up_routes().with_state(AppState {
            metadata: MetadataProviders::at_with(
                &nowhere,
                &nowhere,
                Some("server@example.org"),
                Duration::from_secs(5),
            ),
            ..temp.state(Mailer::Disabled)
        });
        let uri = "/api/v1/metadata/contact";
        let server = serde_json::json!({ "contact": "server@example.org", "from": "server" });

        assert_eq!(contact_shown(&app, &admin).await, server);

        let (status, _, _) = call(
            &app,
            authorized(
                "PUT",
                uri,
                &admin,
                Some(serde_json::json!({ "contact": "app@example.org" })),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert_eq!(
            contact_shown(&app, &admin).await,
            serde_json::json!({ "contact": "app@example.org", "from": "app" }),
            "the app's wins"
        );

        let (status, _, _) = call(&app, authorized("DELETE", uri, &admin, None)).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert_eq!(contact_shown(&app, &admin).await, server);
    }

    #[tokio::test]
    async fn a_contact_that_cannot_be_one_is_refused_and_nothing_is_kept() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));
        let uri = "/api/v1/metadata/contact";

        let too_long = format!("{}@example.org", "a".repeat(190));
        for refused in [
            "",
            "   ",
            too_long.as_str(),
            "jörg@example.org",
            "alice@example.org\r\nX-Injected: 1",
            "tab\tinside@example.org",
        ] {
            let (status, _, answer) = call(
                &app,
                authorized(
                    "PUT",
                    uri,
                    &admin,
                    Some(serde_json::json!({ "contact": refused })),
                ),
            )
            .await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{refused:?}");
            assert_eq!(
                json(&answer),
                serde_json::json!({ "error": "invalid_metadata_contact" }),
                "{refused:?}"
            );
        }
        let (status, _, _) = call(
            &app,
            authorized(
                "PUT",
                uri,
                &admin,
                Some(serde_json::json!({ "email": "alice@example.org" })),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(stored_contact(&temp), None);
        assert_eq!(
            contact_shown(&app, &admin).await,
            serde_json::json!({ "contact": null, "from": null })
        );
    }

    const EMAIL_SETTINGS: &str = "/api/v1/email/settings";
    const APP_PASSWORD: &str = "app-secret-1234";

    /// What `GET /api/v1/email/settings` answers.
    async fn email_settings_shown(app: &Router, admin: &str) -> serde_json::Value {
        let (status, _, body) = call(app, authorized("GET", EMAIL_SETTINGS, admin, None)).await;
        assert_eq!(status, StatusCode::OK);
        json(&body)
    }

    /// The host and the login of the mailer a request takes from `state`; `None` for one that
    /// doesn't send over SMTP.
    fn mailing_through(state: &AppState) -> Option<(String, Option<(String, String)>)> {
        match Mailer::from_ref(state) {
            Mailer::Smtp(config) => Some((config.host.clone(), config.credentials.clone())),
            _ => None,
        }
    }

    /// Settings an admin sets in the app, with `changes` over a full set with a login.
    fn email_change(changes: serde_json::Value) -> Option<serde_json::Value> {
        let mut body = serde_json::json!({
            "host": "smtp.app.example",
            "port": 465,
            "tls": "implicit",
            "username": "books@example.org",
            "password": APP_PASSWORD,
            "from_address": "books@example.org",
            "from_name": "Bücher",
        });
        for (field, value) in changes.as_object().unwrap() {
            body[field] = value.clone();
        }
        Some(body)
    }

    fn app_login() -> Option<(String, String)> {
        Some(("books@example.org".to_string(), APP_PASSWORD.to_string()))
    }

    #[tokio::test]
    async fn an_admin_sets_and_removes_the_email_settings_which_mail_from_the_next_request_on_and_never_show_the_password(
    ) {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let member = logged_in(&temp, "bob", "member");
        let state = temp.state(Mailer::from_config(Some(EmailConfig {
            host: "smtp.server.example".to_string(),
            port: 25,
            tls: SmtpTls::StartTls,
            credentials: Some(("server-user".to_string(), "server-secret".to_string())),
            from: "server@example.org".to_string(),
            from_name: "Server".to_string(),
        })));
        let app = set_up_routes().with_state(state.clone());
        let server = serde_json::json!({
            "source": "server",
            "host": "smtp.server.example",
            "port": 25,
            "tls": "starttls",
            "username": "server-user",
            "password_set": true,
            "from_address": "server@example.org",
            "from_name": "Server",
            "app_unreadable": false,
        });

        for (method, sent) in [
            ("GET", None),
            ("PUT", email_change(serde_json::json!({}))),
            ("DELETE", None),
        ] {
            let (status, _, _) =
                call(&app, authorized(method, EMAIL_SETTINGS, &member, sent)).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{method}");
        }
        assert_eq!(email_settings_shown(&app, &admin).await, server);
        let server_login = Some(("server-user".to_string(), "server-secret".to_string()));
        assert_eq!(
            mailing_through(&state),
            Some(("smtp.server.example".to_string(), server_login.clone()))
        );

        let ((status, _, answer), logs) = capture_logs_of(call(
            &app,
            authorized(
                "PUT",
                EMAIL_SETTINGS,
                &admin,
                email_change(serde_json::json!({ "host": "  smtp.app.example  " })),
            ),
        ))
        .await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert!(answer.is_empty());
        assert!(
            logs.contains("The email settings were set in the app"),
            "{logs}"
        );
        assert!(!logs.contains(APP_PASSWORD), "{logs}");
        assert_eq!(
            mailing_through(&state),
            Some(("smtp.app.example".to_string(), app_login())),
            "the next request mails through them"
        );
        let stored = temp
            .db
            .read_now(|conn| Ok(db_email_settings::stored(conn)?))
            .unwrap()
            .unwrap();
        assert_eq!(stored.host, "smtp.app.example");
        let (username, sealed) = stored.login.unwrap();
        assert_eq!(username, "books@example.org");
        assert!(!sealed.contains(APP_PASSWORD));
        let shown = email_settings_shown(&app, &admin).await;
        assert_eq!(
            shown,
            serde_json::json!({
                "source": "app",
                "host": "smtp.app.example",
                "port": 465,
                "tls": "implicit",
                "username": "books@example.org",
                "password_set": true,
                "from_address": "books@example.org",
                "from_name": "Bücher",
                "app_unreadable": false,
            })
        );

        let without_password = email_change(serde_json::json!({ "port": 587, "tls": "starttls" }))
            .map(|mut body| {
                body.as_object_mut().unwrap().remove("password");
                body
            });
        let (status, _, _) = call(
            &app,
            authorized("PUT", EMAIL_SETTINGS, &admin, without_password),
        )
        .await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert_eq!(
            mailing_through(&state),
            Some(("smtp.app.example".to_string(), app_login())),
            "a password left out keeps the one set before"
        );
        assert_eq!(email_settings_shown(&app, &admin).await["port"], 587);

        for _ in 0..2 {
            let (status, _, _) =
                call(&app, authorized("DELETE", EMAIL_SETTINGS, &admin, None)).await;
            assert_eq!(status, StatusCode::NO_CONTENT, "also with none left");
        }
        assert!(temp
            .db
            .read_now(|conn| Ok(db_email_settings::stored(conn)?))
            .unwrap()
            .is_none());
        assert_eq!(email_settings_shown(&app, &admin).await, server);
        assert_eq!(
            mailing_through(&state),
            Some(("smtp.server.example".to_string(), server_login))
        );
    }

    #[tokio::test]
    async fn without_settings_mail_is_off_and_settings_that_cannot_be_are_refused_with_their_key() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let state = temp.state(Mailer::Disabled);
        let app = set_up_routes().with_state(state.clone());
        let off = serde_json::json!({
            "source": null,
            "host": null,
            "port": null,
            "tls": null,
            "username": null,
            "password_set": false,
            "from_address": null,
            "from_name": null,
            "app_unreadable": false,
        });
        assert_eq!(email_settings_shown(&app, &admin).await, off);

        for (changes, key) in [
            (
                serde_json::json!({ "host": "smtp app.example" }),
                "invalid_smtp_host",
            ),
            (serde_json::json!({ "port": 70000 }), "invalid_smtp_port"),
            (serde_json::json!({ "port": 0 }), "invalid_smtp_port"),
            (serde_json::json!({ "tls": "ssl" }), "invalid_request"),
            (
                serde_json::json!({ "from_address": "books at example.org" }),
                "invalid_sender_address",
            ),
            (
                serde_json::json!({ "from_name": "Books\r\nBcc: everyone@example.org" }),
                "invalid_sender_name",
            ),
            (
                serde_json::json!({ "username": null }),
                "invalid_smtp_login",
            ),
            (
                serde_json::json!({ "password": "" }),
                "invalid_smtp_password",
            ),
            (
                serde_json::json!({ "password": null }),
                "smtp_password_missing",
            ),
            (
                serde_json::json!({ "tls": "none", "port": 1025 }),
                "plaintext_smtp_login",
            ),
        ] {
            let (status, _, body) = call(
                &app,
                authorized("PUT", EMAIL_SETTINGS, &admin, email_change(changes.clone())),
            )
            .await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{changes}");
            assert_eq!(
                json(&body),
                serde_json::json!({ "error": key }),
                "{changes}"
            );
        }
        assert!(temp
            .db
            .read_now(|conn| Ok(db_email_settings::stored(conn)?))
            .unwrap()
            .is_none());
        assert_eq!(email_settings_shown(&app, &admin).await, off);
        assert_eq!(mailing_through(&state), None);

        let mailpit = email_change(serde_json::json!({
            "host": "localhost",
            "port": 1025,
            "tls": "none",
            "username": null,
            "password": null,
        }));
        let (status, _, _) = call(&app, authorized("PUT", EMAIL_SETTINGS, &admin, mailpit)).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert_eq!(
            mailing_through(&state),
            Some(("localhost".to_string(), None))
        );
        let shown = email_settings_shown(&app, &admin).await;
        assert_eq!(
            (
                &shown["source"],
                &shown["tls"],
                &shown["username"],
                &shown["password_set"]
            ),
            (
                &serde_json::json!("app"),
                &serde_json::json!("none"),
                &serde_json::Value::Null,
                &serde_json::json!(false)
            )
        );
    }

    #[tokio::test]
    async fn settings_whose_password_no_longer_opens_show_as_unreadable_until_set_again() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let sealed_elsewhere = MailSettings::new(Mailer::Disabled, &[8; 32], None)
            .sealed(&EmailConfig {
                host: "smtp.app.example".to_string(),
                port: 587,
                tls: SmtpTls::StartTls,
                credentials: app_login(),
                from: "books@example.org".to_string(),
                from_name: "Books".to_string(),
            })
            .unwrap();
        let state = AppState {
            mail: MailSettings::new(Mailer::Disabled, &[7; 32], Some(sealed_elsewhere)),
            ..temp.state(Mailer::Disabled)
        };
        let app = set_up_routes().with_state(state.clone());

        let shown = email_settings_shown(&app, &admin).await;
        assert_eq!(
            (&shown["source"], &shown["app_unreadable"]),
            (&serde_json::Value::Null, &serde_json::json!(true))
        );
        assert_eq!(mailing_through(&state), None);

        let without_password = email_change(serde_json::json!({ "password": null }));
        let (status, _, body) = call(
            &app,
            authorized("PUT", EMAIL_SETTINGS, &admin, without_password),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(
            json(&body),
            serde_json::json!({ "error": "smtp_password_missing" }),
            "a password that doesn't open isn't kept"
        );

        let (status, _, _) = call(
            &app,
            authorized(
                "PUT",
                EMAIL_SETTINGS,
                &admin,
                email_change(serde_json::json!({})),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        let shown = email_settings_shown(&app, &admin).await;
        assert_eq!(
            (&shown["source"], &shown["app_unreadable"]),
            (&serde_json::json!("app"), &serde_json::json!(false))
        );
        assert_eq!(
            mailing_through(&state),
            Some(("smtp.app.example".to_string(), app_login()))
        );
    }

    const TEST_MAILS: &str = "/api/v1/email/test_mails";

    #[tokio::test]
    async fn an_admin_sends_test_mails_to_their_own_address_in_their_language_three_at_once() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let member = logged_in(&temp, "bob", "member");
        temp.db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "INSERT INTO user_settings (user_id, locale) \
                     SELECT id, 'de' FROM users WHERE username = 'alice'",
                    [],
                )
                .unwrap();
                Ok(())
            })
            .unwrap();
        let (mailer, sent) = Mailer::capture();
        let app = set_up_routes().with_state(temp.state(mailer));

        let (status, _, _) = call(&app, authorized("POST", TEST_MAILS, &member, None)).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert!(sent.lock().unwrap().is_empty());

        let ((status, _, answer), logs) =
            capture_logs_of(call(&app, authorized("POST", TEST_MAILS, &admin, None))).await;
        assert_eq!(
            status,
            StatusCode::NO_CONTENT,
            "a member's try isn't counted"
        );
        assert!(answer.is_empty());
        assert!(logs.contains("A test mail went out"), "{logs}");
        {
            let sent = sent.lock().unwrap();
            assert_eq!(sent.len(), 1);
            assert_eq!(sent[0].email, "alice@example.com");
            assert_eq!(sent[0].username, "alice");
            assert_eq!(sent[0].subject, "Test-E-Mail von deinem Buchserver");
            assert!(sent[0].body.starts_with("Hallo alice,"), "{}", sent[0].body);
        }
        for _ in 0..2 {
            let (status, _, _) = call(&app, authorized("POST", TEST_MAILS, &admin, None)).await;
            assert_eq!(status, StatusCode::NO_CONTENT);
        }
        assert_eq!(sent.lock().unwrap().len(), 3);

        let (status, headers, answer) =
            call(&app, authorized("POST", TEST_MAILS, &admin, None)).await;
        assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(
            json(&answer),
            serde_json::json!({ "error": "test_mail_too_soon" })
        );
        let wait: u64 = headers["retry-after"].to_str().unwrap().parse().unwrap();
        assert!((1..=60).contains(&wait), "{wait}");
        assert_eq!(sent.lock().unwrap().len(), 3);
    }

    #[tokio::test]
    async fn without_mail_a_test_mail_is_refused_uncounted_and_then_goes_through_the_settings_set_in_the_app(
    ) {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));

        for _ in 0..3 {
            let (status, _, answer) =
                call(&app, authorized("POST", TEST_MAILS, &admin, None)).await;
            assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
            assert_eq!(
                json(&answer),
                serde_json::json!({ "error": "email_not_configured" })
            );
        }

        let stub = SmtpStub::start(SmtpStubAnswer::Takes).await;
        let through_stub = email_change(serde_json::json!({
            "host": "127.0.0.1",
            "port": stub.port,
            "tls": "none",
            "username": null,
            "password": null,
        }));
        let (status, _, _) = call(
            &app,
            authorized("PUT", EMAIL_SETTINGS, &admin, through_stub),
        )
        .await;
        assert_eq!(status, StatusCode::NO_CONTENT);

        let (status, _, _) = call(&app, authorized("POST", TEST_MAILS, &admin, None)).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        let mails = stub.mails();
        assert_eq!(mails.len(), 1);
        assert_eq!(mails[0].from, "books@example.org");
        assert_eq!(mails[0].to, ["alice@example.com"]);
        assert!(
            mails[0]
                .data
                .contains("Subject: Test mail from your book server"),
            "{}",
            mails[0].data
        );
    }

    #[tokio::test]
    async fn a_test_mail_that_fails_answers_502_with_the_step_and_counts_all_the_same() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let app = set_up_routes().with_state(temp.state(unreachable_mailer()));

        for _ in 0..3 {
            let (status, _, answer) =
                call(&app, authorized("POST", TEST_MAILS, &admin, None)).await;
            assert_eq!(status, StatusCode::BAD_GATEWAY);
            assert_eq!(
                json(&answer),
                serde_json::json!({ "error": "smtp_connect_failed" })
            );
        }
        let (status, _, _) = call(&app, authorized("POST", TEST_MAILS, &admin, None)).await;
        assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);

        let stub = SmtpStub::start(SmtpStubAnswer::Takes).await;
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));
        let without_starttls = email_change(serde_json::json!({
            "host": "127.0.0.1",
            "port": stub.port,
            "tls": "starttls",
            "username": null,
            "password": null,
        }));
        let (status, _, _) = call(
            &app,
            authorized("PUT", EMAIL_SETTINGS, &admin, without_starttls),
        )
        .await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        let (status, _, answer) = call(&app, authorized("POST", TEST_MAILS, &admin, None)).await;
        assert_eq!(status, StatusCode::BAD_GATEWAY);
        assert_eq!(
            json(&answer),
            serde_json::json!({ "error": "smtp_tls_failed" })
        );
        assert!(stub.mails().is_empty());
    }

    #[tokio::test]
    async fn a_bulk_pass_is_only_for_admins_and_a_library_pass_only_for_a_library_a_provider_may_look_up(
    ) {
        let temp = TempDatabase::open();
        let manga = library_holding(&temp, series_in_library(&temp, "Berserk", "manga", false));
        let private = library_holding(&temp, series_in_library(&temp, "Diary", "manga", false));
        temp.db
            .setup_new_transaction(move |conn| {
                conn.execute(
                    "UPDATE library SET is_sensitive = 1 WHERE id = ?1",
                    [private],
                )
                .unwrap();
                Ok(())
            })
            .unwrap();
        let documents =
            library_holding(&temp, series_in_library(&temp, "Novel", "documents", false));
        let stub = ProviderStub::answering(StatusCode::OK, &[], ANILIST_SEARCH).await;
        let admin = logged_in(&temp, "alice", "admin");
        let member = logged_in(&temp, "bob", "member");
        let app = set_up_routes().with_state(asking(&temp, &stub));
        let library_pass = |library: i64| format!("/api/v1/libraries/{library}/metadata/scan");
        let library_rematch =
            |library: i64| format!("/api/v1/libraries/{library}/metadata/rematch");

        for (method, uri) in [
            ("POST", "/api/v1/metadata/scan".to_string()),
            ("POST", library_pass(manga)),
            ("POST", library_rematch(manga)),
            ("GET", "/api/v1/metadata/scan/status".to_string()),
        ] {
            let (status, _, body) = call(&app, authorized(method, &uri, &member, None)).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{method} {uri}");
            assert_eq!(
                json(&body),
                serde_json::json!({ "error": "forbidden" }),
                "{method} {uri}"
            );
        }
        for (library, expected, key) in [
            (999, StatusCode::NOT_FOUND, "not_found"),
            (private, StatusCode::CONFLICT, "sensitive_item"),
            (documents, StatusCode::CONFLICT, "no_metadata_provider"),
        ] {
            for uri in [library_pass(library), library_rematch(library)] {
                let (status, _, body) = call(&app, authorized("POST", &uri, &admin, None)).await;
                assert_eq!(status, expected, "{uri}");
                assert_eq!(json(&body), serde_json::json!({ "error": key }), "{uri}");
            }
        }

        let (_, _, body) = call(
            &app,
            authorized("GET", "/api/v1/metadata/scan/status", &admin, None),
        )
        .await;
        assert_eq!(
            json(&body),
            serde_json::json!({ "current": null, "last": null }),
            "no pass started"
        );
        assert!(stub.requests().is_empty());
    }

    /// Trimmed from Open Library's answers about The Great Gatsby on 2026-11-29: a search, which a
    /// search by key answers alike, and the work's page.
    const OPEN_LIBRARY_SEARCH: &str = r#"{"docs":[{"key":"/works/OL468431W",
      "title":"The Great Gatsby","author_name":["F. Scott Fitzgerald"],
      "first_publish_year":1925,"cover_i":10590366,"subject":["Fiction"]}]}"#;
    const OPEN_LIBRARY_WORK: &str = r#"{"key":"/works/OL468431W","title":"The Great Gatsby",
      "description":{"type":"/type/text","value":"A novel of the Jazz Age.\r\n\r\n----------\r\nAlso contained in:\r\n- [The Fitzgerald Reader](https://openlibrary.org/works/OL468551W)"},
      "subjects":["Fiction","Jazz Age","Long Island (N.Y.)"]}"#;

    #[tokio::test]
    async fn a_lookup_through_a_provider_without_its_key_is_refused_and_says_so() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let saga = series_in_library(&temp, "Saga", "comics", false);
        let stub = ProviderStub::answering(StatusCode::OK, &[], "{}").await;
        let app = set_up_routes().with_state(on_anilists_image_host(&temp, &stub));
        let candidates = format!("/api/v1/series/{saga}/metadata/candidates?provider=metron");
        let choose = format!("/api/v1/series/{saga}/metadata_source");
        let choice = serde_json::json!({ "external_id": "2020", "provider": "metron" });

        let (status, _, body) = call(&app, authorized("GET", &candidates, &admin, None)).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(
            json(&body),
            serde_json::json!({ "error": "provider_key_missing" })
        );

        let (status, _, body) = call(&app, authorized("PUT", &choose, &admin, Some(choice))).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(
            json(&body),
            serde_json::json!({ "error": "provider_key_missing" })
        );
        assert!(stub.seen().is_empty());
    }

    #[tokio::test]
    async fn an_admin_asks_another_provider_of_the_series_types_and_the_series_credits_it() {
        use axum::response::IntoResponse;

        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let mixed = series_in_library(&temp, "The Great Gatsby", "manga", false);
        let unrelated = series_in_library(&temp, "Unrelated", "books", false);
        temp.db
            .setup_new_transaction(move |conn| {
                conn.execute(
                    "INSERT INTO library_elements (library_id, series_id) \
                     SELECT library_id, ?1 FROM library_elements WHERE series_id = ?2",
                    [mixed, unrelated],
                )
                .unwrap();
                Ok(())
            })
            .unwrap();
        let gatsby = series_in_library(&temp, "Gatsby alone", "books", false);
        let stub = ProviderStub::routing(|uri| {
            let body = if uri.starts_with("/works/") {
                OPEN_LIBRARY_WORK
            } else {
                OPEN_LIBRARY_SEARCH
            };
            (StatusCode::OK, body).into_response()
        })
        .await;
        let app = set_up_routes().with_state(asking(&temp, &stub));
        let candidates = |series: i64, provider: &str| {
            format!("/api/v1/series/{series}/metadata/candidates?provider={provider}")
        };

        let (status, _, body) = call(
            &app,
            authorized("GET", &candidates(mixed, "openlibrary"), &admin, None),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let found = json(&body);
        assert_eq!(found["provider"], "openlibrary");
        assert_eq!(
            found["providers"],
            serde_json::json!([
                "anilist",
                "mangadex",
                "mangaupdates",
                "comicvine",
                "openlibrary",
                "wikidata"
            ]),
            "its own first"
        );
        assert_eq!(found["candidates"][0]["external_id"], "OL468431W");
        assert!(
            stub.seen()[0].uri.starts_with("/search.json"),
            "Open Library was asked, not AniList"
        );

        for (uri, key) in [
            (candidates(gatsby, "anilist"), "invalid_metadata_provider"),
            (candidates(gatsby, "goodreads"), "invalid_request"),
        ] {
            let (status, _, body) = call(&app, authorized("GET", &uri, &admin, None)).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{uri}");
            assert_eq!(json(&body), serde_json::json!({ "error": key }), "{uri}");
        }
        let refused = call(
            &app,
            authorized(
                "PUT",
                &format!("/api/v1/series/{gatsby}/metadata_source"),
                &admin,
                Some(serde_json::json!({ "external_id": "30002", "provider": "anilist" })),
            ),
        )
        .await;
        assert_eq!(refused.0, StatusCode::BAD_REQUEST);
        assert_eq!(
            json(&refused.2),
            serde_json::json!({ "error": "invalid_metadata_provider" })
        );

        let series = format!("/api/v1/series/{mixed}");
        let (_, _, before) = call(&app, authorized("GET", &series, &admin, None)).await;
        assert_eq!(json(&before)["metadata_provider"], serde_json::Value::Null);
        let (status, _, _) = call(
            &app,
            authorized(
                "PUT",
                &format!("/api/v1/series/{mixed}/metadata_source"),
                &admin,
                Some(serde_json::json!({ "external_id": "OL468431W", "provider": "openlibrary" })),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert_eq!(
            metadata_sources(&temp)[0].1,
            "openlibrary",
            "the match records the provider asked"
        );
        let (_, _, after) = call(&app, authorized("GET", &series, &admin, None)).await;
        assert_eq!(json(&after)["metadata_provider"], "openlibrary");
        assert_eq!(json(&after)["description"], "A novel of the Jazz Age.");
    }

    #[tokio::test]
    async fn a_books_series_is_looked_up_on_open_library_and_takes_its_details_but_no_cover() {
        use axum::response::IntoResponse;

        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let gatsby = series_in_library(&temp, "The Great Gatsby", "books", false);
        let volume = add_book(&temp, gatsby, "The Great Gatsby");
        let stub = ProviderStub::routing(|uri| {
            let body = if uri.starts_with("/works/") {
                OPEN_LIBRARY_WORK
            } else {
                OPEN_LIBRARY_SEARCH
            };
            (StatusCode::OK, body).into_response()
        })
        .await;
        // Open Library's own image host: candidates keep their addresses, and nothing fetches one.
        let app = set_up_routes().with_state(AppState {
            metadata: MetadataProviders::at_with_covers(
                &stub.url,
                "https://covers.openlibrary.org",
                Duration::from_secs(5),
            ),
            ..temp.state(Mailer::Disabled)
        });

        let (status, _, body) = call(
            &app,
            authorized(
                "GET",
                &format!("/api/v1/series/{gatsby}/metadata/candidates"),
                &admin,
                None,
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let found = json(&body);
        assert_eq!(found["provider"], "openlibrary");
        assert_eq!(
            found["candidates"][0],
            serde_json::json!({
                "external_id": "OL468431W",
                "title": "The Great Gatsby",
                "alternative_titles": [],
                "start_year": 1925,
                "end_year": null,
                "description": null,
                "cover_url": "https://covers.openlibrary.org/b/id/10590366-L.jpg",
                "authors": ["F. Scott Fitzgerald"],
                "tags": ["Fiction"],
                "score": null,
                "exact_match": true,
            })
        );

        let (status, _, _) = call(
            &app,
            authorized(
                "PUT",
                &format!("/api/v1/series/{gatsby}/metadata_source"),
                &admin,
                Some(serde_json::json!({ "external_id": "OL468431W" })),
            ),
        )
        .await;

        assert_eq!(status, StatusCode::NO_CONTENT);
        let (description, year, cover, author, tags) = temp
            .db
            .read_now(move |conn| {
                Ok(conn
                    .query_row(
                        "SELECT series.description, series.start_release_year, \
                         series.cover_image, books.author, books.tags \
                         FROM series JOIN books ON books.series = series.id WHERE books.id = ?1",
                        [volume],
                        |row| {
                            Ok((
                                row.get::<_, Option<String>>(0)?,
                                row.get::<_, Option<i64>>(1)?,
                                row.get::<_, Option<String>>(2)?,
                                row.get::<_, String>(3)?,
                                row.get::<_, String>(4)?,
                            ))
                        },
                    )
                    .unwrap())
            })
            .unwrap();
        assert_eq!(description.as_deref(), Some("A novel of the Jazz Age."));
        assert_eq!(year, Some(1925));
        assert_eq!(cover, None, "Open Library's covers are never fetched");
        assert_eq!(author, "F. Scott Fitzgerald");
        assert_eq!(tags, "Fiction,Jazz Age");
        assert_eq!(
            metadata_sources(&temp),
            [(
                gatsby,
                "openlibrary".to_string(),
                "OL468431W".to_string(),
                "admin".to_string()
            )]
        );
        assert_eq!(
            stub.seen().len(),
            3,
            "a search, then a search by key and the work's page"
        );
    }

    #[tokio::test]
    async fn the_library_s_series_list_sends_each_match_s_score() {
        let temp = TempDatabase::open();
        let member = logged_in(&temp, "bob", "member");
        let vinland = series_in_library(&temp, "Vinland Saga", "manga", false);
        let manga = library_holding(&temp, vinland);
        let unscored = series_in_library(&temp, "Monster", "manga", false);
        let unmatched = series_in_library(&temp, "Pluto", "manga", false);
        temp.db
            .setup_new_transaction(move |conn| {
                for series in [unscored, unmatched] {
                    conn.execute(
                        "INSERT INTO library_elements (library_id, series_id) VALUES (?1, ?2)",
                        [manga, series],
                    )
                    .unwrap();
                }
                conn.execute(
                    "INSERT INTO series_metadata_sources \
                     (series_id, provider, external_id, matched_by, matched_at, score) \
                     VALUES (?1, 'anilist', '30642', 'admin', 1, 87), \
                     (?2, 'anilist', '30001', 'auto', 1, NULL)",
                    [vinland, unscored],
                )
                .unwrap();
                Ok(())
            })
            .unwrap();
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));

        let (status, _, body) = call(
            &app,
            authorized(
                "GET",
                &format!("/api/v1/libraries/{manga}/series"),
                &member,
                None,
            ),
        )
        .await;

        assert_eq!(status, StatusCode::OK);
        let scores: Vec<(String, serde_json::Value)> = json(&body)
            .as_array()
            .unwrap()
            .iter()
            .map(|series| {
                (
                    series["name"].as_str().unwrap().to_string(),
                    series["score"].clone(),
                )
            })
            .collect();
        assert_eq!(
            scores,
            [
                ("Monster".to_string(), serde_json::Value::Null),
                ("Pluto".to_string(), serde_json::Value::Null),
                ("Vinland Saga".to_string(), serde_json::json!(87)),
            ]
        );
    }

    /// `request` as it reaches the router from the client at `address`, as `serve` tells it.
    fn from_client(mut request: Request<Body>, address: &str) -> Request<Body> {
        let address: std::net::SocketAddr = address.parse().unwrap();
        request
            .extensions_mut()
            .insert(axum::extract::ConnectInfo(address));
        request
    }

    /// Sends `request` from 203.0.113.7; answers its status, its body and everything it logged.
    async fn audited(app: &Router, request: Request<Body>) -> (StatusCode, Vec<u8>, String) {
        let ((status, _, body), logged) =
            capture_logs_of(call(app, from_client(request, "203.0.113.7:50000"))).await;
        (status, body, logged)
    }

    /// The one audit line in `logged`, which must hold exactly one.
    fn audit_line(logged: &str) -> &str {
        let lines: Vec<&str> = logged
            .lines()
            .filter(|line| line.contains("event="))
            .collect();
        assert_eq!(lines.len(), 1, "{logged}");
        lines[0]
    }

    fn assert_holds(line: &str, parts: &[&str]) {
        for part in parts {
            assert!(line.contains(part), "{part:?} missing from {line}");
        }
    }

    #[tokio::test]
    async fn a_failed_login_logs_the_account_and_the_client_but_nothing_typed() {
        let temp = TempDatabase::open();
        add_alice_with_password(&temp).await;
        let alice = id_of(&temp, "alice");
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));
        let login = |name: &str, password: &str| {
            post_json(
                "/api/v1/auth/login",
                serde_json::json!({
                    "username_or_email": name,
                    "password": password,
                    "device_name": "phone",
                    "platform": "ios",
                }),
            )
        };

        let (status, _, logged) = audited(&app, login("alice", "Tr0ub4dor wrong guess")).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        let line = audit_line(&logged);
        assert_holds(
            line,
            &[
                "WARN",
                r#"event="login_failed""#,
                &format!("user_id={alice}"),
                r#"step="password""#,
                "client=203.0.113.7",
            ],
        );
        assert!(!logged.contains("Tr0ub4dor"), "{logged}");
        assert!(!logged.contains("alice"), "the typed name: {logged}");

        let (status, _, logged) =
            audited(&app, login("mallory@example.com", "another guess")).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        let line = audit_line(&logged);
        assert_holds(line, &[r#"event="login_failed""#, "client=203.0.113.7"]);
        assert!(
            !line.contains("user_id"),
            "no account has that name: {line}"
        );
        assert!(!logged.contains("mallory"), "{logged}");

        let (status, body, logged) = audited(&app, log_in_as_alice()).await;
        assert_eq!(status, StatusCode::OK);
        assert!(!logged.contains("event="), "a login that worked: {logged}");
        let session = json(&body)["session_token"].as_str().unwrap().to_string();

        enroll_over_http(&app, &session).await;
        let challenge = challenge_token(&app).await;
        let wrong_code = authorized(
            "POST",
            "/api/v1/auth/login/totp",
            &challenge,
            Some(serde_json::json!({ "code": "975318" })),
        );
        let (status, _, logged) = audited(&app, wrong_code).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let line = audit_line(&logged);
        assert_holds(
            line,
            &[
                "WARN",
                r#"event="login_failed""#,
                &format!("user_id={alice}"),
                r#"step="code""#,
                "client=203.0.113.7",
            ],
        );
        assert!(!logged.contains("975318"), "{logged}");
        assert!(!logged.contains(&challenge), "{logged}");
    }

    #[tokio::test]
    async fn ending_sessions_a_new_password_and_an_admins_changes_each_log_one_line() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "carol", "admin");
        let carol = id_of(&temp, "carol");
        add_alice_with_password(&temp).await;
        let alice = id_of(&temp, "alice");
        add_session(
            &temp,
            alice,
            "d1",
            "alice-1",
            "alice-refresh-1",
            unix_now() + 600,
        );
        add_session(
            &temp,
            alice,
            "d2",
            "alice-2",
            "alice-refresh-2",
            unix_now() + 600,
        );
        add_session(
            &temp,
            alice,
            "d3",
            "alice-3",
            "alice-refresh-3",
            unix_now() + 600,
        );
        let second: i64 = temp
            .db
            .read_now(|conn| {
                Ok(conn
                    .query_row(
                        "SELECT session_id FROM sessions WHERE device_id = 'd2'",
                        [],
                        |row| row.get(0),
                    )
                    .unwrap())
            })
            .unwrap();
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));
        let mut logs = String::new();

        let end = authorized(
            "DELETE",
            &format!("/api/v1/account/sessions/{second}"),
            "alice-1",
            None,
        );
        let (status, _, logged) = audited(&app, end).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert_holds(
            audit_line(&logged),
            &[
                "INFO",
                r#"event="sessions_ended""#,
                r#"reason="signed_out_device""#,
                &format!("user_id={alice}"),
                &format!("session_id={second}"),
                "client=203.0.113.7",
            ],
        );
        logs += &logged;

        // An IPv4 client reaching a server that listens on `::` arrives IPv4-mapped.
        let logout = from_client(
            post_with_bearer("/api/v1/auth/logout", "alice-refresh-3"),
            "[::ffff:198.51.100.4]:50000",
        );
        let ((status, _, _), logged) = capture_logs_of(call(&app, logout)).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        let line = audit_line(&logged);
        assert_holds(
            line,
            &[
                r#"event="sessions_ended""#,
                r#"reason="logout""#,
                &format!("user_id={alice}"),
                "client=198.51.100.4",
            ],
        );
        assert!(!line.contains("ffff"), "{line}");
        logs += &logged;
        let (status, _, logged) = audited(
            &app,
            post_with_bearer("/api/v1/auth/logout", "no-such-token"),
        )
        .await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert!(!logged.contains("event="), "no session ended: {logged}");

        let change = serde_json::json!({
            "current_password": "correct horse battery",
            "new_password": "Second Secret Password",
            "new_password_repeat": "Second Secret Password",
        });
        let request = authorized("PUT", "/api/v1/account/password", "alice-1", Some(change));
        let (status, _, logged) = audited(&app, request).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert_holds(
            audit_line(&logged),
            &[
                r#"event="password_changed""#,
                &format!("user_id={alice}"),
                r#"sessions_ended="others""#,
                "client=203.0.113.7",
            ],
        );
        logs += &logged;

        let request = authorized(
            "POST",
            &format!("/api/v1/users/{alice}/password_reset_code"),
            &admin,
            None,
        );
        let (status, body, logged) = audited(&app, request).await;
        assert_eq!(status, StatusCode::OK);
        assert!(!logged.contains("event="), "a code handed out: {logged}");
        logs += &logged;
        let code = json(&body)["code"].as_str().unwrap().to_string();
        let reset = post_json(
            "/api/v1/auth/password_reset/confirm",
            serde_json::json!({
                "email": "alice@example.com",
                "code": code,
                "new_password": "Third Secret Password",
                "new_password_repeat": "Third Secret Password",
            }),
        );
        let (status, _, logged) = audited(&app, reset).await;
        assert_eq!(status, StatusCode::OK);
        assert_holds(
            audit_line(&logged),
            &[
                r#"event="password_reset""#,
                &format!("user_id={alice}"),
                r#"sessions_ended="all""#,
                "client=203.0.113.7",
            ],
        );
        logs += &logged;

        for (method, uri, event, extra) in [
            (
                "PUT",
                format!("/api/v1/users/{alice}/disabled"),
                "account_disabled",
                "",
            ),
            (
                "DELETE",
                format!("/api/v1/users/{alice}/two_factor"),
                "two_factor_removed",
                "was_on=false",
            ),
            (
                "DELETE",
                format!("/api/v1/users/{alice}"),
                "account_deleted",
                "",
            ),
        ] {
            let (status, _, logged) = audited(&app, authorized(method, &uri, &admin, None)).await;
            assert!(status.is_success(), "{uri}: {status}");
            assert_holds(
                audit_line(&logged),
                &[
                    "INFO",
                    &format!(r#"event="{event}""#),
                    &format!("admin_id={carol}"),
                    &format!("user_id={alice}"),
                    r#"sessions_ended="all""#,
                    extra,
                    "client=203.0.113.7",
                ],
            );
            logs += &logged;
        }

        for secret in [
            "correct horse battery",
            "Second Secret Password",
            "Third Secret Password",
            code.as_str(),
            "alice-refresh-3",
            "alice-1",
            &hash_token("alice-refresh-3"),
            &hash_token("alice-1"),
            "carol-session",
            &hash_token("carol-session"),
        ] {
            assert!(!logs.contains(secret), "{secret} logged: {logs}");
        }
    }

    #[tokio::test]
    async fn an_admin_hands_out_invites_and_opens_or_closes_sign_up() {
        let temp = TempDatabase::open();
        let carol = logged_in(&temp, "carol", "admin");
        let bob = logged_in(&temp, "bob", "member");
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));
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

    /// The eight auth routes the pace applies to, each with a body its handler can't read: the
    /// pace counts the request before anything else is read.
    const PACED_ROUTES: [&str; 8] = [
        "/api/v1/auth/register",
        "/api/v1/auth/verify_email",
        "/api/v1/auth/verify_email/resend",
        "/api/v1/auth/login",
        "/api/v1/auth/login/totp",
        "/api/v1/auth/login/recovery_code",
        "/api/v1/auth/password_reset",
        "/api/v1/auth/password_reset/confirm",
    ];

    fn paced_app(temp: &TempDatabase) -> Router {
        set_up_routes().with_state(AppState {
            auth_limits: AuthLimits::new(AUTH_PACE),
            ..temp.state(Mailer::Disabled)
        })
    }

    async fn from(app: &Router, uri: &str, address: &str) -> (StatusCode, HeaderMap, Vec<u8>) {
        let request = post_with_bearer(uri, "no-such-token");
        call(app, from_client(request, address)).await
    }

    #[tokio::test]
    async fn each_auth_route_takes_ten_requests_a_minute_from_a_client() {
        let temp = TempDatabase::open();
        let app = paced_app(&temp);

        for (host, uri) in PACED_ROUTES.iter().enumerate() {
            let address = format!("203.0.113.{}:5000", host + 1);
            for _ in 0..10 {
                let (status, _, _) = from(&app, uri, &address).await;
                assert_ne!(status, StatusCode::TOO_MANY_REQUESTS, "{uri}");
            }
            let (status, headers, body) = from(&app, uri, &address).await;
            assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{uri}");
            assert_eq!(headers.get("retry-after").unwrap(), "6", "{uri}");
            assert_eq!(
                json(&body),
                serde_json::json!({ "error": "too_many_attempts" })
            );
        }

        let (status, _, _) = from(&app, "/api/v1/auth/login", "198.51.100.1:5000").await;
        assert_ne!(
            status,
            StatusCode::TOO_MANY_REQUESTS,
            "another client is counted apart"
        );
        for uri in ["/api/v1/auth/refresh", "/api/v1/auth/logout"] {
            for _ in 0..20 {
                let (status, _, _) = from(&app, uri, "203.0.113.1:5000").await;
                assert_ne!(status, StatusCode::TOO_MANY_REQUESTS, "{uri} isn't paced");
            }
        }
    }

    #[tokio::test]
    async fn a_client_shares_its_ten_among_the_auth_routes() {
        let temp = TempDatabase::open();
        let app = paced_app(&temp);

        for uri in PACED_ROUTES.iter().chain(&PACED_ROUTES[..2]) {
            let (status, _, _) = from(&app, uri, "[2001:db8::1]:5000").await;
            assert_ne!(status, StatusCode::TOO_MANY_REQUESTS, "{uri}");
        }
        let (status, _, _) = from(&app, "/api/v1/auth/login", "[2001:db8::2]:5000").await;
        assert_eq!(
            status,
            StatusCode::TOO_MANY_REQUESTS,
            "the 11th, from another address in the same /64"
        );
    }

    #[tokio::test]
    async fn a_paced_request_without_a_client_address_is_a_logged_server_fault() {
        let temp = TempDatabase::open();
        let app = paced_app(&temp);

        let ((status, _, body), logged) =
            capture_logs_of(call(&app, post_with_bearer("/api/v1/auth/login", "x"))).await;

        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(
            json(&body),
            serde_json::json!({ "error": "internal_error" })
        );
        assert!(logged.contains("no client address"), "{logged}");
    }

    /// Users with a live session each, their tokens their names; their ids in the same order.
    fn viewers(temp: &TempDatabase, names: &[&'static str], expires_in: i64) -> Vec<i64> {
        names
            .iter()
            .map(|name| {
                let user = temp
                    .db
                    .setup_new_transaction(move |conn| Ok(insert_user(conn, name)))
                    .unwrap();
                let refresh = format!("{name}-refresh");
                add_session(temp, user, "d1", name, &refresh, unix_now() + expires_in);
                user
            })
            .collect()
    }

    fn new_room_body() -> serde_json::Value {
        serde_json::json!({
            "server_id": "jf-1",
            "server_name": "Home",
            "item": {"id": "m1", "kind": "movie", "title": "A Movie"},
            "position_ms": 12_000,
        })
    }

    /// Starts a room as `token`: its id and code.
    async fn start_room(app: &Router, token: &str) -> (String, String) {
        let request = authorized("POST", "/api/v1/watch_rooms", token, Some(new_room_body()));
        let (status, _, body) = call(app, request).await;
        assert_eq!(status, StatusCode::CREATED);
        let room = json(&body);
        (
            room["id"].as_str().unwrap().to_string(),
            room["code"].as_str().unwrap().to_string(),
        )
    }

    async fn join_room(app: &Router, token: &str, code: &str) -> (StatusCode, HeaderMap, Vec<u8>) {
        let body = serde_json::json!({ "code": code });
        let uri = "/api/v1/watch_room_memberships";
        call(app, authorized("POST", uri, token, Some(body))).await
    }

    fn unix_ms_now() -> i64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64
    }

    #[tokio::test]
    async fn two_people_start_join_steer_and_leave_a_room() {
        let temp = TempDatabase::open();
        let ids = viewers(&temp, &["alice", "bob"], 600);
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));

        let request = authorized(
            "POST",
            "/api/v1/watch_rooms",
            "alice",
            Some(new_room_body()),
        );
        let (status, headers, body) = call(&app, request).await;
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(
            headers["cache-control"], "no-store",
            "the answer holds the code"
        );
        let room = json(&body);
        let id = room["id"].as_str().unwrap().to_string();
        let code = room["code"].as_str().unwrap().to_string();
        assert_eq!(room["server_id"], "jf-1");
        assert_eq!(room["server_name"], "Home");
        let state = &room["state"];
        assert_eq!(
            state["item"],
            serde_json::json!({"id": "m1", "kind": "movie", "title": "A Movie", "show_title": null})
        );
        assert_eq!(
            (
                &state["playing"],
                &state["waiting"],
                &state["position_ms"],
                &state["revision"]
            ),
            (
                &serde_json::json!(false),
                &serde_json::json!(false),
                &serde_json::json!(12_000),
                &serde_json::json!(1)
            )
        );
        assert_eq!(
            room["members"],
            serde_json::json!([
                {"user_id": ids[0], "username": "alice", "ready": false, "connected": false}
            ])
        );
        let server_time = room["server_time_ms"].as_i64().unwrap();
        assert!(
            (server_time - unix_ms_now()).abs() < 60_000,
            "{server_time}"
        );

        let (status, _, body) = join_room(&app, "bob", &code.to_lowercase()).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json(&body)["members"][1]["username"], "bob");

        let pause = serde_json::json!({"action": "pause", "position_ms": 30_000});
        let uri = format!("/api/v1/watch_rooms/{id}/commands");
        let (status, _, body) = call(&app, authorized("POST", &uri, "bob", Some(pause))).await;
        assert_eq!(status, StatusCode::OK);
        let paused = json(&body)["state"].clone();
        assert_eq!(paused["playing"], false);
        assert_eq!(paused["position_ms"], 30_000);
        assert_eq!(paused["revision"], 2);

        let room_uri = format!("/api/v1/watch_rooms/{id}");
        let (status, _, body) = call(&app, authorized("GET", &room_uri, "alice", None)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json(&body)["state"], paused);

        for command in [
            serde_json::json!({"action": "rewind"}),
            serde_json::json!({"action": "seek"}),
            serde_json::json!({"action": "seek", "position_ms": -1}),
        ] {
            let (status, _, body) = call(
                &app,
                authorized("POST", &uri, "alice", Some(command.clone())),
            )
            .await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{command}");
            assert_eq!(json(&body), serde_json::json!({"error": "invalid_request"}));
        }

        let leave = format!("/api/v1/watch_rooms/{id}/my_membership");
        let (status, _, _) = call(&app, authorized("DELETE", &leave, "bob", None)).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        let (status, _, _) = call(&app, authorized("GET", &room_uri, "bob", None)).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let (_, _, body) = call(&app, authorized("GET", &room_uri, "alice", None)).await;
        assert_eq!(json(&body)["members"].as_array().unwrap().len(), 1);

        let (status, _, _) = call(&app, authorized("DELETE", &leave, "alice", None)).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        let (status, _, body) = call(&app, authorized("GET", &room_uri, "alice", None)).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(json(&body), serde_json::json!({"error": "not_found"}));
    }

    #[tokio::test]
    async fn a_room_is_hidden_from_everyone_outside_it_and_turns_the_eleventh_away() {
        let temp = TempDatabase::open();
        let names = [
            "alice", "bob", "carol", "dave", "erin", "frank", "grace", "heidi", "ivan", "judy",
            "mallory",
        ];
        viewers(&temp, &names, 600);
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));
        let (id, code) = start_room(&app, "alice").await;

        for (method, uri, body) in [
            ("GET", format!("/api/v1/watch_rooms/{id}"), None),
            ("GET", format!("/api/v1/watch_rooms/{id}/events"), None),
            (
                "POST",
                format!("/api/v1/watch_rooms/{id}/commands"),
                Some(serde_json::json!({"action": "play", "position_ms": 0})),
            ),
            (
                "DELETE",
                format!("/api/v1/watch_rooms/{id}/my_membership"),
                None,
            ),
        ] {
            let (status, _, answer) = call(&app, authorized(method, &uri, "mallory", body)).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{method} {uri}");
            assert_eq!(json(&answer), serde_json::json!({"error": "not_found"}));
        }

        for name in &names[1..10] {
            let (status, _, _) = join_room(&app, name, &code).await;
            assert_eq!(status, StatusCode::OK, "{name}");
        }
        let (status, _, body) = join_room(&app, "mallory", &code).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(json(&body), serde_json::json!({"error": "room_full"}));
    }

    #[tokio::test]
    async fn wrong_room_codes_answer_404_then_429_with_retry_after() {
        let temp = TempDatabase::open();
        viewers(&temp, &["alice", "mallory"], 600);
        let app = set_up_routes().with_state(temp.state(Mailer::Disabled));
        let (_, code) = start_room(&app, "alice").await;
        let wrong = if code == "AAAAAAAA" {
            "BBBBBBBB"
        } else {
            "AAAAAAAA"
        };

        for _ in 0..10 {
            let (status, _, body) = join_room(&app, "mallory", wrong).await;
            assert_eq!(status, StatusCode::NOT_FOUND);
            assert_eq!(json(&body), serde_json::json!({"error": "not_found"}));
        }
        let (status, headers, body) = join_room(&app, "mallory", &code).await;
        assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(headers["retry-after"], "6");
        assert_eq!(
            json(&body),
            serde_json::json!({"error": "too_many_room_codes"})
        );
    }

    /// The event's name and its data, or `None` for a keep-alive.
    fn sse_event(frame: &[u8]) -> Option<(String, serde_json::Value)> {
        let text = std::str::from_utf8(frame).unwrap();
        if text == ":\n\n" {
            return None;
        }
        let name = text.lines().find_map(|line| line.strip_prefix("event: "));
        let data = text.lines().find_map(|line| line.strip_prefix("data: "));
        Some((
            name.unwrap().to_string(),
            serde_json::from_str(data.unwrap()).unwrap(),
        ))
    }

    /// The stream's next frame as [`sse_event`] reads it; `None` once the stream ended.
    async fn next_sse(
        frames: &mut axum::body::BodyDataStream,
    ) -> Option<Option<(String, serde_json::Value)>> {
        use futures::StreamExt;
        let frame = frames.next().await?;
        Some(sse_event(&frame.unwrap()))
    }

    #[tokio::test(start_paused = true)]
    async fn a_rooms_events_stream_its_changes_keep_alive_and_end_with_the_session() {
        let temp = TempDatabase::open();
        viewers(&temp, &["alice"], 25);
        viewers(&temp, &["bob"], 600);
        let state = temp.state(Mailer::Disabled);
        let rooms = state.watch_rooms.clone();
        let app = set_up_routes().with_state(state);
        let (id, code) = start_room(&app, "alice").await;

        let uri = format!("/api/v1/watch_rooms/{id}/events");
        let response = app
            .clone()
            .oneshot(authorized("GET", &uri, "alice", None))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let headers = response.headers();
        assert_eq!(headers["content-type"], "text/event-stream");
        assert_eq!(headers["cache-control"], "no-cache");
        assert_eq!(headers["x-accel-buffering"], "no");
        let mut frames = response.into_body().into_data_stream();

        let started = tokio::time::Instant::now();
        let (name, first) = next_sse(&mut frames).await.unwrap().unwrap();
        assert_eq!(
            (name.as_str(), &first["revision"]),
            ("state", &serde_json::json!(1))
        );
        let (name, members) = next_sse(&mut frames).await.unwrap().unwrap();
        assert_eq!(name, "members");
        assert_eq!(members[0]["connected"], true);

        join_room(&app, "bob", &code).await;
        let (name, members) = next_sse(&mut frames).await.unwrap().unwrap();
        assert_eq!(
            (name.as_str(), members[1]["username"].as_str()),
            ("members", Some("bob"))
        );

        let commands = format!("/api/v1/watch_rooms/{id}/commands");
        let play = serde_json::json!({"action": "play", "position_ms": 90_000});
        call(&app, authorized("POST", &commands, "bob", Some(play))).await;
        let (name, sought) = next_sse(&mut frames).await.unwrap().unwrap();
        assert_eq!(
            (name.as_str(), &sought["position_ms"]),
            ("state", &serde_json::json!(90_000))
        );

        assert_eq!(sought["waiting"], true);

        let ready = serde_json::json!({"action": "ready", "revision": sought["revision"]});
        call(&app, authorized("POST", &commands, "alice", Some(ready))).await;
        let (name, members) = next_sse(&mut frames).await.unwrap().unwrap();
        assert_eq!(
            (name.as_str(), &members[0]["ready"]),
            ("members", &serde_json::json!(true))
        );
        let (name, playing) = next_sse(&mut frames).await.unwrap().unwrap();
        assert_eq!(
            (name.as_str(), &playing["waiting"]),
            ("state", &serde_json::json!(false)),
            "bob has no stream open, so alice is everyone the wait waits for"
        );

        for seconds in [10, 20] {
            assert_eq!(next_sse(&mut frames).await, Some(None), "a keep-alive");
            assert_eq!(started.elapsed().as_secs(), seconds);
        }
        assert!(
            next_sse(&mut frames).await.is_none(),
            "the stream ends with alice's session, 25 s in"
        );
        assert!(
            started.elapsed() <= Duration::from_secs(25),
            "{:?}",
            started.elapsed()
        );
        // As the server does once a body has ended.
        drop(frames);
        let members = rooms
            .view(&id, 2, crate::routes::watch_rooms::Now::current())
            .unwrap()
            .members;
        assert!(!members[0].connected, "and stops counting her as connected");
    }

    #[tokio::test]
    async fn closing_every_room_ends_its_streams_with_ended() {
        use futures::StreamExt;

        let temp = TempDatabase::open();
        viewers(&temp, &["alice"], 600);
        let state = temp.state(Mailer::Disabled);
        let rooms = state.watch_rooms.clone();
        let app = set_up_routes().with_state(state);
        let (id, _) = start_room(&app, "alice").await;
        let uri = format!("/api/v1/watch_rooms/{id}/events");
        let response = app
            .oneshot(authorized("GET", &uri, "alice", None))
            .await
            .unwrap();
        let mut frames = response.into_body().into_data_stream();
        frames.next().await;
        frames.next().await;

        rooms.close_all();
        let ended = frames.next().await.unwrap().unwrap();
        assert_eq!(
            sse_event(&ended),
            Some(("ended".to_string(), serde_json::json!({})))
        );
        assert!(frames.next().await.is_none());
    }
}
