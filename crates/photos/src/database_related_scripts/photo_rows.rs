//! Photos' models as the operation traits see them: each one's table and key, how a row reads and
//! how it is inserted, updated, searched and deleted; and how a `PhotoFormat` is stored.

use rusqlite::{
    params,
    types::{FromSql, FromSqlError, FromSqlResult, ToSqlOutput, ValueRef},
    Connection, Row, ToSql,
};

use crate::photo_models::{Photo, PhotoAlbum, PhotoAlbumColumns, PhotoColumns, PhotoFormat};
use bookserver_core::{
    database_related_scripts::{
        db::logged,
        db_delete::Delete,
        db_from_row::FromRow,
        db_search::Search,
        db_update::Update,
        extract::Extract,
        insert::Insert,
        table::{Keyed, Table},
    },
    error_types::DatabaseError,
};

impl ToSql for PhotoFormat {
    fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
        Ok(self.as_str().into())
    }
}

impl FromSql for PhotoFormat {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        let stored = value.as_str()?;
        PhotoFormat::ALL
            .into_iter()
            .find(|format| format.as_str() == stored)
            .ok_or(FromSqlError::InvalidType)
    }
}

// === Albums ==================================================================

impl Table for PhotoAlbum {
    const TABLE: &'static str = "photos_albums";
}

impl Keyed for PhotoAlbum {
    const KEY: &'static str = "id";
}

impl FromRow for PhotoAlbum {
    fn from_row(row: &Row) -> rusqlite::Result<Self> {
        Ok(Self {
            directory_id: row.get("directory_id")?,
            path: row.get("path")?,
            parent_id: row.get("parent_id")?,
        })
    }
}

impl Extract for PhotoAlbum {
    const COLUMNS: &'static str = "id, directory_id, path, parent_id";
}

impl Insert for PhotoAlbum {
    fn insert(&self, conn: &Connection) -> Result<i64, DatabaseError> {
        conn.execute(
            "INSERT INTO photos_albums (directory_id, path, parent_id) VALUES (?1, ?2, ?3)",
            params![self.directory_id, self.path, self.parent_id],
        )
        .map_err(logged(
            "inserting into",
            "photos_albums",
            DatabaseError::InsertionFailure,
        ))?;
        Ok(conn.last_insert_rowid())
    }
}

impl Search for PhotoAlbum {
    type Column = PhotoAlbumColumns;
}

// === Photos ==================================================================

impl Table for Photo {
    const TABLE: &'static str = "photos_items";
}

impl Keyed for Photo {
    const KEY: &'static str = "id";
}

impl FromRow for Photo {
    fn from_row(row: &Row) -> rusqlite::Result<Self> {
        Ok(Self {
            album_id: row.get("album_id")?,
            directory_id: row.get("directory_id")?,
            file_path: row.get("file_path")?,
            format: row.get("format")?,
            taken_at: row.get("taken_at")?,
            width: row.get("width")?,
            height: row.get("height")?,
            camera: row.get("camera")?,
            has_location: row.get("has_location")?,
            fingerprint: row.get("fingerprint")?,
            file_hash: row.get("file_hash")?,
        })
    }
}

impl Extract for Photo {
    const COLUMNS: &'static str = "id, album_id, directory_id, file_path, format, taken_at, \
        width, height, camera, has_location, fingerprint, file_hash";
}

impl Insert for Photo {
    fn insert(&self, conn: &Connection) -> Result<i64, DatabaseError> {
        let query = "INSERT INTO photos_items (album_id, directory_id, file_path, format, \
            taken_at, width, height, camera, has_location, fingerprint, file_hash) \
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)";
        let params = params![
            self.album_id,
            self.directory_id,
            self.file_path,
            self.format,
            self.taken_at,
            self.width,
            self.height,
            self.camera,
            self.has_location,
            self.fingerprint,
            self.file_hash
        ];
        conn.execute(query, params).map_err(logged(
            "inserting into",
            "photos_items",
            DatabaseError::InsertionFailure,
        ))?;
        Ok(conn.last_insert_rowid())
    }
}

impl Update for Photo {
    type Column = PhotoColumns;
}

impl Search for Photo {
    type Column = PhotoColumns;
}

impl Delete for Photo {
    type Column = PhotoColumns;
}
