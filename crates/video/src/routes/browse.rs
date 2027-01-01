//! Video's lists and items: a library's movies or shows, read whole, then filtered, ordered and
//! paged in Rust as books' lists are, a show's seasons and episodes, and a movie or an episode
//! with its files.

use std::sync::Arc;

use rusqlite::Connection;
use serde::Serialize;

use crate::{
    data_models::{
        browse_model::{
            EpisodeEntry, FileEntry, MovieEntry, MovieListQuery, MovieOrder, SeasonEntry,
            ShowEntry, ShowListQuery, ShowOrder, TrackEntry, WithDetails, WithFiles,
        },
        metadata_model::{Details, EpisodeDetails, Genre},
        progress_model::Watchable,
    },
    database_related_scripts::{db_browse, db_video},
    metadata::WorkId,
    video_models::{Movie, Show, Track, TrackSource, VideoFile},
};
use bookserver_core::{
    db::Database,
    error_types::{AppErrors, DatabaseError},
    listing::{name_order, Directed, Page, SortDirection},
    models::{LibraryMetadata, LibraryType, WithId},
};

/// 404 `not_found` for a library of another type than `library_type`, as for none.
fn require_type(
    conn: &Connection,
    library_id: i64,
    library_type: LibraryType,
) -> Result<(), DatabaseError> {
    let library = Database::get_entry_with_connection::<LibraryMetadata>(conn, library_id)?;
    if library.library_type == library_type {
        Ok(())
    } else {
        Err(DatabaseError::EntryNotFound)
    }
}

/// The movies of the library `library_id` in `query`'s order and page, with the progress of the
/// user `user_id`; 400 `invalid_request` for a limit of 0 or over `MAX_PAGE`.
pub async fn movies_of_library(
    db: Arc<Database>,
    user_id: i64,
    library_id: i64,
    query: MovieListQuery,
) -> Result<Vec<WithId<MovieEntry>>, AppErrors> {
    let page = Page::new(query.limit, query.offset)?;
    let mut movies = db
        .read(move |conn| {
            require_type(conn, library_id, LibraryType::Movies)?;
            let ids = db_browse::works_in_library::<Movie>(conn, library_id, query.genre)?;
            Ok(db_browse::movies(conn, user_id, &ids)?)
        })
        .await?;
    if let Some(watched) = query.watched {
        movies.retain(|movie| movie.data.progress.watched == watched);
    }
    let (order, direction) = (query.sort, query.direction);
    match order {
        MovieOrder::Title => by_title(&mut movies, direction, |movie| &movie.title),
        MovieOrder::Year => by_year(&mut movies, direction, |movie| (movie.year, &movie.title)),
        // Ids run in the order movies were found: AUTOINCREMENT never hands an id out twice.
        MovieOrder::Added => by_newest(&mut movies, direction, |movie| movie.id),
        MovieOrder::Rating => {
            by_rating(&mut movies, direction, |movie| (movie.rating, &movie.title));
        }
    }
    Ok(page.cut(movies))
}

/// The shows of the library `library_id`, as [`movies_of_library`].
pub async fn shows_of_library(
    db: Arc<Database>,
    user_id: i64,
    library_id: i64,
    query: ShowListQuery,
) -> Result<Vec<WithId<ShowEntry>>, AppErrors> {
    let page = Page::new(query.limit, query.offset)?;
    let (mut shows, newest) = db
        .read(move |conn| {
            require_type(conn, library_id, LibraryType::Shows)?;
            let ids = db_browse::works_in_library::<Show>(conn, library_id, query.genre)?;
            let shows = db_browse::shows(conn, user_id, &ids)?;
            Ok((shows, db_browse::newest_episodes(conn, library_id)?))
        })
        .await?;
    if let Some(watched) = query.watched {
        shows.retain(|show| (show.data.watched_count == show.data.episode_count) == watched);
    }
    let (order, direction) = (query.sort, query.direction);
    match order {
        ShowOrder::Title => by_title(&mut shows, direction, |show| &show.title),
        ShowOrder::Year => by_year(&mut shows, direction, |show| (show.year, &show.title)),
        ShowOrder::Added => by_newest(&mut shows, direction, |show| show.id),
        ShowOrder::LatestEpisode => {
            by_newest(&mut shows, direction, |show| newest.get(&show.id).copied());
        }
        ShowOrder::Rating => by_rating(&mut shows, direction, |show| (show.rating, &show.title)),
    }
    Ok(page.cut(shows))
}

/// By title, from A unless `direction` says otherwise.
fn by_title<T: Serialize>(
    items: &mut [WithId<T>],
    direction: Option<SortDirection>,
    title: impl Fn(&T) -> &str,
) {
    let direction = direction.unwrap_or(SortDirection::Asc);
    items.sort_by_cached_key(|item| Directed {
        key: name_order(title(&item.data), item.id),
        direction,
    });
}

/// By year, the newest first unless `direction` says otherwise, those without one last either way,
/// equal ones by title.
fn by_year<T: Serialize>(
    items: &mut [WithId<T>],
    direction: Option<SortDirection>,
    year_and_title: impl Fn(&T) -> (Option<i64>, &str),
) {
    let direction = direction.unwrap_or(SortDirection::Desc);
    items.sort_by_cached_key(|item| {
        let (year, title) = year_and_title(&item.data);
        (
            year.is_none(),
            Directed {
                key: year,
                direction,
            },
            name_order(title, item.id),
        )
    });
}

/// By rating, the best first unless `direction` says otherwise, those without one last either way,
/// equal ones by title.
fn by_rating<T: Serialize>(
    items: &mut [WithId<T>],
    direction: Option<SortDirection>,
    rating_and_title: impl Fn(&T) -> (Option<f64>, &str),
) {
    let direction = direction.unwrap_or(SortDirection::Desc);
    items.sort_by_cached_key(|item| {
        let (rating, title) = rating_and_title(&item.data);
        (
            rating.is_none(),
            Directed {
                // A float has no total order; TMDB's ratings have three decimals at most.
                key: rating.map(|rating| (rating * 1000.0).round() as i64),
                direction,
            },
            name_order(title, item.id),
        )
    });
}

/// The genres of the library `library_id`'s movies or shows by name; 404 `not_found` for a library
/// of another type.
pub async fn genres_of_library(
    db: Arc<Database>,
    library_id: i64,
) -> Result<Vec<Genre>, AppErrors> {
    let mut genres = db
        .read(move |conn| {
            let library = Database::get_entry_with_connection::<LibraryMetadata>(conn, library_id)?;
            if !matches!(
                library.library_type,
                LibraryType::Movies | LibraryType::Shows
            ) {
                return Err(DatabaseError::EntryNotFound.into());
            }
            Ok(db_browse::genres_in_library(conn, library_id)?)
        })
        .await?;
    genres.sort_by_cached_key(|genre| name_order(&genre.name, genre.id));
    Ok(genres)
}

/// By the id `newest` answers, the newest first unless `direction` says otherwise.
fn by_newest<T: Serialize, K: Ord>(
    items: &mut [WithId<T>],
    direction: Option<SortDirection>,
    newest: impl Fn(&WithId<T>) -> K,
) {
    let direction = direction.unwrap_or(SortDirection::Desc);
    items.sort_by_key(|item| Directed {
        key: newest(item),
        direction,
    });
}

/// The movie `movie_id` with its files.
pub async fn movie(
    db: Arc<Database>,
    user_id: i64,
    movie_id: i64,
) -> Result<WithFiles<MovieEntry, Details>, AppErrors> {
    db.read(move |conn| {
        let found = db_browse::movies(conn, user_id, &[movie_id])?;
        Ok(WithFiles {
            entry: only(found)?,
            details: db_browse::details_of_work(conn, WorkId::Movie(movie_id))?,
            files: files_of(conn, Watchable::Movie(movie_id))?,
        })
    })
    .await
}

pub async fn show(db: Arc<Database>, user_id: i64, show_id: i64) -> Result<WithDetails, AppErrors> {
    db.read(move |conn| {
        Ok(WithDetails {
            entry: only(db_browse::shows(conn, user_id, &[show_id])?)?,
            details: db_browse::details_of_work(conn, WorkId::Show(show_id))?,
        })
    })
    .await
}

/// The episode `episode_id` with its files.
pub async fn episode(
    db: Arc<Database>,
    user_id: i64,
    episode_id: i64,
) -> Result<WithFiles<EpisodeEntry, EpisodeDetails>, AppErrors> {
    db.read(move |conn| {
        let found = db_browse::episodes(conn, user_id, &[episode_id])?;
        Ok(WithFiles {
            entry: only(found)?,
            details: db_browse::details_of_episode(conn, episode_id)?,
            files: files_of(conn, Watchable::Episode(episode_id))?,
        })
    })
    .await
}

pub async fn seasons_of_show(
    db: Arc<Database>,
    user_id: i64,
    show_id: i64,
) -> Result<Vec<WithId<SeasonEntry>>, AppErrors> {
    db.read(move |conn| Ok(db_browse::seasons(conn, user_id, show_id)?))
        .await
}

pub async fn episodes_of_show(
    db: Arc<Database>,
    user_id: i64,
    show_id: i64,
) -> Result<Vec<WithId<EpisodeEntry>>, AppErrors> {
    db.read(move |conn| {
        let ids = db_browse::episodes_of_show(conn, show_id)?;
        Ok(db_browse::episodes(conn, user_id, &ids)?)
    })
    .await
}

pub async fn episodes_of_season(
    db: Arc<Database>,
    user_id: i64,
    season_id: i64,
) -> Result<Vec<WithId<EpisodeEntry>>, AppErrors> {
    db.read(move |conn| {
        let ids = db_browse::episodes_of_season(conn, season_id)?;
        Ok(db_browse::episodes(conn, user_id, &ids)?)
    })
    .await
}

/// The one entry of `found`; 404 `not_found` when it was deleted since the caller was let in.
fn only<T>(found: Vec<T>) -> Result<T, DatabaseError> {
    found.into_iter().next().ok_or(DatabaseError::EntryNotFound)
}

fn files_of(conn: &Connection, item: Watchable) -> Result<Vec<WithId<FileEntry>>, DatabaseError> {
    let played = db_browse::files_of(conn, item)?;
    played
        .into_iter()
        .map(|played| {
            let file = Database::get_entry_with_connection::<VideoFile>(conn, played.id)?;
            let tracks = db_video::tracks_of(conn, played.id)?;
            Ok(WithId {
                id: played.id,
                data: FileEntry {
                    version: file.version,
                    container: file.container,
                    size: file.size,
                    duration_ms: file.duration_ms,
                    bitrate: file.bitrate,
                    tracks: tracks.into_iter().map(track_entry).collect(),
                    chapters: db_video::chapters_of(conn, played.id)?,
                },
            })
        })
        .collect()
}

fn track_entry(track: WithId<Track>) -> WithId<TrackEntry> {
    let WithId { id, data: track } = track;
    WithId {
        id,
        data: TrackEntry {
            kind: track.kind,
            stream_index: match track.source {
                TrackSource::Stream(index) => Some(index),
                TrackSource::File(_) => None,
            },
            codec: track.codec,
            profile: track.profile,
            language: track.language,
            title: track.title,
            width: track.width,
            height: track.height,
            frame_rate: track.frame_rate,
            interlaced: track.interlaced,
            hdr: track.hdr,
            dolby_vision_profile: track.dolby_vision_profile,
            dolby_vision_compatibility: track.dolby_vision_compatibility,
            channels: track.channels,
            is_default: track.is_default,
            is_forced: track.is_forced,
            is_hearing_impaired: track.is_hearing_impaired,
        },
    }
}
