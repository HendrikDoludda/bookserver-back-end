//! What a user marks in a PDF, for themselves alone: highlights, each with a comment or without —
//! listing a book's, and adding, commenting and removing one.

use std::sync::Arc;

use crate::{
    book_errors::CatalogError,
    book_models::{BookFormat, BookMetadata, PdfAnnotation, PdfAnnotationDatabaseColumns},
    data_models::books_model::{NewPdfAnnotation, PdfAnnotationChange},
    routes::book_chapters::has_page,
};
use bookserver_core::{
    db::Database,
    error_types::{AppErrors, DatabaseError},
    models::{QuerySeparator, WithId},
};

const MAX_COMMENT_CHARS: usize = 5_000;
/// More lines than a page of text has.
const MAX_RECTS: usize = 200;

/// `comment` as an annotation keeps it: trimmed, none when that leaves nothing.
fn checked_comment(comment: Option<String>) -> Result<Option<String>, CatalogError> {
    let Some(text) = comment else {
        return Ok(None);
    };
    let text = text.trim();
    if text.chars().count() > MAX_COMMENT_CHARS {
        return Err(CatalogError::AnnotationTooLong);
    }
    Ok((!text.is_empty()).then(|| text.to_string()))
}

/// Whether `rects` mark a part of a page: 1 to 200, each within the page and not empty.
fn on_a_page(rects: &[[f64; 4]]) -> bool {
    let fits = |&[left, top, right, bottom]: &[f64; 4]| {
        0.0 <= left && left < right && right <= 1.0 && 0.0 <= top && top < bottom && bottom <= 1.0
    };
    (1..=MAX_RECTS).contains(&rects.len()) && rects.iter().all(fits)
}

/// What the user `user_id` marked in the book `book_id`, by page, that of one page in the order it
/// was added.
pub async fn annotations_of_book(
    db: Arc<Database>,
    user_id: i64,
    book_id: i64,
) -> Result<Vec<WithId<PdfAnnotation>>, AppErrors> {
    db.read(move |conn| {
        let mut annotations =
            Database::search_for_multiple_rows_with_id_with_connection::<PdfAnnotation>(
                conn,
                &[
                    PdfAnnotationDatabaseColumns::UserId,
                    PdfAnnotationDatabaseColumns::BookId,
                ],
                &[&user_id, &book_id],
                QuerySeparator::And,
            )?;
        annotations.sort_by_key(|annotation| (annotation.data.page, annotation.id));
        Ok(annotations)
    })
    .await
}

/// Adds `new`, marked by the user `user_id` at `now`, to the book `book_id` and answers it. 400
/// `invalid_annotation` for a book that is no PDF, a page it doesn't have or rectangles
/// [`on_a_page`] refuses, `annotation_too_long` for a comment past 5000 characters; 404 for an
/// unknown book.
pub async fn add_annotation(
    db: Arc<Database>,
    user_id: i64,
    book_id: i64,
    new: NewPdfAnnotation,
    now: i64,
) -> Result<WithId<PdfAnnotation>, AppErrors> {
    let comment = checked_comment(new.comment)?;
    if !on_a_page(&new.rects) {
        return Err(CatalogError::InvalidAnnotation.into());
    }
    db.transact(move |conn| {
        let book = Database::get_entry_with_connection::<BookMetadata>(conn, book_id)?;
        if !matches!(book.format, BookFormat::Pdf) || !has_page(&book, new.page) {
            return Err(CatalogError::InvalidAnnotation.into());
        }
        let annotation = PdfAnnotation {
            user_id,
            book_id,
            page: new.page,
            rects: new.rects,
            comment,
            created_at: now,
            updated_at: now,
        };
        let id = Database::insert_with_connection(conn, &annotation)?;
        Ok(WithId {
            id,
            data: annotation,
        })
    })
    .await
}

/// Sets the comment of the annotation `id`, or with `null` leaves a plain highlight, and answers
/// it. 400 `invalid_request` for no comment named, `annotation_too_long` as [`add_annotation`]; 404
/// for an unknown annotation.
pub async fn change_annotation(
    db: Arc<Database>,
    id: i64,
    change: PdfAnnotationChange,
    now: i64,
) -> Result<WithId<PdfAnnotation>, AppErrors> {
    let comment = checked_comment(change.comment.ok_or(AppErrors::InvalidRequest)?)?;
    db.transact(move |conn| {
        let mut annotation = Database::get_entry_with_connection::<PdfAnnotation>(conn, id)?;
        annotation.comment = comment;
        annotation.updated_at = now;
        Database::update_multiple_values_with_connection::<PdfAnnotation>(
            conn,
            &[
                PdfAnnotationDatabaseColumns::Comment,
                PdfAnnotationDatabaseColumns::UpdatedAt,
            ],
            &[&annotation.comment, &annotation.updated_at],
            id,
        )?;
        Ok(WithId {
            id,
            data: annotation,
        })
    })
    .await
}

/// Removes the annotation `id`; 404 for an unknown one.
pub async fn remove_annotation(db: Arc<Database>, id: i64) -> Result<(), AppErrors> {
    db.transact(move |conn| {
        if Database::remove_entry_with_connection::<PdfAnnotation>(conn, id)? == 0 {
            return Err(DatabaseError::EntryNotFound.into());
        }
        Ok(())
    })
    .await
}

#[cfg(test)]
mod tests {
    use axum::{http::StatusCode, Router};
    use rusqlite::params;
    use serde_json::{json, Value};

    use super::*;
    use crate::test_support::{books_app, BooksDatabase};
    use bookserver_core::{
        routes::email_helper::Mailer,
        test_support::{authorized, call, logged_in, restrict, TempDatabase},
    };

    /// A book of `format` in a library of its own; answers the library's id and the book's.
    fn book(temp: &TempDatabase, format: &str, page_count: Option<i64>) -> (i64, i64) {
        temp.db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "INSERT INTO library (library_name, library_type) \
                     VALUES ('Shelf ' || (SELECT COUNT(*) FROM library), 'books')",
                    [],
                )
                .unwrap();
                let library = conn.last_insert_rowid();
                conn.execute("INSERT INTO series (name) VALUES ('Papers')", [])
                    .unwrap();
                let series = conn.last_insert_rowid();
                conn.execute(
                    "INSERT INTO library_elements (library_id, series_id) VALUES (?1, ?2)",
                    [library, series],
                )
                .unwrap();
                conn.execute(
                    "INSERT INTO books (title, author, format, language, tags, file_path, \
                     page_count, series) VALUES ('Paper', 'Someone', ?1, 'en', '', \
                     '/books/' || (SELECT COUNT(*) FROM books), ?2, ?3)",
                    params![format, page_count, series],
                )
                .unwrap();
                Ok((library, conn.last_insert_rowid()))
            })
            .unwrap()
    }

    async fn ask(
        app: &Router,
        method: &str,
        path: &str,
        token: &str,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let request = authorized(method, &format!("/api/v1{path}"), token, body);
        let (status, _, body) = call(app, request).await;
        let answer = if body.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&body).unwrap()
        };
        (status, answer)
    }

    /// Marks a line on `page` of the book and answers the annotation's id.
    async fn mark(app: &Router, token: &str, book: i64, page: i64) -> i64 {
        let body = json!({ "page": page, "rects": [[0.1, 0.1, 0.9, 0.2]] });
        let path = format!("/books/{book}/annotations");
        let (status, answer) = ask(app, "POST", &path, token, Some(body)).await;
        assert_eq!(status, StatusCode::CREATED, "{answer}");
        answer["id"].as_i64().unwrap()
    }

    #[tokio::test]
    async fn a_reader_marks_comments_and_removes_and_lists_by_page() {
        let temp = TempDatabase::open();
        let (_, pdf) = book(&temp, "pdf", Some(3));
        let bob = logged_in(&temp, "bob", "member");
        let app = books_app(temp.state(Mailer::Disabled));
        let path = format!("/books/{pdf}/annotations");

        assert_eq!(
            ask(&app, "GET", &path, &bob, None).await,
            (StatusCode::OK, json!([]))
        );
        let last_page = mark(&app, &bob, pdf, 2).await;
        let rects = json!([[0.0, 0.25, 1.0, 0.5], [0.125, 0.5, 0.75, 1.0]]);
        let (status, commented) = ask(
            &app,
            "POST",
            &path,
            &bob,
            Some(json!({ "page": 0, "rects": rects, "comment": "  Why?\nSee p. 3 " })),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let id = commented["id"].as_i64().unwrap();
        assert_eq!(commented["rects"], rects);
        assert_eq!(commented["comment"], "Why?\nSee p. 3");
        assert_eq!(commented["book_id"], pdf);
        assert!(commented["created_at"].as_i64().unwrap() > 0);
        assert!(commented.get("user_id").is_none());

        let (_, listed) = ask(&app, "GET", &path, &bob, None).await;
        assert_eq!(listed[0], commented, "stored as it was answered");
        assert_eq!(listed[1]["id"], last_page);
        assert_eq!(listed[1]["comment"], Value::Null);

        let one = format!("/annotations/{id}");
        for (sent, kept) in [
            (json!("Because."), json!("Because.")),
            (json!("  "), Value::Null),
            (json!("Again"), json!("Again")),
            (Value::Null, Value::Null),
        ] {
            let (status, answer) =
                ask(&app, "PATCH", &one, &bob, Some(json!({ "comment": sent }))).await;
            assert_eq!((status, &answer["comment"]), (StatusCode::OK, &kept));
            assert_eq!(answer["rects"], rects);
        }
        let (status, answer) = ask(&app, "PATCH", &one, &bob, Some(json!({}))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(answer["error"], "invalid_request");

        let (status, _) = ask(&app, "DELETE", &one, &bob, None).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        let (status, _) = ask(&app, "DELETE", &one, &bob, None).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let (_, listed) = ask(&app, "GET", &path, &bob, None).await;
        assert_eq!(listed.as_array().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn anothers_annotation_is_not_found_not_even_by_an_admin() {
        let temp = TempDatabase::open();
        let (_, pdf) = book(&temp, "pdf", None);
        let bob = logged_in(&temp, "bob", "member");
        let carol = logged_in(&temp, "carol", "admin");
        let app = books_app(temp.state(Mailer::Disabled));
        let path = format!("/books/{pdf}/annotations");
        let bobs = mark(&app, &bob, pdf, 0).await;
        let one = format!("/annotations/{bobs}");

        let change = json!({ "comment": "mine now" });
        for (method, body) in [("PATCH", Some(change)), ("DELETE", None)] {
            let (status, answer) = ask(&app, method, &one, &carol, body).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{method}");
            assert_eq!(answer["error"], "not_found");
        }
        assert_eq!(
            ask(&app, "GET", &path, &carol, None).await.1,
            json!([]),
            "nor listed"
        );
        // A user named in the request is not whose it is.
        let body = json!({ "page": 0, "rects": [[0.0, 0.0, 1.0, 1.0]], "user_id": 1 });
        ask(&app, "POST", &path, &carol, Some(body)).await;
        let (_, listed) = ask(&app, "GET", &path, &bob, None).await;
        assert_eq!(listed.as_array().unwrap().len(), 1);
        assert_eq!(listed[0]["comment"], Value::Null);
    }

    #[tokio::test]
    async fn who_no_longer_sees_the_book_reaches_nothing_of_it() {
        let temp = TempDatabase::open();
        let (library, pdf) = book(&temp, "pdf", None);
        let (other, _) = book(&temp, "pdf", None);
        let bob = logged_in(&temp, "bob", "member");
        let app = books_app(temp.state(Mailer::Disabled));
        let id = mark(&app, &bob, pdf, 0).await;
        restrict(&temp, "bob", &[other]);

        let path = format!("/books/{pdf}/annotations");
        let one = format!("/annotations/{id}");
        let new = json!({ "page": 0, "rects": [[0.0, 0.0, 1.0, 1.0]] });
        for (method, path, body) in [
            ("GET", &path, None),
            ("POST", &path, Some(new)),
            ("PATCH", &one, Some(json!({ "comment": "x" }))),
            ("DELETE", &one, None),
        ] {
            let (status, _) = ask(&app, method, path, &bob, body).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{method} {path}");
        }

        restrict(&temp, "bob", &[other, library]);
        let (_, listed) = ask(&app, "GET", &path, &bob, None).await;
        assert_eq!(listed[0]["id"], id, "kept until they see it again");
    }

    #[tokio::test]
    async fn only_a_place_on_a_page_of_a_pdf_can_be_marked() {
        let temp = TempDatabase::open();
        let (_, counted) = book(&temp, "pdf", Some(3));
        let (_, uncounted) = book(&temp, "pdf", None);
        let (_, comic) = book(&temp, "cbz", Some(3));
        let bob = logged_in(&temp, "bob", "member");
        let app = books_app(temp.state(Mailer::Disabled));
        let line = json!([0.1, 0.1, 0.9, 0.2]);
        let one = json!([line]);
        let marks = |rects: &Value, page: i64| json!({ "page": page, "rects": rects });

        for (book, body, status) in [
            (counted, marks(&one, 2), 201),
            (counted, marks(&one, 3), 400),
            (counted, marks(&one, -1), 400),
            (uncounted, marks(&one, 9_000), 201),
            (uncounted, marks(&one, -1), 400),
            (comic, marks(&one, 0), 400),
            (counted, marks(&json!([]), 0), 400),
            (counted, marks(&json!(vec![&line; 200]), 0), 201),
            (counted, marks(&json!(vec![&line; 201]), 0), 400),
            (counted, marks(&json!([[-0.1, 0.1, 0.9, 0.2]]), 0), 400),
            (counted, marks(&json!([[0.1, 0.1, 1.1, 0.2]]), 0), 400),
            (counted, marks(&json!([[0.1, -0.1, 0.9, 0.2]]), 0), 400),
            (counted, marks(&json!([[0.1, 0.1, 0.9, 1.2]]), 0), 400),
            (counted, marks(&json!([[0.9, 0.1, 0.1, 0.2]]), 0), 400),
            (counted, marks(&json!([[0.1, 0.2, 0.9, 0.2]]), 0), 400),
            (counted, marks(&json!([line, [0.5, 0.5, 0.5, 0.6]]), 0), 400),
        ] {
            let path = format!("/books/{book}/annotations");
            let (answered, answer) = ask(&app, "POST", &path, &bob, Some(body.clone())).await;
            assert_eq!(answered.as_u16(), status, "{body}");
            if status == 400 {
                assert_eq!(answer["error"], "invalid_annotation");
            }
        }
        let (status, _) = ask(
            &app,
            "POST",
            "/books/999/annotations",
            &bob,
            Some(marks(&one, 0)),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn a_comment_has_up_to_5000_characters() {
        let temp = TempDatabase::open();
        let (_, pdf) = book(&temp, "pdf", None);
        let bob = logged_in(&temp, "bob", "member");
        let app = books_app(temp.state(Mailer::Disabled));
        let path = format!("/books/{pdf}/annotations");
        let id = mark(&app, &bob, pdf, 0).await;

        // Asked for directly: an answer this long is more than the test's client takes.
        let longest = "ü".repeat(5_000);
        let change = PdfAnnotationChange {
            comment: Some(Some(longest.clone())),
        };
        let changed = change_annotation(temp.db.clone(), id, change, 7)
            .await
            .unwrap();
        assert_eq!(changed.data.comment, Some(longest));
        assert_eq!(changed.data.updated_at, 7);

        let comment = "ü".repeat(5_001);
        let new = json!({ "page": 0, "rects": [[0.0, 0.0, 1.0, 1.0]], "comment": comment });
        let one = format!("/annotations/{id}");
        for (method, path, body) in [
            ("POST", &path, new),
            ("PATCH", &one, json!({ "comment": comment })),
        ] {
            let (status, answer) = ask(&app, method, path, &bob, Some(body)).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{method}");
            assert_eq!(answer["error"], "annotation_too_long");
        }
    }

    #[tokio::test]
    async fn a_book_that_leaves_the_catalog_takes_its_annotations_along() {
        let temp = TempDatabase::open();
        let (_, pdf) = book(&temp, "pdf", None);
        let (_, kept) = book(&temp, "pdf", None);
        let bob = logged_in(&temp, "bob", "member");
        let app = books_app(temp.state(Mailer::Disabled));
        mark(&app, &bob, pdf, 0).await;
        let other = mark(&app, &bob, kept, 0).await;

        let left: Vec<i64> = temp
            .db
            .setup_new_transaction(|conn| {
                conn.execute("DELETE FROM books WHERE id = ?1", [pdf])
                    .unwrap();
                Ok(conn
                    .prepare("SELECT id FROM pdf_annotations")
                    .unwrap()
                    .query_map([], |row| row.get(0))
                    .unwrap()
                    .collect::<Result<_, _>>()
                    .unwrap())
            })
            .unwrap();

        assert_eq!(left, [other]);
    }
}
