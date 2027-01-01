//! A user's place in movies and episodes: storing one or a mark, the episode they go on with, and
//! what they have going.

use std::sync::Arc;

use rusqlite::Connection;

use crate::{
    data_models::{
        browse_model::{EpisodeEntry, PlayableEntry},
        progress_model::{EpisodeGroup, Progress, ProgressChange, Watchable},
    },
    database_related_scripts::{
        db_browse::{self, PlayedFile},
        db_progress::{self, EpisodeState, Reached},
        db_video,
    },
};
use bookserver_core::{
    db::Database,
    error_types::{AppErrors, DatabaseError},
    models::WithId,
};

/// A place before this isn't kept: a wrong click mustn't fill Continue watching.
const FIRST_KEPT_MS: i64 = 60_000;

/// The most movies and episodes Continue watching holds.
const MOST_CONTINUED: usize = 20;

/// What a change stores.
enum Change {
    Place { position_ms: i64, file: Option<i64> },
    Mark(bool),
}

/// Stores the change to the user's progress in `item` and answers the progress as stored: a place
/// under [`FIRST_KEPT_MS`] leaves none, one at the end of its file marks every episode that file
/// holds watched, and one sent with its `watched_at` is stored only while nothing reached later
/// is. 400 `invalid_request` for a change that isn't one place or one mark, a place before the
/// start, a file without a place, or a `watched_at` not after 1970.
pub async fn save_progress(
    db: Arc<Database>,
    user_id: i64,
    item: Watchable,
    change: ProgressChange,
    now: i64,
) -> Result<Progress, AppErrors> {
    let reached = match change.watched_at {
        None => Reached::Now(now),
        // A device's clock running ahead mustn't keep its place above the ones reached after it.
        Some(at) if at > 0 => Reached::Earlier(at.min(now)),
        Some(_) => return Err(AppErrors::InvalidRequest),
    };
    let change = match (change.position_ms, change.file_id, change.watched) {
        (Some(position_ms), file, None) if position_ms >= 0 => Change::Place { position_ms, file },
        (None, None, Some(watched)) => Change::Mark(watched),
        _ => return Err(AppErrors::InvalidRequest),
    };
    db.transact(move |conn| {
        match change {
            Change::Mark(watched) => db_progress::mark(conn, user_id, item, watched, reached)?,
            Change::Place { position_ms, file } => {
                save_place(conn, user_id, item, (position_ms, file), reached)?;
            }
        }
        Ok(db_progress::find(conn, user_id, item)?.unwrap_or_default())
    })
    .await
}

fn save_place(
    conn: &Connection,
    user_id: i64,
    item: Watchable,
    (position_ms, file): (i64, Option<i64>),
    reached: Reached,
) -> Result<(), DatabaseError> {
    let files = db_browse::files_of(conn, item)?;
    // Refused by the foreign key as well, but as a 500.
    let played = files
        .iter()
        .find(|played| Some(played.id) == file)
        .or(files.first())
        .ok_or(DatabaseError::EntryNotFound)?;
    if at_the_end(position_ms, played) {
        for watched in all_in_file(conn, item, played.id)? {
            db_progress::mark(conn, user_id, watched, true, reached)?;
        }
        return Ok(());
    }
    if position_ms < FIRST_KEPT_MS {
        return db_progress::clear_place(conn, user_id, item, reached);
    }
    db_progress::save_place(conn, user_id, item, position_ms, reached)
}

/// Whether what is left of `file` from `position_ms` on is its last tenth: the credits. Never for
/// a file whose length isn't known.
fn at_the_end(position_ms: i64, file: &PlayedFile) -> bool {
    file.duration_ms
        .is_some_and(|length| length > 0 && position_ms >= length - length / 10)
}

/// Everything the file `file_id`, which plays `item`, plays from start to end.
fn all_in_file(
    conn: &Connection,
    item: Watchable,
    file_id: i64,
) -> Result<Vec<Watchable>, DatabaseError> {
    match item {
        Watchable::Movie(_) => Ok(vec![item]),
        Watchable::Episode(_) => {
            let episodes = db_video::episodes_of_file(conn, file_id)?;
            Ok(episodes.into_iter().map(Watchable::Episode).collect())
        }
    }
}

/// Marks every episode of `group` watched or not watched.
pub async fn mark_group(
    db: Arc<Database>,
    user_id: i64,
    group: EpisodeGroup,
    watched: bool,
    now: i64,
) -> Result<(), AppErrors> {
    db.transact(move |conn| Ok(db_progress::mark_group(conn, user_id, group, watched, now)?))
        .await
}

/// The episode of the show `show_id` the user goes on with; `None` while they watched none of it,
/// and once none is left.
pub async fn next_episode(
    db: Arc<Database>,
    user_id: i64,
    show_id: i64,
) -> Result<Option<WithId<EpisodeEntry>>, AppErrors> {
    db.read(move |conn| Ok(next_of_show(conn, user_id, show_id)?))
        .await
}

fn next_of_show(
    conn: &Connection,
    user_id: i64,
    show_id: i64,
) -> Result<Option<WithId<EpisodeEntry>>, DatabaseError> {
    let episodes = db_progress::episode_states(conn, user_id, show_id)?;
    let Some(next) = next_among(&episodes) else {
        return Ok(None);
    };
    Ok(db_browse::episodes(conn, user_id, &[next])?
        .into_iter()
        .next())
}

/// The one of `episodes`, a show's in order, to go on with: the one the user is in the middle of,
/// unless they finished a later one since; else the first unwatched one after the one they watched
/// last. A special follows only a special.
fn next_among(episodes: &[EpisodeState]) -> Option<i64> {
    // Marked together, episodes share their moment: the last of them counts.
    let latest = |counts: &dyn Fn(&EpisodeState) -> bool| {
        episodes
            .iter()
            .enumerate()
            .filter(|(_, episode)| counts(episode))
            .max_by_key(|(at, episode)| (episode.last_watched_at, *at))
    };
    let finished = latest(&|episode| episode.watched && !episode.has_place);
    if let Some((at, begun)) = latest(&|episode| episode.has_place) {
        let passed = finished.is_some_and(|(later, episode)| {
            later > at && episode.last_watched_at > begun.last_watched_at
        });
        if !passed {
            return Some(begun.id);
        }
    }
    let after = |(at, last): (usize, &EpisodeState)| {
        episodes[at + 1..]
            .iter()
            .find(|next| !next.watched && is_special(next) == is_special(last))
    };
    finished
        .and_then(after)
        .or_else(|| {
            latest(&|episode| episode.watched && !episode.has_place && !is_special(episode))
                .and_then(after)
        })
        .map(|next| next.id)
}

/// Season 0 holds the specials.
fn is_special(episode: &EpisodeState) -> bool {
    episode.season_number == 0
}

/// The movies the user has a place in, and the episode to go on with of each show they watch, the
/// ones watched last first, at most [`MOST_CONTINUED`].
pub async fn continue_watching(
    db: Arc<Database>,
    user_id: i64,
) -> Result<Vec<PlayableEntry>, AppErrors> {
    db.read(move |conn| {
        let begun = db_progress::movies_begun(conn, user_id, MOST_CONTINUED)?;
        let ids: Vec<i64> = begun.iter().map(|(id, _)| *id).collect();
        let movies = db_browse::movies(conn, user_id, &ids)?;
        let mut found: Vec<(i64, PlayableEntry)> = begun
            .iter()
            .map(|(_, at)| *at)
            .zip(movies.into_iter().map(PlayableEntry::Movie))
            .collect();
        let mut shows = 0;
        for (show, at) in db_progress::shows_begun(conn, user_id)? {
            if shows == MOST_CONTINUED {
                break;
            }
            if let Some(next) = next_of_show(conn, user_id, show)? {
                found.push((at, PlayableEntry::Episode(next)));
                shows += 1;
            }
        }
        found.sort_by_key(|(at, _)| std::cmp::Reverse(*at));
        found.truncate(MOST_CONTINUED);
        Ok(found.into_iter().map(|(_, entry)| entry).collect())
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The index of the next of `episodes`, each its season, then a letter — `.` untouched, `w`
    /// watched, `p` with a place, `r` with a place again — and when that was.
    fn next(episodes: &[(i64, char, i64)]) -> Option<i64> {
        let states: Vec<EpisodeState> = (0..)
            .zip(episodes)
            .map(
                |(id, &(season_number, state, last_watched_at))| EpisodeState {
                    id,
                    season_number,
                    has_place: matches!(state, 'p' | 'r'),
                    watched: matches!(state, 'w' | 'r'),
                    last_watched_at,
                },
            )
            .collect();
        next_among(&states)
    }

    #[test]
    fn the_next_episode_is_the_one_begun_else_the_first_unwatched_after_the_last_watched() {
        let untouched = (1, '.', 0);
        for (name, episodes, expected) in [
            ("nothing watched", vec![untouched, untouched], None),
            (
                "one begun",
                vec![(1, 'w', 1), (1, 'p', 2), untouched],
                Some(1),
            ),
            ("the last watched", vec![(1, 'w', 1), untouched], Some(1)),
            (
                "across seasons",
                vec![(1, 'w', 1), (1, 'w', 2), (2, '.', 0)],
                Some(2),
            ),
            (
                "one skipped before it stays behind",
                vec![untouched, (1, 'w', 1), untouched],
                Some(2),
            ),
            (
                "those watched already are passed over",
                vec![(1, 'w', 9), (1, 'w', 1), untouched],
                Some(2),
            ),
            (
                "marked together, the last counts",
                vec![(1, 'w', 5), (1, 'w', 5), (1, 'w', 5), untouched],
                Some(3),
            ),
            ("all watched", vec![(1, 'w', 1), (1, 'w', 2)], None),
            (
                "one begun long ago, a later one finished since",
                vec![(1, 'p', 1), (1, 'w', 2), untouched],
                Some(2),
            ),
            (
                "an earlier one marked while another is begun",
                vec![(1, 'w', 9), untouched, (1, 'p', 2)],
                Some(2),
            ),
            (
                "one watched again",
                vec![(1, 'r', 9), (1, 'w', 2), untouched],
                Some(0),
            ),
            (
                "the later begun of two",
                vec![(1, 'p', 1), (1, 'p', 2)],
                Some(1),
            ),
            (
                "a special follows a special",
                vec![(0, 'w', 3), (0, '.', 0), (1, 'w', 1), untouched],
                Some(1),
            ),
            (
                "the last special leads back to the show",
                vec![(0, 'w', 3), (1, 'w', 1), untouched],
                Some(2),
            ),
            (
                "no special follows the show",
                vec![(0, '.', 0), (1, 'w', 1)],
                None,
            ),
            (
                "a special seen in between doesn't end an episode begun",
                vec![(0, 'w', 3), (1, 'p', 1)],
                Some(1),
            ),
            ("specials alone", vec![(0, 'w', 1), untouched], None),
        ] {
            assert_eq!(next(&episodes), expected, "{name}");
        }
    }

    #[test]
    fn the_last_tenth_is_the_end_and_an_unknown_length_has_none() {
        let file = |duration_ms| PlayedFile { id: 1, duration_ms };
        assert!(!at_the_end(89_999, &file(Some(100_000))));
        assert!(at_the_end(90_000, &file(Some(100_000))));
        assert!(at_the_end(200_000, &file(Some(100_000))));
        assert!(!at_the_end(0, &file(Some(0))));
        assert!(!at_the_end(i64::MAX, &file(None)));
    }
}
