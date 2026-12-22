//! Music's bulk pass: looks up each album of its scope never matched to a MusicBrainz release, in
//! no sensitive library, and stores a match only where it is certain — the release the album's
//! tags name, else the best-scored of the releases a search finds with the album's title, its
//! artist and its track count, when all of them are pressings of one release group.

use std::{future::Future, sync::Arc, time::SystemTime};

use rusqlite::Connection;

use super::{
    merge::{self, ClearedAlbum},
    metadata_jobs::{AlbumPassJobs, ProgressReporter},
    musicbrainz::{MusicBrainz, Release},
};
use crate::{
    api_models::{AlbumPassOutcome, AlbumPassProgress, AlbumPassScope, AlbumPassStatus},
    database_related_scripts::db_music,
    music_errors::MusicMetadataError,
    music_models::{MatchedBy, MusicAlbum},
};
use bookserver_core::{
    db::{convert_system_time_to_unix_time, Database},
    error_types::{AppErrors, DatabaseError},
    models::{LibraryMetadata, LibraryType},
    providers::{cache, cache::Kept, http::Caller, ProviderError},
    scanner::{cover_image_retriever::Covers, scan::match_key},
};

/// MusicBrainz failing this many lookups in a row is taken to be down: the pass stops rather than
/// wait out a timeout for each album left.
const FAILURES_IN_A_ROW: usize = 5;

/// The scope of a pass over the library `library_id`: 404 `not_found` for one that holds no
/// music, 409 `sensitive_library` for a sensitive one.
pub fn library_scope(conn: &Connection, library_id: i64) -> Result<AlbumPassScope, AppErrors> {
    let library = Database::get_entry_with_connection::<LibraryMetadata>(conn, library_id)?;
    if library.library_type != LibraryType::Music {
        return Err(DatabaseError::EntryNotFound.into());
    }
    if library.is_sensitive {
        return Err(MusicMetadataError::SensitiveLibrary.into());
    }
    Ok(AlbumPassScope::Library(library_id))
}

/// Starts a pass over `scope` in the background through `jobs`, and answers the status that shows
/// it running; 409 `metadata_contact_missing` without a contact, `metadata_scan_in_progress`
/// while a pass runs.
pub fn start(
    jobs: &AlbumPassJobs,
    db: Arc<Database>,
    musicbrainz: MusicBrainz,
    covers: Covers,
    scope: AlbumPassScope,
) -> Result<AlbumPassStatus, MusicMetadataError> {
    musicbrainz.check_contact()?;
    jobs.request(scope, move |reporter| {
        run(db, musicbrainz, covers, scope, reporter)
    })
}

/// Deletes the kept answers no longer fresh, then looks up each album of `scope` never matched,
/// one after another at MusicBrainz's pace, and reports after each. MusicBrainz failing
/// `FAILURES_IN_A_ROW` lookups in a row stops the pass: the albums left count as failed.
async fn run(
    db: Arc<Database>,
    musicbrainz: MusicBrainz,
    covers: Covers,
    scope: AlbumPassScope,
    reporter: ProgressReporter,
) -> AlbumPassOutcome {
    let library_id = match scope {
        AlbumPassScope::All => None,
        AlbumPassScope::Library(library_id) => Some(library_id),
    };
    // Logged where each became a `DatabaseError`.
    if cache::delete_expired(&db, SystemTime::now()).await.is_err() {
        return AlbumPassOutcome::Failed;
    }
    let listed = Arc::clone(&db)
        .read(move |conn| Ok(db_music::unmatched_albums(conn, library_id)?))
        .await;
    let Ok(album_ids) = listed else {
        return AlbumPassOutcome::Failed;
    };

    let mut progress = AlbumPassProgress {
        albums: album_ids.len(),
        ..AlbumPassProgress::default()
    };
    reporter.report(progress);
    let mut failures_in_a_row = 0;
    for (done, &album_id) in album_ids.iter().enumerate() {
        let outcome = match look_up(&db, &musicbrainz, &covers, album_id, SystemTime::now()).await {
            Ok(outcome) => outcome,
            Err(err) => outcome_of(err),
        };
        match outcome {
            AlbumOutcome::Matched => progress.matched += 1,
            AlbumOutcome::Unmatched => progress.unmatched += 1,
            AlbumOutcome::Skipped => {}
            AlbumOutcome::ProviderFailed | AlbumOutcome::Failed => progress.failed += 1,
        }
        match outcome {
            AlbumOutcome::Matched | AlbumOutcome::Unmatched => failures_in_a_row = 0,
            AlbumOutcome::ProviderFailed => failures_in_a_row += 1,
            AlbumOutcome::Skipped | AlbumOutcome::Failed => {}
        }
        if failures_in_a_row == FAILURES_IN_A_ROW {
            progress.failed += album_ids.len() - done - 1;
            reporter.report(progress);
            tracing::warn!(
                "Music's bulk pass stopped: MusicBrainz failed {FAILURES_IN_A_ROW} lookups in a row"
            );
            return AlbumPassOutcome::ProviderUnavailable;
        }
        reporter.report(progress);
    }
    AlbumPassOutcome::Completed
}

/// What looking up one album came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AlbumOutcome {
    Matched,
    Unmatched,
    /// Deleted, matched by an admin, or its library marked sensitive while it was looked up.
    Skipped,
    /// MusicBrainz failed — when it throttled, a second time — or the contact is gone.
    ProviderFailed,
    /// Something else failed: the database, mostly.
    Failed,
}

/// What a lookup that failed with `err` came to.
fn outcome_of(err: AppErrors) -> AlbumOutcome {
    match err.module::<MusicMetadataError>() {
        Some(MusicMetadataError::Provider(_) | MusicMetadataError::ContactMissing) => {
            AlbumOutcome::ProviderFailed
        }
        Some(MusicMetadataError::SensitiveLibrary) => AlbumOutcome::Skipped,
        // The release a search found is gone from MusicBrainz since.
        Some(MusicMetadataError::ReleaseNotFound) => AlbumOutcome::Unmatched,
        None if matches!(err, AppErrors::Database(DatabaseError::EntryNotFound)) => {
            AlbumOutcome::Skipped
        }
        _ => AlbumOutcome::Failed,
    }
}

/// Asks once more when MusicBrainz throttled the request: that moved its next turn to the time it
/// named, which the second ask waits for.
async fn once_more_if_limited<T, Ask>(ask: impl Fn() -> Ask) -> Result<T, AppErrors>
where
    Ask: Future<Output = Result<T, AppErrors>>,
{
    match ask().await {
        Err(err)
            if matches!(
                err.module::<MusicMetadataError>(),
                Some(MusicMetadataError::Provider(
                    ProviderError::RateLimited { .. }
                ))
            ) =>
        {
            ask().await
        }
        answered => answered,
    }
}

/// Looks the album `album_id` up — the release its tags name, else its [`best_match`] — and
/// stores what it finds as an automatic match, with the release's front cover for an album without
/// one of its own; logged. An album an admin matched meanwhile keeps their match.
async fn look_up(
    db: &Arc<Database>,
    musicbrainz: &MusicBrainz,
    covers: &Covers,
    album_id: i64,
    now: SystemTime,
) -> Result<AlbumOutcome, AppErrors> {
    let album = Arc::clone(db)
        .read(move |conn| merge::clear(conn, album_id))
        .await?;
    let tagged = match &album.tagged_release {
        Some(id) => {
            let found = once_more_if_limited(|| {
                musicbrainz.lookup(db, id, Caller::BulkPass, Kept::Use, now)
            })
            .await;
            match found {
                Ok(release) => Some(release),
                Err(err)
                    if matches!(
                        err.module::<MusicMetadataError>(),
                        Some(MusicMetadataError::ReleaseNotFound)
                    ) =>
                {
                    None
                }
                Err(err) => return Err(err),
            }
        }
        None => None,
    };
    let (release, score) = match tagged {
        Some(release) => (release, 100),
        None => {
            let Some(hit) = best_match(db, musicbrainz, &album, now).await? else {
                return Ok(AlbumOutcome::Unmatched);
            };
            let release = once_more_if_limited(|| {
                musicbrainz.lookup(db, &hit.release_id, Caller::BulkPass, Kept::Use, now)
            })
            .await?;
            (release, hit.score.unwrap_or(0))
        }
    };

    let fetched = match album.has_own_cover {
        true => None,
        false => musicbrainz.front_cover(&release.release_id).await,
    };
    let naming = covers.hold_naming().await;
    let cover = match fetched {
        Some(fetched) => fetched.write(covers, &naming).await,
        None => None,
    };
    let release_id = release.release_id.clone();
    let matched_at = convert_system_time_to_unix_time(now);
    let stored = Arc::clone(db)
        .transact(move |conn| {
            Database::get_entry_with_connection::<MusicAlbum>(conn, album_id)?;
            if merge::is_matched(conn, album_id)? {
                return Ok(false);
            }
            merge::store(
                conn,
                album_id,
                &release,
                cover.as_deref(),
                MatchedBy::Auto,
                score,
                matched_at,
            )?;
            Ok(true)
        })
        .await;
    // Released only after the commit: until then, a scan would take the new cover for an orphan.
    drop(naming);
    if !stored? {
        return Ok(AlbumOutcome::Skipped);
    }
    tracing::info!(
        "Album {album_id} ({:?}) was matched automatically to MusicBrainz release {release_id}",
        album.title
    );
    Ok(AlbumOutcome::Matched)
}

/// The best-scored release — the first of a tie — a search for `album` finds with its title — as
/// a match key folds it — its credited artist and its track count; `None` for none, for several of
/// more than one release group or of an unknown one, and for an album that credits no artist.
async fn best_match(
    db: &Arc<Database>,
    musicbrainz: &MusicBrainz,
    album: &ClearedAlbum,
    now: SystemTime,
) -> Result<Option<Release>, AppErrors> {
    let Some(artist) = album.credited_artist() else {
        return Ok(None);
    };
    let found = once_more_if_limited(|| {
        musicbrainz.search(db, album.search(), Caller::BulkPass, Kept::Use, now)
    })
    .await?;
    let (title, artist) = (match_key(&album.title), loose_key(artist));
    let matching: Vec<Release> = found
        .into_iter()
        .filter(|release| {
            match_key(&release.title) == title
                && release.artist.as_deref().map(loose_key).as_ref() == Some(&artist)
                && release.track_count == Some(album.track_count)
        })
        .collect();
    let Some(first) = matching.first() else {
        return Ok(None);
    };
    // A studio and a live album may share title, artist and track count; only one release group
    // makes them pressings of one album.
    let one_group = matching.len() == 1
        || (first.release_group_id.is_some()
            && matching
                .iter()
                .all(|release| release.release_group_id == first.release_group_id));
    if !one_group {
        return Ok(None);
    }
    // `max_by_key` keeps the last of a tie; reversed, that is the first of the search's order.
    Ok(matching
        .into_iter()
        .rev()
        .max_by_key(|release| release.score.unwrap_or(0)))
}

/// `name`'s letters and digits alone, as its match key folds them: tags join several album
/// artists with ", ", MusicBrainz with its own words — "Simon, Garfunkel", "Simon & Garfunkel".
fn loose_key(name: &str) -> String {
    match_key(name)
        .chars()
        .filter(|c| c.is_alphanumeric())
        .collect()
}

#[cfg(test)]
mod tests {
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    };

    use axum::{http::StatusCode, response::IntoResponse};
    use rusqlite::params;
    use serde_json::{json, Value};

    use super::*;
    use crate::{
        metadata::musicbrainz::tests::{
            contact, covered_at, found, in_group, json_answer, looked_up, musicbrainz_at,
            parameter, refusal, HOMOGENIC, POST,
        },
        music_models::MusicAlbumMetadata,
        test_support::{
            album, artist, library_with_directory, music_database, track, AlbumRow, TrackRow,
        },
    };
    use bookserver_core::{
        providers::contact::Contact,
        test_support::{ProviderStub, TempDatabase},
    };

    const DEBUT: &str = "11111111-2222-4333-8444-555555555555";
    const TELEGRAM: &str = "66666666-7777-4888-9999-aaaaaaaaaaaa";

    fn write<T>(temp: &TempDatabase, operation: impl FnOnce(&Connection) -> T) -> T {
        temp.db
            .setup_new_transaction(|conn| Ok(operation(conn)))
            .unwrap()
    }

    /// An album `title` by `artist` in `directory`, holding `tracks` tracks of its artist, its
    /// tags naming `tagged` as its release.
    fn album_of(
        conn: &Connection,
        directory: i64,
        title: &str,
        artist_id: i64,
        tracks: i64,
        tagged: Option<&str>,
    ) -> i64 {
        let id = album(
            conn,
            AlbumRow {
                directory,
                title,
                album_artist: Some(artist_id),
                year: None,
                cover: None,
            },
        );
        conn.execute(
            "UPDATE music_albums SET tagged_release_id = ?1 WHERE id = ?2",
            params![tagged, id],
        )
        .unwrap();
        for number in 1..=tracks {
            track(
                conn,
                TrackRow {
                    album: id,
                    directory,
                    file_path: &format!("/music/{title}/{number}.flac"),
                    title: "t",
                    disc: None,
                    number: Some(number),
                    duration_ms: None,
                    artists: &[artist_id],
                },
            );
        }
        id
    }

    /// The match stored for the album `album_id`: its release, score and who made it.
    fn stored(temp: &TempDatabase, album_id: i64) -> Option<(String, i64, MatchedBy)> {
        temp.db
            .read_now(move |conn| {
                Ok(
                    match Database::get_entry_with_connection::<MusicAlbumMetadata>(conn, album_id)
                    {
                        Ok(row) => Some((row.release_id, row.score, row.matched_by)),
                        Err(_) => None,
                    },
                )
            })
            .unwrap()
    }

    /// MusicBrainz's stand-in: a search answers what `searched` makes of its query, a lookup
    /// the release it names.
    async fn musicbrainz_stub(
        searched: impl Fn(&str) -> Vec<Value> + Send + Sync + 'static,
    ) -> ProviderStub {
        ProviderStub::routing(move |uri| {
            if uri.starts_with("/release?") {
                let query = parameter(uri, "query").unwrap();
                return json_answer(json!({ "releases": searched(&query) }));
            }
            let id = uri
                .strip_prefix("/release/")
                .and_then(|rest| rest.split('?').next())
                .unwrap();
            json_answer(looked_up(id, "Looked up"))
        })
        .await
    }

    async fn pass(
        temp: &TempDatabase,
        musicbrainz: MusicBrainz,
        scope: AlbumPassScope,
    ) -> AlbumPassStatus {
        let jobs = AlbumPassJobs::new();
        let covers = Covers::in_folder(temp.covers.path()).unwrap();
        start(&jobs, Arc::clone(&temp.db), musicbrainz, covers, scope).unwrap();
        jobs.idle().await;
        jobs.status()
    }

    fn progress(
        albums: usize,
        matched: usize,
        unmatched: usize,
        failed: usize,
    ) -> AlbumPassProgress {
        AlbumPassProgress {
            albums,
            matched,
            unmatched,
            failed,
        }
    }

    fn lookups(stub: &ProviderStub) -> Vec<String> {
        stub.seen()
            .into_iter()
            .filter(|request| request.uri.starts_with("/release/"))
            .map(|request| request.uri[9..45].to_string())
            .collect()
    }

    #[tokio::test]
    async fn a_tagged_release_is_looked_up_at_once_and_a_single_exact_hit_is_stored() {
        let temp = music_database();
        let (bjork_album, post_album, tagged_album) = write(&temp, |conn| {
            let (_, directory) = library_with_directory(conn, "Music", "music", "/music");
            let bjork = artist(conn, "Björk");
            (
                album_of(conn, directory, "Homogenic", bjork, 10, None),
                album_of(conn, directory, "Post", bjork, 11, None),
                album_of(conn, directory, "Debut", bjork, 12, Some(DEBUT)),
            )
        });
        let stub = musicbrainz_stub(|query| {
            if query.contains("Homogenic") {
                vec![
                    found(HOMOGENIC, "HOMOGENIC", "björk", 10, 97),
                    found(POST, "Homogenic (Remixes)", "Björk", 10, 80),
                ]
            } else {
                vec![found(POST, "Post", "Björk", 11, 88)]
            }
        })
        .await;

        let status = pass(&temp, musicbrainz_at(&stub, contact()), AlbumPassScope::All).await;

        let last = status.last.unwrap();
        assert_eq!(
            (last.outcome, last.progress),
            (AlbumPassOutcome::Completed, progress(3, 3, 0, 0))
        );
        assert_eq!(
            stored(&temp, bjork_album),
            Some((HOMOGENIC.to_string(), 97, MatchedBy::Auto))
        );
        assert_eq!(
            stored(&temp, post_album),
            Some((POST.to_string(), 88, MatchedBy::Auto))
        );
        assert_eq!(
            stored(&temp, tagged_album),
            Some((DEBUT.to_string(), 100, MatchedBy::Auto))
        );
        let searches: Vec<String> = stub
            .seen()
            .iter()
            .filter_map(|request| parameter(&request.uri, "query"))
            .collect();
        assert_eq!(
            searches,
            [
                r#"release:"Homogenic" AND artist:"Björk""#,
                r#"release:"Post" AND artist:"Björk""#,
            ],
            "the tagged album is never searched for"
        );
        assert_eq!(lookups(&stub), [HOMOGENIC, POST, DEBUT]);
    }

    #[tokio::test]
    async fn hits_of_several_or_unknown_release_groups_another_artist_or_another_track_count_leave_the_album_unmatched(
    ) {
        let temp = music_database();
        let albums = write(&temp, |conn| {
            let (_, directory) = library_with_directory(conn, "Music", "music", "/music");
            let bjork = artist(conn, "Björk");
            ["Twice", "Ungrouped", "Elsewhere", "Longer", "Nothing"]
                .map(|title| album_of(conn, directory, title, bjork, 10, None))
        });
        let stub = musicbrainz_stub(|query| match query {
            q if q.contains("Twice") => vec![
                in_group(found(HOMOGENIC, "Twice", "Björk", 10, 100), Some("studio")),
                in_group(found(POST, "Twice", "Björk", 10, 90), Some("live")),
            ],
            q if q.contains("Ungrouped") => vec![
                in_group(found(HOMOGENIC, "Ungrouped", "Björk", 10, 100), None),
                in_group(found(POST, "Ungrouped", "Björk", 10, 90), None),
            ],
            q if q.contains("Elsewhere") => {
                vec![found(HOMOGENIC, "Elsewhere", "Bjork Tribute", 10, 100)]
            }
            q if q.contains("Longer") => vec![found(HOMOGENIC, "Longer", "Björk", 11, 100)],
            _ => vec![],
        })
        .await;

        let status = pass(&temp, musicbrainz_at(&stub, contact()), AlbumPassScope::All).await;

        assert_eq!(status.last.unwrap().progress, progress(5, 0, 5, 0));
        for album_id in albums {
            assert_eq!(stored(&temp, album_id), None);
        }
        assert!(lookups(&stub).is_empty());
    }

    #[tokio::test]
    async fn of_several_pressings_of_one_release_group_the_best_scored_is_stored_the_first_of_a_tie(
    ) {
        let temp = music_database();
        let (pressed, tied, half_known) = write(&temp, |conn| {
            let (_, directory) = library_with_directory(conn, "Music", "music", "/music");
            let bjork = artist(conn, "Björk");
            (
                album_of(conn, directory, "Pressed", bjork, 10, None),
                album_of(conn, directory, "Tied", bjork, 10, None),
                album_of(conn, directory, "Half known", bjork, 10, None),
            )
        });
        let stub = musicbrainz_stub(|query| match query {
            q if q.contains("Pressed") => vec![
                in_group(found(HOMOGENIC, "Pressed", "Björk", 10, 80), Some("one")),
                in_group(found(POST, "Pressed", "Björk", 10, 95), Some("one")),
                in_group(found(DEBUT, "Pressed", "Björk", 10, 90), Some("one")),
                in_group(found(TELEGRAM, "Pressed", "Björk", 12, 100), Some("other")),
            ],
            q if q.contains("Tied") => vec![
                in_group(found(DEBUT, "Tied", "Björk", 10, 90), Some("one")),
                in_group(found(TELEGRAM, "Tied", "Björk", 10, 90), Some("one")),
            ],
            _ => vec![
                in_group(found(HOMOGENIC, "Half known", "Björk", 10, 90), Some("one")),
                in_group(found(POST, "Half known", "Björk", 10, 80), None),
            ],
        })
        .await;

        let status = pass(&temp, musicbrainz_at(&stub, contact()), AlbumPassScope::All).await;

        assert_eq!(status.last.unwrap().progress, progress(3, 2, 1, 0));
        assert_eq!(
            stored(&temp, pressed),
            Some((POST.to_string(), 95, MatchedBy::Auto)),
            "a hit with another track count is no pressing, whatever its group"
        );
        assert_eq!(
            stored(&temp, tied),
            Some((DEBUT.to_string(), 90, MatchedBy::Auto))
        );
        assert_eq!(
            stored(&temp, half_known),
            None,
            "a hit without a group may be another album"
        );
        assert_eq!(lookups(&stub), [POST, DEBUT]);
    }

    #[tokio::test]
    async fn a_compilation_is_searched_as_various_artists_and_joined_artists_match_loosely() {
        let temp = music_database();
        let (mix, duo) = write(&temp, |conn| {
            let (_, directory) = library_with_directory(conn, "Music", "music", "/music");
            let [a, b] = ["A", "B"].map(|name| artist(conn, name));
            let mix = album(
                conn,
                AlbumRow {
                    directory,
                    title: "Hits",
                    album_artist: None,
                    year: None,
                    cover: None,
                },
            );
            for (number, artist_id) in [(1, a), (2, b)] {
                track(
                    conn,
                    TrackRow {
                        album: mix,
                        directory,
                        file_path: &format!("/music/hits/{number}.flac"),
                        title: "t",
                        disc: None,
                        number: Some(number),
                        duration_ms: None,
                        artists: &[artist_id],
                    },
                );
            }
            let duo_artist = artist(conn, "Simon, Garfunkel");
            (
                mix,
                album_of(conn, directory, "Bookends", duo_artist, 2, None),
            )
        });
        let stub = musicbrainz_stub(|query| match query {
            q if q.contains("Hits") => vec![found(HOMOGENIC, "Hits", "Various Artists", 2, 90)],
            _ => vec![found(POST, "Bookends", "Simon & Garfunkel", 2, 95)],
        })
        .await;

        pass(&temp, musicbrainz_at(&stub, contact()), AlbumPassScope::All).await;

        assert_eq!(
            stored(&temp, mix).map(|row| row.0),
            Some(HOMOGENIC.to_string())
        );
        assert_eq!(stored(&temp, duo).map(|row| row.0), Some(POST.to_string()));
        let first = parameter(&stub.seen()[0].uri, "query").unwrap();
        assert_eq!(first, r#"release:"Hits" AND artist:"Various Artists""#);
    }

    #[tokio::test]
    async fn a_tagged_release_musicbrainz_doesnt_know_is_searched_for_instead() {
        let temp = music_database();
        let album_id = write(&temp, |conn| {
            let (_, directory) = library_with_directory(conn, "Music", "music", "/music");
            let bjork = artist(conn, "Björk");
            album_of(conn, directory, "Debut", bjork, 12, Some(DEBUT))
        });
        let stub = ProviderStub::routing(|uri| {
            if uri.starts_with(&format!("/release/{DEBUT}")) {
                StatusCode::NOT_FOUND.into_response()
            } else if uri.starts_with("/release?") {
                json_answer(json!({ "releases": [found(POST, "Debut", "Björk", 12, 91)] }))
            } else {
                json_answer(looked_up(POST, "Debut"))
            }
        })
        .await;

        pass(&temp, musicbrainz_at(&stub, contact()), AlbumPassScope::All).await;

        assert_eq!(
            stored(&temp, album_id),
            Some((POST.to_string(), 91, MatchedBy::Auto))
        );
    }

    #[tokio::test]
    async fn a_matched_album_or_one_of_a_sensitive_library_is_never_looked_up_and_a_library_pass_keeps_to_its_library(
    ) {
        let temp = music_database();
        let (first, kept, other) = write(&temp, |conn| {
            let (first, directory) = library_with_directory(conn, "First", "music", "/first");
            let (_, other_directory) = library_with_directory(conn, "Other", "music", "/other");
            let (hidden, hidden_directory) =
                library_with_directory(conn, "Hidden", "music", "/hidden");
            conn.execute(
                "UPDATE library SET is_sensitive = TRUE WHERE id = ?1",
                [hidden],
            )
            .unwrap();
            let bjork = artist(conn, "Björk");
            let matched = album_of(conn, directory, "Matched", bjork, 1, None);
            conn.execute(
                "INSERT INTO music_album_metadata (album_id, release_id, score, matched_by, \
                 matched_at) VALUES (?1, ?2, 100, 'admin', 0)",
                params![matched, POST],
            )
            .unwrap();
            album_of(conn, hidden_directory, "Hidden", bjork, 1, None);
            let kept = album_of(conn, directory, "Kept", bjork, 1, None);
            let other = album_of(conn, other_directory, "Other", bjork, 1, None);
            (first, kept, other)
        });
        let stub = musicbrainz_stub(|query| {
            let title = query.split('"').nth(1).unwrap().to_string();
            vec![found(HOMOGENIC, &title, "Björk", 1, 99)]
        })
        .await;

        let status = pass(
            &temp,
            musicbrainz_at(&stub, contact()),
            AlbumPassScope::Library(first),
        )
        .await;

        assert_eq!(status.last.unwrap().progress, progress(1, 1, 0, 0));
        assert!(stored(&temp, kept).is_some());
        assert_eq!(stored(&temp, other), None);
        let searched: Vec<String> = stub
            .seen()
            .iter()
            .filter_map(|request| parameter(&request.uri, "query"))
            .collect();
        assert_eq!(searched, [r#"release:"Kept" AND artist:"Björk""#]);
    }

    #[tokio::test]
    async fn five_failures_in_a_row_stop_the_pass_and_the_albums_left_count_as_failed() {
        let temp = music_database();
        write(&temp, |conn| {
            let (_, directory) = library_with_directory(conn, "Music", "music", "/music");
            let bjork = artist(conn, "Björk");
            for number in 0..8 {
                album_of(conn, directory, &format!("Album {number}"), bjork, 1, None);
            }
        });
        let asked = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&asked);
        let stub = ProviderStub::routing(move |uri| {
            let number = counted.fetch_add(1, Ordering::SeqCst);
            // The first search finds nothing; each after it fails.
            if number == 0 && uri.starts_with("/release?") {
                json_answer(json!({ "releases": [] }))
            } else {
                StatusCode::INTERNAL_SERVER_ERROR.into_response()
            }
        })
        .await;

        let status = pass(&temp, musicbrainz_at(&stub, contact()), AlbumPassScope::All).await;

        let last = status.last.unwrap();
        assert_eq!(
            (last.outcome, last.progress),
            (AlbumPassOutcome::ProviderUnavailable, progress(8, 0, 1, 7))
        );
        assert_eq!(asked.load(Ordering::SeqCst), 6);
    }

    #[tokio::test]
    async fn a_pass_without_a_contact_or_beside_another_is_refused_before_it_starts() {
        let temp = music_database();
        let stub = ProviderStub::answering(StatusCode::OK, &[], "{}").await;
        let jobs = AlbumPassJobs::new();
        let covers = Covers::in_folder(temp.covers.path()).unwrap();

        let without = start(
            &jobs,
            Arc::clone(&temp.db),
            musicbrainz_at(&stub, Contact::default()),
            covers.clone(),
            AlbumPassScope::All,
        );
        assert!(matches!(without, Err(MusicMetadataError::ContactMissing)));
        assert_eq!(jobs.status(), AlbumPassStatus::default());

        let (hold, held) = tokio::sync::oneshot::channel::<()>();
        jobs.request(AlbumPassScope::All, |_| async move {
            let _ = held.await;
            AlbumPassOutcome::Completed
        })
        .unwrap();
        let beside = start(
            &jobs,
            Arc::clone(&temp.db),
            musicbrainz_at(&stub, contact()),
            covers,
            AlbumPassScope::All,
        );
        assert!(matches!(
            beside,
            Err(MusicMetadataError::BulkPassInProgress)
        ));
        hold.send(()).unwrap();
        jobs.idle().await;
        assert!(stub.seen().is_empty());
    }

    #[test]
    fn a_library_pass_is_refused_for_a_sensitive_library_or_one_that_holds_no_music() {
        let temp = music_database();
        write(&temp, |conn| {
            let (music, _) = library_with_directory(conn, "Music", "music", "/music");
            let (hidden, _) = library_with_directory(conn, "Hidden", "music", "/hidden");
            conn.execute(
                "UPDATE library SET is_sensitive = TRUE WHERE id = ?1",
                [hidden],
            )
            .unwrap();
            let (manga, _) = library_with_directory(conn, "Manga", "manga", "/manga");

            assert_eq!(
                library_scope(conn, music).unwrap(),
                AlbumPassScope::Library(music)
            );
            assert_eq!(
                refusal(&library_scope(conn, hidden).unwrap_err()).1,
                "sensitive_library"
            );
            for missing in [manga, 404] {
                assert!(matches!(
                    library_scope(conn, missing),
                    Err(AppErrors::Database(DatabaseError::EntryNotFound))
                ));
            }
        });
    }

    #[tokio::test]
    async fn an_album_without_a_cover_of_its_own_gets_the_releases_front_cover() {
        let temp = music_database();
        let (bare, covered) = write(&temp, |conn| {
            let (_, directory) = library_with_directory(conn, "Music", "music", "/music");
            let bjork = artist(conn, "Björk");
            let bare = album_of(conn, directory, "Debut", bjork, 1, Some(DEBUT));
            let covered = album_of(conn, directory, "Post", bjork, 1, Some(POST));
            conn.execute(
                "UPDATE music_albums SET cover_image = 'own.jpg' WHERE id = ?1",
                [covered],
            )
            .unwrap();
            (bare, covered)
        });
        let picture = bookserver_core::test_support::encoded_image(image::ImageFormat::Png, 4, 4);
        let archive =
            ProviderStub::routing(move |_| (StatusCode::OK, picture.clone()).into_response()).await;
        let stub = musicbrainz_stub(|_| vec![]).await;

        pass(
            &temp,
            covered_at(&stub, &archive.url, contact()),
            AlbumPassScope::All,
        )
        .await;

        let cover_of = |album_id: i64| {
            temp.db
                .read_now(move |conn| {
                    Ok(
                        Database::get_entry_with_connection::<MusicAlbumMetadata>(conn, album_id)
                            .unwrap()
                            .cover_image,
                    )
                })
                .unwrap()
        };
        let name = cover_of(bare).expect("a fetched cover");
        assert!(temp.covers.path().join(&name).is_file());
        assert_eq!(cover_of(covered), None);
        let fetched: Vec<String> = archive.seen().into_iter().map(|seen| seen.uri).collect();
        assert_eq!(fetched, [format!("/release/{DEBUT}/front-500")]);
    }

    #[test]
    fn a_loose_key_keeps_letters_and_digits_alone() {
        assert_eq!(
            loose_key("Simon, Garfunkel"),
            loose_key("Simon & Garfunkel")
        );
        assert_eq!(loose_key("AC/DC"), "acdc");
        assert_ne!(loose_key("Björk"), loose_key("Bjork"));
    }
}
