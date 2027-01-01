//! The gate every lookup passes: a movie or a show is looked up online only once it is cleared.

use rusqlite::{params, Connection};

use super::{tmdb::Language, WorkId};
use crate::{
    database_related_scripts::{db_video::rows, db_video_metadata},
    video_errors::VideoMetadataError,
    video_models::Source,
};
use bookserver_core::{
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
    /// TMDB's, while it has one.
    sealed_key: Option<SealedKey>,
    /// It is a show, and TVmaze is on.
    asks_tvmaze: bool,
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

    /// The language its details are asked in, by a source that has more than one.
    pub fn language(&self) -> &Language {
        &self.language
    }

    /// Whether `source` may be asked for it.
    pub fn asks(&self, source: Source) -> bool {
        match source {
            Source::Tmdb => self.sealed_key.is_some(),
            Source::TvMaze => self.asks_tvmaze,
        }
    }

    /// Refuses a `source` that may not be asked for it.
    pub fn check(&self, source: Source) -> Result<(), VideoMetadataError> {
        match source {
            _ if self.asks(source) => Ok(()),
            Source::Tmdb => Err(VideoMetadataError::KeyMissing),
            Source::TvMaze => Err(VideoMetadataError::SwitchedOff),
        }
    }

    pub(super) fn sealed_key(&self) -> Option<&SealedKey> {
        self.sealed_key.as_ref()
    }
}

/// `id`, cleared to be looked up: 404 `not_found` for an unknown one, 409 `sensitive_library` for
/// one in a sensitive library, which is checked before all else, and 409 `provider_key_missing`
/// while no source may be asked for it, which a key for TMDB changes.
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
    let sealed_key = db_video_metadata::sealed_tmdb_key(conn)?;
    let asks_tvmaze = matches!(id, WorkId::Show(_)) && db_video_metadata::asks_tvmaze(conn)?;
    if sealed_key.is_none() && !asks_tvmaze {
        return Err(VideoMetadataError::KeyMissing.into());
    }
    Ok(ClearedWork {
        id,
        title,
        year,
        named,
        name,
        sealed_key: sealed_key.map(SealedKey::new),
        asks_tvmaze,
        language: db_video_metadata::language(conn)?,
    })
}
