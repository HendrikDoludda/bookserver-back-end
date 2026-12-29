//! Which series and books a user may see: those of a library they see — any one of a series' — and,
//! for a user who sees everything, those in no library too.

use rusqlite::Connection;

use crate::book_models::PdfAnnotation;
use bookserver_core::{
    database_related_scripts::{
        db::{logged, Database},
        db_library_access::sees_everything,
    },
    error_types::DatabaseError,
};

/// Whether the user may see the series. An unknown id passes for a user who sees everything, for
/// each route to answer as it does.
pub fn sees_series(conn: &Connection, user_id: i64, series_id: i64) -> Result<bool, DatabaseError> {
    Ok(sees_everything(conn, user_id)?
        || in_visible_library(
            conn,
            "SELECT EXISTS (SELECT 1 FROM library_elements \
             JOIN visible_libraries ON visible_libraries.library_id = library_elements.library_id \
             WHERE visible_libraries.user_id = ?1 AND library_elements.series_id = ?2)",
            user_id,
            series_id,
        )?)
}

/// Whether the user may see the book, as [`sees_series`] says of its series; one in no series only
/// a user who sees everything.
pub fn sees_book(conn: &Connection, user_id: i64, book_id: i64) -> Result<bool, DatabaseError> {
    Ok(sees_everything(conn, user_id)?
        || in_visible_library(
            conn,
            "SELECT EXISTS (SELECT 1 FROM books \
             JOIN library_elements ON library_elements.series_id = books.series \
             JOIN visible_libraries ON visible_libraries.library_id = library_elements.library_id \
             WHERE visible_libraries.user_id = ?1 AND books.id = ?2)",
            user_id,
            book_id,
        )?)
}

/// Whether the PDF annotation is the user's own, in a book they see.
pub fn owns_annotation(
    conn: &Connection,
    user_id: i64,
    annotation_id: i64,
) -> Result<bool, DatabaseError> {
    match Database::get_entry_with_connection::<PdfAnnotation>(conn, annotation_id) {
        Ok(annotation) if annotation.user_id == user_id => {
            sees_book(conn, user_id, annotation.book_id)
        }
        Ok(_) | Err(DatabaseError::EntryNotFound) => Ok(false),
        Err(error) => Err(error),
    }
}

fn in_visible_library(
    conn: &Connection,
    query: &str,
    user_id: i64,
    id: i64,
) -> Result<bool, DatabaseError> {
    conn.prepare_cached(query)
        .and_then(|mut statement| statement.query_row([user_id, id], |row| row.get(0)))
        .map_err(logged(
            "reading",
            "library_elements",
            DatabaseError::QueryFailure,
        ))
}
