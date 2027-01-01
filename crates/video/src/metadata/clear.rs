//! The gate every lookup passes: a movie or a show is looked up online only once it is cleared.

use rusqlite::{params, Connection};

use super::{
    tmdb::{Language, PROVIDER},
    WorkId,
};
use crate::{
    database_related_scripts::{db_video::rows, db_video_metadata},
    video_errors::VideoMetadataError,
};
use bookserver_core::{
    database_related_scripts::db_providers,
    error_types::{AppErrors, DatabaseError},
    providers::keys::SealedKey,
};

/// A movie or a show in no sensitive library, with what looking it up takes. Only [`clear`] makes
/// one, so a lookup that takes it can't skip the check.
#[derive(Debug, Clone)]
pub struct ClearedWork {
    id: WorkId,
    title: String,
    year: Option<i64>,
    named: NamedIds,
    name: String,
    sealed_key: SealedKey,
    language: Language,
}

/// The ids the name of its files gives, such as `{tmdb-949}`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NamedIds {
    pub tmdb: Option<i64>,
    pub tvdb: Option<i64>,
    pub imdb: Option<String>,
}

impl ClearedWork {
    pub fn id(&self) -> WorkId {
        self.id
    }

    /// The title its files' names give.
    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn year(&self) -> Option<i64> {
        self.year
    }

    pub fn named(&self) -> &NamedIds {
        &self.named
    }

    /// All its files' names say of it, in one text: an automatic match stands while it is the same.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The language its details are asked in.
    pub fn language(&self) -> &Language {
        &self.language
    }

    pub(super) fn sealed_key(&self) -> &SealedKey {
        &self.sealed_key
    }
}

/// `id`, cleared to be looked up: 404 `not_found` for an unknown one, 409 `sensitive_library` for
/// one in a sensitive library, which is checked before all else, and 409 `provider_key_missing`
/// while TMDB has no key.
pub fn clear(conn: &Connection, id: WorkId) -> Result<ClearedWork, AppErrors> {
    let table = id.table();
    let query = format!(
        "SELECT works.title, works.year, works.tmdb_id, works.tvdb_id, works.imdb_id, {}, \
         COALESCE(library.is_sensitive, 0) \
         FROM {table} AS works JOIN directories ON directories.id = works.directory_id \
         LEFT JOIN library ON library.id = directories.library_id WHERE works.id = ?1",
        db_video_metadata::NAME
    );
    let found = rows(conn, table, &query, params![id.row()], |row| {
        let named = NamedIds {
            tmdb: row.get(2)?,
            tvdb: row.get(3)?,
            imdb: row.get(4)?,
        };
        let title: String = row.get(0)?;
        let sensitive: bool = row.get(6)?;
        Ok((title, row.get(1)?, named, row.get(5)?, sensitive))
    })?;
    let (title, year, named, name, sensitive) = found
        .into_iter()
        .next()
        .ok_or(DatabaseError::EntryNotFound)?;
    if sensitive {
        return Err(VideoMetadataError::SensitiveLibrary.into());
    }
    let sealed_key =
        db_providers::sealed_key(conn, PROVIDER)?.ok_or(VideoMetadataError::KeyMissing)?;
    Ok(ClearedWork {
        id,
        title,
        year,
        named,
        name,
        sealed_key: SealedKey::new(sealed_key),
        language: db_video_metadata::language(conn)?,
    })
}
