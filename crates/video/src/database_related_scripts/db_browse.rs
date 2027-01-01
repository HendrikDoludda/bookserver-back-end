//! What video's lists show: a library's movies and shows, a show's seasons and episodes, each with
//! the user's progress, and the files they play from, the best picture first.

use std::collections::HashMap;

use rusqlite::{params, Connection, Row};

use super::{db_video::rows, video_rows::WorkRow};
use crate::{
    data_models::{
        browse_model::{EpisodeEntry, MovieEntry, SeasonEntry, ShowEntry, ShowName},
        metadata_model::{Details, EpisodeDetails, Genre, Person},
        progress_model::{Progress, Watchable},
    },
    metadata::WorkId,
    video_models::{Episode, Movie, Season, Show, Source, VideoFile},
};
use bookserver_core::{
    database_related_scripts::table::Table, error_types::DatabaseError, listing::initial,
    models::WithId,
};

/// A show's episodes in order, over `seasons` and `episodes`: the specials, season 0, first.
pub(super) const EPISODE_ORDER: &str =
    "seasons.number, episodes.number IS NULL, episodes.number, episodes.aired_on";

/// `files`, the best picture first: the largest, then the one with the most data.
const BEST_FIRST: &str = "(SELECT MAX(tracks.width * tracks.height) FROM video_tracks AS tracks \
    WHERE tracks.file_id = files.id AND tracks.kind = 'video') DESC NULLS LAST, \
    files.bitrate DESC NULLS LAST, files.id";

/// The fewest votes a rating of TMDB's is shown from: a handful says nothing.
const FEWEST_VOTES: i64 = 10;

/// What its source says of `movies`, and of `shows`.
const MOVIE_KNOWN: &str = "LEFT JOIN video_metadata AS known ON known.movie_id = movies.id";
const SHOW_KNOWN: &str = "LEFT JOIN video_metadata AS known ON known.show_id = shows.id";

/// What [`show_name`] reads of `shows` and `known`: the source's title, and the pictures beside the
/// files before the source's.
const SHOW_NAME: &str = "shows.id, COALESCE(known.title, shows.title), \
    COALESCE(shows.poster_image, known.poster_image), \
    COALESCE(shows.backdrop_image, known.backdrop_image)";

/// The rating of a row called `row` of `known` or of its episodes, once enough people gave one;
/// TVmaze doesn't say how many did.
fn rating_of(row: &str) -> String {
    format!(
        "CASE WHEN {row}.votes >= {FEWEST_VOTES} OR known.source = 'tvmaze' THEN {row}.rating END"
    )
}

/// Who matched `known`, when the user `?2` is an admin.
const MATCHED: &str = "CASE WHEN known.entry_id IS NOT NULL AND EXISTS \
    (SELECT 1 FROM users WHERE users.id = ?2 AND users.role = 'admin') THEN known.matched_by END";

/// What tells a picture from the one it replaced: the start of its file's name, a hash of its
/// bytes.
fn tag(image: Option<String>) -> Option<String> {
    const LENGTH: usize = 16;
    image.map(|name| {
        let hash = name.split('.').next().unwrap_or_default();
        hash.chars().take(LENGTH).collect()
    })
}

/// The ids as the JSON array `json_each` reads: a statement takes only so many parameters, and a
/// library may hold more movies.
fn listed(ids: &[i64]) -> String {
    serde_json::Value::from(ids).to_string()
}

/// The movies or the shows of the library `library_id`, only those of TMDB's genre `genre` when
/// given, in no order.
pub fn works_in_library<W: WorkRow>(
    conn: &Connection,
    library_id: i64,
    genre: Option<i64>,
) -> Result<Vec<i64>, DatabaseError> {
    let table = W::TABLE;
    let query = format!(
        "SELECT {table}.id FROM {table} JOIN directories ON directories.id = {table}.directory_id \
         WHERE directories.library_id = ?1 AND (?2 IS NULL OR EXISTS \
         (SELECT 1 FROM video_metadata AS known \
         JOIN video_metadata_genres AS genres ON genres.metadata_id = known.id \
         WHERE known.{} = {table}.id AND genres.genre_id = ?2))",
        W::IN_METADATA
    );
    rows(conn, table, &query, params![library_id, genre], |row| {
        row.get(0)
    })
}

/// The genres of the library `library_id`'s movies and shows, in no order.
pub fn genres_in_library(conn: &Connection, library_id: i64) -> Result<Vec<Genre>, DatabaseError> {
    rows(
        conn,
        "video_genres",
        "SELECT DISTINCT genres.id, genres.name FROM video_metadata AS known \
         JOIN video_metadata_genres AS links ON links.metadata_id = known.id \
         JOIN video_genres AS genres ON genres.id = links.genre_id \
         LEFT JOIN video_movies AS movies ON movies.id = known.movie_id \
         LEFT JOIN video_shows AS shows ON shows.id = known.show_id \
         JOIN directories ON directories.id = COALESCE(movies.directory_id, shows.directory_id) \
         WHERE directories.library_id = ?1",
        [library_id],
        read_genre,
    )
}

fn read_genre(row: &Row) -> rusqlite::Result<Genre> {
    Ok(Genre {
        id: row.get(0)?,
        name: row.get(1)?,
    })
}

/// The movies `ids` names, in its order, with the user's progress.
pub fn movies(
    conn: &Connection,
    user_id: i64,
    ids: &[i64],
) -> Result<Vec<WithId<MovieEntry>>, DatabaseError> {
    let files = files_of_movies(conn, ids)?;
    let rating = rating_of("known");
    let query = format!(
        "SELECT movies.id, COALESCE(known.title, movies.title), \
         COALESCE(movies.year, CAST(substr(known.released_on, 1, 4) AS INTEGER)), \
         COALESCE(movies.poster_image, known.poster_image), \
         COALESCE(movies.backdrop_image, known.backdrop_image), \
         progress.position_ms, COALESCE(progress.watched, 0), {rating}, {MATCHED} \
         FROM json_each(?1) AS asked JOIN video_movies AS movies ON movies.id = asked.value \
         {MOVIE_KNOWN} LEFT JOIN video_progress AS progress \
         ON progress.movie_id = movies.id AND progress.user_id = ?2 ORDER BY asked.key"
    );
    rows(
        conn,
        Movie::TABLE,
        &query,
        params![listed(ids), user_id],
        |row| {
            let id = row.get(0)?;
            let title: String = row.get(1)?;
            let (poster, backdrop) = (tag(row.get(3)?), tag(row.get(4)?));
            Ok(WithId {
                id,
                data: MovieEntry {
                    initial: initial(&title),
                    title,
                    year: row.get(2)?,
                    duration_ms: length_of(files.get(&id)),
                    rating: row.get(7)?,
                    has_poster: poster.is_some(),
                    has_backdrop: backdrop.is_some(),
                    poster_tag: poster,
                    backdrop_tag: backdrop,
                    matched: row.get(8)?,
                    progress: progress_at(row, 5)?,
                },
            })
        },
    )
}

/// The shows `ids` names, in its order, each with how many of its episodes the user watched.
pub fn shows(
    conn: &Connection,
    user_id: i64,
    ids: &[i64],
) -> Result<Vec<WithId<ShowEntry>>, DatabaseError> {
    let rating = rating_of("known");
    let query = format!(
        "SELECT {SHOW_NAME}, \
         COALESCE(shows.year, CAST(substr(known.released_on, 1, 4) AS INTEGER)), \
         (SELECT COUNT(*) FROM video_seasons AS seasons \
         JOIN video_episodes AS episodes ON episodes.season_id = seasons.id \
         WHERE seasons.show_id = shows.id), \
         (SELECT COUNT(*) FROM video_seasons AS seasons \
         JOIN video_episodes AS episodes ON episodes.season_id = seasons.id \
         JOIN video_progress AS progress \
         ON progress.episode_id = episodes.id AND progress.user_id = ?2 AND progress.watched \
         WHERE seasons.show_id = shows.id), {rating}, {MATCHED} \
         FROM json_each(?1) AS asked JOIN video_shows AS shows ON shows.id = asked.value \
         {SHOW_KNOWN} ORDER BY asked.key"
    );
    rows(
        conn,
        Show::TABLE,
        &query,
        params![listed(ids), user_id],
        |row| {
            let show = show_name(row)?;
            Ok(WithId {
                id: show.id,
                data: ShowEntry {
                    initial: initial(&show.title),
                    title: show.title,
                    year: row.get(4)?,
                    rating: row.get(7)?,
                    has_poster: show.has_poster,
                    has_backdrop: show.has_backdrop,
                    poster_tag: show.poster_tag,
                    backdrop_tag: show.backdrop_tag,
                    episode_count: row.get(5)?,
                    watched_count: row.get(6)?,
                    matched: row.get(8)?,
                },
            })
        },
    )
}

/// The newest episode of each show of the library `library_id`, by show: ids run in the order
/// episodes were found.
pub fn newest_episodes(
    conn: &Connection,
    library_id: i64,
) -> Result<HashMap<i64, i64>, DatabaseError> {
    let newest = rows(
        conn,
        Episode::TABLE,
        "SELECT shows.id, MAX(episodes.id) FROM video_episodes AS episodes \
         JOIN video_seasons AS seasons ON seasons.id = episodes.season_id \
         JOIN video_shows AS shows ON shows.id = seasons.show_id \
         JOIN directories ON directories.id = shows.directory_id \
         WHERE directories.library_id = ?1 GROUP BY shows.id",
        [library_id],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    Ok(newest.into_iter().collect())
}

/// The seasons of the show `show_id` in order, each with how many of its episodes the user watched.
pub fn seasons(
    conn: &Connection,
    user_id: i64,
    show_id: i64,
) -> Result<Vec<WithId<SeasonEntry>>, DatabaseError> {
    let query = format!(
        "SELECT {SHOW_NAME}, seasons.id, seasons.number, \
         COALESCE(seasons.poster_image, details.poster_image), \
         COUNT(episodes.id), COUNT(progress.episode_id), details.title \
         FROM video_seasons AS seasons JOIN video_shows AS shows ON shows.id = seasons.show_id \
         {SHOW_KNOWN} LEFT JOIN video_season_metadata AS details ON details.season_id = seasons.id \
         LEFT JOIN video_episodes AS episodes ON episodes.season_id = seasons.id \
         LEFT JOIN video_progress AS progress \
         ON progress.episode_id = episodes.id AND progress.user_id = ?2 AND progress.watched \
         WHERE shows.id = ?1 GROUP BY seasons.id ORDER BY seasons.number"
    );
    rows(conn, Season::TABLE, &query, [show_id, user_id], |row| {
        let poster = tag(row.get(6)?);
        Ok(WithId {
            id: row.get(4)?,
            data: SeasonEntry {
                show: show_name(row)?,
                number: row.get(5)?,
                title: row.get(9)?,
                has_poster: poster.is_some(),
                poster_tag: poster,
                episode_count: row.get(7)?,
                watched_count: row.get(8)?,
            },
        })
    })
}

/// The episodes of the show `show_id` in order, season by season.
pub fn episodes_of_show(conn: &Connection, show_id: i64) -> Result<Vec<i64>, DatabaseError> {
    episodes_where(conn, "seasons.show_id", show_id)
}

/// The episodes of the season `season_id` in order.
pub fn episodes_of_season(conn: &Connection, season_id: i64) -> Result<Vec<i64>, DatabaseError> {
    episodes_where(conn, "seasons.id", season_id)
}

fn episodes_where(
    conn: &Connection,
    column: &'static str,
    id: i64,
) -> Result<Vec<i64>, DatabaseError> {
    let query = format!(
        "SELECT episodes.id FROM video_episodes AS episodes \
         JOIN video_seasons AS seasons ON seasons.id = episodes.season_id \
         WHERE {column} = ?1 ORDER BY {EPISODE_ORDER}"
    );
    rows(conn, Episode::TABLE, &query, [id], |row| row.get(0))
}

/// The episodes `ids` names, in its order, with the user's progress.
pub fn episodes(
    conn: &Connection,
    user_id: i64,
    ids: &[i64],
) -> Result<Vec<WithId<EpisodeEntry>>, DatabaseError> {
    let files = files_of_episodes(conn, ids)?;
    let rating = rating_of("details");
    let query = format!(
        "SELECT {SHOW_NAME}, \
         episodes.id, seasons.id, seasons.number, episodes.number, episodes.aired_on, \
         COALESCE(details.title, episodes.title), \
         COALESCE(episodes.still_image, details.still_image), \
         progress.position_ms, COALESCE(progress.watched, 0), {rating} \
         FROM json_each(?1) AS asked \
         JOIN video_episodes AS episodes ON episodes.id = asked.value \
         JOIN video_seasons AS seasons ON seasons.id = episodes.season_id \
         JOIN video_shows AS shows ON shows.id = seasons.show_id {SHOW_KNOWN} \
         LEFT JOIN video_episode_metadata AS details ON details.episode_id = episodes.id \
         LEFT JOIN video_progress AS progress \
         ON progress.episode_id = episodes.id AND progress.user_id = ?2 ORDER BY asked.key"
    );
    rows(
        conn,
        Episode::TABLE,
        &query,
        params![listed(ids), user_id],
        |row| {
            let id = row.get(4)?;
            let files = files.get(&id);
            let still = tag(row.get(10)?);
            Ok(WithId {
                id,
                data: EpisodeEntry {
                    show: show_name(row)?,
                    season_id: row.get(5)?,
                    season_number: row.get(6)?,
                    number: row.get(7)?,
                    aired_on: row.get(8)?,
                    title: row.get(9)?,
                    duration_ms: length_of(files),
                    rating: row.get(13)?,
                    has_still: still.is_some(),
                    still_tag: still,
                    file_ids: files
                        .map(|files| files.iter().map(|file| file.id).collect())
                        .unwrap_or_default(),
                    progress: progress_at(row, 11)?,
                },
            })
        },
    )
}

/// The show a row names in its first four columns, [`SHOW_NAME`].
fn show_name(row: &Row) -> rusqlite::Result<ShowName> {
    let (poster, backdrop) = (tag(row.get(2)?), tag(row.get(3)?));
    Ok(ShowName {
        id: row.get(0)?,
        title: row.get(1)?,
        has_poster: poster.is_some(),
        has_backdrop: backdrop.is_some(),
        poster_tag: poster,
        backdrop_tag: backdrop,
    })
}

// === What a source says ======================================================

/// What its source says of `work` beyond its list entry; `None` while it says nothing.
pub fn details_of_work(conn: &Connection, work: WorkId) -> Result<Option<Details>, DatabaseError> {
    let query = format!(
        "SELECT id, entry_id, imdb_id, overview, tagline, content_rating, released_on, ended_on, \
         status, studios, original_title, source FROM video_metadata \
         WHERE {} = ?1 AND fetched_at IS NOT NULL",
        work.column()
    );
    let found = rows(conn, "video_metadata", &query, [work.row()], |row| {
        let studios: String = row.get(9)?;
        let (source, entry_id) = (row.get(11)?, row.get(1)?);
        let details = Details {
            source,
            entry_id,
            tmdb_id: (source == Source::Tmdb).then_some(entry_id),
            imdb_id: row.get(2)?,
            original_title: row.get(10)?,
            overview: row.get(3)?,
            tagline: row.get(4)?,
            content_rating: row.get(5)?,
            released_on: row.get(6)?,
            ended_on: row.get(7)?,
            status: row.get(8)?,
            studios: serde_json::from_str(&studios).unwrap_or_default(),
            genres: Vec::new(),
            people: Vec::new(),
        };
        Ok((row.get::<_, i64>(0)?, details))
    })?;
    let Some((metadata_id, details)) = found.into_iter().next() else {
        return Ok(None);
    };
    let genres = rows(
        conn,
        "video_genres",
        "SELECT genres.id, genres.name FROM video_metadata_genres AS links \
         JOIN video_genres AS genres ON genres.id = links.genre_id \
         WHERE links.metadata_id = ?1 ORDER BY links.position",
        [metadata_id],
        read_genre,
    )?;
    let people = rows(
        conn,
        "video_credits",
        "SELECT people.id, people.name, credits.kind, credits.role, people.portrait_image \
         FROM video_credits AS credits JOIN video_people AS people ON people.id = credits.person_id \
         WHERE credits.metadata_id = ?1 ORDER BY credits.position",
        [metadata_id],
        |row| {
            Ok(Person {
                id: row.get(0)?,
                name: row.get(1)?,
                kind: row.get(2)?,
                role: row.get(3)?,
                portrait_tag: tag(row.get(4)?),
            })
        },
    )?;
    Ok(Some(Details {
        genres,
        people,
        ..details
    }))
}

/// As [`details_of_work`], of an episode.
pub fn details_of_episode(
    conn: &Connection,
    episode_id: i64,
) -> Result<Option<EpisodeDetails>, DatabaseError> {
    let found = rows(
        conn,
        "video_episode_metadata",
        "SELECT details.overview, details.aired_on, COALESCE(known.source, 'tmdb') \
         FROM video_episode_metadata AS details \
         JOIN video_episodes AS episodes ON episodes.id = details.episode_id \
         JOIN video_seasons AS seasons ON seasons.id = episodes.season_id \
         LEFT JOIN video_metadata AS known ON known.show_id = seasons.show_id \
         WHERE details.episode_id = ?1",
        [episode_id],
        |row| {
            Ok(EpisodeDetails {
                source: row.get(2)?,
                overview: row.get(0)?,
                released_on: row.get(1)?,
            })
        },
    )?;
    Ok(found.into_iter().next())
}

/// The progress a row holds in the two columns from `column` on.
fn progress_at(row: &Row, column: usize) -> rusqlite::Result<Progress> {
    Ok(Progress {
        position_ms: row.get(column)?,
        watched: row.get(column + 1)?,
    })
}

/// A file something plays from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlayedFile {
    pub id: i64,
    pub duration_ms: Option<i64>,
}

fn length_of(files: Option<&Vec<PlayedFile>>) -> Option<i64> {
    files?.first()?.duration_ms
}

/// The files `item` plays from, the best picture first.
pub fn files_of(conn: &Connection, item: Watchable) -> Result<Vec<PlayedFile>, DatabaseError> {
    let (mut found, id) = match item {
        Watchable::Movie(id) => (files_of_movies(conn, &[id])?, id),
        Watchable::Episode(id) => (files_of_episodes(conn, &[id])?, id),
    };
    Ok(found.remove(&id).unwrap_or_default())
}

fn files_of_movies(
    conn: &Connection,
    ids: &[i64],
) -> Result<HashMap<i64, Vec<PlayedFile>>, DatabaseError> {
    let query = format!(
        "SELECT files.movie_id, files.id, files.duration_ms FROM video_files AS files \
         WHERE files.movie_id IN (SELECT value FROM json_each(?1)) ORDER BY {BEST_FIRST}"
    );
    files_by_item(conn, &query, ids)
}

fn files_of_episodes(
    conn: &Connection,
    ids: &[i64],
) -> Result<HashMap<i64, Vec<PlayedFile>>, DatabaseError> {
    let query = format!(
        "SELECT links.episode_id, files.id, files.duration_ms \
         FROM video_file_episodes AS links JOIN video_files AS files ON files.id = links.file_id \
         WHERE links.episode_id IN (SELECT value FROM json_each(?1)) ORDER BY {BEST_FIRST}"
    );
    files_by_item(conn, &query, ids)
}

fn files_by_item(
    conn: &Connection,
    query: &str,
    ids: &[i64],
) -> Result<HashMap<i64, Vec<PlayedFile>>, DatabaseError> {
    let found: Vec<(i64, PlayedFile)> =
        rows(conn, VideoFile::TABLE, query, [listed(ids)], |row| {
            let file = PlayedFile {
                id: row.get(1)?,
                duration_ms: row.get(2)?,
            };
            Ok((row.get(0)?, file))
        })?;
    let mut by_item: HashMap<i64, Vec<PlayedFile>> = HashMap::new();
    for (item, file) in found {
        by_item.entry(item).or_default().push(file);
    }
    Ok(by_item)
}
