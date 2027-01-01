//! The server as it is built: the modules compiled into it, and the tests of the whole of it.

use std::sync::Arc;

#[cfg(all(
    test,
    feature = "books",
    feature = "music",
    feature = "video",
    feature = "photos",
    feature = "reports"
))]
use axum::Router;
#[cfg(feature = "books")]
use bookserver_books::book_module::BooksModule;
use bookserver_core::modules::{Module, ModuleConflict, Modules};
#[cfg(feature = "music")]
use bookserver_music::music_module::MusicModule;
#[cfg(feature = "photos")]
use bookserver_photos::photos_module::PhotosModule;
#[cfg(feature = "reports")]
use bookserver_reports::reports_module::ReportsModule;
#[cfg(feature = "video")]
use bookserver_video::video_module::VideoModule;

/// The modules compiled into the server that are built with parts of their own.
pub struct BuiltModules {
    #[cfg(feature = "books")]
    pub books: BooksModule,
    #[cfg(feature = "music")]
    pub music: MusicModule,
    #[cfg(feature = "video")]
    pub video: VideoModule,
    #[cfg(feature = "photos")]
    pub photos: PhotosModule,
    #[cfg(feature = "reports")]
    pub reports: ReportsModule,
}

/// The modules compiled into the server, each behind its Cargo feature, in the order their
/// migrations and scanners run.
pub fn server_modules(built: BuiltModules) -> Result<Modules, ModuleConflict> {
    let BuiltModules {
        #[cfg(feature = "books")]
        books,
        #[cfg(feature = "music")]
        music,
        #[cfg(feature = "video")]
        video,
        #[cfg(feature = "photos")]
        photos,
        #[cfg(feature = "reports")]
        reports,
    } = built;
    let modules: Vec<Arc<dyn Module>> = vec![
        #[cfg(feature = "books")]
        Arc::new(books),
        #[cfg(feature = "music")]
        Arc::new(music),
        #[cfg(feature = "video")]
        Arc::new(video),
        #[cfg(feature = "photos")]
        Arc::new(photos),
        #[cfg(feature = "reports")]
        Arc::new(reports),
    ];
    Modules::new(modules)
}

/// The whole app as the server builds it, for route tests: books' parts from `state`, and video
/// with rooms of its own.
#[cfg(all(
    test,
    feature = "books",
    feature = "music",
    feature = "video",
    feature = "photos",
    feature = "reports"
))]
pub(crate) fn test_app(state: bookserver_books::book_module::BooksState) -> Router {
    use bookserver_books::book_module::BooksState;
    use bookserver_core::{app_state::CoreState, routes::api_routes::app};
    use bookserver_video::{metadata::VideoMetadata, routes::watch_rooms::WatchRooms};
    let BooksState {
        core,
        metadata,
        metadata_jobs,
    } = state;
    let built = BuiltModules {
        books: BooksModule::new(metadata, metadata_jobs),
        music: music_for_tests(),
        video: VideoModule::new(WatchRooms::new(), VideoMetadata::offline()),
        photos: PhotosModule::default(),
        reports: ReportsModule::default(),
    };
    let modules = server_modules(built).expect("the server's modules register");
    app(CoreState { modules, ..core })
}

/// The modules compiled in as `main` builds them, the metadata providers pointed at a closed port.
#[cfg(test)]
fn built_for_tests() -> BuiltModules {
    BuiltModules {
        #[cfg(feature = "books")]
        books: {
            use bookserver_books::metadata::{metadata_jobs::MetadataJobs, MetadataProviders};
            use bookserver_core::test_support::unused_port;
            let metadata = MetadataProviders::at(
                &format!("http://127.0.0.1:{}", unused_port()),
                std::time::Duration::from_secs(5),
            );
            BooksModule::new(metadata, MetadataJobs::new())
        },
        #[cfg(feature = "music")]
        music: music_for_tests(),
        #[cfg(feature = "video")]
        video: VideoModule::new(
            bookserver_video::routes::watch_rooms::WatchRooms::new(),
            bookserver_video::metadata::VideoMetadata::offline(),
        ),
        #[cfg(feature = "photos")]
        photos: PhotosModule::default(),
        #[cfg(feature = "reports")]
        reports: ReportsModule::default(),
    }
}

/// Music as `main` builds it, without a contact: MusicBrainz is never asked.
#[cfg(all(test, feature = "music"))]
fn music_for_tests() -> MusicModule {
    use bookserver_core::providers::contact::Contact;
    use bookserver_music::metadata::MusicMetadata;
    MusicModule::new(MusicMetadata::new(Contact::default()).expect("MusicBrainz's clients"))
}

#[cfg(test)]
mod registered {
    use bookserver_core::modules::ModuleId;

    use super::*;

    #[test]
    fn the_server_registers_exactly_the_modules_compiled_in() {
        let modules = server_modules(built_for_tests()).expect("the server's modules register");

        let compiled_in = [
            (cfg!(feature = "books"), ModuleId::Books),
            (cfg!(feature = "music"), ModuleId::Music),
            (cfg!(feature = "video"), ModuleId::Video),
            (cfg!(feature = "photos"), ModuleId::Photos),
            (cfg!(feature = "reports"), ModuleId::Reports),
        ];
        let expected: Vec<ModuleId> = compiled_in
            .into_iter()
            .filter_map(|(on, id)| on.then_some(id))
            .collect();
        let ids: Vec<ModuleId> = modules.iter().map(|module| module.id()).collect();
        assert_eq!(ids, expected);
    }
}

#[cfg(all(
    test,
    feature = "books",
    feature = "music",
    feature = "video",
    feature = "photos",
    feature = "reports"
))]
mod tests {
    use axum::http::StatusCode;

    use super::*;
    use bookserver_books::{book_module::BooksState, test_support::BooksDatabase};
    use bookserver_core::{
        app_state::CoreState,
        routes::{api_routes::app, email_helper::Mailer},
        test_support::{
            add_session, authorized, bare, call, insert_user, json, logged_in, schema_trespasses,
            unix_now, TempDatabase,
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
    /// `GET /api/v1/locales/{code}/translations`). A route added to the core, books, music or
    /// video belongs in its owner's list, so the tests below prove it can't be reached without a
    /// login and that its owner alone serves it.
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
        ("GET", "/api/v1/directories/1/folders"),
        ("POST", "/api/v1/directories/1/upload_previews"),
        (
            "PUT",
            "/api/v1/directories/1/files/Berserk/Berserk%20v01.cbz",
        ),
        ("GET", "/api/v1/modules"),
        ("PATCH", "/api/v1/modules/books"),
        ("GET", "/api/v1/email/settings"),
        ("PUT", "/api/v1/email/settings"),
        ("DELETE", "/api/v1/email/settings"),
        ("POST", "/api/v1/email/test_mails"),
        ("GET", "/api/v1/metadata/contact"),
        ("PUT", "/api/v1/metadata/contact"),
        ("DELETE", "/api/v1/metadata/contact"),
        ("GET", "/api/v1/metadata/providers"),
        ("PUT", "/api/v1/metadata/providers/metron/key"),
        ("DELETE", "/api/v1/metadata/providers/metron/key"),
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
        ("GET", "/api/v1/books/1/annotations"),
        ("POST", "/api/v1/books/1/annotations"),
        ("PATCH", "/api/v1/annotations/1"),
        ("DELETE", "/api/v1/annotations/1"),
        ("GET", "/api/v1/covers/book/1"),
        ("POST", "/api/v1/metadata/scan"),
        ("GET", "/api/v1/metadata/scan/status"),
        ("GET", "/api/v1/search"),
    ];

    /// Every route of music's.
    const MUSIC_GUARDED_ROUTES: &[(&str, &str)] = &[
        ("GET", "/api/v1/music/libraries/1/artists"),
        ("GET", "/api/v1/music/libraries/1/albums"),
        ("GET", "/api/v1/music/artists/1/albums"),
        ("GET", "/api/v1/music/albums/1/tracks"),
        ("GET", "/api/v1/music/albums/1/cover"),
        ("GET", "/api/v1/music/tracks/1/file"),
        ("GET", "/api/v1/music/search"),
        ("GET", "/api/v1/music/playlists"),
        ("POST", "/api/v1/music/playlists"),
        ("PATCH", "/api/v1/music/playlists/1"),
        ("DELETE", "/api/v1/music/playlists/1"),
        ("GET", "/api/v1/music/playlists/1/tracks"),
        ("PUT", "/api/v1/music/playlists/1/tracks"),
        ("GET", "/api/v1/music/albums/1/metadata/candidates"),
        ("PUT", "/api/v1/music/albums/1/metadata_source"),
        ("DELETE", "/api/v1/music/albums/1/metadata_source"),
        ("POST", "/api/v1/music/libraries/1/metadata/scan"),
        ("POST", "/api/v1/music/metadata/scan"),
        ("GET", "/api/v1/music/metadata/scan/status"),
    ];

    /// Every route of photos'.
    const PHOTOS_GUARDED_ROUTES: &[(&str, &str)] = &[
        ("GET", "/api/v1/photos/libraries/1/months"),
        ("GET", "/api/v1/photos/libraries/1/items"),
        ("GET", "/api/v1/photos/libraries/1/albums"),
        ("GET", "/api/v1/photos/albums/1"),
        ("GET", "/api/v1/photos/albums/1/items"),
        ("GET", "/api/v1/photos/items/1"),
        ("GET", "/api/v1/photos/items/1/thumbnail"),
        ("GET", "/api/v1/photos/items/1/file"),
    ];

    /// Every route of reports'.
    const REPORTS_GUARDED_ROUTES: &[(&str, &str)] = &[
        ("GET", "/api/v1/reports/libraries/1/items"),
        ("POST", "/api/v1/reports/libraries/1/items"),
        ("GET", "/api/v1/reports/1"),
        ("PATCH", "/api/v1/reports/1"),
        ("DELETE", "/api/v1/reports/1"),
        ("POST", "/api/v1/reports/1/ops"),
        ("GET", "/api/v1/reports/1/events"),
        ("GET", "/api/v1/reports/1/versions"),
        ("GET", "/api/v1/reports/1/versions/1"),
        ("POST", "/api/v1/reports/1/restorations"),
    ];

    /// Every route of video's.
    const VIDEO_GUARDED_ROUTES: &[(&str, &str)] = &[
        ("POST", "/api/v1/watch_rooms"),
        ("GET", "/api/v1/watch_rooms/1"),
        ("GET", "/api/v1/watch_rooms/1/events"),
        ("POST", "/api/v1/watch_rooms/1/commands"),
        ("DELETE", "/api/v1/watch_rooms/1/my_membership"),
        ("POST", "/api/v1/watch_room_memberships"),
        ("GET", "/api/v1/video/libraries/1/movies"),
        ("GET", "/api/v1/video/libraries/1/shows"),
        ("GET", "/api/v1/video/libraries/1/genres"),
        ("GET", "/api/v1/video/movies/1"),
        ("GET", "/api/v1/video/movies/1/metadata/candidates"),
        ("PUT", "/api/v1/video/movies/1/metadata_source"),
        ("DELETE", "/api/v1/video/movies/1/metadata_source"),
        ("GET", "/api/v1/video/shows/1/metadata/candidates"),
        ("PUT", "/api/v1/video/shows/1/metadata_source"),
        ("DELETE", "/api/v1/video/shows/1/metadata_source"),
        ("GET", "/api/v1/video/people/1/portrait"),
        ("GET", "/api/v1/video/metadata/unmatched"),
        ("POST", "/api/v1/video/metadata/scan"),
        ("GET", "/api/v1/video/metadata/scan/status"),
        ("GET", "/api/v1/video/metadata/settings"),
        ("PUT", "/api/v1/video/metadata/settings"),
        ("PATCH", "/api/v1/video/movies/1/progress"),
        ("GET", "/api/v1/video/movies/1/poster"),
        ("GET", "/api/v1/video/movies/1/backdrop"),
        ("GET", "/api/v1/video/shows/1"),
        ("GET", "/api/v1/video/shows/1/seasons"),
        ("GET", "/api/v1/video/shows/1/episodes"),
        ("GET", "/api/v1/video/shows/1/next_episode"),
        ("PATCH", "/api/v1/video/shows/1/progress"),
        ("GET", "/api/v1/video/shows/1/poster"),
        ("GET", "/api/v1/video/shows/1/backdrop"),
        ("GET", "/api/v1/video/seasons/1/episodes"),
        ("PATCH", "/api/v1/video/seasons/1/progress"),
        ("GET", "/api/v1/video/seasons/1/poster"),
        ("GET", "/api/v1/video/episodes/1"),
        ("PATCH", "/api/v1/video/episodes/1/progress"),
        ("GET", "/api/v1/video/episodes/1/still"),
        ("GET", "/api/v1/video/files/1/file"),
        ("POST", "/api/v1/video/files/1/playbacks"),
        ("DELETE", "/api/v1/video/playbacks/1"),
        ("GET", "/api/v1/video/playbacks/1/playlist.m3u8"),
        ("GET", "/api/v1/video/playbacks/1/init.mp4"),
        ("GET", "/api/v1/video/playbacks/1/parts/1.m4s"),
        ("GET", "/api/v1/video/conversion_settings"),
        ("PUT", "/api/v1/video/conversion_settings"),
        ("GET", "/api/v1/video/conversions"),
        ("DELETE", "/api/v1/video/conversions/1"),
        ("GET", "/api/v1/video/subtitles/1/file"),
        ("GET", "/api/v1/video/continue_watching"),
        ("GET", "/api/v1/video/search?query=a"),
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
            .chain(MUSIC_GUARDED_ROUTES)
            .chain(VIDEO_GUARDED_ROUTES)
            .chain(PHOTOS_GUARDED_ROUTES)
            .chain(REPORTS_GUARDED_ROUTES);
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
        use bookserver_video::{
            metadata::VideoMetadata, routes::watch_rooms::WatchRooms, video_module::VideoModule,
        };
        use std::sync::Arc;

        let temp = TempDatabase::open();
        let books = || -> Arc<dyn Module> {
            let BooksState {
                metadata,
                metadata_jobs,
                ..
            } = temp.state(Mailer::Disabled);
            Arc::new(BooksModule::new(metadata, metadata_jobs))
        };
        let video = || -> Arc<dyn Module> {
            Arc::new(VideoModule::new(
                WatchRooms::new(),
                VideoMetadata::offline(),
            ))
        };
        let music = || -> Arc<dyn Module> { Arc::new(super::music_for_tests()) };

        let photos = || -> Arc<dyn Module> {
            Arc::new(bookserver_photos::photos_module::PhotosModule::default())
        };

        let reports = || -> Arc<dyn Module> { Arc::new(ReportsModule::default()) };

        for (modules, with_books, with_music, with_video, with_photos, with_reports) in [
            (vec![], false, false, false, false, false),
            (vec![books()], true, false, false, false, false),
            (vec![music()], false, true, false, false, false),
            (vec![video()], false, false, true, false, false),
            (vec![photos()], false, false, false, true, false),
            (vec![reports()], false, false, false, false, true),
        ] {
            let app = app(CoreState {
                modules: Modules::new(modules).unwrap(),
                ..temp.core_state(Mailer::Disabled)
            });
            for (routes, served) in [
                (CORE_GUARDED_ROUTES, true),
                (BOOKS_GUARDED_ROUTES, with_books),
                (MUSIC_GUARDED_ROUTES, with_music),
                (VIDEO_GUARDED_ROUTES, with_video),
                (PHOTOS_GUARDED_ROUTES, with_photos),
                (REPORTS_GUARDED_ROUTES, with_reports),
            ] {
                let (expected, key) = match served {
                    true => (StatusCode::UNAUTHORIZED, "unauthorized"),
                    false => (StatusCode::NOT_FOUND, "not_found"),
                };
                for &(method, uri) in routes {
                    let (status, _, body) = call(&app, bare(method, uri)).await;
                    let mounted = format!(
                        "{method} {uri}, books {with_books}, music {with_music}, video {with_video}, photos {with_photos}, reports {with_reports}"
                    );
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

    fn the_servers_modules() -> Modules {
        server_modules(built_for_tests()).unwrap()
    }

    #[tokio::test]
    async fn a_photo_library_is_created_only_while_photos_is_on() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let app = test_app(temp.state(Mailer::Disabled));
        let send = async |method: &str, uri: &str, body: Option<serde_json::Value>| {
            let (status, _, body) = call(&app, authorized(method, uri, &admin, body)).await;
            (status, json(&body))
        };
        let photo_library =
            || Some(serde_json::json!({ "name": "Trips", "library_type": "photos" }));
        let switched = |on: bool| Some(serde_json::json!({ "enabled": on }));

        let (_, listed) = send("GET", "/api/v1/modules", None).await;
        assert!(
            listed
                .as_array()
                .unwrap()
                .contains(&serde_json::json!({ "name": "photos", "enabled": true })),
            "{listed}"
        );

        let (status, _) = send("PATCH", "/api/v1/modules/photos", switched(false)).await;
        assert_eq!(status, StatusCode::OK);
        let (status, refused) = send("POST", "/api/v1/libraries", photo_library()).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(refused, serde_json::json!({ "error": "module_off" }));
        for &(method, uri) in PHOTOS_GUARDED_ROUTES {
            // Without a session: a route that is on answers 401.
            let (status, _, _) = call(&app, bare(method, uri)).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{uri}");
        }

        let (status, _) = send("PATCH", "/api/v1/modules/photos", switched(true)).await;
        assert_eq!(status, StatusCode::OK);
        let (status, created) = send("POST", "/api/v1/libraries", photo_library()).await;
        assert!(status.is_success(), "{status} {created}");
        assert_eq!(created["library_type"], "photos");
    }

    #[tokio::test]
    async fn with_books_off_only_a_directory_the_server_does_not_scan_takes_uploads() {
        use bookserver_core::test_support::{canonical, TempDir};
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let app = test_app(temp.state(Mailer::Disabled));
        let files = TempDir::new();
        files.write("Books/Berserk/Berserk v01.cbz", b"cbz");
        files.write("Movies/Other.mkv", b"mkv");
        let [books, movies] = [("Books", true), ("Movies", false)].map(|(folder, scanned)| {
            temp.db
                .setup_new_transaction(|conn| {
                    conn.execute(
                        "INSERT INTO directories (path, scanned) VALUES (?1, ?2)",
                        (canonical(&files.path().join(folder)), scanned),
                    )
                    .unwrap();
                    Ok(conn.last_insert_rowid())
                })
                .unwrap()
        });
        let send = async |method: &str, uri: String, body: Option<serde_json::Value>| {
            let (status, _, body) = call(&app, authorized(method, &uri, &admin, body)).await;
            (status, json(&body))
        };
        let folders = |id: i64| format!("/api/v1/directories/{id}/folders");
        let previews = |id: i64| format!("/api/v1/directories/{id}/upload_previews");
        let heat = || Some(serde_json::json!({ "names": ["Heat.mkv"] }));
        let switched = |on: bool| Some(serde_json::json!({ "enabled": on }));
        let switch = || "/api/v1/modules/books".to_string();

        let (status, _) = send("PATCH", switch(), switched(false)).await;
        assert_eq!(status, StatusCode::OK);
        for refused in [
            send("GET", folders(books), None).await,
            send("POST", previews(books), heat()).await,
        ] {
            let module_off = serde_json::json!({ "error": "module_off" });
            assert_eq!(refused, (StatusCode::CONFLICT, module_off));
        }
        let (status, _) = send("GET", folders(movies), None).await;
        assert_eq!(status, StatusCode::OK);
        let (status, shown) = send("POST", previews(movies), heat()).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(shown["files"][0]["kind"], "media");

        let (status, _) = send("PATCH", switch(), switched(true)).await;
        assert_eq!(status, StatusCode::OK);
        let (status, listed) = send("GET", folders(books), None).await;
        assert_eq!(
            (status, listed),
            (StatusCode::OK, serde_json::json!(["Berserk"]))
        );
    }

    #[test]
    fn a_folder_of_pictures_is_a_book_in_a_comics_library_and_photos_in_a_photo_library() {
        use bookserver_core::{
            data_models::scan_model::ScanScope,
            modules::ModuleSwitches,
            scanner::{cover_image_retriever::Covers, heartbeat::Heartbeat, scan},
            test_support::{encoded_image, TempDir},
        };
        let modules = the_servers_modules();
        let temp = TempDatabase::open_with(&modules);
        let files = TempDir::new();
        let covers = TempDir::new();
        for library_type in ["comics", "photos"] {
            for picture in ["1.jpg", "2.jpg"] {
                files.write(
                    &format!("{library_type}/Summer/{picture}"),
                    &encoded_image(image::ImageFormat::Jpeg, 6, 4),
                );
            }
            let root = std::fs::canonicalize(files.path().join(library_type)).unwrap();
            temp.db
                .setup_new_transaction(|conn| {
                    conn.execute(
                        "INSERT INTO library (library_name, library_type) VALUES (?1, ?1)",
                        [library_type],
                    )
                    .unwrap();
                    conn.execute(
                        "INSERT INTO directories (path, library_id)
                         VALUES (?1, last_insert_rowid())",
                        [root.to_str().unwrap()],
                    )
                    .unwrap();
                    Ok(())
                })
                .unwrap();
        }

        let report = scan::scan(
            &temp.db,
            &Covers::in_folder(covers.path()).unwrap(),
            &modules,
            &ModuleSwitches::default(),
            &ScanScope::All,
            &Heartbeat::default(),
            &mut |_| {},
        )
        .unwrap();

        assert!(report.failures.is_empty(), "{:?}", report.failures);
        let books: Vec<String> = temp
            .db
            .read_now(|conn| {
                let mut rows = conn.prepare("SELECT file_path FROM books").unwrap();
                let paths = rows.query_map([], |row| row.get(0)).unwrap();
                Ok(paths.map(Result::unwrap).collect())
            })
            .unwrap();
        assert_eq!(books.len(), 1, "{books:?}");
        assert!(books[0].contains("comics"), "{books:?}");
        let photos: Vec<String> = temp
            .db
            .read_now(|conn| {
                let mut rows = conn.prepare("SELECT file_path FROM photos_items").unwrap();
                let paths = rows.query_map([], |row| row.get(0)).unwrap();
                Ok(paths.map(Result::unwrap).collect())
            })
            .unwrap();
        assert_eq!(photos.len(), 2, "{photos:?}");
        assert!(photos.iter().all(|path| path.contains("photos/Summer")));
    }

    #[test]
    fn the_servers_modules_come_in_order_and_each_reads_its_own_libraries_alone() {
        use bookserver_core::{models::LibraryType, modules::ModuleId};
        let modules = the_servers_modules();
        let ids: Vec<ModuleId> = modules.iter().map(|module| module.id()).collect();
        assert_eq!(
            ids,
            [
                ModuleId::Books,
                ModuleId::Music,
                ModuleId::Video,
                ModuleId::Photos,
                ModuleId::Reports
            ]
        );
        for library_type in LibraryType::ALL {
            let owner = modules.owner_of(library_type).map(|module| module.id());
            let expected = match library_type {
                LibraryType::Music => ModuleId::Music,
                LibraryType::Photos => ModuleId::Photos,
                LibraryType::Reports => ModuleId::Reports,
                LibraryType::Movies | LibraryType::Shows => ModuleId::Video,
                _ => ModuleId::Books,
            };
            assert_eq!(owner, Some(expected), "{library_type:?}");
        }
    }

    #[test]
    fn a_music_librarys_folder_is_read_by_musics_scanner_alone() {
        use bookserver_books::test_support::BookFiles;
        use bookserver_core::{
            data_models::scan_model::ScanScope,
            modules::ModuleSwitches,
            scanner::{cover_image_retriever::Covers, heartbeat::Heartbeat, scan::scan},
            test_support::{canonical, TempDir},
        };
        let temp = TempDatabase::open_with(&the_servers_modules());
        let files = TempDir::new();
        let cbz: &[(&str, &[u8])] = &[("001.jpg", b"not a picture")];
        files.write_cbz("Albums/Saga v01.cbz", cbz);
        files.write_cbz("Comics/Saga v01.cbz", cbz);
        // Music stores a file it can't parse by its name, so no real audio is needed.
        files.write("Albums/Song.mp3", b"not audio");
        files.write("Comics/Song.mp3", b"not audio");
        let (albums, comics) = temp
            .db
            .setup_new_transaction(|conn| {
                let directory_of = |library_type: &str, folder: &str| {
                    conn.execute(
                        "INSERT INTO library (library_name, library_type) VALUES (?1, ?1)",
                        [library_type],
                    )
                    .unwrap();
                    conn.execute(
                        "INSERT INTO directories (path, library_id) \
                         VALUES (?1, last_insert_rowid())",
                        [canonical(&files.path().join(folder))],
                    )
                    .unwrap();
                    conn.last_insert_rowid()
                };
                Ok((
                    directory_of("music", "Albums"),
                    directory_of("comics", "Comics"),
                ))
            })
            .unwrap();
        let covers = Covers::in_folder(temp.covers.path()).unwrap();

        let report = scan(
            &temp.db,
            &covers,
            &the_servers_modules(),
            &ModuleSwitches::default(),
            &ScanScope::All,
            &Heartbeat::default(),
            &mut |_| {},
        )
        .unwrap();

        assert_eq!(report.added, 2, "{report:?}");
        let directories_of = |table: &str| -> Vec<i64> {
            temp.db
                .read_now(|conn| {
                    Ok(conn
                        .prepare(&format!("SELECT directory_id FROM {table}"))
                        .unwrap()
                        .query_map([], |row| row.get(0))
                        .unwrap()
                        .collect::<Result<_, _>>()
                        .unwrap())
                })
                .unwrap()
        };
        assert_eq!(
            directories_of("books"),
            [comics],
            "the comics library's book alone"
        );
        assert_eq!(
            directories_of("music_tracks"),
            [albums],
            "the music library's track alone"
        );
    }

    #[test]
    fn a_full_scan_keeps_the_covers_musics_albums_name() {
        use bookserver_core::{
            data_models::scan_model::ScanScope,
            modules::ModuleSwitches,
            scanner::{cover_image_retriever::Covers, heartbeat::Heartbeat, scan::scan},
            test_support::{canonical, TempDir},
        };
        let temp = TempDatabase::open_with(&the_servers_modules());
        let files = TempDir::new();
        files.write("Albums/Summer/Song.mp3", b"not audio");
        // A JPEG's first bytes are all `Picture::read` looks at.
        files.write("Albums/Summer/cover.jpg", b"\xFF\xD8\xFF not a whole jpeg");
        temp.db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "INSERT INTO library (library_name, library_type) VALUES ('Music', 'music')",
                    [],
                )
                .unwrap();
                conn.execute(
                    "INSERT INTO directories (path, library_id) VALUES (?1, last_insert_rowid())",
                    [canonical(&files.path().join("Albums"))],
                )
                .unwrap();
                Ok(())
            })
            .unwrap();
        let covers = Covers::in_folder(temp.covers.path()).unwrap();
        let stray = temp.covers.write("stray.jpg", b"named by no row");
        let full_scan = || {
            scan(
                &temp.db,
                &covers,
                &the_servers_modules(),
                &ModuleSwitches::default(),
                &ScanScope::All,
                &Heartbeat::default(),
                &mut |_| {},
            )
            .unwrap()
        };

        full_scan();
        full_scan();

        let named: String = temp
            .db
            .read_now(|conn| {
                Ok(conn
                    .query_row("SELECT cover_image FROM music_albums", [], |row| row.get(0))
                    .unwrap())
            })
            .unwrap();
        assert!(covers.path_of(&named).is_file(), "{named}");
        assert!(!stray.exists(), "the clean-up ran");
    }

    #[tokio::test]
    async fn musics_routes_answer_under_music() {
        let temp = TempDatabase::open_with(&the_servers_modules());
        let member = logged_in(&temp, "bob", "member");
        let app = test_app(temp.state(Mailer::Disabled));

        let body = serde_json::json!({ "name": "Mix" });
        let request = authorized("POST", "/api/v1/music/playlists", &member, Some(body));
        let (status, _, made) = call(&app, request).await;
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(json(&made)["name"], "Mix");
        for uri in [
            "/api/v1/music/playlists",
            "/api/v1/music/search?query=mix",
            "/api/v1/music/libraries/1/albums",
        ] {
            let (status, _, _) = call(&app, authorized("GET", uri, &member, None)).await;
            assert_eq!(status, StatusCode::OK, "{uri}");
        }
        let (status, _, _) =
            call(&app, authorized("GET", "/api/v1/playlists", &member, None)).await;
        assert_eq!(
            status,
            StatusCode::NOT_FOUND,
            "music's routes lie under /music alone"
        );
    }

    #[test]
    fn the_servers_modules_migrate_only_what_is_named_after_them() {
        assert_eq!(
            schema_trespasses(&the_servers_modules()),
            Vec::<String>::new()
        );
    }

    #[tokio::test]
    async fn a_module_switched_off_answers_as_one_not_compiled_in_and_on_again_as_before() {
        let temp = TempDatabase::open_with(&the_servers_modules());
        let admin = logged_in(&temp, "alice", "admin");
        let library = temp
            .db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "INSERT INTO library (library_name, library_type) VALUES ('Manga', 'manga')",
                    [],
                )
                .unwrap();
                Ok(conn.last_insert_rowid())
            })
            .unwrap();
        let app = test_app(temp.state(Mailer::Disabled));
        let switch = |name: &str, enabled: bool| {
            authorized(
                "PATCH",
                &format!("/api/v1/modules/{name}"),
                &admin,
                Some(serde_json::json!({ "enabled": enabled })),
            )
        };
        let books_music_and_video = [
            ("GET", "/api/v1/series".to_string()),
            ("GET", format!("/api/v1/libraries/{library}/series")),
            ("GET", "/api/v1/music/playlists".to_string()),
            ("GET", "/api/v1/music/search?query=mix".to_string()),
            ("GET", "/api/v1/watch_rooms/1".to_string()),
            ("PUT", "/api/v1/watch_rooms".to_string()),
        ];

        for name in ["books", "music", "video"] {
            let (status, _, _) = call(&app, switch(name, false)).await;
            assert_eq!(status, StatusCode::OK, "{name}");
        }
        for (method, uri) in &books_music_and_video {
            let (status, _, body) = call(&app, authorized(method, uri, &admin, None)).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{method} {uri}");
            assert_eq!(json(&body), serde_json::json!({ "error": "not_found" }));
        }
        let (status, _, listed) =
            call(&app, authorized("GET", "/api/v1/libraries", &admin, None)).await;
        assert_eq!(status, StatusCode::OK, "the core's routes still answer");
        assert_eq!(
            json(&listed),
            serde_json::json!([]),
            "books' library is left out"
        );

        for name in ["books", "music", "video"] {
            call(&app, switch(name, true)).await;
        }
        for uri in ["/api/v1/series", "/api/v1/music/playlists"] {
            let (status, _, _) = call(&app, authorized("GET", uri, &admin, None)).await;
            assert_eq!(status, StatusCode::OK, "{uri}");
        }
        let (_, _, listed) = call(&app, authorized("GET", "/api/v1/libraries", &admin, None)).await;
        assert_eq!(json(&listed)[0]["id"], library, "its rows stayed");
        let (status, _, _) =
            call(&app, authorized("PUT", "/api/v1/watch_rooms", &admin, None)).await;
        assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);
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
