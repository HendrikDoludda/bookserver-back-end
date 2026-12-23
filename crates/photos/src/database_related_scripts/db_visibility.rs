//! Which albums and photos a user may see: those of a directory whose library they see, and, for a
//! user who sees everything, those of a directory without one too.

use rusqlite::{Connection, OptionalExtension};

use bookserver_core::{
    database_related_scripts::{
        db::logged,
        db_library_access::{sees_everything, sees_library},
    },
    error_types::DatabaseError,
};

/// Whether the user may see the album. An unknown id passes for a user who sees everything, for
/// each route to answer as it does.
pub fn sees_album(conn: &Connection, user_id: i64, album_id: i64) -> Result<bool, DatabaseError> {
    sees(
        conn,
        user_id,
        "SELECT library_id FROM photos_albums AS one \
         JOIN directories ON directories.id = one.directory_id WHERE one.id = ?1",
        album_id,
    )
}

/// Whether the user may see the photo, an unknown one as [`sees_album`] says.
pub fn sees_photo(conn: &Connection, user_id: i64, photo_id: i64) -> Result<bool, DatabaseError> {
    sees(
        conn,
        user_id,
        "SELECT library_id FROM photos_items AS one \
         JOIN directories ON directories.id = one.directory_id WHERE one.id = ?1",
        photo_id,
    )
}

fn sees(conn: &Connection, user_id: i64, library_of: &str, id: i64) -> Result<bool, DatabaseError> {
    let library: Option<Option<i64>> = conn
        .query_row(library_of, [id], |row| row.get(0))
        .optional()
        .map_err(logged(
            "reading",
            "photos' directories",
            DatabaseError::QueryFailure,
        ))?;
    match library.flatten() {
        Some(library) => sees_library(conn, user_id, library),
        None => sees_everything(conn, user_id),
    }
}
