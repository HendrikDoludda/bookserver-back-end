//! What the sources say of movies, shows, seasons and episodes, as it is stored: written and forgotten
//! by the passes and an admin, and aged out by the upkeep. Each table hangs on another's row, so it
//! gets these dedicated functions instead of the generic traits.

use std::collections::HashSet;

use rusqlite::{params, Connection, OptionalExtension, Params, Row};

use super::db_video::{change, rows};
use crate::{
    metadata::{
        described::{Details, EntryId, EpisodeDetails, PicturePath, SeasonDetails},
        tmdb::{self, Language, Size},
        WorkId,
    },
    video_models::{MatchedBy, Source},
};
use bookserver_core::{
    database_related_scripts::{db::logged, db_providers},
    error_types::DatabaseError,
};

const TABLE: &str = "video_metadata";
const SEASONS: &str = "video_season_metadata";
const EPISODES: &str = "video_episode_metadata";
const PEOPLE: &str = "video_people";
const FETCHED: &str = "video_fetched_pictures";

const DAY: i64 = 24 * 60 * 60;
/// Well before TMDB's 6 months are over, so a server that is off for some weeks still has time.
pub const REFRESHED_AFTER: i64 = 150 * DAY;
/// TMDB allows nothing to be kept longer than 6 months, the shortest of which are 181 days.
pub const KEPT_AT_MOST: i64 = 175 * DAY;
/// How often TMDB is asked again for a show only another source had an entry for.
pub const TMDB_ASKED_AGAIN_AFTER: i64 = 30 * DAY;
/// How often a season is asked for again while an episode of it lacks its details.
const ASKED_AGAIN_AFTER: i64 = DAY;
/// How long after it aired an episode's description is waited for; some never get one.
const DESCRIBED_WITHIN_DAYS: i64 = 60;

/// All the files' names say of a movie or a show, over `works`.
pub const NAME: &str = "concat_ws('|', works.match_key, 'tmdb ' || works.tmdb_id, \
    'tvdb ' || works.tvdb_id, 'imdb ' || works.imdb_id)";

/// What the files' names say of `work` now, in one text.
pub fn name_of(conn: &Connection, work: WorkId) -> Result<String, DatabaseError> {
    let table = work.table();
    let query = format!("SELECT {NAME} FROM {table} AS works WHERE works.id = ?1");
    let found = rows(conn, table, &query, [work.row()], |row| row.get(0))?;
    found.into_iter().next().ok_or(DatabaseError::EntryNotFound)
}

/// The file of the person `person_id`'s portrait, if there is one.
pub fn portrait(conn: &Connection, person_id: i64) -> Result<Option<String>, DatabaseError> {
    let found: Vec<Option<String>> = rows(
        conn,
        PEOPLE,
        "SELECT portrait_image FROM video_people WHERE id = ?1",
        [person_id],
        |row| row.get(0),
    )?;
    Ok(found.into_iter().next().flatten())
}

// === The settings ============================================================

/// TMDB's key, sealed; `None` while it has none.
pub fn sealed_tmdb_key(conn: &Connection) -> Result<Option<String>, DatabaseError> {
    db_providers::sealed_key(conn, tmdb::PROVIDER)
}

/// Whether an admin switched TVmaze on.
pub fn asks_tvmaze(conn: &Connection) -> Result<bool, DatabaseError> {
    let on: Vec<bool> = rows(
        conn,
        "video_metadata_settings",
        "SELECT tvmaze FROM video_metadata_settings",
        [],
        |row| row.get(0),
    )?;
    Ok(on.first().copied().unwrap_or(false))
}

pub fn set_asks_tvmaze(conn: &Connection, on: bool) -> Result<(), DatabaseError> {
    change(
        conn,
        "video_metadata_settings",
        "INSERT INTO video_metadata_settings (id, language, tvmaze) VALUES (1, ?1, ?2) \
         ON CONFLICT (id) DO UPDATE SET tvmaze = excluded.tvmaze",
        params![Language::english().as_str(), on],
    )?;
    Ok(())
}

/// The sources that may be asked now, in the order they are.
pub fn askable(conn: &Connection) -> Result<Vec<Source>, DatabaseError> {
    let has_key = sealed_tmdb_key(conn)?.is_some();
    let asks_tvmaze = asks_tvmaze(conn)?;
    Ok(Source::ALL
        .into_iter()
        .filter(|source| match source {
            Source::Tmdb => has_key,
            Source::TvMaze => asks_tvmaze,
        })
        .collect())
}

/// The language an admin chose for what a source says; English without a choice.
pub fn language(conn: &Connection) -> Result<Language, DatabaseError> {
    let stored: Option<String> = conn
        .query_row("SELECT language FROM video_metadata_settings", [], |row| {
            row.get(0)
        })
        .optional()
        .map_err(logged(
            "reading",
            "video_metadata_settings",
            DatabaseError::QueryFailure,
        ))?;
    Ok(stored
        .and_then(|stored| Language::parse(&stored))
        .unwrap_or_else(Language::english))
}

pub fn set_language(conn: &Connection, language: &Language) -> Result<(), DatabaseError> {
    change(
        conn,
        "video_metadata_settings",
        "INSERT INTO video_metadata_settings (id, language) VALUES (1, ?1) \
         ON CONFLICT (id) DO UPDATE SET language = excluded.language",
        [language.as_str()],
    )?;
    Ok(())
}

// === Matches =================================================================

/// The entry a movie or a show is matched to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Match {
    /// `None` for one an admin keeps unmatched.
    pub entry: Option<EntryId>,
    pub matched_by: MatchedBy,
    /// The name its files had.
    pub name: String,
    /// When TMDB, asked first, had no certain entry for a show that is matched to another source's.
    pub tmdb_asked_at: Option<i64>,
}

/// The entry a row names in the columns `source` and `entry_id` from `column` on; `None` for one
/// that is kept unmatched.
fn entry_at(row: &Row, column: usize) -> rusqlite::Result<Option<EntryId>> {
    let source = row.get(column)?;
    let id: Option<i64> = row.get(column + 1)?;
    Ok(id.map(|id| EntryId { source, id }))
}

pub fn match_of(conn: &Connection, work: WorkId) -> Result<Option<Match>, DatabaseError> {
    let query = format!(
        "SELECT source, entry_id, matched_by, matched_name, tmdb_asked_at FROM video_metadata \
         WHERE {} = ?1",
        work.column()
    );
    let found = rows(conn, TABLE, &query, [work.row()], |row| {
        Ok(Match {
            entry: entry_at(row, 0)?,
            matched_by: row.get(2)?,
            name: row.get(3)?,
            tmdb_asked_at: row.get(4)?,
        })
    })?;
    Ok(found.into_iter().next())
}

/// Makes `details`, answered in `language` at `now`, what is known of `work`, in place of all
/// before; its seasons' and episodes' are forgotten when it was another entry. Its pictures are
/// still to be fetched ([`missing_pictures`]). Meant for one transaction.
pub fn store(
    conn: &Connection,
    work: WorkId,
    details: &Details,
    matched: &Match,
    language: &Language,
    now: i64,
) -> Result<(), DatabaseError> {
    // Also without one before: it may have expired before its episodes did.
    let before = match_of(conn, work)?.and_then(|before| before.entry);
    if before != Some(details.entry) {
        forget_episodes(conn, work)?;
    }
    remove(conn, work)?;
    let query = format!(
        "INSERT INTO video_metadata ({}, entry_id, matched_by, matched_at, matched_name, \
         fetched_at, language, imdb_id, tvdb_id, title, original_title, overview, tagline, \
         content_rating, released_on, ended_on, status, rating, votes, studios, poster_path, \
         backdrop_path, source, tmdb_asked_at) VALUES (?1, ?2, ?3, ?4, ?5, ?4, ?6, ?7, ?8, ?9, \
         ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23)",
        work.column()
    );
    change(
        conn,
        TABLE,
        &query,
        params![
            work.row(),
            details.entry.id,
            matched.matched_by,
            now,
            matched.name,
            language.as_str(),
            details.imdb_id,
            details.tvdb_id,
            details.title,
            details.original_title,
            details.overview,
            details.tagline,
            details.content_rating,
            details.released_on,
            details.ended_on,
            details.status,
            details.rating,
            details.votes,
            serde_json::Value::from(details.studios.clone()).to_string(),
            details.poster.as_ref().map(PicturePath::as_str),
            details.backdrop.as_ref().map(PicturePath::as_str),
            details.entry.source,
            matched.tmdb_asked_at,
        ],
    )?;
    let metadata_id = conn.last_insert_rowid();
    // TMDB's names are in the admin's language, others' only in English.
    let known_genre = match details.entry.source {
        Source::Tmdb => "UPDATE SET name = excluded.name",
        Source::TvMaze => "NOTHING",
    };
    for (position, (id, name)) in details.genres.iter().enumerate() {
        change(
            conn,
            "video_genres",
            &format!(
                "INSERT INTO video_genres (id, name) VALUES (?1, ?2) \
                 ON CONFLICT (id) DO {known_genre}"
            ),
            params![id, name],
        )?;
        change(
            conn,
            "video_metadata_genres",
            "INSERT INTO video_metadata_genres (metadata_id, position, genre_id) \
             VALUES (?1, ?2, ?3)",
            params![metadata_id, position as i64, id],
        )?;
    }
    for (position, credit) in details.credits.iter().enumerate() {
        let portrait = credit.portrait.as_ref().map(PicturePath::as_str);
        // The portrait stays while it is the same picture: the person may be in other titles.
        let person: Vec<i64> = rows(
            conn,
            PEOPLE,
            "INSERT INTO video_people (source, source_id, name, portrait_path) \
             VALUES (?1, ?2, ?3, ?4) ON CONFLICT (source, source_id) DO UPDATE SET name = excluded.name, \
             portrait_image = CASE WHEN portrait_path IS excluded.portrait_path \
             THEN portrait_image END, \
             portrait_fetched_at = CASE WHEN portrait_path IS excluded.portrait_path \
             THEN portrait_fetched_at END, \
             portrait_path = excluded.portrait_path RETURNING id",
            params![details.entry.source, credit.person_id, credit.name, portrait],
            |row| row.get(0),
        )?;
        change(
            conn,
            "video_credits",
            "INSERT INTO video_credits (metadata_id, position, person_id, kind, role) \
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                metadata_id,
                position as i64,
                person[0],
                credit.kind,
                credit.role
            ],
        )?;
    }
    Ok(())
}

/// TMDB, asked at `now`, had no certain entry for `work`, which keeps its match to another source's.
pub fn tmdb_had_none(conn: &Connection, work: WorkId, now: i64) -> Result<(), DatabaseError> {
    let query = format!(
        "UPDATE video_metadata SET tmdb_asked_at = ?2 WHERE {} = ?1",
        work.column()
    );
    change(conn, TABLE, &query, [work.row(), now])?;
    Ok(())
}

/// Forgets what is known of `work` and its episodes, and who matched it.
pub fn forget(conn: &Connection, work: WorkId) -> Result<(), DatabaseError> {
    forget_episodes(conn, work)?;
    remove(conn, work)
}

/// [`forget`], and no pass looks it up again.
pub fn keep_unmatched(
    conn: &Connection,
    work: WorkId,
    name: &str,
    now: i64,
) -> Result<(), DatabaseError> {
    forget(conn, work)?;
    let left_alone = Match {
        entry: None,
        matched_by: MatchedBy::Admin,
        name: name.to_string(),
        tmdb_asked_at: None,
    };
    insert_match(conn, work, &left_alone, now)
}

/// A match of which nothing its source says is here.
fn insert_match(
    conn: &Connection,
    work: WorkId,
    matched: &Match,
    now: i64,
) -> Result<(), DatabaseError> {
    let query = format!(
        "INSERT INTO video_metadata ({}, entry_id, matched_by, matched_at, matched_name, source, \
         tmdb_asked_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        work.column()
    );
    let values = params![
        work.row(),
        matched.entry.map(|entry| entry.id),
        matched.matched_by,
        now,
        matched.name,
        matched.entry.map_or(Source::Tmdb, |entry| entry.source),
        matched.tmdb_asked_at,
    ];
    change(conn, TABLE, &query, values)?;
    Ok(())
}

fn remove(conn: &Connection, work: WorkId) -> Result<(), DatabaseError> {
    let query = format!("DELETE FROM video_metadata WHERE {} = ?1", work.column());
    change(conn, TABLE, &query, [work.row()])?;
    Ok(())
}

fn forget_episodes(conn: &Connection, work: WorkId) -> Result<(), DatabaseError> {
    let WorkId::Show(show_id) = work else {
        return Ok(());
    };
    change(
        conn,
        EPISODES,
        "DELETE FROM video_episode_metadata WHERE episode_id IN (SELECT episodes.id \
         FROM video_episodes AS episodes \
         JOIN video_seasons AS seasons ON seasons.id = episodes.season_id \
         WHERE seasons.show_id = ?1)",
        [show_id],
    )?;
    change(
        conn,
        SEASONS,
        "DELETE FROM video_season_metadata WHERE season_id IN \
         (SELECT id FROM video_seasons WHERE show_id = ?1)",
        [show_id],
    )?;
    Ok(())
}

// === What a pass has to do ===================================================

/// Over `episodes` and their `details`, `?1` being now: one its source may describe by now.
fn lacking() -> String {
    format!(
        "(details.episode_id IS NULL OR (details.overview IS NULL \
         AND details.aired_on > date(?1, 'unixepoch', '-{DESCRIBED_WITHIN_DAYS} days')))"
    )
}

/// The condition on a row of `seasons`: its show is matched to TVmaze, which has one language.
const SEASON_OF_TVMAZE: &str = "EXISTS (SELECT 1 FROM video_metadata AS of_show \
    WHERE of_show.show_id = seasons.show_id AND of_show.source = 'tvmaze')";

/// The condition on a row of `seasons`, `?1` being now and `?2` the language: it is to be asked
/// for.
fn season_is_due() -> String {
    format!(
        "NOT EXISTS (SELECT 1 FROM video_season_metadata AS asked \
         WHERE asked.season_id = seasons.id \
         AND (asked.language = ?2 OR {SEASON_OF_TVMAZE}) \
         AND asked.fetched_at > ?1 - {REFRESHED_AFTER} \
         AND (asked.asked_at > ?1 - {ASKED_AGAIN_AFTER} OR NOT EXISTS \
         (SELECT 1 FROM video_episodes AS episodes LEFT JOIN video_episode_metadata AS details \
         ON details.episode_id = episodes.id \
         WHERE episodes.season_id = seasons.id AND {})))",
        lacking()
    )
}

/// The condition on a row of `known`, `?1` being now and `?2` the language: what its source says of
/// it is here, recent and in the language, unless `in_any_language` holds.
fn is_current(in_any_language: &str) -> String {
    format!(
        "COALESCE((known.language = ?2 OR {in_any_language}) \
         AND known.fetched_at > ?1 - {REFRESHED_AFTER}, 0)"
    )
}

/// The condition on a row of `known` that [`is_current`] takes.
const WORK_OF_TVMAZE: &str = "known.source = 'tvmaze'";

/// What a pass at `now` has to look up, asking only `askable`: each movie and show in no sensitive
/// library that was never matched, whose files changed their name since it was matched
/// automatically, of which something its source says is missing, old or in another language than
/// `language`, that lacks a picture, or that TMDB is to be asked for again.
pub fn due(
    conn: &Connection,
    language: &Language,
    askable: &[Source],
    now: i64,
) -> Result<Vec<WorkId>, DatabaseError> {
    let (current, season_is_due) = (is_current(WORK_OF_TVMAZE), season_is_due());
    // `?3` is whether TMDB may be asked, `?4` whether TVmaze may.
    let query = |table: &str, column: &str, any: &str, also: &str| {
        format!(
            "SELECT works.id FROM {table} AS works \
             JOIN directories ON directories.id = works.directory_id \
             LEFT JOIN library ON library.id = directories.library_id \
             LEFT JOIN video_metadata AS known ON known.{column} = works.id \
             WHERE COALESCE(library.is_sensitive, 0) = 0 AND (({any} AND (known.id IS NULL \
             OR (known.matched_by = 'auto' AND known.matched_name <> {NAME}))) \
             OR (?3 AND known.source = 'tvmaze' AND known.matched_by = 'auto' \
             AND COALESCE(known.tmdb_asked_at, 0) <= ?1 - {TMDB_ASKED_AGAIN_AFTER}) \
             OR (known.entry_id IS NOT NULL \
             AND CASE known.source WHEN 'tmdb' THEN ?3 ELSE ?4 END AND (NOT {current} \
             OR (works.poster_image IS NULL AND known.poster_image IS NULL \
             AND known.poster_path IS NOT NULL) \
             OR (works.backdrop_image IS NULL AND known.backdrop_image IS NULL \
             AND known.backdrop_path IS NOT NULL) {also}))) ORDER BY works.id"
        )
    };
    let movies = query("video_movies", "movie_id", "?3", "");
    let shows = query(
        "video_shows",
        "show_id",
        "(?3 OR ?4)",
        &format!(
            "OR EXISTS (SELECT 1 FROM video_seasons AS seasons \
             WHERE seasons.show_id = works.id AND {season_is_due}) \
             OR EXISTS (SELECT 1 FROM video_seasons AS seasons \
             JOIN video_season_metadata AS details ON details.season_id = seasons.id \
             WHERE seasons.show_id = works.id AND seasons.poster_image IS NULL \
             AND details.poster_image IS NULL AND details.poster_path IS NOT NULL) \
             OR EXISTS (SELECT 1 FROM video_seasons AS seasons \
             JOIN video_episodes AS episodes ON episodes.season_id = seasons.id \
             JOIN video_episode_metadata AS details ON details.episode_id = episodes.id \
             WHERE seasons.show_id = works.id AND episodes.still_image IS NULL \
             AND details.still_image IS NULL AND details.still_path IS NOT NULL)"
        ),
    );
    let [tmdb, tvmaze] = Source::ALL.map(|source| askable.contains(&source));
    let values = params![now, language.as_str(), tmdb, tvmaze];
    let mut due = rows(conn, "video_movies", &movies, values, |row| {
        row.get(0).map(WorkId::Movie)
    })?;
    due.extend(rows(conn, "video_shows", &shows, values, |row| {
        row.get(0).map(WorkId::Show)
    })?);
    Ok(due)
}

/// Whether what its source says of `work` itself is here, recent and in `language` at `now`.
pub fn is_current_at(
    conn: &Connection,
    work: WorkId,
    language: &Language,
    now: i64,
) -> Result<bool, DatabaseError> {
    let query = format!(
        "SELECT {} FROM video_metadata AS known WHERE known.{} = ?3",
        is_current(WORK_OF_TVMAZE),
        work.column()
    );
    let values = params![now, language.as_str(), work.row()];
    let found = rows(conn, TABLE, &query, values, |row| row.get(0))?;
    Ok(found.first().copied().unwrap_or(false))
}

/// A season to ask a source for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DueSeason {
    pub id: i64,
    pub number: i64,
    /// Everything known of it is old, in another language, or not there yet: all is replaced. Else
    /// only what is said of its `episodes` is.
    pub whole: bool,
    pub episodes: Vec<DueEpisode>,
}

/// An episode of a [`DueSeason`] whose details are to be stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DueEpisode {
    pub id: i64,
    pub number: Option<i64>,
    pub aired_on: Option<String>,
}

/// The seasons of the show `show_id` to ask its source for at `now`.
pub fn due_seasons(
    conn: &Connection,
    show_id: i64,
    language: &Language,
    now: i64,
) -> Result<Vec<DueSeason>, DatabaseError> {
    let query = format!(
        "SELECT seasons.id, seasons.number, NOT EXISTS (SELECT 1 \
         FROM video_season_metadata AS known WHERE known.season_id = seasons.id AND {}) \
         FROM video_seasons AS seasons WHERE seasons.show_id = ?3 AND {} ORDER BY seasons.number",
        is_current(SEASON_OF_TVMAZE),
        season_is_due()
    );
    let values = params![now, language.as_str(), show_id];
    let seasons: Vec<(i64, i64, bool)> = rows(conn, SEASONS, &query, values, |row| {
        Ok((row.get(0)?, row.get(1)?, row.get(2)?))
    })?;
    let query = format!(
        "SELECT episodes.id, episodes.number, episodes.aired_on FROM video_episodes AS episodes \
         LEFT JOIN video_episode_metadata AS details ON details.episode_id = episodes.id \
         WHERE episodes.season_id = ?2 AND (?3 OR {}) ORDER BY episodes.id",
        lacking()
    );
    seasons
        .into_iter()
        .map(|(id, number, whole)| {
            let episodes = rows(conn, EPISODES, &query, params![now, id, whole], |row| {
                Ok(DueEpisode {
                    id: row.get(0)?,
                    number: row.get(1)?,
                    aired_on: row.get(2)?,
                })
            })?;
            Ok(DueSeason {
                id,
                number,
                whole,
                episodes,
            })
        })
        .collect()
}

/// Stores what a source said of `season` in `language` at `now`: of the season itself when it is
/// asked for whole, and of each of `episodes`, by its row; what a scan deleted meanwhile is left
/// out. Meant for one transaction.
pub fn store_season(
    conn: &Connection,
    season: &DueSeason,
    details: &SeasonDetails,
    episodes: &[(i64, EpisodeDetails)],
    language: &Language,
    now: i64,
) -> Result<(), DatabaseError> {
    let still_there = rows(
        conn,
        "video_seasons",
        "SELECT 1 FROM video_seasons WHERE id = ?1",
        [season.id],
        |_| Ok(()),
    )?;
    if still_there.is_empty() {
        return Ok(());
    }
    if season.whole {
        change(
            conn,
            SEASONS,
            "DELETE FROM video_season_metadata WHERE season_id = ?1",
            [season.id],
        )?;
        change(
            conn,
            EPISODES,
            "DELETE FROM video_episode_metadata WHERE episode_id IN \
             (SELECT id FROM video_episodes WHERE season_id = ?1)",
            [season.id],
        )?;
        change(
            conn,
            SEASONS,
            "INSERT INTO video_season_metadata (season_id, fetched_at, language, asked_at, title, \
             overview, poster_path) VALUES (?1, ?2, ?3, ?2, ?4, ?5, ?6)",
            params![
                season.id,
                now,
                language.as_str(),
                details.title,
                details.overview,
                details.poster.as_ref().map(PicturePath::as_str)
            ],
        )?;
    } else {
        change(
            conn,
            SEASONS,
            "UPDATE video_season_metadata SET asked_at = ?2 WHERE season_id = ?1",
            params![season.id, now],
        )?;
    }
    for (episode_id, details) in episodes {
        change(
            conn,
            EPISODES,
            "DELETE FROM video_episode_metadata WHERE episode_id = ?1",
            [episode_id],
        )?;
        change(
            conn,
            EPISODES,
            "INSERT INTO video_episode_metadata (episode_id, fetched_at, title, overview, \
             aired_on, rating, votes, still_path) SELECT id, ?2, ?3, ?4, ?5, ?6, ?7, ?8 \
             FROM video_episodes WHERE id = ?1",
            params![
                episode_id,
                now,
                details.title,
                details.overview,
                details.aired_on,
                details.rating,
                details.votes,
                details.still.as_ref().map(PicturePath::as_str)
            ],
        )?;
    }
    Ok(())
}

// === Pictures ================================================================

/// A row's picture at its source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PictureSlot {
    WorkPoster(WorkId),
    WorkBackdrop(WorkId),
    SeasonPoster(i64),
    EpisodeStill(i64),
    Portrait(i64),
}

impl PictureSlot {
    pub fn size(self) -> Size {
        match self {
            PictureSlot::WorkPoster(_) | PictureSlot::SeasonPoster(_) => Size::Poster,
            PictureSlot::WorkBackdrop(_) => Size::Backdrop,
            PictureSlot::EpisodeStill(_) => Size::Still,
            PictureSlot::Portrait(_) => Size::Portrait,
        }
    }

    /// Its table, the column that names its row, that row, and what its path and its file's columns
    /// start with.
    fn place(self) -> (&'static str, &'static str, i64, &'static str) {
        match self {
            PictureSlot::WorkPoster(work) => (TABLE, work.column(), work.row(), "poster"),
            PictureSlot::WorkBackdrop(work) => (TABLE, work.column(), work.row(), "backdrop"),
            PictureSlot::SeasonPoster(id) => (SEASONS, "season_id", id, "poster"),
            PictureSlot::EpisodeStill(id) => (EPISODES, "episode_id", id, "still"),
            PictureSlot::Portrait(id) => (PEOPLE, "id", id, "portrait"),
        }
    }
}

/// The file in the cover folder that is shown for `slot`: the picture beside the files, else its
/// source's.
pub fn shown_picture(
    conn: &Connection,
    slot: PictureSlot,
) -> Result<Option<String>, DatabaseError> {
    let (table, key, id, prefix) = slot.place();
    let own = match slot {
        PictureSlot::WorkPoster(work) | PictureSlot::WorkBackdrop(work) => work.table(),
        PictureSlot::SeasonPoster(_) => "video_seasons",
        PictureSlot::EpisodeStill(_) => "video_episodes",
        PictureSlot::Portrait(_) => return portrait(conn, id),
    };
    let query = format!(
        "SELECT COALESCE(own.{prefix}_image, known.{prefix}_image) FROM {own} AS own \
         LEFT JOIN {table} AS known ON known.{key} = own.id WHERE own.id = ?1"
    );
    let found: Vec<Option<String>> = rows(conn, table, &query, [id], |row| row.get(0))?;
    Ok(found.into_iter().next().flatten())
}

/// A picture to fetch.
pub type Wanted = (PictureSlot, PicturePath);

/// The pictures its source has of `work`, its seasons and its episodes that aren't here yet and that no
/// picture beside the files stands for.
pub fn missing_pictures(conn: &Connection, work: WorkId) -> Result<Vec<Wanted>, DatabaseError> {
    let mut wanted = Vec::new();
    for (own, slot) in [
        ("poster", PictureSlot::WorkPoster(work)),
        ("backdrop", PictureSlot::WorkBackdrop(work)),
    ] {
        let query = format!(
            "SELECT works.id, known.{own}_path FROM video_metadata AS known \
             JOIN {} AS works ON works.id = known.{} \
             WHERE works.id = ?1 AND works.{own}_image IS NULL AND known.{own}_image IS NULL \
             AND known.{own}_path IS NOT NULL",
            work.table(),
            work.column()
        );
        wanted.extend(wanted_by(conn, &query, [work.row()], |_| slot)?);
    }
    let WorkId::Show(show_id) = work else {
        return Ok(wanted);
    };
    wanted.extend(wanted_by(
        conn,
        "SELECT seasons.id, details.poster_path FROM video_seasons AS seasons \
         JOIN video_season_metadata AS details ON details.season_id = seasons.id \
         WHERE seasons.show_id = ?1 AND seasons.poster_image IS NULL \
         AND details.poster_image IS NULL AND details.poster_path IS NOT NULL \
         ORDER BY seasons.number",
        [show_id],
        PictureSlot::SeasonPoster,
    )?);
    wanted.extend(wanted_by(
        conn,
        "SELECT episodes.id, details.still_path FROM video_seasons AS seasons \
         JOIN video_episodes AS episodes ON episodes.season_id = seasons.id \
         JOIN video_episode_metadata AS details ON details.episode_id = episodes.id \
         WHERE seasons.show_id = ?1 AND episodes.still_image IS NULL \
         AND details.still_image IS NULL AND details.still_path IS NOT NULL \
         ORDER BY episodes.id",
        [show_id],
        PictureSlot::EpisodeStill,
    )?);
    Ok(wanted)
}

/// The portraits that aren't here yet of the people credited in a title of no sensitive library.
pub fn missing_portraits(conn: &Connection) -> Result<Vec<Wanted>, DatabaseError> {
    wanted_by(
        conn,
        "SELECT people.id, people.portrait_path FROM video_people AS people \
         WHERE people.portrait_image IS NULL AND people.portrait_path IS NOT NULL \
         AND EXISTS (SELECT 1 FROM video_credits AS credits \
         JOIN video_metadata AS known ON known.id = credits.metadata_id \
         LEFT JOIN video_movies AS movies ON movies.id = known.movie_id \
         LEFT JOIN video_shows AS shows ON shows.id = known.show_id \
         JOIN directories ON directories.id = COALESCE(movies.directory_id, shows.directory_id) \
         LEFT JOIN library ON library.id = directories.library_id \
         WHERE credits.person_id = people.id AND COALESCE(library.is_sensitive, 0) = 0) \
         ORDER BY people.id",
        [],
        PictureSlot::Portrait,
    )
}

fn wanted_by(
    conn: &Connection,
    query: &str,
    params: impl Params,
    slot: impl Fn(i64) -> PictureSlot,
) -> Result<Vec<Wanted>, DatabaseError> {
    let found: Vec<(i64, String)> = rows(conn, "video's pictures online", query, params, |row| {
        Ok((row.get(0)?, row.get(1)?))
    })?;
    Ok(found
        .into_iter()
        .filter_map(|(id, path)| Some((slot(id), PicturePath::parse(&path)?)))
        .collect())
}

/// Names `image`, written to the cover folder at `now`, as the picture of `slot` that lies at
/// `path`; `false` when the row is gone or has another picture by now. The file is a fetched one
/// either way, which [`unnamed_pictures`] finds again.
pub fn name_picture(
    conn: &Connection,
    slot: PictureSlot,
    path: &PicturePath,
    image: &str,
    now: i64,
) -> Result<bool, DatabaseError> {
    change(
        conn,
        FETCHED,
        "INSERT INTO video_fetched_pictures (name) VALUES (?1) ON CONFLICT (name) DO NOTHING",
        [image],
    )?;
    let (table, key, id, prefix) = slot.place();
    let values = params![image, id, path.as_str(), now];
    // A portrait outlives the titles it was fetched for, so it has an age of its own.
    let named = match slot {
        PictureSlot::Portrait(_) => change(
            conn,
            table,
            "UPDATE video_people SET portrait_image = ?1, portrait_fetched_at = ?4 \
             WHERE id = ?2 AND portrait_path = ?3",
            values,
        ),
        _ => change(
            conn,
            table,
            &format!(
                "UPDATE {table} SET {prefix}_image = ?1 WHERE {key} = ?2 AND {prefix}_path = ?3"
            ),
            &values[..3],
        ),
    };
    Ok(named? > 0)
}

/// Every cover file that is a source's picture.
pub fn picture_names(conn: &Connection) -> Result<HashSet<String>, DatabaseError> {
    let names = rows(
        conn,
        "video's fetched pictures",
        "SELECT poster_image AS name FROM video_metadata WHERE name IS NOT NULL \
         UNION SELECT backdrop_image AS name FROM video_metadata WHERE name IS NOT NULL \
         UNION SELECT poster_image AS name FROM video_season_metadata WHERE name IS NOT NULL \
         UNION SELECT still_image AS name FROM video_episode_metadata WHERE name IS NOT NULL \
         UNION SELECT portrait_image FROM video_people WHERE portrait_image IS NOT NULL",
        [],
        |row| row.get(0),
    )?;
    Ok(names.into_iter().collect())
}

/// Of the pictures ever fetched, those `named` doesn't hold.
pub fn unnamed_pictures(
    conn: &Connection,
    named: &HashSet<String>,
) -> Result<Vec<String>, DatabaseError> {
    let fetched: Vec<String> = rows(
        conn,
        FETCHED,
        "SELECT name FROM video_fetched_pictures ORDER BY name",
        [],
        |row| row.get(0),
    )?;
    Ok(fetched
        .into_iter()
        .filter(|name| !named.contains(name))
        .collect())
}

/// The file of each of `names` is deleted.
pub fn forget_pictures(conn: &Connection, names: &[String]) -> Result<(), DatabaseError> {
    for name in names {
        change(
            conn,
            FETCHED,
            "DELETE FROM video_fetched_pictures WHERE name = ?1",
            [name],
        )?;
    }
    Ok(())
}

// === Age =====================================================================

/// Deletes all TMDB said more than [`KEPT_AT_MOST`] before `now` — of an admin's match all but the
/// entry they chose — and the portraits that are to be fetched again.
pub fn expire(conn: &Connection, now: i64) -> Result<(), DatabaseError> {
    let oldest = now - KEPT_AT_MOST;
    change(
        conn,
        EPISODES,
        "DELETE FROM video_episode_metadata WHERE fetched_at <= ?1 AND episode_id NOT IN \
         (SELECT episodes.id FROM video_metadata AS known \
         JOIN video_seasons AS seasons ON seasons.show_id = known.show_id \
         JOIN video_episodes AS episodes ON episodes.season_id = seasons.id \
         WHERE known.source <> 'tmdb')",
        [oldest],
    )?;
    change(
        conn,
        SEASONS,
        "DELETE FROM video_season_metadata WHERE fetched_at <= ?1 AND season_id NOT IN \
         (SELECT seasons.id FROM video_metadata AS known \
         JOIN video_seasons AS seasons ON seasons.show_id = known.show_id \
         WHERE known.source <> 'tmdb')",
        [oldest],
    )?;
    let by_admin = rows(
        conn,
        TABLE,
        "SELECT movie_id, show_id, source, entry_id, matched_by, matched_name, tmdb_asked_at \
         FROM video_metadata \
         WHERE fetched_at <= ?1 AND source = 'tmdb' AND matched_by = 'admin'",
        [oldest],
        |row| {
            let work = match row.get(0)? {
                Some(movie_id) => WorkId::Movie(movie_id),
                None => WorkId::Show(row.get(1)?),
            };
            let matched = Match {
                entry: entry_at(row, 2)?,
                matched_by: row.get(4)?,
                name: row.get(5)?,
                tmdb_asked_at: row.get(6)?,
            };
            Ok((work, matched))
        },
    )?;
    change(
        conn,
        TABLE,
        "DELETE FROM video_metadata WHERE fetched_at <= ?1 AND source = 'tmdb'",
        [oldest],
    )?;
    for (work, matched) in by_admin {
        insert_match(conn, work, &matched, now)?;
    }
    change(
        conn,
        PEOPLE,
        "UPDATE video_people SET portrait_image = NULL, portrait_fetched_at = NULL \
         WHERE portrait_fetched_at <= ?1 AND source = 'tmdb'",
        [now - REFRESHED_AFTER],
    )?;
    Ok(())
}

/// Deletes the genres and the people no title names any more.
pub fn remove_unused(conn: &Connection) -> Result<(), DatabaseError> {
    change(
        conn,
        "video_genres",
        "DELETE FROM video_genres WHERE NOT EXISTS \
         (SELECT 1 FROM video_metadata_genres WHERE genre_id = video_genres.id)",
        [],
    )?;
    change(
        conn,
        PEOPLE,
        "DELETE FROM video_people WHERE NOT EXISTS \
         (SELECT 1 FROM video_credits WHERE person_id = video_people.id)",
        [],
    )?;
    Ok(())
}

// === What an admin is shown ==================================================

/// A movie or a show without an entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unmatched {
    pub work: WorkId,
    pub title: String,
    pub year: Option<i64>,
    pub library_id: Option<i64>,
    /// An admin keeps it so.
    pub left_alone: bool,
}

/// The movies, then the shows in no sensitive library that are matched to no entry, by title.
pub fn unmatched(conn: &Connection) -> Result<Vec<Unmatched>, DatabaseError> {
    let mut found = Vec::new();
    for (work, table, column) in [
        (
            WorkId::Movie as fn(i64) -> WorkId,
            "video_movies",
            "movie_id",
        ),
        (WorkId::Show as fn(i64) -> WorkId, "video_shows", "show_id"),
    ] {
        let query = format!(
            "SELECT works.id, works.title, works.year, directories.library_id, \
             known.id IS NOT NULL FROM {table} AS works \
             JOIN directories ON directories.id = works.directory_id \
             LEFT JOIN library ON library.id = directories.library_id \
             LEFT JOIN video_metadata AS known ON known.{column} = works.id \
             WHERE COALESCE(library.is_sensitive, 0) = 0 AND known.entry_id IS NULL \
             ORDER BY works.match_key, works.id"
        );
        found.extend(rows(conn, table, &query, [], |row| {
            Ok(Unmatched {
                work: work(row.get(0)?),
                title: row.get(1)?,
                year: row.get(2)?,
                library_id: row.get(3)?,
                left_alone: row.get(4)?,
            })
        })?);
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use serde_json::json;

    use super::*;
    use crate::{
        database_related_scripts::{db_video, db_video_search},
        test_support::{
            episode, library_with_directory, movie, season, show, video_connection, video_modules,
        },
        video_models::{CreditKind, Episode, Movie, Show},
        video_module::{migrations_before_metadata, migrations_before_sources},
    };
    use bookserver_core::{
        database_related_scripts::migrations::{self, Migration},
        models::LibraryType,
        modules::{Module, ModuleId, Modules},
        test_support::{insert_user, migrated_with},
    };

    fn details(tmdb_id: i64, title: &str, original: &str) -> Details {
        serde_json::from_value::<crate::metadata::tmdb::EntryAnswer>(json!({
            "id": tmdb_id, "title": title, "original_title": original, "original_language": "en",
            "vote_average": 7.0, "vote_count": 12, "poster_path": "/p.jpg",
            "genres": [{ "id": 18, "name": "Drama" }],
            "credits": { "cast": [
                { "id": 1, "name": "Ann", "character": "A", "profile_path": "/ann.jpg" }
            ] }
        }))
        .unwrap()
        .details(&Language::english())
        .unwrap()
    }

    fn auto(name: &str) -> Match {
        Match {
            entry: None,
            matched_by: MatchedBy::Auto,
            name: name.to_string(),
            tmdb_asked_at: None,
        }
    }

    fn stored(conn: &Connection, work: WorkId, details: &Details) {
        store(conn, work, details, &auto("x"), &Language::english(), 1_000).unwrap();
    }

    fn count(conn: &Connection, table: &str) -> i64 {
        conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
            row.get(0)
        })
        .unwrap()
    }

    fn path(raw: &str) -> PicturePath {
        PicturePath::parse(raw).unwrap()
    }

    /// The ids a search of `T` for the word `word` finds.
    fn hits<T: db_video_search::Searched>(conn: &Connection, user: i64, word: &str) -> Vec<i64> {
        db_video_search::hits::<T>(conn, user, &format!("\"{word}\""), 10).unwrap()
    }

    /// Video as it was with these migrations alone.
    struct EarlierVideo(&'static [Migration]);

    impl Module for EarlierVideo {
        fn id(&self) -> ModuleId {
            ModuleId::Video
        }

        fn library_types(&self) -> &'static [LibraryType] {
            &[LibraryType::Movies, LibraryType::Shows]
        }

        fn migrations(&self) -> &'static [Migration] {
            self.0
        }
    }

    fn before(migrations: &'static [Migration]) -> Connection {
        migrated_with(&Modules::new(vec![Arc::new(EarlierVideo(migrations))]).unwrap())
    }

    #[test]
    fn a_database_filled_by_tmdb_alone_keeps_all_of_it() {
        let mut conn = before(migrations_before_sources());
        let user = insert_user(&conn, "alice");
        let (_, films) = library_with_directory(&conn, "Films", "movies", "/films");
        let (_, shows) = library_with_directory(&conn, "Shows", "shows", "/shows");
        let film = movie(&conn, films, "Hitze", Some(1995));
        let left_alone = movie(&conn, films, "Home video", None);
        let series = show(&conn, shows, "Ordner", None);
        conn.execute_batch(&format!(
            "INSERT INTO video_metadata (movie_id, tmdb_id, matched_by, matched_at, matched_name, \
             fetched_at, language, title) VALUES ({film}, 949, 'admin', 1, 'x', 1, 'de', 'Heat'); \
             INSERT INTO video_people (id, name, portrait_path, portrait_image, \
             portrait_fetched_at) VALUES (1158, 'Al Pacino', '/a.jpg', 'a.jpg', 5); \
             INSERT INTO video_credits VALUES (1, 0, 1158, 'actor', 'Vincent'); \
             INSERT INTO video_metadata (movie_id, tmdb_id, matched_by, matched_at, matched_name) \
             VALUES ({left_alone}, NULL, 'admin', 1, 'x'); \
             INSERT INTO video_metadata (show_id, tmdb_id, matched_by, matched_at, matched_name, \
             fetched_at, language, title) VALUES ({series}, 1396, 'auto', 1, 'x', 1, 'de', 'Haus'); \
             INSERT INTO video_metadata_settings (id, language) VALUES (1, 'de');"
        ))
        .unwrap();

        migrations::run(&mut conn, &video_modules()).unwrap();

        let entry = |work| match_of(&conn, work).unwrap().unwrap().entry;
        assert_eq!(entry(WorkId::Movie(film)), Some(EntryId::tmdb(949)));
        assert_eq!(entry(WorkId::Movie(left_alone)), None);
        assert_eq!(entry(WorkId::Show(series)), Some(EntryId::tmdb(1396)));
        assert_eq!(language(&conn).unwrap().as_str(), "de");
        assert!(
            !asks_tvmaze(&conn).unwrap(),
            "off until an admin asks for it"
        );
        assert_eq!(portrait(&conn, 1158).unwrap().as_deref(), Some("a.jpg"));
        assert_eq!(hits::<Movie>(&conn, user, "heat"), [film]);
        assert_eq!(hits::<Show>(&conn, user, "haus"), [series]);
        // The person is still the same one to what TMDB says next.
        let mut known = details(949, "Heat", "Heat");
        known.credits[0].person_id = 1158;
        known.credits[0].portrait = Some(path("/a.jpg"));
        stored(&conn, WorkId::Movie(film), &known);
        assert_eq!(count(&conn, PEOPLE), 1);
        assert_eq!(portrait(&conn, 1158).unwrap().as_deref(), Some("a.jpg"));
    }

    /// As [`details`], said by TVmaze.
    fn tvmazes(id: i64, title: &str) -> Details {
        Details {
            entry: EntryId::tvmaze(id),
            ..details(id, title, title)
        }
    }

    #[test]
    fn one_number_at_two_sources_is_two_people_and_two_entries() {
        let conn = video_connection();
        let (_, shows) = library_with_directory(&conn, "Shows", "shows", "/shows");
        let one = WorkId::Show(show(&conn, shows, "One", None));
        let two = WorkId::Show(show(&conn, shows, "Two", None));
        stored(&conn, one, &details(5, "One", "One"));
        let mut other = tvmazes(5, "Two");
        other.credits[0].name = "Bob".to_string();
        other.genres = vec![(18, "Not TMDB's name".to_string())];
        stored(&conn, two, &other);

        let names: Vec<String> = rows(
            &conn,
            PEOPLE,
            "SELECT people.name FROM video_credits AS credits \
             JOIN video_people AS people ON people.id = credits.person_id \
             ORDER BY credits.metadata_id",
            [],
            |row| row.get(0),
        )
        .unwrap();
        assert_eq!(names, ["Ann", "Bob"]);
        let genre = "SELECT name FROM video_genres WHERE id = 18";
        let named = || conn.query_row(genre, [], |row| row.get::<_, String>(0));
        assert_eq!(named().unwrap(), "Drama");

        // The same number elsewhere is another entry, whose seasons are others.
        let WorkId::Show(series) = one else { panic!() };
        season(&conn, series, 1);
        let english = Language::english();
        let due = due_seasons(&conn, series, &english, 1_000).unwrap();
        store_season(
            &conn,
            &due[0],
            &SeasonDetails::default(),
            &[],
            &english,
            1_000,
        )
        .unwrap();
        stored(&conn, one, &tvmazes(5, "One"));
        assert_eq!(count(&conn, SEASONS), 0);
    }

    #[test]
    fn tvmaze_has_no_movies() {
        let conn = video_connection();
        let (_, films) = library_with_directory(&conn, "Films", "movies", "/films");
        let film = WorkId::Movie(movie(&conn, films, "Film", None));
        let refused = store(
            &conn,
            film,
            &tvmazes(1, "Film"),
            &auto("x"),
            &Language::english(),
            1,
        );
        assert!(refused.is_err());
    }

    #[test]
    fn a_language_asks_only_tmdb_again() {
        let conn = video_connection();
        let (_, shows) = library_with_directory(&conn, "Shows", "shows", "/shows");
        let (one, two) = (
            show(&conn, shows, "One", None),
            show(&conn, shows, "Two", None),
        );
        let (english, german) = (Language::english(), Language::parse("de").unwrap());
        for (series, known) in [(one, details(1, "One", "One")), (two, tvmazes(2, "Two"))] {
            season(&conn, series, 1);
            stored(&conn, WorkId::Show(series), &known);
            let due = due_seasons(&conn, series, &english, 1_000).unwrap();
            store_season(
                &conn,
                &due[0],
                &SeasonDetails::default(),
                &[],
                &english,
                1_000,
            )
            .unwrap();
        }
        for (series, is_due) in [(one, true), (two, false)] {
            let work = WorkId::Show(series);
            assert_eq!(!is_current_at(&conn, work, &german, 2_000).unwrap(), is_due);
            let seasons = due_seasons(&conn, series, &german, 2_000).unwrap();
            assert_eq!(!seasons.is_empty(), is_due);
        }
    }

    #[test]
    fn a_filled_database_gains_the_metadata_and_its_titles_are_still_found() {
        let mut conn = before(migrations_before_metadata());
        let user = insert_user(&conn, "alice");
        let (_, films) = library_with_directory(&conn, "Films", "movies", "/films");
        let film = movie(&conn, films, "Hitze", Some(1995));
        assert_eq!(hits::<Movie>(&conn, user, "hitze"), [film]);

        migrations::run(&mut conn, &video_modules()).unwrap();

        assert_eq!(hits::<Movie>(&conn, user, "hitze"), [film]);
        assert_eq!(count(&conn, TABLE), 0);
        stored(&conn, WorkId::Movie(film), &details(949, "Heat", "Heat"));
        assert_eq!(hits::<Movie>(&conn, user, "heat"), [film]);
    }

    #[test]
    fn a_title_is_found_by_its_files_by_tmdbs_and_by_the_original_one() {
        let conn = video_connection();
        let user = insert_user(&conn, "alice");
        let (_, films) = library_with_directory(&conn, "Films", "movies", "/films");
        let (_, shows) = library_with_directory(&conn, "Shows", "shows", "/shows");
        let film = movie(&conn, films, "Folder", None);
        let series = show(&conn, shows, "Ordner", None);
        let one = season(&conn, series, 1);
        let first = episode(&conn, one, 1, Some("Datei"));
        stored(
            &conn,
            WorkId::Movie(film),
            &details(1, "Parasite", "Gisaengchung"),
        );
        stored(&conn, WorkId::Show(series), &details(2, "Haus", "Casa"));
        let due = due_seasons(&conn, series, &Language::english(), 2_000).unwrap();
        let described = EpisodeDetails {
            number: 1,
            title: Some("Pilot".to_string()),
            overview: Some("It begins.".to_string()),
            aired_on: None,
            rating: None,
            votes: 0,
            still: None,
        };
        store_season(
            &conn,
            &due[0],
            &SeasonDetails::default(),
            &[(first, described), (9_999, due_episode_details())],
            &Language::english(),
            2_000,
        )
        .expect("an episode that is gone is left out");

        for word in ["folder", "parasite", "gisaengchung"] {
            assert_eq!(hits::<Movie>(&conn, user, word), [film], "{word}");
        }
        for word in ["ordner", "haus", "casa"] {
            assert_eq!(hits::<Show>(&conn, user, word), [series], "{word}");
        }
        for word in ["datei", "pilot"] {
            assert_eq!(hits::<Episode>(&conn, user, word), [first], "{word}");
        }

        // A rescan renames the files: TMDB's title stays found.
        conn.execute("UPDATE video_movies SET title = 'Renamed'", [])
            .unwrap();
        assert_eq!(hits::<Movie>(&conn, user, "renamed"), [film]);
        assert_eq!(hits::<Movie>(&conn, user, "parasite"), [film]);
        assert!(hits::<Movie>(&conn, user, "folder").is_empty());

        forget(&conn, WorkId::Movie(film)).unwrap();
        forget(&conn, WorkId::Show(series)).unwrap();
        assert!(hits::<Movie>(&conn, user, "parasite").is_empty());
        assert_eq!(hits::<Movie>(&conn, user, "renamed"), [film]);
        assert!(hits::<Show>(&conn, user, "haus").is_empty());
        assert!(hits::<Episode>(&conn, user, "pilot").is_empty());
        assert_eq!(hits::<Episode>(&conn, user, "datei"), [first]);
    }

    fn due_episode_details() -> EpisodeDetails {
        EpisodeDetails {
            number: 2,
            title: None,
            overview: None,
            aired_on: None,
            rating: None,
            votes: 0,
            still: None,
        }
    }

    #[test]
    fn a_deleted_title_takes_its_metadata_along_and_leaves_no_word_in_the_index() {
        let conn = video_connection();
        let (_, films) = library_with_directory(&conn, "Films", "movies", "/films");
        let film = movie(&conn, films, "Folder", None);
        stored(
            &conn,
            WorkId::Movie(film),
            &details(1, "Parasite", "Parasite"),
        );

        conn.execute("DELETE FROM video_movies", []).unwrap();
        for table in [
            TABLE,
            "video_credits",
            "video_metadata_genres",
            "video_movies_fts",
        ] {
            assert_eq!(count(&conn, table), 0, "{table}");
        }
        assert_eq!(count(&conn, PEOPLE), 1);
        remove_unused(&conn).unwrap();
        assert_eq!(count(&conn, PEOPLE), 0);
        assert_eq!(count(&conn, "video_genres"), 0);
    }

    #[test]
    fn another_entry_takes_the_old_ones_episodes_along_and_the_same_one_keeps_them() {
        let conn = video_connection();
        let (_, shows) = library_with_directory(&conn, "Shows", "shows", "/shows");
        let series = show(&conn, shows, "Show", None);
        season(&conn, series, 1);
        let english = Language::english();
        let work = WorkId::Show(series);
        stored(&conn, work, &details(2, "Show", "Show"));
        let due = due_seasons(&conn, series, &english, 1_000).unwrap();
        let nothing = SeasonDetails::default();
        store_season(&conn, &due[0], &nothing, &[], &english, 1_000).unwrap();

        stored(&conn, work, &details(2, "Show", "Show"));
        assert_eq!(count(&conn, SEASONS), 1);
        stored(&conn, work, &details(3, "Another", "Another"));
        assert_eq!(count(&conn, SEASONS), 0);
    }

    #[test]
    fn a_portrait_stays_while_it_is_the_same_picture() {
        let conn = video_connection();
        let (_, films) = library_with_directory(&conn, "Films", "movies", "/films");
        let film = WorkId::Movie(movie(&conn, films, "Film", None));
        let mut known = details(1, "Film", "Film");
        stored(&conn, film, &known);
        let slot = PictureSlot::Portrait(1);
        assert!(name_picture(&conn, slot, &path("/ann.jpg"), "ann-file.jpg", 5).unwrap());
        assert_eq!(missing_portraits(&conn).unwrap(), []);

        stored(&conn, film, &known);
        assert_eq!(missing_portraits(&conn).unwrap(), []);

        known.credits[0].portrait = Some(path("/ann2.jpg"));
        stored(&conn, film, &known);
        assert_eq!(
            missing_portraits(&conn).unwrap(),
            [(slot, path("/ann2.jpg"))]
        );
        assert!(
            !name_picture(&conn, slot, &path("/ann.jpg"), "late.jpg", 6).unwrap(),
            "a picture that came late is no one's"
        );
        let unnamed = unnamed_pictures(&conn, &db_video::cover_names(&conn).unwrap()).unwrap();
        assert_eq!(unnamed, ["ann-file.jpg", "late.jpg"], "but is found again");
    }

    #[test]
    fn every_picture_of_tmdbs_counts_as_named() {
        let conn = video_connection();
        let (_, shows) = library_with_directory(&conn, "Shows", "shows", "/shows");
        let series = show(&conn, shows, "Show", None);
        let one = season(&conn, series, 1);
        let first = episode(&conn, one, 1, None);
        let work = WorkId::Show(series);
        let mut known = details(2, "Show", "Show");
        known.backdrop = Some(path("/b.jpg"));
        stored(&conn, work, &known);
        let english = Language::english();
        let due = due_seasons(&conn, series, &english, 1_000).unwrap();
        let described = EpisodeDetails {
            still: Some(path("/s.jpg")),
            ..due_episode_details()
        };
        let of_season = SeasonDetails {
            poster: Some(path("/sp.jpg")),
            ..SeasonDetails::default()
        };
        let episodes = [(first, described)];
        store_season(&conn, &due[0], &of_season, &episodes, &english, 1_000).unwrap();

        let mut wanted = missing_pictures(&conn, work).unwrap();
        wanted.extend(missing_portraits(&conn).unwrap());
        assert_eq!(wanted.len(), 5);
        for (at, (slot, path)) in wanted.iter().enumerate() {
            assert!(name_picture(&conn, *slot, path, &format!("{at}.jpg"), 7).unwrap());
        }

        assert_eq!(missing_pictures(&conn, work).unwrap(), []);
        let named = db_video::cover_names(&conn).unwrap();
        assert_eq!(named.len(), 5, "{named:?}");
    }

    #[test]
    fn a_description_is_waited_for_60_days_after_an_episode_was_aired() {
        let conn = video_connection();
        let (_, shows) = library_with_directory(&conn, "Shows", "shows", "/shows");
        let series = show(&conn, shows, "Show", None);
        let one = season(&conn, series, 1);
        let first = episode(&conn, one, 1, None);
        let english = Language::english();
        // 2027-01-01.
        let now = 1_798_761_600;
        let describe = |aired: &str| {
            conn.execute("DELETE FROM video_season_metadata", [])
                .unwrap();
            let whole = due_seasons(&conn, series, &english, now).unwrap();
            assert!(whole[0].whole);
            let details = EpisodeDetails {
                aired_on: Some(aired.to_string()),
                ..due_episode_details()
            };
            let nothing = SeasonDetails::default();
            store_season(
                &conn,
                &whole[0],
                &nothing,
                &[(first, details)],
                &english,
                now,
            )
            .unwrap();
        };

        describe("2026-12-20");
        assert_eq!(due_seasons(&conn, series, &english, now + 60).unwrap(), []);
        let tomorrow = due_seasons(&conn, series, &english, now + DAY + 1).unwrap();
        assert!(!tomorrow[0].whole);
        assert_eq!(tomorrow[0].episodes.len(), 1);

        describe("2026-10-01");
        assert_eq!(
            due_seasons(&conn, series, &english, now + DAY + 1).unwrap(),
            [],
            "TMDB won't describe it any more"
        );
    }

    #[test]
    fn the_language_is_english_until_an_admin_chooses() {
        let conn = video_connection();
        assert_eq!(language(&conn).unwrap(), Language::english());
        let german = Language::parse("de").unwrap();
        set_language(&conn, &Language::parse("fr").unwrap()).unwrap();
        set_language(&conn, &german).unwrap();
        assert_eq!(language(&conn).unwrap(), german);
        assert_eq!(count(&conn, "video_metadata_settings"), 1);
    }

    #[test]
    fn each_kind_of_credit_is_read_back_as_it_was_stored() {
        let conn = video_connection();
        for kind in CreditKind::ALL {
            let read: CreditKind = conn
                .query_row("SELECT ?1", [kind], |row| row.get(0))
                .unwrap();
            assert_eq!(read, kind);
        }
    }
}
