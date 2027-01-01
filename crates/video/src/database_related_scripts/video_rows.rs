//! Video's models as the operation traits see them: each one's table and key, how a row reads and
//! how it is inserted, updated, searched and deleted; and how its enums are stored.

use rusqlite::{
    params,
    types::{FromSql, FromSqlError, FromSqlResult, ToSqlOutput, ValueRef},
    Connection, Row, ToSql,
};
use serde::Serialize;

use crate::data_models::conversion_model::Pictures;
use crate::video_models::{
    Container, CreditKind, Episode, EpisodeColumns, Hdr, MatchedBy, Movie, Season, SeasonColumns,
    Show, ShowStatus, Source, TrackKind, VideoFile, VideoFileColumns, Work, WorkColumns,
};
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

// === Enums ===================================================================

/// The one of `all` stored as `value`'s text.
fn stored_as<T: Copy>(
    value: ValueRef<'_>,
    all: &[T],
    as_str: impl Fn(&T) -> &'static str,
) -> FromSqlResult<T> {
    let stored = value.as_str()?;
    all.iter()
        .find(|one| as_str(one) == stored)
        .copied()
        .ok_or(FromSqlError::InvalidType)
}

/// Stores each enum as its `as_str`, and reads it back.
macro_rules! stored_as_text {
    ($($name:ident),+) => {$(
        impl ToSql for $name {
            fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
                Ok(self.as_str().into())
            }
        }

        impl FromSql for $name {
            fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
                stored_as(value, &$name::ALL, $name::as_str)
            }
        }
    )+};
}

stored_as_text!(Container, TrackKind, Hdr, MatchedBy, ShowStatus, CreditKind, Source, Pictures);

// === Movies and shows ========================================================

/// A movie or a show: a [`Work`] in a table of its own.
pub trait WorkRow:
    Extract
    + Insert
    + Update<Column = WorkColumns>
    + Search<Column = WorkColumns>
    + Delete<Column = WorkColumns>
    + Serialize
    + From<Work>
    + Into<Work>
{
    /// The column of `video_metadata` that names one.
    const IN_METADATA: &'static str;
}

const WORK_COLUMNS: &str = "id, directory_id, title, year, match_key, tmdb_id, tvdb_id, imdb_id, \
    poster_image, backdrop_image, pictures_fingerprint";

impl FromRow for Work {
    fn from_row(row: &Row) -> rusqlite::Result<Self> {
        Ok(Self {
            directory_id: row.get("directory_id")?,
            title: row.get("title")?,
            year: row.get("year")?,
            match_key: row.get("match_key")?,
            tmdb_id: row.get("tmdb_id")?,
            tvdb_id: row.get("tvdb_id")?,
            imdb_id: row.get("imdb_id")?,
            poster_image: row.get("poster_image")?,
            backdrop_image: row.get("backdrop_image")?,
            pictures_fingerprint: row.get("pictures_fingerprint")?,
        })
    }
}

fn insert_work(conn: &Connection, table: &'static str, work: &Work) -> Result<i64, DatabaseError> {
    let query = format!(
        "INSERT INTO {table} (directory_id, title, year, match_key, tmdb_id, tvdb_id, imdb_id, \
         poster_image, backdrop_image, pictures_fingerprint) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)"
    );
    let params = params![
        work.directory_id,
        work.title,
        work.year,
        work.match_key,
        work.tmdb_id,
        work.tvdb_id,
        work.imdb_id,
        work.poster_image,
        work.backdrop_image,
        work.pictures_fingerprint
    ];
    conn.execute(&query, params).map_err(logged(
        "inserting into",
        table,
        DatabaseError::InsertionFailure,
    ))?;
    Ok(conn.last_insert_rowid())
}

impl WorkRow for Movie {
    const IN_METADATA: &'static str = "movie_id";
}

impl From<Work> for Movie {
    fn from(work: Work) -> Self {
        Movie(work)
    }
}

impl From<Movie> for Work {
    fn from(movie: Movie) -> Self {
        movie.0
    }
}

impl Table for Movie {
    const TABLE: &'static str = "video_movies";
}

impl Keyed for Movie {
    const KEY: &'static str = "id";
}

impl FromRow for Movie {
    fn from_row(row: &Row) -> rusqlite::Result<Self> {
        Work::from_row(row).map(Movie)
    }
}

impl Extract for Movie {
    const COLUMNS: &'static str = WORK_COLUMNS;
}

impl Insert for Movie {
    fn insert(&self, conn: &Connection) -> Result<i64, DatabaseError> {
        insert_work(conn, Self::TABLE, &self.0)
    }
}

impl Update for Movie {
    type Column = WorkColumns;
}

impl Search for Movie {
    type Column = WorkColumns;
}

impl Delete for Movie {
    type Column = WorkColumns;
}

impl WorkRow for Show {
    const IN_METADATA: &'static str = "show_id";
}

impl From<Work> for Show {
    fn from(work: Work) -> Self {
        Show(work)
    }
}

impl From<Show> for Work {
    fn from(show: Show) -> Self {
        show.0
    }
}

impl Table for Show {
    const TABLE: &'static str = "video_shows";
}

impl Keyed for Show {
    const KEY: &'static str = "id";
}

impl FromRow for Show {
    fn from_row(row: &Row) -> rusqlite::Result<Self> {
        Work::from_row(row).map(Show)
    }
}

impl Extract for Show {
    const COLUMNS: &'static str = WORK_COLUMNS;
}

impl Insert for Show {
    fn insert(&self, conn: &Connection) -> Result<i64, DatabaseError> {
        insert_work(conn, Self::TABLE, &self.0)
    }
}

impl Update for Show {
    type Column = WorkColumns;
}

impl Search for Show {
    type Column = WorkColumns;
}

impl Delete for Show {
    type Column = WorkColumns;
}

// === Seasons =================================================================

impl Table for Season {
    const TABLE: &'static str = "video_seasons";
}

impl Keyed for Season {
    const KEY: &'static str = "id";
}

impl FromRow for Season {
    fn from_row(row: &Row) -> rusqlite::Result<Self> {
        Ok(Self {
            show_id: row.get("show_id")?,
            number: row.get("number")?,
            poster_image: row.get("poster_image")?,
            pictures_fingerprint: row.get("pictures_fingerprint")?,
        })
    }
}

impl Extract for Season {
    const COLUMNS: &'static str = "id, show_id, number, poster_image, pictures_fingerprint";
}

impl Insert for Season {
    fn insert(&self, conn: &Connection) -> Result<i64, DatabaseError> {
        conn.execute(
            "INSERT INTO video_seasons (show_id, number, poster_image, pictures_fingerprint) \
             VALUES (?1, ?2, ?3, ?4)",
            params![
                self.show_id,
                self.number,
                self.poster_image,
                self.pictures_fingerprint
            ],
        )
        .map_err(logged(
            "inserting into",
            "video_seasons",
            DatabaseError::InsertionFailure,
        ))?;
        Ok(conn.last_insert_rowid())
    }
}

impl Update for Season {
    type Column = SeasonColumns;
}

impl Search for Season {
    type Column = SeasonColumns;
}

// === Episodes ================================================================

impl Table for Episode {
    const TABLE: &'static str = "video_episodes";
}

impl Keyed for Episode {
    const KEY: &'static str = "id";
}

impl FromRow for Episode {
    fn from_row(row: &Row) -> rusqlite::Result<Self> {
        Ok(Self {
            season_id: row.get("season_id")?,
            number: row.get("number")?,
            aired_on: row.get("aired_on")?,
            title: row.get("title")?,
            still_image: row.get("still_image")?,
            pictures_fingerprint: row.get("pictures_fingerprint")?,
        })
    }
}

impl Extract for Episode {
    const COLUMNS: &'static str =
        "id, season_id, number, aired_on, title, still_image, pictures_fingerprint";
}

impl Insert for Episode {
    fn insert(&self, conn: &Connection) -> Result<i64, DatabaseError> {
        conn.execute(
            "INSERT INTO video_episodes \
             (season_id, number, aired_on, title, still_image, pictures_fingerprint) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                self.season_id,
                self.number,
                self.aired_on,
                self.title,
                self.still_image,
                self.pictures_fingerprint
            ],
        )
        .map_err(logged(
            "inserting into",
            "video_episodes",
            DatabaseError::InsertionFailure,
        ))?;
        Ok(conn.last_insert_rowid())
    }
}

impl Update for Episode {
    type Column = EpisodeColumns;
}

impl Search for Episode {
    type Column = EpisodeColumns;
}

// === Files ===================================================================

impl Table for VideoFile {
    const TABLE: &'static str = "video_files";
}

impl Keyed for VideoFile {
    const KEY: &'static str = "id";
}

impl FromRow for VideoFile {
    fn from_row(row: &Row) -> rusqlite::Result<Self> {
        Ok(Self {
            directory_id: row.get("directory_id")?,
            movie_id: row.get("movie_id")?,
            file_path: row.get("file_path")?,
            version: row.get("version")?,
            container: row.get("container")?,
            size: row.get("size")?,
            duration_ms: row.get("duration_ms")?,
            bitrate: row.get("bitrate")?,
            fingerprint: row.get("fingerprint")?,
            file_hash: row.get("file_hash")?,
        })
    }
}

impl Extract for VideoFile {
    const COLUMNS: &'static str = "id, directory_id, movie_id, file_path, version, container, \
        size, duration_ms, bitrate, fingerprint, file_hash";
}

impl Insert for VideoFile {
    fn insert(&self, conn: &Connection) -> Result<i64, DatabaseError> {
        let query = "INSERT INTO video_files (directory_id, movie_id, file_path, version, \
            container, size, duration_ms, bitrate, fingerprint, file_hash) \
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)";
        let params = params![
            self.directory_id,
            self.movie_id,
            self.file_path,
            self.version,
            self.container,
            self.size,
            self.duration_ms,
            self.bitrate,
            self.fingerprint,
            self.file_hash
        ];
        conn.execute(query, params).map_err(logged(
            "inserting into",
            "video_files",
            DatabaseError::InsertionFailure,
        ))?;
        Ok(conn.last_insert_rowid())
    }
}

impl Update for VideoFile {
    type Column = VideoFileColumns;
}

impl Search for VideoFile {
    type Column = VideoFileColumns;
}

impl Delete for VideoFile {
    type Column = VideoFileColumns;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{insert_directory, sound_file, video_connection, work};
    use bookserver_core::{
        db::Database,
        models::QuerySeparator,
        test_support::{assert_tables_and_keys_in, keyed},
    };

    #[test]
    fn every_video_models_table_exists_and_its_key_is_the_tables_primary_key() {
        assert_tables_and_keys_in(
            &video_connection(),
            &[
                keyed::<Movie>(),
                keyed::<Show>(),
                keyed::<Season>(),
                keyed::<Episode>(),
                keyed::<VideoFile>(),
            ],
        );
    }

    #[test]
    fn every_model_reads_back_as_inserted_and_is_found_by_a_column() {
        let conn = video_connection();
        let directory = insert_directory(&conn, "/video");
        let full = Work {
            year: Some(1995),
            tmdb_id: Some(949),
            tvdb_id: Some(12),
            imdb_id: Some("tt0113277".to_string()),
            poster_image: Some("a.jpg".to_string()),
            backdrop_image: Some("b.jpg".to_string()),
            pictures_fingerprint: Some("1".to_string()),
            ..work(directory, "Heat")
        };
        let movie = Database::insert_with_connection(&conn, &Movie(full.clone())).unwrap();
        let show = Database::insert_with_connection(&conn, &Show(full.clone())).unwrap();
        let season = Season {
            show_id: show,
            number: 0,
            poster_image: Some("s.jpg".to_string()),
            pictures_fingerprint: Some("2".to_string()),
        };
        let season_id = Database::insert_with_connection(&conn, &season).unwrap();
        let episode = Episode {
            season_id,
            number: None,
            aired_on: Some("2024-05-01".to_string()),
            title: Some("Pilot".to_string()),
            still_image: Some("e.jpg".to_string()),
            pictures_fingerprint: Some("3".to_string()),
        };
        let episode_id = Database::insert_with_connection(&conn, &episode).unwrap();
        let file = VideoFile {
            movie_id: Some(movie),
            version: Some("4K".to_string()),
            ..sound_file(directory, "/video/Heat.mkv")
        };
        let file_id = Database::insert_with_connection(&conn, &file).unwrap();

        assert_eq!(
            Database::get_entry_with_connection::<Movie>(&conn, movie).unwrap(),
            Movie(full.clone())
        );
        assert_eq!(
            Database::get_entry_with_connection::<Show>(&conn, show).unwrap(),
            Show(full)
        );
        assert_eq!(
            Database::get_entry_with_connection::<Season>(&conn, season_id).unwrap(),
            season
        );
        assert_eq!(
            Database::get_entry_with_connection::<Episode>(&conn, episode_id).unwrap(),
            episode
        );
        let found = Database::search_for_single_row_with_id_with_connection::<VideoFile>(
            &conn,
            &[VideoFileColumns::FilePath],
            &[&"/video/Heat.mkv"],
            QuerySeparator::And,
        )
        .unwrap()
        .unwrap();
        assert_eq!((found.id, found.data), (file_id, file));
    }

    #[test]
    fn every_container_track_kind_and_hdr_is_stored_under_the_name_it_reads_back_by() {
        fn round_trip<T: ToSql + FromSql>(conn: &Connection, value: T) -> T {
            conn.query_row("SELECT ?1", [value], |row| row.get(0))
                .unwrap()
        }
        let conn = video_connection();

        for container in Container::ALL {
            assert_eq!(round_trip(&conn, container), container);
        }
        for kind in TrackKind::ALL {
            assert_eq!(round_trip(&conn, kind), kind);
        }
        for hdr in Hdr::ALL {
            assert_eq!(round_trip(&conn, hdr), hdr);
        }
        let unknown = conn.query_row("SELECT 'realmedia'", [], |row| row.get::<_, Container>(0));
        assert!(unknown.is_err(), "an unknown one is an error, not a guess");
    }
}
