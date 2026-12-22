//! Music's scanner: each folder the core hands it walked once, each audio file in it stored as a
//! track in a transaction of its own — its album given a cover while it has none — the tracks no
//! walk met deleted where the drive is surely there, and what couldn't be read or stored reported.

use std::{
    collections::BTreeSet,
    fs::{self, File},
    io::{BufReader, Read},
    panic::{self, AssertUnwindSafe},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use rusqlite::Connection;
use tracing::{info, warn};
use walkdir::WalkDir;

use crate::{
    database_related_scripts::db_music,
    metadata::ReleaseId,
    music_models::{MusicAlbum, MusicAlbumColumns, MusicTrack, MusicTrackColumns},
    scanner::{
        albums,
        described::{self, Described},
    },
};
use bookserver_audio::{
    is_cover_image, media_type,
    tags::{self, AudioTags, Reading},
};
use bookserver_core::{
    data_models::{
        models::{QuerySeparator, WithId},
        scan_model::{ScanFailure, ScanProblem, ScanProgress, ScanReport},
    },
    db::Database,
    error_types::{AppErrors, DatabaseError},
    scanner::{
        cover_image_retriever::{Covers, Picture},
        found_files::{file_fingerprint, hash_files, root_problem, ScanContext},
        heartbeat::Heartbeat,
        measure::Measure,
        scan::{self, is_hidden, ScanTarget},
    },
};

const READING: Reading = Reading {
    tags: true,
    length: true,
    pictures: false,
    chapters: false,
};

/// A track read again for its album's cover: its pictures, which lie in its tags.
const PICTURES: Reading = Reading {
    tags: true,
    length: false,
    pictures: true,
    chapters: false,
};

/// The most of a cover image beside the tracks that is read: far beyond any album's art, so a
/// larger file named `cover.jpg` is something else.
const MAX_COVER_BYTES: u64 = 16 * 1024 * 1024;

/// Scans `targets` — music's folders of the scan, as [`scan::Scanner::scan`] hands them over — and
/// answers what it did and where its time went, once its last track is written. `progress` hears
/// how many tracks the walk found, then how far the scan got after each track. `heartbeat` hears
/// every step; once the worker gives up on the scan, it writes nothing more.
pub fn scan(
    db: &Database,
    covers: &Covers,
    targets: &[ScanTarget],
    heartbeat: &Heartbeat,
    progress: &mut dyn FnMut(ScanProgress),
) -> Result<ScanReport, AppErrors> {
    let started = Instant::now();
    let measure = Measure::default();
    // Every folder is walked before any track is read, so the progress knows how many there are.
    let walks: Vec<Walk> = measure.time(&measure.walk, || {
        targets
            .iter()
            .map(|target| {
                heartbeat.in_directory(target.directory_id, &target.root);
                walk(&target.root, &target.folder, heartbeat)
            })
            .collect()
    });
    let found = walks.iter().map(|walk| walk.tracks.len()).sum();
    progress(ScanProgress {
        found,
        ..ScanProgress::default()
    });
    let mut context = ScanContext::default();
    for (target, walk) in targets.iter().zip(&walks) {
        let found = walk.tracks.iter().map(PathBuf::as_path);
        context.add(target, found, &walk.problems);
    }
    let mut report = ScanReport::default();
    for (target, walk) in targets.iter().zip(walks) {
        heartbeat.in_directory(target.directory_id, &target.root);
        record(
            &mut report,
            target,
            walk,
            |path| {
                if heartbeat.given_up() {
                    return Err(ScanProblem::Stalled);
                }
                heartbeat.at(path);
                let reading = Instant::now();
                let stored = store(db, covers, target, path, &context, heartbeat, &measure);
                let format = path
                    .extension()
                    .map(|extension| extension.to_string_lossy().to_ascii_lowercase())
                    .unwrap_or_default();
                let took = reading.elapsed();
                measure.book(target.directory_id, &target.root, path, &format, took);
                stored
            },
            |report| {
                progress(ScanProgress {
                    found,
                    added: report.added,
                    updated: report.updated,
                    unchanged: report.unchanged,
                    moved: report.moved,
                    failed: report.failures.len(),
                })
            },
        );
    }
    heartbeat.beat();
    report.removed = transaction(db, heartbeat, &measure, |conn| {
        Ok(remove_lost(conn, &context)?)
    })?;
    report.measures = measure.finish();
    log_ended(&report, found, started.elapsed());
    Ok(report)
}

/// The log line a scan that ran to its end leaves: what it did, and where its time went.
fn log_ended(report: &ScanReport, found: usize, took: Duration) {
    let measures = &report.measures;
    // A scan that found nothing may end within the clock's resolution.
    let tracks_per_second = found as f64 / took.as_secs_f64().max(0.001);
    info!(
        "a scan of {found} tracks ended in {took:.1?}: {} added, {} updated, {} unchanged, \
         {} moved, {} removed, {} failed; walk {} ms, hash {} ms ({:.1} MB), tags {} ms, \
         store {} ms; {tracks_per_second:.1} tracks/s",
        report.added,
        report.updated,
        report.unchanged,
        report.moved,
        report.removed,
        report.failures.len(),
        measures.walk_ms,
        measures.hash_ms,
        measures.bytes_hashed as f64 / 1_000_000.0,
        measures.details_ms,
        measures.store_ms,
    );
}

/// What a walk found: the audio files, and the folders it couldn't read.
#[derive(Debug, Default)]
struct Walk {
    tracks: Vec<PathBuf>,
    problems: Vec<(PathBuf, ScanProblem)>,
}

/// The audio files in `folder` — the directory at `root`, or a folder inside it — in name order,
/// and what couldn't be read on the way. A symlink is never followed and a hidden entry never read.
fn walk(root: &Path, folder: &Path, heartbeat: &Heartbeat) -> Walk {
    let mut walk = Walk::default();
    if let Some(problem) = root_problem(root) {
        walk.problems.push((root.to_path_buf(), problem));
        return walk;
    }
    let entries = WalkDir::new(folder)
        .min_depth(if folder == root { 1 } else { 0 })
        .sort_by_file_name()
        .into_iter()
        .filter_entry(|entry| !is_hidden(entry.file_name()));
    for entry in entries {
        let entry = match entry {
            Ok(entry) => {
                heartbeat.at(entry.path());
                entry
            }
            Err(error) => {
                heartbeat.beat();
                warn!("part of the directory {root:?} can't be read: {error}");
                let path = error.path().unwrap_or(root).to_path_buf();
                walk.problems.push((path, ScanProblem::FolderUnreadable));
                continue;
            }
        };
        // The entry's own type — `walkdir` follows no symlink: what one leads to may lie outside
        // the directory.
        if entry.file_type().is_file() && media_type(entry.path()).is_some() {
            walk.tracks.push(entry.into_path());
        }
    }
    walk
}

/// How a found track left the scan.
#[derive(Debug, PartialEq)]
enum Stored {
    Added,
    /// Its file's contents changed, and it was read again.
    Updated,
    /// Left as it was, or only its fingerprint renewed.
    Unchanged,
    /// A row whose file this scan lost took it over.
    Moved,
}

/// Adds the walk's problems to `report`, then reads its tracks one at a time with `read`, telling
/// `after_each` the report so far. A track that fails — or makes a library reading it panic —
/// costs that track only.
fn record(
    report: &mut ScanReport,
    target: &ScanTarget,
    walk: Walk,
    mut read: impl FnMut(&Path) -> Result<Stored, ScanProblem>,
    mut after_each: impl FnMut(&ScanReport),
) {
    let failure =
        |path: &Path, problem| ScanFailure::at(target.directory_id, &target.root, path, problem);
    for (path, problem) in walk.problems {
        report.failures.push(failure(&path, problem));
    }
    after_each(report);
    for path in &walk.tracks {
        let outcome = panic::catch_unwind(AssertUnwindSafe(|| read(path))).unwrap_or_else(|_| {
            warn!("reading {path:?} panicked; the scan goes on");
            Err(ScanProblem::Panicked)
        });
        match outcome {
            Ok(Stored::Added) => report.added += 1,
            Ok(Stored::Updated) => report.updated += 1,
            Ok(Stored::Unchanged) => report.unchanged += 1,
            Ok(Stored::Moved) => report.moved += 1,
            Err(problem) => report.failures.push(failure(path, problem)),
        }
        after_each(report);
    }
}

/// Where a found track lies, and what its file holds.
struct Place<'a> {
    target: &'a ScanTarget,
    path: &'a Path,
    file_path: &'a str,
    fingerprint: Option<String>,
    hash: &'a str,
}

/// Stores the track at `path` as a new one — or as a moved one, in the row whose file `context`
/// shows gone — or brings its stored row up to date with it. Its file is read only when its
/// fingerprint changed, its tags only when its contents did.
fn store(
    db: &Database,
    covers: &Covers,
    target: &ScanTarget,
    path: &Path,
    context: &ScanContext,
    heartbeat: &Heartbeat,
    measure: &Measure,
) -> Result<Stored, ScanProblem> {
    measure.sized(None);
    let file_path = path.to_string_lossy().into_owned();
    // Taken before the file is read: a change while it is read then shows at the next scan.
    let fingerprint = fs::metadata(path)
        .ok()
        .and_then(|metadata| file_fingerprint(&metadata));
    let stored = measure
        .time(&measure.store, || {
            db.search_for_single_row_with_id::<MusicTrack>(
                &[MusicTrackColumns::FilePath],
                &[&file_path],
                QuerySeparator::And,
            )
        })
        .map_err(|_| ScanProblem::StoreFailed)?;
    if let Some(stored) = &stored {
        let unchanged = fingerprint.is_some()
            && fingerprint == stored.data.fingerprint
            && stored.data.file_hash.is_some();
        if unchanged {
            return Ok(Stored::Unchanged);
        }
    }
    let contents = measure.time(&measure.hash, || {
        hash_files(&[path.to_path_buf()], heartbeat, &mut |read| {
            measure.hashed(read)
        })
    })?;
    measure.sized(contents.size);
    let place = Place {
        target,
        path,
        file_path: &file_path,
        fingerprint,
        hash: &contents.hash,
    };
    match stored {
        Some(stored) => refresh(db, covers, &place, stored, heartbeat, measure),
        None => add(db, covers, &place, context, heartbeat, measure),
    }
}

/// Brings the stored track up to date with its file: one only touched takes its new fingerprint,
/// one whose contents changed is read again into the same row. A row another write changed since
/// it was read is left as that write made it.
fn refresh(
    db: &Database,
    covers: &Covers,
    place: &Place,
    stored: WithId<MusicTrack>,
    heartbeat: &Heartbeat,
    measure: &Measure,
) -> Result<Stored, ScanProblem> {
    let as_read = |row: &MusicTrack| {
        row.file_path == stored.data.file_path
            && row.fingerprint == stored.data.fingerprint
            && row.file_hash == stored.data.file_hash
    };
    if stored.data.file_hash.as_deref() == Some(place.hash) {
        return transaction(db, heartbeat, measure, |conn| {
            if read_row(conn, stored.id)?.is_some_and(|row| as_read(&row)) {
                Database::update_value_with_connection::<MusicTrack>(
                    conn,
                    MusicTrackColumns::Fingerprint,
                    &place.fingerprint,
                    stored.id,
                )?;
            }
            Ok(Stored::Unchanged)
        })
        .map_err(|_| ScanProblem::StoreFailed);
    }
    let described = read_described(db, covers, place, measure)?;
    transaction(db, heartbeat, measure, |conn| {
        let Some(row) = read_row(conn, stored.id)?.filter(|row| as_read(row)) else {
            return Ok(Stored::Unchanged);
        };
        write(conn, Some((stored.id, &row)), place, &described)?;
        Ok(Stored::Updated)
    })
    .map_err(|_| ScanProblem::StoreFailed)
}

/// Stores the track at `place` as a new one: in the row of a track it is a moved copy of, else in
/// a new one, each in one transaction with its album and artists.
fn add(
    db: &Database,
    covers: &Covers,
    place: &Place,
    context: &ScanContext,
    heartbeat: &Heartbeat,
    measure: &Measure,
) -> Result<Stored, ScanProblem> {
    let described = read_described(db, covers, place, measure)?;
    let moved = measure
        .time(&measure.store, || moved_from(db, place.hash, context))
        .map_err(|_| ScanProblem::StoreFailed)?;
    if let Some((id, old_path)) = moved {
        let taken = transaction(db, heartbeat, measure, |conn| {
            let row = read_row(conn, id)?.filter(|row| row.file_path == old_path);
            let Some(row) = row else {
                return Ok(false);
            };
            if stored_at(conn, place.file_path)? {
                return Ok(false);
            }
            write(conn, Some((id, &row)), place, &described)?;
            Ok(true)
        })
        .map_err(|_| ScanProblem::StoreFailed)?;
        if taken {
            return Ok(Stored::Moved);
        }
    }
    transaction(db, heartbeat, measure, |conn| {
        // Another scan may have stored it since the check above.
        if stored_at(conn, place.file_path)? {
            return Ok(Stored::Unchanged);
        }
        write(conn, None, place, &described)?;
        Ok(Stored::Added)
    })
    .map_err(|_| ScanProblem::StoreFailed)
}

/// The row a new file whose contents hash to `hash` takes over, as `(id, stored path)`: one whose
/// file `context` shows gone, so a copy elsewhere never takes an unplugged drive's track.
fn moved_from(
    db: &Database,
    hash: &str,
    context: &ScanContext,
) -> Result<Option<(i64, String)>, AppErrors> {
    let rows = db.search_for_multiple_rows_with_id::<MusicTrack>(
        &[MusicTrackColumns::FileHash],
        &[&hash],
        QuerySeparator::And,
    )?;
    for row in rows {
        if context.gone(db, Some(row.data.directory_id), &row.data.file_path)? {
            return Ok(Some((row.id, row.data.file_path)));
        }
    }
    Ok(None)
}

/// The track at `place` as its tags describe it, and the cover file it gives its album.
fn read_described(
    db: &Database,
    covers: &Covers,
    place: &Place,
    measure: &Measure,
) -> Result<(Described, Option<String>), ScanProblem> {
    measure.time(&measure.details, || {
        let tags = read_tags(place.path)?;
        let described = described::describe(&place.target.root, place.path, tags.as_ref());
        let cover = album_cover(db, covers, place, &described);
        Ok((described, cover))
    })
}

/// The cover file the track at `place` gives the album `described` names, written to `covers`:
/// none while that album has one. Its front picture, else the first cover image beside it or — in
/// a disc folder — in the folder above, each told a picture by its bytes.
fn album_cover(
    db: &Database,
    covers: &Covers,
    place: &Place,
    described: &Described,
) -> Option<String> {
    let album = db
        .search_for_single_row_with_id::<MusicAlbum>(
            &[MusicAlbumColumns::DirectoryId, MusicAlbumColumns::MatchKey],
            &[&place.target.directory_id, &described.album.match_key],
            QuerySeparator::And,
        )
        .ok()?;
    if album.is_some_and(|album| album.data.cover_image.is_some()) {
        return None;
    }
    let picture =
        embedded_picture(place.path).or_else(|| folder_picture(&place.target.root, place.path))?;
    let hash = blake3::hash(&picture.bytes).to_hex();
    covers
        .existing(&hash)
        .or_else(|| covers.write_picture(&hash, &picture))
}

/// The front picture — else the first — the tags of the file at `path` hold, when it is a cover.
fn embedded_picture(path: &Path) -> Option<Picture> {
    let file = File::open(path).ok()?;
    let bytes = tags::read(BufReader::new(file), PICTURES).ok()?.picture?;
    let picture = Picture::read(bytes);
    if picture.is_none() {
        warn!("{path:?} holds a picture that is no JPEG, PNG, WebP or GIF, so it is no cover");
    }
    picture
}

/// The first cover image, by name, in the folder of the track at `path`, else — when that is a
/// disc folder — in the folder above it, when it is a picture.
fn folder_picture(root: &Path, path: &Path) -> Option<Picture> {
    let own = path.parent()?;
    let album = described::album_folder(root, path);
    let image =
        cover_image_in(own).or_else(|| (album != own).then(|| cover_image_in(album)).flatten())?;
    let mut bytes = Vec::new();
    let read = File::open(&image)
        .and_then(|file| file.take(MAX_COVER_BYTES + 1).read_to_end(&mut bytes))
        .inspect_err(|error| warn!("{image:?} can't be read: {error}"))
        .ok()?;
    if read as u64 > MAX_COVER_BYTES {
        warn!("{image:?} is larger than {MAX_COVER_BYTES} bytes, so it is no cover");
        return None;
    }
    let picture = Picture::read(bytes);
    if picture.is_none() {
        warn!("{image:?} is no JPEG, PNG, WebP or GIF, so it is no cover");
    }
    picture
}

/// The first cover image directly in `folder`, by name.
fn cover_image_in(folder: &Path) -> Option<PathBuf> {
    let mut images: Vec<PathBuf> = fs::read_dir(folder)
        .ok()?
        .filter_map(|entry| entry.ok())
        // A symlink is never a cover: what it names may lie outside the directory.
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
        .filter(|entry| entry.file_name().to_str().is_some_and(is_cover_image))
        .map(|entry| entry.path())
        .collect();
    images.sort();
    images.into_iter().next()
}

/// What the file at `path` states; `None`, logged, when lofty can't parse it. Such a file is
/// stored by its name, and read again only once it changes.
fn read_tags(path: &Path) -> Result<Option<AudioTags>, ScanProblem> {
    let file = File::open(path).map_err(|error| {
        warn!("{path:?} can't be read: {error}");
        ScanProblem::FileUnreadable
    })?;
    match tags::read(BufReader::new(file), READING) {
        Ok(tags) => Ok(Some(tags)),
        Err(error) => {
            warn!("{path:?} is stored by its name alone: {error}");
            Ok(None)
        }
    }
}

/// Writes `described` as the track at `place`, its album given `cover` while it has none: into
/// the row `old` — its id, and the row as it is now — else into a new one. The album and artists
/// the old row named go once nothing names them.
fn write(
    conn: &Connection,
    old: Option<(i64, &MusicTrack)>,
    place: &Place,
    (described, cover): &(Described, Option<String>),
) -> Result<(), AppErrors> {
    let directory_id = place.target.directory_id;
    let album_id = albums::album_for(
        conn,
        directory_id,
        &described.album,
        described.year,
        described.release_id.as_ref().map(ReleaseId::as_str),
        cover.as_deref(),
    )?;
    let artists = albums::artists_for(conn, &described.artists)?;
    let track = MusicTrack {
        album_id,
        directory_id,
        file_path: place.file_path.to_string(),
        title: described.title.clone(),
        disc_number: described.disc_number,
        track_number: described.track_number,
        genres: described.genres.clone(),
        duration_ms: described.duration_ms,
        fingerprint: place.fingerprint.clone(),
        file_hash: Some(place.hash.to_string()),
    };
    let Some((id, row)) = old else {
        let id = Database::insert_with_connection(conn, &track)?;
        db_music::set_track_artists(conn, id, &artists)?;
        return Ok(());
    };
    let left_artists: BTreeSet<i64> = db_music::track_artists(conn, id)?.into_iter().collect();
    Database::update_multiple_values_with_connection::<MusicTrack>(
        conn,
        &[
            MusicTrackColumns::AlbumId,
            MusicTrackColumns::DirectoryId,
            MusicTrackColumns::FilePath,
            MusicTrackColumns::Title,
            MusicTrackColumns::DiscNumber,
            MusicTrackColumns::TrackNumber,
            MusicTrackColumns::Genres,
            MusicTrackColumns::DurationMs,
            MusicTrackColumns::Fingerprint,
            MusicTrackColumns::FileHash,
        ],
        &[
            &track.album_id,
            &track.directory_id,
            &track.file_path,
            &track.title,
            &track.disc_number,
            &track.track_number,
            &track.genres,
            &track.duration_ms,
            &track.fingerprint,
            &track.file_hash,
        ],
        id,
    )?;
    db_music::set_track_artists(conn, id, &artists)?;
    db_music::remove_emptied(conn, &BTreeSet::from([row.album_id]), &left_artists)?;
    Ok(())
}

/// The track row `id`, if there still is one.
fn read_row(conn: &Connection, id: i64) -> Result<Option<MusicTrack>, DatabaseError> {
    match Database::get_entry_with_connection::<MusicTrack>(conn, id) {
        Ok(row) => Ok(Some(row)),
        Err(DatabaseError::EntryNotFound) => Ok(None),
        Err(error) => Err(error),
    }
}

/// Whether a track is stored at `file_path`.
fn stored_at(conn: &Connection, file_path: &str) -> Result<bool, DatabaseError> {
    let stored = Database::search_for_single_row_with_connection::<MusicTrack>(
        conn,
        &[MusicTrackColumns::FilePath],
        &[&file_path],
        QuerySeparator::And,
    )?;
    Ok(stored.is_some())
}

/// Deletes the tracks of the available directories this scan read whose files no walk met, then
/// the albums and artists they leave without tracks; answers how many tracks went.
fn remove_lost(conn: &Connection, context: &ScanContext) -> Result<usize, DatabaseError> {
    let mut removed = 0;
    let mut albums = BTreeSet::new();
    let mut artists = BTreeSet::new();
    for directory_id in context.available_directories() {
        let tracks = Database::search_for_multiple_rows_with_id_with_connection::<MusicTrack>(
            conn,
            &[MusicTrackColumns::DirectoryId],
            &[&directory_id],
            QuerySeparator::And,
        )?;
        for track in tracks {
            if context.lost(Some(directory_id), &track.data.file_path) {
                artists.extend(db_music::track_artists(conn, track.id)?);
                Database::remove_entry_with_connection::<MusicTrack>(conn, track.id)?;
                albums.insert(track.data.album_id);
                removed += 1;
            }
        }
    }
    db_music::remove_emptied(conn, &albums, &artists)?;
    Ok(removed)
}

/// A write of the scan ([`scan::transaction`]), its time counted as storing.
fn transaction<T>(
    db: &Database,
    heartbeat: &Heartbeat,
    measure: &Measure,
    operation: impl FnOnce(&Connection) -> Result<T, AppErrors>,
) -> Result<T, AppErrors> {
    measure.time(&measure.store, || {
        scan::transaction(db, heartbeat, operation)
    })
}

#[cfg(test)]
mod tests {
    use std::{collections::BTreeSet, time::SystemTime};

    use image::ImageFormat;
    use lofty::{picture::PictureType, tag::ItemKey};
    use rusqlite::OptionalExtension;

    use super::*;
    use crate::test_support::{
        add_music_directory, column, count, music_database, scan_all, scan_with_music,
    };
    use bookserver_audio::test_support::{write_audio, Silence, Tagging};
    use bookserver_core::{
        data_models::scan_model::ScanScope,
        error_types::ScanError,
        test_support::{capture_logs, encoded_image, insert_user, TempDir},
    };

    /// `dir`'s folder, made and canonical: a directory's path as the core stores it.
    fn root(dir: &TempDir) -> PathBuf {
        fs::create_dir_all(dir.path()).unwrap();
        fs::canonicalize(dir.path()).unwrap()
    }

    /// A one-second FLAC at `relative` in `root`, tagged with `items`.
    fn flac(root: &Path, relative: &str, items: &[(ItemKey, &str)]) -> PathBuf {
        let tagging = Tagging {
            items,
            ..Tagging::default()
        };
        write_audio(root, relative, Silence::Flac, &tagging)
    }

    /// What `report` counts: added, updated, unchanged, moved and removed.
    fn counts(report: &ScanReport) -> (usize, usize, usize, usize, usize) {
        (
            report.added,
            report.updated,
            report.unchanged,
            report.moved,
            report.removed,
        )
    }

    fn track_id(db: &Database, path: &Path) -> Option<i64> {
        db.read_now(|conn| {
            Ok(conn
                .query_row(
                    "SELECT id FROM music_tracks WHERE file_path = ?1",
                    [path.to_string_lossy()],
                    |row| row.get(0),
                )
                .optional()
                .unwrap())
        })
        .unwrap()
    }

    fn track(db: &Database, path: &Path) -> MusicTrack {
        db.get_entry(track_id(db, path).expect("a stored track"))
            .unwrap()
    }

    /// Every album's title, album artist and year, by title.
    fn albums(db: &Database) -> Vec<(String, Option<String>, Option<i64>)> {
        db.read_now(|conn| {
            Ok(conn
                .prepare(
                    "SELECT albums.title, artists.name, albums.year FROM music_albums AS albums \
                     LEFT JOIN music_artists AS artists ON artists.id = albums.album_artist_id \
                     ORDER BY albums.title, albums.id",
                )
                .unwrap()
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap())
        })
        .unwrap()
    }

    fn artists(db: &Database) -> Vec<String> {
        column(db, "SELECT name FROM music_artists ORDER BY name")
    }

    /// The names of the artists of the track at `path`, in its order.
    fn artists_of(db: &Database, path: &Path) -> Vec<String> {
        let id = track_id(db, path).expect("a stored track");
        column(
            db,
            &format!(
                "SELECT artists.name FROM music_track_artists AS links \
                 JOIN music_artists AS artists ON artists.id = links.artist_id \
                 WHERE links.track_id = {id} ORDER BY links.position"
            ),
        )
    }

    /// A playlist of alice's holding `tracks`, in order; answers its id.
    fn playlist(db: &Database, tracks: &[i64]) -> i64 {
        db.setup_new_transaction(|conn| {
            let alice = insert_user(conn, "alice");
            conn.execute(
                "INSERT INTO music_playlists (user_id, name) VALUES (?1, 'Mix')",
                [alice],
            )
            .unwrap();
            let id = conn.last_insert_rowid();
            for (position, track) in tracks.iter().enumerate() {
                conn.execute(
                    "INSERT INTO music_playlist_entries (playlist_id, position, track_id) \
                     VALUES (?1, ?2, ?3)",
                    [id, position as i64, *track],
                )
                .unwrap();
            }
            Ok(id)
        })
        .unwrap()
    }

    fn entries(db: &Database, playlist_id: i64) -> Vec<i64> {
        column(
            db,
            &format!(
                "SELECT track_id FROM music_playlist_entries WHERE playlist_id = {playlist_id} \
                 ORDER BY position"
            ),
        )
    }

    /// A FLAC at `relative` in `root` of Björk's album Homogenic, its tags holding `pictures`.
    fn pictured(root: &Path, relative: &str, pictures: &[(PictureType, &[u8])]) -> PathBuf {
        let tagging = Tagging {
            items: &[
                (ItemKey::AlbumTitle, "Homogenic"),
                (ItemKey::AlbumArtist, "Björk"),
            ],
            pictures,
            ..Tagging::default()
        };
        write_audio(root, relative, Silence::Flac, &tagging)
    }

    /// The cover file the album titled `title` names, and what that file holds.
    fn cover_of(db: &Database, title: &str) -> Option<(String, Vec<u8>)> {
        let names: Vec<Option<String>> = column(
            db,
            &format!("SELECT cover_image FROM music_albums WHERE title = '{title}'"),
        );
        let name = names.into_iter().next().expect("the album")?;
        let bytes = fs::read(db.folder().join("covers").join(&name)).unwrap();
        Some((name, bytes))
    }

    /// The name a cover holding `picture` is written under, `extension` its type's.
    fn hash_name(picture: &[u8], extension: &str) -> String {
        format!("{}.{extension}", blake3::hash(picture).to_hex())
    }

    #[test]
    fn an_embedded_front_picture_is_the_albums_cover_named_by_its_hash_before_any_image_file() {
        let dir = TempDir::new();
        let root = root(&dir);
        let temp = music_database();
        add_music_directory(&temp.db, &root);
        let front = encoded_image(ImageFormat::Png, 2, 2);
        let back = encoded_image(ImageFormat::Jpeg, 3, 3);
        pictured(
            &root,
            "Homogenic/01.flac",
            &[
                (PictureType::CoverBack, &back),
                (PictureType::CoverFront, &front),
            ],
        );
        dir.write(
            "Homogenic/cover.jpg",
            &encoded_image(ImageFormat::Jpeg, 4, 4),
        );

        scan_all(&temp.db);

        assert_eq!(
            cover_of(&temp.db, "Homogenic"),
            Some((hash_name(&front, "png"), front))
        );
    }

    #[test]
    fn without_a_picture_the_cover_image_beside_the_track_else_above_its_disc_is_taken() {
        let dir = TempDir::new();
        let root = root(&dir);
        let temp = music_database();
        add_music_directory(&temp.db, &root);
        let [png, jpeg, webp] = [ImageFormat::Png, ImageFormat::Jpeg, ImageFormat::WebP]
            .map(|format| encoded_image(format, 2, 2));
        flac(&root, "Summer/1.flac", &[]);
        dir.write("Summer/scan.jpg", &jpeg);
        dir.write("Summer/folder.png", &png);
        flac(&root, "Concert/CD1/1.flac", &[]);
        dir.write("Concert/Cover.JPG", &jpeg);
        flac(&root, "Live/CD1/1.flac", &[]);
        dir.write("Live/CD1/cover.webp", &webp);
        dir.write("Live/cover.jpg", &jpeg);

        scan_all(&temp.db);

        assert_eq!(
            cover_of(&temp.db, "Summer"),
            Some((hash_name(&png, "png"), png))
        );
        assert_eq!(
            cover_of(&temp.db, "Concert"),
            Some((hash_name(&jpeg, "jpg"), jpeg))
        );
        assert_eq!(
            cover_of(&temp.db, "Live"),
            Some((hash_name(&webp, "webp"), webp))
        );
    }

    #[cfg(unix)]
    #[test]
    fn what_is_no_picture_a_symlink_or_an_image_over_16_mib_is_no_cover() {
        use std::os::unix::fs::symlink;

        let dir = TempDir::new();
        let outside = TempDir::new();
        let root = root(&dir);
        let temp = music_database();
        add_music_directory(&temp.db, &root);
        let bmp = encoded_image(ImageFormat::Bmp, 2, 2);
        pictured(
            &root,
            "Homogenic/01.flac",
            &[(PictureType::CoverFront, &bmp)],
        );
        dir.write("Homogenic/cover.jpg", b"not a picture");
        flac(&root, "Linked/1.flac", &[]);
        let private = outside.write("cover.jpg", &encoded_image(ImageFormat::Jpeg, 2, 2));
        symlink(&private, root.join("Linked/cover.jpg")).unwrap();
        flac(&root, "Huge/1.flac", &[]);
        let mut huge = encoded_image(ImageFormat::Jpeg, 2, 2);
        huge.resize(MAX_COVER_BYTES as usize + 1, 0);
        dir.write("Huge/cover.jpg", &huge);

        let logs = capture_logs(|| {
            scan_all(&temp.db);
        });

        let covers: Vec<Option<String>> = column(&temp.db, "SELECT cover_image FROM music_albums");
        assert_eq!(covers, [None, None, None]);
        assert!(!temp.db.folder().join("covers").exists());
        assert!(logs.contains("holds a picture that is no JPEG"), "{logs}");
        assert!(logs.contains("cover.jpg\" is no JPEG"), "{logs}");
        assert!(logs.contains("is larger than 16777216 bytes"), "{logs}");
    }

    #[test]
    fn an_album_takes_the_first_cover_a_track_brings_and_keeps_it() {
        let dir = TempDir::new();
        let root = root(&dir);
        let temp = music_database();
        add_music_directory(&temp.db, &root);
        let [first, second] = [2, 3].map(|size| encoded_image(ImageFormat::Png, size, size));
        pictured(&root, "Homogenic/01.flac", &[]);
        scan_all(&temp.db);
        assert_eq!(cover_of(&temp.db, "Homogenic"), None);

        pictured(
            &root,
            "Homogenic/02.flac",
            &[(PictureType::CoverFront, &first)],
        );
        scan_all(&temp.db);
        pictured(
            &root,
            "Homogenic/03.flac",
            &[(PictureType::CoverFront, &second)],
        );
        let report = scan_all(&temp.db);

        assert_eq!(counts(&report), (1, 0, 2, 0, 0), "{report:?}");
        assert_eq!(
            cover_of(&temp.db, "Homogenic"),
            Some((hash_name(&first, "png"), first))
        );
        let written = fs::read_dir(temp.db.folder().join("covers"))
            .unwrap()
            .count();
        assert_eq!(written, 1, "the second track's picture is never written");
    }

    #[test]
    fn a_tagged_album_is_stored_with_its_album_artist_and_each_tracks_artists_in_order() {
        let dir = TempDir::new();
        let root = root(&dir);
        let temp = music_database();
        let music = add_music_directory(&temp.db, &root);
        let hunter = flac(
            &root,
            "Björk/Homogenic/03 Hunter.flac",
            &[
                (ItemKey::TrackTitle, "Hunter"),
                (ItemKey::AlbumTitle, "Homogenic"),
                (ItemKey::AlbumArtist, "Björk"),
                (ItemKey::TrackArtist, "Björk"),
                (ItemKey::TrackArtist, "Mark Bell"),
                (ItemKey::DiscNumber, "1"),
                (ItemKey::TrackNumber, "3"),
                (ItemKey::RecordingDate, "1997"),
                (ItemKey::Genre, "Electronic"),
                (ItemKey::Genre, "Trip hop"),
            ],
        );
        let joga = flac(
            &root,
            "Björk/Homogenic/01 Jóga.flac",
            &[
                (ItemKey::TrackTitle, "Jóga"),
                (ItemKey::AlbumTitle, "Homogenic"),
                (ItemKey::AlbumArtist, "Björk"),
                (ItemKey::TrackArtist, "Björk"),
            ],
        );

        let report = scan_all(&temp.db);

        assert_eq!(counts(&report), (2, 0, 0, 0, 0), "{report:?}");
        assert!(report.failures.is_empty());
        let stored = track(&temp.db, &hunter);
        assert_eq!(
            (
                stored.title.as_str(),
                stored.directory_id,
                stored.disc_number,
                stored.track_number,
                stored.genres.as_deref(),
            ),
            (
                "Hunter",
                music,
                Some(1),
                Some(3),
                Some("Electronic, Trip hop")
            )
        );
        assert!(
            stored
                .duration_ms
                .is_some_and(|ms| (900..=1100).contains(&ms)),
            "{:?}",
            stored.duration_ms
        );
        assert_eq!(stored.album_id, track(&temp.db, &joga).album_id);
        assert_eq!(
            albums(&temp.db),
            [(
                "Homogenic".to_string(),
                Some("Björk".to_string()),
                Some(1997)
            )]
        );
        assert_eq!(artists_of(&temp.db, &hunter), ["Björk", "Mark Bell"]);
        assert_eq!(artists_of(&temp.db, &joga), ["Björk"]);
        assert_eq!(artists(&temp.db), ["Björk", "Mark Bell"]);
    }

    #[test]
    fn an_album_keeps_the_first_musicbrainz_release_its_tracks_name_in_musicbrainzs_form() {
        let dir = TempDir::new();
        let root = root(&dir);
        let temp = music_database();
        add_music_directory(&temp.db, &root);
        let album = |title| (ItemKey::AlbumTitle, title);
        let release = |id| (ItemKey::MusicBrainzReleaseId, id);
        flac(&root, "Post/1.flac", &[album("Post"), release("not an id")]);
        flac(
            &root,
            "Post/2.flac",
            &[
                album("Post"),
                release("C2B6E1A4-1B4F-4C1E-9D4B-7B2C1E0F3A5D"),
            ],
        );
        flac(&root, "Debut/1.flac", &[album("Debut")]);

        scan_all(&temp.db);
        flac(
            &root,
            "Post/3.flac",
            &[
                album("Post"),
                release("00000000-0000-0000-0000-000000000000"),
            ],
        );
        scan_all(&temp.db);

        let releases: Vec<(String, Option<String>)> = db_rows(
            &temp.db,
            "SELECT title, tagged_release_id FROM music_albums ORDER BY title",
        );
        assert_eq!(
            releases,
            [
                ("Debut".to_string(), None),
                (
                    "Post".to_string(),
                    Some("c2b6e1a4-1b4f-4c1e-9d4b-7b2c1e0f3a5d".to_string())
                ),
            ]
        );
    }

    /// Every row `statement` selects, as its two columns.
    fn db_rows<A: rusqlite::types::FromSql, B: rusqlite::types::FromSql>(
        db: &Database,
        statement: &str,
    ) -> Vec<(A, B)> {
        db.read_now(|conn| {
            Ok(conn
                .prepare(statement)
                .unwrap()
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap())
        })
        .unwrap()
    }

    #[test]
    fn an_untagged_file_is_named_by_its_file_and_its_folder_is_its_album() {
        let dir = TempDir::new();
        let root = root(&dir);
        let temp = music_database();
        add_music_directory(&temp.db, &root);
        let opening = flac(&root, "Mixes/Summer/01 Opening.flac", &[]);

        scan_all(&temp.db);

        assert_eq!(track(&temp.db, &opening).title, "01 Opening");
        assert_eq!(albums(&temp.db), [("Summer".to_string(), None, None)]);
        assert!(artists_of(&temp.db, &opening).is_empty());
        assert_eq!(count(&temp.db, "music_artists"), 0);
    }

    #[test]
    fn an_album_artist_ties_folders_into_one_album_and_without_one_only_discs_are_tied() {
        let dir = TempDir::new();
        let root = root(&dir);
        let temp = music_database();
        add_music_directory(&temp.db, &root);
        let album = |title| (ItemKey::AlbumTitle, title);
        let by_band = (ItemKey::AlbumArtist, "Band");
        flac(&root, "Band/A/1.flac", &[album("Greatest"), by_band]);
        flac(&root, "Band/B/2.flac", &[album("GREATEST"), by_band]);
        flac(&root, "X/1.flac", &[album("Live")]);
        flac(&root, "Y/2.flac", &[album("Live")]);
        flac(&root, "Concert/CD1/1.flac", &[album("Concert")]);
        flac(&root, "Concert/Disc 2/1.flac", &[album("Concert")]);

        scan_all(&temp.db);

        let titles: Vec<String> = albums(&temp.db).into_iter().map(|album| album.0).collect();
        assert_eq!(titles, ["Concert", "Greatest", "Live", "Live"]);
    }

    #[test]
    fn the_same_album_in_two_directories_is_two_albums_of_one_artist() {
        let (first, second) = (TempDir::new(), TempDir::new());
        let temp = music_database();
        let tags = [
            (ItemKey::AlbumTitle, "Homogenic"),
            (ItemKey::AlbumArtist, "Björk"),
        ];
        for dir in [&first, &second] {
            let root = root(dir);
            add_music_directory(&temp.db, &root);
            flac(&root, "Homogenic/1.flac", &tags);
        }

        scan_all(&temp.db);

        assert_eq!(count(&temp.db, "music_albums"), 2);
        assert_eq!(artists(&temp.db), ["Björk"]);
    }

    #[test]
    fn an_artist_in_other_capitals_or_composed_apart_is_one_named_as_first_found() {
        let dir = TempDir::new();
        let root = root(&dir);
        let temp = music_database();
        add_music_directory(&temp.db, &root);
        for (name, artist) in [("a", "Björk"), ("b", "BJÖRK"), ("c", "Bjo\u{308}rk")] {
            flac(
                &root,
                &format!("{name}.flac"),
                &[(ItemKey::TrackTitle, name), (ItemKey::TrackArtist, artist)],
            );
        }

        scan_all(&temp.db);

        assert_eq!(artists(&temp.db), ["Björk"]);
        assert_eq!(count(&temp.db, "music_track_artists"), 3);
    }

    #[test]
    fn two_album_artists_are_one_artist_joined_by_a_comma() {
        let dir = TempDir::new();
        let root = root(&dir);
        let temp = music_database();
        add_music_directory(&temp.db, &root);
        flac(
            &root,
            "1.flac",
            &[
                (ItemKey::AlbumTitle, "Bookends"),
                (ItemKey::AlbumArtist, "Simon"),
                (ItemKey::AlbumArtist, "Garfunkel"),
            ],
        );

        scan_all(&temp.db);

        assert_eq!(
            albums(&temp.db),
            [(
                "Bookends".to_string(),
                Some("Simon, Garfunkel".to_string()),
                None
            )]
        );
        assert_eq!(artists(&temp.db), ["Simon, Garfunkel"]);
    }

    #[test]
    fn a_title_of_600_characters_keeps_its_first_500() {
        let dir = TempDir::new();
        let root = root(&dir);
        let temp = music_database();
        add_music_directory(&temp.db, &root);
        let long = "ä".repeat(600);
        let path = flac(&root, "1.flac", &[(ItemKey::TrackTitle, &long)]);

        scan_all(&temp.db);

        assert_eq!(track(&temp.db, &path).title, "ä".repeat(500));
    }

    #[test]
    fn a_rescan_reads_no_file_and_changes_nothing() {
        let dir = TempDir::new();
        let root = root(&dir);
        let temp = music_database();
        add_music_directory(&temp.db, &root);
        flac(&root, "a/1.flac", &[(ItemKey::TrackTitle, "One")]);
        flac(&root, "a/2.flac", &[(ItemKey::TrackTitle, "Two")]);
        let first = scan_all(&temp.db);

        let second = scan_all(&temp.db);

        assert!(first.measures.bytes_hashed > 0);
        assert_eq!(counts(&second), (0, 0, 2, 0, 0));
        assert_eq!(second.measures.bytes_hashed, 0, "no file was read");
    }

    #[test]
    fn a_touched_file_is_read_once_more_and_keeps_its_row_unchanged() {
        let dir = TempDir::new();
        let root = root(&dir);
        let temp = music_database();
        add_music_directory(&temp.db, &root);
        let path = flac(&root, "1.flac", &[(ItemKey::TrackTitle, "One")]);
        scan_all(&temp.db);
        let before = track(&temp.db, &path);
        let later = SystemTime::now() + Duration::from_secs(60);
        File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(later)
            .unwrap();

        let touched = scan_all(&temp.db);
        let after = scan_all(&temp.db);

        assert_eq!(counts(&touched), (0, 0, 1, 0, 0));
        assert!(touched.measures.bytes_hashed > 0);
        let stored = track(&temp.db, &path);
        assert_ne!(stored.fingerprint, before.fingerprint);
        assert_eq!(stored.file_hash, before.file_hash);
        assert_eq!(
            after.measures.bytes_hashed, 0,
            "its new fingerprint was kept"
        );
    }

    #[test]
    fn a_retagged_file_keeps_its_row_and_its_old_album_and_artists_go() {
        let dir = TempDir::new();
        let root = root(&dir);
        let temp = music_database();
        add_music_directory(&temp.db, &root);
        let path = flac(
            &root,
            "a/1.flac",
            &[
                (ItemKey::AlbumTitle, "Old"),
                (ItemKey::AlbumArtist, "Old Band"),
                (ItemKey::TrackArtist, "Old Singer"),
            ],
        );
        scan_all(&temp.db);
        let id = track_id(&temp.db, &path);
        flac(
            &root,
            "a/1.flac",
            &[
                (ItemKey::AlbumTitle, "A Newer Album"),
                (ItemKey::AlbumArtist, "A Newer Band"),
                (ItemKey::TrackArtist, "A Newer Singer"),
            ],
        );

        let report = scan_all(&temp.db);

        assert_eq!(counts(&report), (0, 1, 0, 0, 0));
        assert_eq!(track_id(&temp.db, &path), id);
        assert_eq!(
            albums(&temp.db),
            [(
                "A Newer Album".to_string(),
                Some("A Newer Band".to_string()),
                None
            )]
        );
        assert_eq!(artists(&temp.db), ["A Newer Band", "A Newer Singer"]);
    }

    #[test]
    fn a_moved_file_keeps_its_row_and_its_place_in_a_playlist() {
        let dir = TempDir::new();
        let root = root(&dir);
        let temp = music_database();
        add_music_directory(&temp.db, &root);
        let old = flac(&root, "a/1.flac", &[(ItemKey::AlbumTitle, "Mix")]);
        scan_all(&temp.db);
        let id = track_id(&temp.db, &old).unwrap();
        let list = playlist(&temp.db, &[id]);
        let new = root.join("b/renamed.flac");
        fs::create_dir_all(new.parent().unwrap()).unwrap();
        fs::rename(&old, &new).unwrap();

        let report = scan_all(&temp.db);

        assert_eq!(counts(&report), (0, 0, 0, 1, 0));
        assert_eq!(track_id(&temp.db, &new), Some(id));
        assert_eq!(track_id(&temp.db, &old), None);
        assert_eq!(entries(&temp.db, list), [id]);
        assert_eq!(
            albums(&temp.db),
            [("Mix".to_string(), None, None)],
            "the album of folder a went, one of folder b came"
        );
        let album_key: Vec<String> = column(&temp.db, "SELECT match_key FROM music_albums");
        assert_eq!(album_key, ["folder\u{1f}b\u{1f}mix"]);
    }

    #[test]
    fn a_copy_takes_no_row_whose_file_is_still_there() {
        let dir = TempDir::new();
        let root = root(&dir);
        let temp = music_database();
        add_music_directory(&temp.db, &root);
        let first = flac(&root, "a/1.flac", &[(ItemKey::TrackTitle, "One")]);
        scan_all(&temp.db);
        let copy = root.join("b/1.flac");
        fs::create_dir_all(copy.parent().unwrap()).unwrap();
        fs::copy(&first, &copy).unwrap();

        let report = scan_all(&temp.db);

        assert_eq!(counts(&report), (1, 0, 1, 0, 0));
        assert_ne!(track_id(&temp.db, &first), track_id(&temp.db, &copy));
    }

    #[test]
    fn a_deleted_file_goes_with_its_playlist_places_and_the_album_and_artists_it_left() {
        let dir = TempDir::new();
        let root = root(&dir);
        let temp = music_database();
        add_music_directory(&temp.db, &root);
        let tagged = |album, band, singer| {
            [
                (ItemKey::AlbumTitle, album),
                (ItemKey::AlbumArtist, band),
                (ItemKey::TrackArtist, singer),
            ]
        };
        let gone = flac(
            &root,
            "a/1.flac",
            &tagged("Gone", "Gone Band", "Gone Singer"),
        );
        let kept = flac(
            &root,
            "b/2.flac",
            &tagged("Kept", "Kept Band", "Kept Singer"),
        );
        scan_all(&temp.db);
        let ids = [&gone, &kept].map(|path| track_id(&temp.db, path).unwrap());
        let list = playlist(&temp.db, &ids);
        fs::remove_file(&gone).unwrap();

        let report = scan_all(&temp.db);

        assert_eq!(counts(&report), (0, 0, 1, 0, 1));
        assert_eq!(entries(&temp.db, list), [ids[1]]);
        assert_eq!(
            albums(&temp.db),
            [("Kept".to_string(), Some("Kept Band".to_string()), None)]
        );
        assert_eq!(artists(&temp.db), ["Kept Band", "Kept Singer"]);
    }

    #[test]
    fn a_missing_directory_deletes_nothing_and_is_reported_missing() {
        let dir = TempDir::new();
        let root = root(&dir).join("drive");
        let temp = music_database();
        flac(&root, "1.flac", &[]);
        let music = add_music_directory(&temp.db, &root);
        scan_all(&temp.db);
        fs::rename(&root, root.with_file_name("unplugged")).unwrap();

        let report = scan_all(&temp.db);

        assert_eq!(counts(&report), (0, 0, 0, 0, 0));
        assert_eq!(
            report.failures,
            [ScanFailure {
                directory_id: music,
                relative_path: String::new(),
                error_key: ScanProblem::DirectoryMissing,
            }]
        );
        assert_eq!(count(&temp.db, "music_tracks"), 1);
    }

    #[test]
    fn an_emptied_directory_deletes_nothing_as_an_unplugged_drives_mount_point() {
        let dir = TempDir::new();
        let root = root(&dir);
        let temp = music_database();
        add_music_directory(&temp.db, &root);
        flac(&root, "a/1.flac", &[]);
        scan_all(&temp.db);
        fs::remove_dir_all(root.join("a")).unwrap();

        let report = scan_all(&temp.db);

        assert_eq!(report.removed, 0);
        assert_eq!(count(&temp.db, "music_tracks"), 1);
        assert_eq!(count(&temp.db, "music_albums"), 1);
    }

    #[cfg(unix)]
    #[test]
    fn an_unreadable_folder_keeps_its_tracks_and_is_reported() {
        use std::os::unix::fs::PermissionsExt;
        let set_mode = |path: &Path, mode| {
            fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
        };
        let dir = TempDir::new();
        let root = root(&dir);
        let temp = music_database();
        let music = add_music_directory(&temp.db, &root);
        flac(&root, "open/1.flac", &[(ItemKey::TrackTitle, "One")]);
        flac(&root, "locked/2.flac", &[(ItemKey::TrackTitle, "Two")]);
        scan_all(&temp.db);
        let locked = root.join("locked");
        set_mode(&locked, 0o000);

        let report = scan_all(&temp.db);
        // So that the folder can be deleted again.
        set_mode(&locked, 0o755);

        assert_eq!(counts(&report), (0, 0, 1, 0, 0));
        assert_eq!(
            report.failures,
            [ScanFailure {
                directory_id: music,
                relative_path: "locked".to_string(),
                error_key: ScanProblem::FolderUnreadable,
            }]
        );
        assert_eq!(count(&temp.db, "music_tracks"), 2);
    }

    #[test]
    fn a_scan_of_one_folder_deletes_only_within_it() {
        let dir = TempDir::new();
        let root = root(&dir);
        let temp = music_database();
        add_music_directory(&temp.db, &root);
        let inside = flac(&root, "a/1.flac", &[(ItemKey::TrackTitle, "One")]);
        let outside = flac(&root, "b/2.flac", &[(ItemKey::TrackTitle, "Two")]);
        flac(&root, "a/3.flac", &[(ItemKey::TrackTitle, "Three")]);
        scan_all(&temp.db);
        fs::remove_file(&inside).unwrap();
        fs::remove_file(&outside).unwrap();

        let report = scan_with_music(
            &temp.db,
            &ScanScope::Folders(BTreeSet::from([root.join("a")])),
            &Heartbeat::default(),
            &mut |_| {},
        )
        .unwrap();

        assert_eq!(counts(&report), (0, 0, 1, 0, 1));
        assert_eq!(track_id(&temp.db, &inside), None);
        assert!(track_id(&temp.db, &outside).is_some());
    }

    #[cfg(unix)]
    #[test]
    fn hidden_files_symlinks_and_other_files_are_never_tracks() {
        use std::os::unix::fs::symlink;

        let dir = TempDir::new();
        let outside = TempDir::new();
        let root = root(&dir);
        for name in [
            "a.flac",
            "b.MP3",
            "cover.jpg",
            "notes.txt",
            ".hidden.flac",
            "._a.flac",
            ".Trashes/c.flac",
            "@eaDir/a.flac/d.flac",
        ] {
            let path = root.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, b"audio").unwrap();
        }
        let private = outside.write("private.flac", b"audio");
        symlink(&private, root.join("link.flac")).unwrap();
        symlink(outside.path(), root.join("Linked")).unwrap();
        symlink(&root, root.join("Loop")).unwrap();

        let walk = walk(&root, &root, &Heartbeat::default());

        assert_eq!(walk.tracks, [root.join("a.flac"), root.join("b.MP3")]);
        assert!(walk.problems.is_empty());
    }

    #[test]
    fn a_file_lofty_cant_parse_is_stored_by_its_name_and_not_read_again() {
        let dir = TempDir::new();
        let root = root(&dir);
        let temp = music_database();
        add_music_directory(&temp.db, &root);
        let broken = root.join("Broken/Song.flac");
        fs::create_dir_all(broken.parent().unwrap()).unwrap();
        fs::write(&broken, b"not audio at all").unwrap();

        let first = scan_all(&temp.db);
        let second = scan_all(&temp.db);

        assert_eq!(counts(&first), (1, 0, 0, 0, 0));
        assert!(first.failures.is_empty());
        let stored = track(&temp.db, &broken);
        assert_eq!((stored.title.as_str(), stored.duration_ms), ("Song", None));
        assert_eq!(albums(&temp.db), [("Broken".to_string(), None, None)]);
        assert_eq!(counts(&second), (0, 0, 1, 0, 0));
        assert_eq!(second.measures.bytes_hashed, 0);
    }

    #[test]
    fn a_scan_given_up_on_adds_and_removes_nothing() {
        let dir = TempDir::new();
        let root = root(&dir);
        let temp = music_database();
        add_music_directory(&temp.db, &root);
        let lost = flac(&root, "1.flac", &[(ItemKey::TrackTitle, "One")]);
        scan_all(&temp.db);
        fs::remove_file(&lost).unwrap();
        let new = flac(&root, "2.flac", &[(ItemKey::TrackTitle, "Two")]);
        let heartbeat = Heartbeat::default();
        heartbeat.give_up();

        let result = scan_with_music(&temp.db, &ScanScope::All, &heartbeat, &mut |_| {});

        assert!(matches!(result, Err(AppErrors::Scan(ScanError::GivenUp))));
        assert!(track_id(&temp.db, &lost).is_some(), "the lost row stays");
        assert_eq!(track_id(&temp.db, &new), None);
    }

    #[test]
    fn a_scan_tells_what_it_found_then_how_far_it_got() {
        let dir = TempDir::new();
        let root = root(&dir);
        let temp = music_database();
        add_music_directory(&temp.db, &root);
        flac(&root, "1.flac", &[(ItemKey::TrackTitle, "One")]);
        flac(&root, "2.flac", &[(ItemKey::TrackTitle, "Two")]);
        let mut heard = Vec::new();

        scan_with_music(
            &temp.db,
            &ScanScope::All,
            &Heartbeat::default(),
            &mut |step| heard.push(step),
        )
        .unwrap();

        let found = ScanProgress {
            found: 2,
            ..ScanProgress::default()
        };
        assert_eq!(heard.first(), Some(&found));
        assert_eq!(heard.last(), Some(&ScanProgress { added: 2, ..found }));
    }
}
