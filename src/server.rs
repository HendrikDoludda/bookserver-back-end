//! The server as it is built: the modules compiled into it, and the tests of the whole of it.

use std::sync::Arc;

#[cfg(test)]
use axum::Router;
use bookserver_books::book_module::BooksModule;
use bookserver_core::modules::{ModuleConflict, Modules};
use bookserver_video::video_module::VideoModule;

/// The modules compiled into the server.
pub fn server_modules(books: BooksModule, video: VideoModule) -> Result<Modules, ModuleConflict> {
    Modules::new(vec![Arc::new(books), Arc::new(video)])
}

/// The whole app as the server builds it, for route tests: books' parts from `state`, and video
/// with rooms of its own.
#[cfg(test)]
pub(crate) fn test_app(state: bookserver_books::book_module::BooksState) -> Router {
    use bookserver_books::book_module::BooksState;
    use bookserver_core::{app_state::CoreState, routes::api_routes::app};
    use bookserver_video::routes::watch_rooms::WatchRooms;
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

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use axum::http::StatusCode;

    use super::*;
    use bookserver_books::{
        book_module::BooksState,
        metadata::MetadataProviders,
        test_support::{test_provider_keys, BooksDatabase},
    };
    use bookserver_core::{
        app_state::CoreState,
        routes::{api_routes::app, email_helper::Mailer},
        test_support::{
            add_session, authorized, bare, call, insert_user, json, logged_in, unix_now,
            unused_port, TempDatabase,
        },
    };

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
        use bookserver_books::book_module::BooksModule;
        use bookserver_core::modules::{Module, Modules};
        use bookserver_video::{routes::watch_rooms::WatchRooms, video_module::VideoModule};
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
            let app = app(CoreState {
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

    #[test]
    fn the_servers_modules_are_books_and_video_and_books_reads_every_library_type() {
        use bookserver_books::{book_module::BooksModule, metadata::metadata_jobs::MetadataJobs};
        use bookserver_core::{models::LibraryType, modules::ModuleId};
        use bookserver_video::{routes::watch_rooms::WatchRooms, video_module::VideoModule};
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

    #[tokio::test]
    async fn a_modules_routes_answer_a_wrong_method_as_the_cores_do() {
        let temp = TempDatabase::open();
        let server = test_app(temp.state(Mailer::Disabled));

        for (method, uri) in [
            ("PUT", "/api/v1/watch_rooms"),
            ("GET", "/api/v1/watch_room_memberships"),
        ] {
            let (status, headers, body) = call(&server, bare(method, uri)).await;
            assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED, "{method} {uri}");
            assert_eq!(
                json(&body),
                serde_json::json!({ "error": "method_not_allowed" }),
                "{method} {uri}"
            );
            assert!(headers.contains_key("allow"), "{method} {uri}");
        }
    }
}
