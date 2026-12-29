//! The extractors of books' member routes: a valid session of a user who may see the series, the
//! book or the cover the path names; 404 `not_found` otherwise, as for one that doesn't exist.

use std::sync::Arc;

use axum::{
    extract::{FromRef, FromRequestParts},
    http::request::Parts,
};
use serde::Deserialize;

use crate::{database_related_scripts::db_visibility, routes::covers::CoverKind};
use bookserver_core::{
    database_related_scripts::db_library_access,
    db::Database,
    error_types::AppErrors,
    routes::api_caller::extractors::{caller_seeing, PathId},
};

/// The caller sees the series `{id}`.
pub struct SeriesReader {
    pub user_id: i64,
    pub id: i64,
}

impl<S> FromRequestParts<S> for SeriesReader
where
    S: Send + Sync,
    Arc<Database>: FromRef<S>,
{
    type Rejection = AppErrors;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let (user_id, PathId { id }) =
            caller_seeing(parts, state, |conn, user_id, path: &PathId| {
                db_visibility::sees_series(conn, user_id, path.id)
            })
            .await?;
        Ok(SeriesReader { user_id, id })
    }
}

/// The caller sees the book `{id}`.
pub struct BookReader {
    pub user_id: i64,
    pub id: i64,
}

impl<S> FromRequestParts<S> for BookReader
where
    S: Send + Sync,
    Arc<Database>: FromRef<S>,
{
    type Rejection = AppErrors;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let (user_id, PathId { id }) =
            caller_seeing(parts, state, |conn, user_id, path: &PathId| {
                db_visibility::sees_book(conn, user_id, path.id)
            })
            .await?;
        Ok(BookReader { user_id, id })
    }
}

/// The PDF annotation `{id}` is the caller's own, in a book they see.
pub struct AnnotationOwner {
    pub id: i64,
}

impl<S> FromRequestParts<S> for AnnotationOwner
where
    S: Send + Sync,
    Arc<Database>: FromRef<S>,
{
    type Rejection = AppErrors;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let (_, PathId { id }) = caller_seeing(parts, state, |conn, user_id, path: &PathId| {
            db_visibility::owns_annotation(conn, user_id, path.id)
        })
        .await?;
        Ok(AnnotationOwner { id })
    }
}

/// The caller sees the `{kind}` row `{id}` whose cover is asked for.
#[derive(Deserialize)]
pub struct CoverReader {
    pub kind: CoverKind,
    pub id: i64,
}

impl<S> FromRequestParts<S> for CoverReader
where
    S: Send + Sync,
    Arc<Database>: FromRef<S>,
{
    type Rejection = AppErrors;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let (_, cover) =
            caller_seeing(
                parts,
                state,
                |conn, user_id, cover: &CoverReader| match cover.kind {
                    CoverKind::Book => db_visibility::sees_book(conn, user_id, cover.id),
                    CoverKind::Series => db_visibility::sees_series(conn, user_id, cover.id),
                    CoverKind::Library => db_library_access::sees_library(conn, user_id, cover.id),
                },
            )
            .await?;
        Ok(cover)
    }
}

#[cfg(test)]
mod tests {
    use axum::{http::StatusCode, Router};
    use rusqlite::params;
    use serde_json::{json, Value};

    use crate::test_support::{books_app, BookFiles, BooksDatabase};
    use bookserver_core::{
        routes::email_helper::Mailer,
        test_support::{
            authorized, call, encoded_image, logged_in, restrict, TempDatabase, TempDir,
        },
    };

    struct Shelf {
        library: i64,
        series: i64,
        book: i64,
    }

    /// A library `name` with one series and one CBZ of that name in the folder.
    fn shelf(temp: &TempDatabase, folder: &TempDir, name: &str) -> Shelf {
        let page = encoded_image(image::ImageFormat::Png, 2, 3);
        let file = folder.write_cbz(&format!("{name}.cbz"), &[("1.png", &page)]);
        temp.db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "INSERT INTO library (library_name, library_type) VALUES (?1, 'comics')",
                    [name],
                )
                .unwrap();
                let library = conn.last_insert_rowid();
                let series = add_series(conn, name, Some(library));
                conn.execute(
                    "INSERT OR IGNORE INTO directories (path) VALUES (?1)",
                    [bookserver_core::test_support::canonical(folder.path())],
                )
                .unwrap();
                conn.execute(
                    "INSERT INTO books (title, author, format, language, tags, file_path, series, \
                     directory_id) SELECT ?1, 'Someone', 'cbz', 'en', '', ?2, ?3, id \
                     FROM directories",
                    params![
                        name,
                        bookserver_core::test_support::canonical(&file),
                        series
                    ],
                )
                .unwrap();
                Ok(Shelf {
                    library,
                    series,
                    book: conn.last_insert_rowid(),
                })
            })
            .unwrap()
    }

    fn add_series(conn: &rusqlite::Connection, name: &str, library: Option<i64>) -> i64 {
        conn.execute("INSERT INTO series (name) VALUES (?1)", [name])
            .unwrap();
        let series = conn.last_insert_rowid();
        if let Some(library) = library {
            conn.execute(
                "INSERT INTO library_elements (library_id, series_id) VALUES (?1, ?2)",
                [library, series],
            )
            .unwrap();
        }
        series
    }

    async fn answer(
        app: &Router,
        token: &str,
        request: &(&str, String, Option<Value>),
    ) -> (StatusCode, Value) {
        let (method, uri, body) = request;
        let uri = format!("/api/v1{uri}");
        let (status, _, body) = call(app, authorized(method, &uri, token, body.clone())).await;
        (status, serde_json::from_slice(&body).unwrap_or(Value::Null))
    }

    async fn ids(app: &Router, token: &str, uri: &str, list: &str) -> Vec<i64> {
        let (status, body) = answer(app, token, &("GET", uri.to_string(), None)).await;
        assert_eq!(status, StatusCode::OK, "{uri}");
        body.pointer(list)
            .and_then(Value::as_array)
            .unwrap()
            .iter()
            .map(|one| one["id"].as_i64().unwrap())
            .collect()
    }

    /// Every route a member reads or changes a library, a series or a book through, but the covers.
    fn member_routes(shelf: &Shelf) -> Vec<(&'static str, String, Option<Value>)> {
        let Shelf {
            library,
            series,
            book,
        } = shelf;
        let mode = || Some(json!({ "mode": "ltr" }));
        vec![
            ("GET", format!("/libraries/{library}/series"), None),
            ("GET", format!("/libraries/{library}/tags"), None),
            ("GET", format!("/libraries/{library}/authors"), None),
            ("PUT", format!("/libraries/{library}/reading_mode"), mode()),
            ("DELETE", format!("/libraries/{library}/reading_mode"), None),
            ("GET", format!("/series/{series}"), None),
            ("GET", format!("/series/{series}/books"), None),
            ("GET", format!("/series/{series}/current_book"), None),
            ("GET", format!("/series/{series}/checkpoints"), None),
            ("PUT", format!("/series/{series}/reading_mode"), mode()),
            ("PUT", format!("/series/{series}/planned"), None),
            ("DELETE", format!("/series/{series}/planned"), None),
            (
                "PUT",
                format!("/series/{series}/my_score"),
                Some(json!({ "score": 7 })),
            ),
            ("DELETE", format!("/series/{series}/my_score"), None),
            ("GET", format!("/books/{book}"), None),
            ("GET", format!("/books/{book}/next"), None),
            ("GET", format!("/books/{book}/file"), None),
            ("GET", format!("/books/{book}/pages"), None),
            ("GET", format!("/books/{book}/pages/1"), None),
            ("GET", format!("/books/{book}/progress"), None),
            (
                "PATCH",
                format!("/books/{book}/progress"),
                Some(json!({ "position": 0, "total": 9 })),
            ),
            ("GET", format!("/books/{book}/chapters"), None),
        ]
    }

    #[tokio::test]
    async fn every_member_route_answers_404_for_what_is_hidden_and_works_for_the_rest() {
        let (temp, folder) = (TempDatabase::open(), TempDir::new());
        let (kids, adults) = (
            shelf(&temp, &folder, "Kids"),
            shelf(&temp, &folder, "Adults"),
        );
        let [child, member, admin] = [("child", "member"), ("bob", "member"), ("alice", "admin")]
            .map(|(name, role)| logged_in(&temp, name, role));
        restrict(&temp, "child", &[kids.library]);
        restrict(&temp, "alice", &[]);
        let app = books_app(temp.state(Mailer::Disabled));

        for request in member_routes(&adults) {
            let (status, body) = answer(&app, &child, &request).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{request:?}");
            assert_eq!(body, json!({ "error": "not_found" }), "{request:?}");
            for token in [&member, &admin] {
                let (status, _) = answer(&app, token, &request).await;
                assert!(status.is_success(), "{request:?}: {status}");
            }
        }
        for request in member_routes(&kids) {
            let (status, _) = answer(&app, &child, &request).await;
            assert!(status.is_success(), "{request:?}: {status}");
        }
        let track = ("GET", format!("/books/{}/tracks", adults.book), None);
        assert_eq!(answer(&app, &child, &track).await.0, StatusCode::NOT_FOUND);
        let track = ("GET", format!("/books/{}/tracks/1", adults.book), None);
        assert_eq!(answer(&app, &child, &track).await.0, StatusCode::NOT_FOUND);
        let stored: i64 = temp
            .db
            .read_now(|conn| {
                Ok(conn
                    .query_row(
                        "SELECT COUNT(*) FROM reading_progress WHERE book_id = ?1",
                        [adults.book],
                        |row| row.get(0),
                    )
                    .unwrap())
            })
            .unwrap();
        assert_eq!(stored, 2, "the child's refused place is not stored");
    }

    #[tokio::test]
    async fn a_hidden_cover_answers_404_for_each_kind() {
        let (temp, folder) = (TempDatabase::open(), TempDir::new());
        let adults = shelf(&temp, &folder, "Adults");
        let child = logged_in(&temp, "child", "member");
        let bob = logged_in(&temp, "bob", "member");
        restrict(&temp, "child", &[]);
        let state = temp.state(Mailer::Disabled);
        std::fs::create_dir_all(&state.core.covers.folder).unwrap();
        std::fs::write(state.core.covers.folder.join("a.png"), b"png").unwrap();
        temp.db
            .setup_new_transaction(|conn| {
                conn.execute("UPDATE books SET cover_image = 'a.png'", [])
                    .unwrap();
                Ok(())
            })
            .unwrap();
        let app = books_app(state);

        for (kind, id) in [
            ("library", adults.library),
            ("series", adults.series),
            ("book", adults.book),
        ] {
            let request = ("GET", format!("/covers/{kind}/{id}"), None);
            assert_eq!(
                answer(&app, &bob, &request).await.0,
                StatusCode::OK,
                "{kind}"
            );
            assert_eq!(
                answer(&app, &child, &request).await.0,
                StatusCode::NOT_FOUND,
                "{kind}"
            );
        }
    }

    #[tokio::test]
    async fn the_lists_and_the_search_leave_out_what_is_hidden() {
        let (temp, folder) = (TempDatabase::open(), TempDir::new());
        let (kids, adults) = (
            shelf(&temp, &folder, "Kids"),
            shelf(&temp, &folder, "Adults"),
        );
        let child = logged_in(&temp, "child", "member");
        let app = books_app(temp.state(Mailer::Disabled));
        for shelf in [&kids, &adults] {
            for request in [
                ("PUT", format!("/series/{}/planned", shelf.series), None),
                (
                    "PATCH",
                    format!("/books/{}/progress", shelf.book),
                    Some(json!({ "position": 0, "total": 9 })),
                ),
            ] {
                assert!(answer(&app, &child, &request).await.0.is_success());
            }
        }
        let lists = [
            ("/libraries", "", kids.library, adults.library),
            ("/series/planned", "", kids.series, adults.series),
            ("/books/started", "", kids.book, adults.book),
            (
                "/search?query=someone",
                "/series",
                kids.series,
                adults.series,
            ),
        ];
        for (uri, list, one, other) in lists {
            let mut all = ids(&app, &child, uri, list).await;
            all.sort_unstable();
            assert_eq!(all, [one, other], "{uri}");
        }

        restrict(&temp, "child", &[kids.library]);

        for (uri, list, one, _) in lists {
            assert_eq!(ids(&app, &child, uri, list).await, [one], "{uri}");
        }
    }

    #[tokio::test]
    async fn a_series_in_two_libraries_shows_through_either_and_names_only_the_one_seen() {
        let (temp, folder) = (TempDatabase::open(), TempDir::new());
        let (kids, adults) = (
            shelf(&temp, &folder, "Kids"),
            shelf(&temp, &folder, "Adults"),
        );
        temp.db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "INSERT INTO library_elements (library_id, series_id) VALUES (?1, ?2)",
                    [adults.library, kids.series],
                )
                .unwrap();
                Ok(())
            })
            .unwrap();
        let child = logged_in(&temp, "child", "member");
        restrict(&temp, "child", &[kids.library]);
        let app = books_app(temp.state(Mailer::Disabled));

        let search = ("GET", "/search?query=kids".to_string(), None);
        let (_, found) = answer(&app, &child, &search).await;
        assert_eq!(found["series"][0]["library_ids"], json!([kids.library]));

        restrict(&temp, "child", &[adults.library]);
        let book = ("GET", format!("/books/{}", kids.book), None);
        assert_eq!(answer(&app, &child, &book).await.0, StatusCode::OK);
    }

    #[tokio::test]
    async fn a_series_in_no_library_shows_only_to_who_sees_everything() {
        let (temp, folder) = (TempDatabase::open(), TempDir::new());
        let kids = shelf(&temp, &folder, "Kids");
        temp.db
            .setup_new_transaction(|conn| {
                conn.execute("DELETE FROM library_elements", []).unwrap();
                Ok(())
            })
            .unwrap();
        let child = logged_in(&temp, "child", "member");
        let bob = logged_in(&temp, "bob", "member");
        restrict(&temp, "child", &[kids.library]);
        let app = books_app(temp.state(Mailer::Disabled));

        let book = ("GET", format!("/books/{}", kids.book), None);
        assert_eq!(answer(&app, &bob, &book).await.0, StatusCode::OK);
        assert_eq!(answer(&app, &child, &book).await.0, StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn hidden_hits_never_push_visible_ones_out_of_a_search() {
        let temp = TempDatabase::open();
        let child = logged_in(&temp, "child", "member");
        let (library, last) = temp
            .db
            .setup_new_transaction(|conn| {
                let [hidden, seen] = ["Hidden", "Seen"].map(|name| {
                    conn.execute(
                        "INSERT INTO library (library_name, library_type) VALUES (?1, 'manga')",
                        [name],
                    )
                    .unwrap();
                    conn.last_insert_rowid()
                });
                for _ in 0..60 {
                    add_series(conn, "Dragon", Some(hidden));
                }
                Ok((seen, add_series(conn, "Dragon", Some(seen))))
            })
            .unwrap();
        restrict(&temp, "child", &[library]);
        let app = books_app(temp.state(Mailer::Disabled));

        let found = ids(&app, &child, "/search?query=dragon", "/series").await;

        assert_eq!(found, [last]);
    }

    #[tokio::test]
    async fn a_request_without_a_session_answers_401_before_anything_else() {
        let temp = TempDatabase::open();
        let app = books_app(temp.state(Mailer::Disabled));
        for uri in [
            "/books/abc",
            "/series/1",
            "/libraries/1/series",
            "/covers/book/1",
        ] {
            let request = ("GET", uri.to_string(), None);
            assert_eq!(
                answer(&app, "nobody", &request).await.0,
                StatusCode::UNAUTHORIZED,
                "{uri}"
            );
        }
        let bob = logged_in(&temp, "bob", "member");
        let request = ("GET", "/books/abc".to_string(), None);
        assert_eq!(
            answer(&app, &bob, &request).await.0,
            StatusCode::BAD_REQUEST
        );
    }
}
