use std::{net::SocketAddr, path::Path, sync::Arc};

use axum::{
    routing::{delete, get, patch, post, put},
    Router,
};
use axum_server::Handle;
use tokio::net::TcpListener;
use tracing::info;

use crate::{
    app_state::CoreState,
    book_module::BooksModule,
    error_types::RoutingErrors,
    listener::{
        serve, stop_on_signal, Certificate, CERTIFICATE_CHECK_INTERVAL, CONNECTION_TIME_LIMIT,
    },
    modules::{ModuleConflict, ModuleId, Modules},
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
        libraries::{add_library, delete_library, get_libraries, update_library},
        locales::{
            add_locale, delete_locale_text, get_translations, list_locale_texts, list_locales,
            list_managed_locales, save_locale_text, update_locale,
        },
        scans::{scan_all_directories, scan_directory, scan_status},
        settings::{get_settings, replace_settings},
        totp::{
            disable_totp, finalize_totp_set_up, renew_totp_recovery_codes, sign_in_totp,
            sign_in_totp_with_recovery_code, totp_start_set_up, totp_status,
        },
        users::{
            create_reset_code, disable_user, enable_user, list_users, remove_user,
            turn_off_two_factor, update_user,
        },
    },
    video_module::VideoModule,
};

/// Binds to `address` and serves the API, and the admin page in `admin_page` if there is one —
/// over HTTPS only when there is a `certificate`, which is read again once a day — until Ctrl-C
/// or SIGTERM stops it.
pub async fn start_server(
    core: CoreState,
    address: SocketAddr,
    admin_page: Option<&Path>,
    certificate: Option<Certificate>,
) -> Result<(), RoutingErrors> {
    let modules = core.modules.clone();
    let router = with_admin_page(app(core), admin_page);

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
        modules.stopping();
    });
    serve(router, listener, tls, handle, CONNECTION_TIME_LIMIT).await?;
    info!("Server stopped");
    Ok(())
}

/// The modules compiled into the server.
pub fn server_modules(books: BooksModule, video: VideoModule) -> Result<Modules, ModuleConflict> {
    Modules::new(vec![Arc::new(books), Arc::new(video)])
}

/// Everything the server answers: `/health`, and under `/api/v1` the core's routes with each
/// module's in `core.modules`.
pub fn app(core: CoreState) -> Router {
    let api = core
        .modules
        .iter()
        .fold(core_routes().with_state(core.clone()), |api, module| {
            let routes = module.router(&core);
            match module.id() {
                // The apps already released call books' and video's paths without a module's name.
                ModuleId::Books | ModuleId::Video => api.merge(routes),
                ModuleId::Music => api.nest(&format!("/{}", module.id()), routes),
            }
        });
    // The fallbacks last: `method_not_allowed_fallback` reaches only the routes already there.
    Router::new()
        .route("/health", get(ping_server))
        .nest("/api/v1", api)
        .fallback(not_found)
        .method_not_allowed_fallback(method_not_allowed)
}

/// The whole app as the server builds it, for route tests: books' parts from `state`, and video
/// with rooms of its own.
#[cfg(test)]
pub(crate) fn test_app(state: crate::book_module::BooksState) -> Router {
    use crate::{book_module::BooksState, routes::watch_rooms::WatchRooms};
    let BooksState {
        core,
        provider_keys,
        metadata,
        metadata_jobs,
    } = state;
    let books = BooksModule::new(provider_keys, metadata, metadata_jobs);
    let modules = server_modules(books, VideoModule::new(WatchRooms::new()))
        .expect("the server's modules register");
    app(CoreState { modules, ..core })
}

/// The core alone, with no module, for the core's route tests.
#[cfg(test)]
pub(crate) fn core_app(core: CoreState) -> Router {
    app(CoreState {
        modules: Modules::default(),
        ..core
    })
}

/// The core's routes, relative to `/api/v1`. Routes mapped to `not_implemented` are placeholders
/// whose handlers don't exist yet.
fn core_routes() -> Router<CoreState> {
    Router::new()
        .route("/scan", post(scan_all_directories))
        .route("/scan/status", get(scan_status))
        .route("/libraries", get(get_libraries).post(add_library))
        .route(
            "/libraries/{id}",
            patch(update_library).delete(delete_library),
        )
        .route("/directories", get(list_directories).post(add_directory))
        .route("/directories/{id}", delete(remove_directory))
        .route("/directories/{id}/scan", post(scan_directory))
        .route(
            "/email/settings",
            get(get_email_settings)
                .put(set_email_settings)
                .delete(remove_email_settings),
        )
        .route("/email/test_mails", post(send_test_mail))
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
        )
}

#[cfg(test)]
mod tests {
    use axum::{
        body::{to_bytes, Body},
        http::{Request, StatusCode},
    };
    use tower::ServiceExt;

    use std::time::Duration;

    use axum::Router;

    use crate::{
        app_state::CoreState,
        book_module::BooksState,
        metadata::MetadataProviders,
        routes::email_helper::Mailer,
        test_support::{
            add_session, authorized, call, insert_user, json, test_provider_keys, unix_now,
            unused_port, TempDatabase,
        },
    };

    use super::test_app;
    use crate::test_support::{bare, guarded, logged_in};

    #[tokio::test]
    async fn health_answers_pong_through_the_router() {
        let temp = TempDatabase::open();
        let app = test_app(temp.state(Mailer::Disabled));

        let response = app
            .oneshot(Request::get("/health").body(Body::empty()).unwrap())
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        let body = to_bytes(response.into_body(), 1024).await.unwrap();
        assert_eq!(&body[..], b"pong");
    }

    #[tokio::test]
    async fn every_route_answers_on_its_new_path_and_the_old_paths_are_gone() {
        let temp = TempDatabase::open();
        let member = logged_in(&temp, "bob", "member");
        let admin = logged_in(&temp, "alice", "admin");
        let app = test_app(temp.state(Mailer::Disabled));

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
    async fn an_unknown_path_answers_404_json_and_a_wrong_method_405_json() {
        let temp = TempDatabase::open();
        let app = test_app(temp.state(Mailer::Disabled));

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

    /// Every route of the core's except `/health`, `GET /api/v1/server`, the public
    /// `/api/v1/auth/…` routes and the catalog's reads (`GET /api/v1/locales`,
    /// `GET /api/v1/locales/{code}/translations`). A route added to the core, books or video
    /// belongs in its owner's list, so the tests below prove it can't be reached without a login
    /// and that its owner alone serves it.
    const CORE_GUARDED_ROUTES: &[(&str, &str)] = &[
        ("POST", "/api/v1/scan"),
        ("GET", "/api/v1/scan/status"),
        ("GET", "/api/v1/libraries"),
        ("POST", "/api/v1/libraries"),
        ("PATCH", "/api/v1/libraries/1"),
        ("DELETE", "/api/v1/libraries/1"),
        ("GET", "/api/v1/directories"),
        ("POST", "/api/v1/directories"),
        ("DELETE", "/api/v1/directories/1"),
        ("POST", "/api/v1/directories/1/scan"),
        ("GET", "/api/v1/email/settings"),
        ("PUT", "/api/v1/email/settings"),
        ("DELETE", "/api/v1/email/settings"),
        ("POST", "/api/v1/email/test_mails"),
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
    ];

    /// Every route of books'.
    const BOOKS_GUARDED_ROUTES: &[(&str, &str)] = &[
        ("GET", "/api/v1/libraries/1/series"),
        ("GET", "/api/v1/libraries/1/tags"),
        ("GET", "/api/v1/libraries/1/authors"),
        ("PUT", "/api/v1/libraries/1/series/1"),
        ("DELETE", "/api/v1/libraries/1/series/1"),
        ("PUT", "/api/v1/libraries/1/cover"),
        ("DELETE", "/api/v1/libraries/1/cover"),
        ("PUT", "/api/v1/libraries/1/reading_mode"),
        ("DELETE", "/api/v1/libraries/1/reading_mode"),
        ("POST", "/api/v1/libraries/1/metadata/scan"),
        ("POST", "/api/v1/libraries/1/metadata/rematch"),
        ("GET", "/api/v1/series"),
        ("GET", "/api/v1/series/1"),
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
        ("GET", "/api/v1/search"),
    ];

    /// Every route of video's.
    const VIDEO_GUARDED_ROUTES: &[(&str, &str)] = &[
        ("POST", "/api/v1/watch_rooms"),
        ("GET", "/api/v1/watch_rooms/1"),
        ("GET", "/api/v1/watch_rooms/1/events"),
        ("POST", "/api/v1/watch_rooms/1/commands"),
        ("DELETE", "/api/v1/watch_rooms/1/my_membership"),
        ("POST", "/api/v1/watch_room_memberships"),
    ];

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
        let app = test_app(temp.state(Mailer::Disabled));

        let routes = CORE_GUARDED_ROUTES
            .iter()
            .chain(BOOKS_GUARDED_ROUTES)
            .chain(VIDEO_GUARDED_ROUTES);
        for &(method, uri) in routes {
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

    #[tokio::test]
    async fn each_guarded_route_is_answered_by_the_core_or_by_its_own_module_only() {
        use crate::{
            book_module::BooksModule,
            modules::{Module, Modules},
            routes::watch_rooms::WatchRooms,
            video_module::VideoModule,
        };
        use std::sync::Arc;

        let temp = TempDatabase::open();
        let books = || -> Arc<dyn Module> {
            let BooksState {
                provider_keys,
                metadata,
                metadata_jobs,
                ..
            } = temp.state(Mailer::Disabled);
            Arc::new(BooksModule::new(provider_keys, metadata, metadata_jobs))
        };
        let video = || -> Arc<dyn Module> { Arc::new(VideoModule::new(WatchRooms::new())) };

        for (modules, with_books, with_video) in [
            (vec![], false, false),
            (vec![books()], true, false),
            (vec![video()], false, true),
        ] {
            let app = super::app(CoreState {
                modules: Modules::new(modules).unwrap(),
                ..temp.core_state(Mailer::Disabled)
            });
            for (routes, served) in [
                (CORE_GUARDED_ROUTES, true),
                (BOOKS_GUARDED_ROUTES, with_books),
                (VIDEO_GUARDED_ROUTES, with_video),
            ] {
                let (expected, key) = match served {
                    true => (StatusCode::UNAUTHORIZED, "unauthorized"),
                    false => (StatusCode::NOT_FOUND, "not_found"),
                };
                for &(method, uri) in routes {
                    let (status, _, body) = call(&app, bare(method, uri)).await;
                    let mounted = format!("{method} {uri}, books {with_books}, video {with_video}");
                    assert_eq!(status, expected, "{mounted}");
                    assert_eq!(
                        json(&body),
                        serde_json::json!({ "error": key }),
                        "{mounted}"
                    );
                }
            }
        }
    }

    /// A module whose one route, `GET /things`, answers its id.
    struct Mounted(crate::modules::ModuleId);

    impl crate::modules::Module for Mounted {
        fn id(&self) -> crate::modules::ModuleId {
            self.0
        }

        fn library_types(&self) -> &'static [crate::models::LibraryType] {
            &[]
        }

        fn router(&self, _core: &CoreState) -> Router {
            let id = self.0.as_str();
            Router::new().route("/things", axum::routing::get(move || async move { id }))
        }
    }

    fn mounted_app(temp: &TempDatabase) -> Router {
        use crate::modules::{ModuleId, Modules};
        let modules = Modules::new(vec![
            std::sync::Arc::new(Mounted(ModuleId::Video)),
            std::sync::Arc::new(Mounted(ModuleId::Music)),
        ])
        .unwrap();
        super::app(CoreState {
            modules,
            ..temp.core_state(Mailer::Disabled)
        })
    }

    #[tokio::test]
    async fn video_routes_are_mounted_under_api_v1_and_a_new_modules_under_its_name() {
        let temp = TempDatabase::open();
        let app = mounted_app(&temp);

        for (uri, expected) in [
            ("/api/v1/things", "video"),
            ("/api/v1/music/things", "music"),
        ] {
            let request = Request::get(uri).body(Body::empty()).unwrap();
            let (status, _, body) = call(&app, request).await;
            assert_eq!(status, StatusCode::OK, "{uri}");
            assert_eq!(body, expected.as_bytes(), "{uri}");
        }
        let (status, _, _) = call(&app, guarded(None)).await;
        assert_eq!(
            status,
            StatusCode::UNAUTHORIZED,
            "the core's routes are there too"
        );
    }

    #[tokio::test]
    async fn a_modules_routes_answer_a_wrong_method_or_path_as_the_cores_do() {
        let temp = TempDatabase::open();
        let mounted = mounted_app(&temp);
        let server = test_app(temp.state(Mailer::Disabled));

        for (app, method, uri, status, key) in [
            (
                &server,
                "PUT",
                "/api/v1/watch_rooms",
                405,
                "method_not_allowed",
            ),
            (
                &server,
                "GET",
                "/api/v1/watch_room_memberships",
                405,
                "method_not_allowed",
            ),
            (
                &mounted,
                "DELETE",
                "/api/v1/music/things",
                405,
                "method_not_allowed",
            ),
            (&mounted, "GET", "/api/v1/music/nothing", 404, "not_found"),
            (&mounted, "GET", "/api/v1/video/things", 404, "not_found"),
        ] {
            let request = Request::builder()
                .method(method)
                .uri(uri)
                .body(Body::empty())
                .unwrap();
            let (answered, _, body) = call(app, request).await;
            assert_eq!(answered.as_u16(), status, "{method} {uri}");
            assert_eq!(
                json(&body),
                serde_json::json!({ "error": key }),
                "{method} {uri}"
            );
        }
    }

    #[test]
    fn the_servers_modules_are_books_and_video_and_books_reads_every_library_type() {
        use crate::{
            book_module::BooksModule, metadata::metadata_jobs::MetadataJobs, models::LibraryType,
            modules::ModuleId, routes::watch_rooms::WatchRooms, video_module::VideoModule,
        };
        let metadata = MetadataProviders::at(
            &format!("http://127.0.0.1:{}", unused_port()),
            Duration::from_secs(5),
        );
        let books = BooksModule::new(test_provider_keys(), metadata, MetadataJobs::new());
        let modules = super::server_modules(books, VideoModule::new(WatchRooms::new())).unwrap();
        let ids: Vec<ModuleId> = modules.iter().map(|module| module.id()).collect();
        assert_eq!(ids, [ModuleId::Books, ModuleId::Video]);
        for library_type in LibraryType::ALL {
            let owner = modules.owner_of(library_type).map(|module| module.id());
            assert_eq!(owner, Some(ModuleId::Books), "{library_type:?}");
        }
    }
}
