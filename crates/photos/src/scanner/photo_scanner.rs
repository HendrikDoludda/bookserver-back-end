//! Photos' scanner: each folder the core hands it walked once, each picture in it read and given
//! its thumbnail, several at once, then stored as a photo in a transaction of its own with its
//! albums, the photos no walk met deleted where the drive is surely there, and what couldn't be
//! read or stored reported.

use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, Instant},
};

use rusqlite::Connection;
use tracing::{info, warn};

use crate::{
    photo_models::{Photo, PhotoColumns},
    scanner::{
        albums,
        photo_details::{self, PhotoDetails},
        thumbnails::{Thumbnails, Unpacking},
    },
};
use bookserver_core::{
    data_models::{
        models::{QuerySeparator, WithId},
        scan_model::{ScanProblem, ScanProgress, ScanReport},
    },
    db::Database,
    error_types::{AppErrors, DatabaseError},
    scanner::{
        file_scan::{record_ahead, walk, Stored, Walk},
        found_files::{file_fingerprint, hash_files, ScanContext},
        heartbeat::Heartbeat,
        lock,
        measure::Measure,
        read_ahead::threads_for,
        scan::{self, ScanTarget},
    },
};

/// Scans `targets` — photos' folders of the scan, as [`scan::Scanner::scan`] hands them over — and
/// answers what it did and where its time went. `progress` hears how many photos the walk found,
/// then how far the scan got after each. `heartbeat` hears every step; once the worker gives up on
/// the scan, it writes nothing more. Up to `threads` threads read photos at once, while this one
/// stores them in the order the walk found them.
pub fn scan(
    db: &Database,
    targets: &[ScanTarget],
    threads: usize,
    heartbeat: &Heartbeat,
    progress: &mut dyn FnMut(ScanProgress),
) -> Result<ScanReport, AppErrors> {
    let started = Instant::now();
    let measure = Measure::default();
    let thumbnails = Thumbnails::of(db);
    let reading = Reading {
        db,
        thumbnails: &thumbnails,
        unpacking: Unpacking::on(threads),
        heartbeat,
        measure: &measure,
        looking_up: Mutex::new(()),
    };
    // Every folder is walked before any photo is read, so the progress knows how many there are.
    let walks: Vec<Walk> = measure.time(&measure.walk, || {
        targets
            .iter()
            .map(|target| {
                heartbeat.in_directory(target.directory_id, &target.root);
                walk(
                    &target.root,
                    &target.folder,
                    photo_details::is_photo,
                    heartbeat,
                )
            })
            .collect()
    });
    let found = walks.iter().map(|walk| walk.files.len()).sum();
    progress(ScanProgress {
        found,
        ..ScanProgress::default()
    });
    let mut context = ScanContext::default();
    for (target, walk) in targets.iter().zip(&walks) {
        let found = walk.files.iter().map(PathBuf::as_path);
        context.add(target, found, &walk.problems);
    }
    let mut report = ScanReport::default();
    for (target, walk) in targets.iter().zip(walks) {
        heartbeat.in_directory(target.directory_id, &target.root);
        measure.read_by(threads_for(threads, walk.files.len()));
        record_ahead(
            &mut report,
            target,
            walk,
            threads,
            |path| reading.read(path),
            // Told by this thread alone: a stalled scan is stuck at the photo it waits for.
            |path| heartbeat.at(path),
            |path, read| {
                if heartbeat.given_up() {
                    return Err(ScanProblem::Stalled);
                }
                let storing = Instant::now();
                let stored = read.outcome.and_then(|photo| {
                    let stored = store(db, target, path, &photo, &context, heartbeat, &measure)?;
                    // Told only now: without its thumbnail, the photo is stored all the same.
                    photo.thumbnail.map(|()| stored)
                });
                let format = path
                    .extension()
                    .map(|extension| extension.to_string_lossy().to_ascii_lowercase())
                    .unwrap_or_default();
                measure.book(
                    target.directory_id,
                    &target.root,
                    path,
                    &format,
                    read.size,
                    read.took + storing.elapsed(),
                );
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
    if let Err(error) = thumbnails.remove_unnamed(db, heartbeat) {
        warn!("the thumbnail folder couldn't be tidied: {error}");
    }
    report.measures = measure.finish();
    log_ended(&report, found, started.elapsed());
    Ok(report)
}

/// The log line a scan that ran to its end leaves: what it did, and where its time went.
fn log_ended(report: &ScanReport, found: usize, took: Duration) {
    let measures = &report.measures;
    info!(
        "a scan of {found} photos ended in {took:.1?}: {} added, {} updated, {} unchanged, \
         {} moved, {} removed, {} failed; walk {} ms, hash {} ms ({:.1} MB), details {} ms, \
         store {} ms, read by {} threads",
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
        measures.threads,
    );
}

/// Where a found photo lies, and what its file holds.
struct Place<'a> {
    target: &'a ScanTarget,
    path: &'a Path,
    file_path: &'a str,
    fingerprint: Option<String>,
    hash: &'a str,
}

/// What the threads that read photos share.
struct Reading<'a> {
    db: &'a Database,
    thumbnails: &'a Thumbnails,
    unpacking: Unpacking,
    heartbeat: &'a Heartbeat,
    measure: &'a Measure,
    /// Held by a thread while it looks a photo up: together the threads take one of the pool's few
    /// connections, and leave the others to requests.
    looking_up: Mutex<()>,
}

/// What a thread read of a found photo, and what reading it took.
struct ReadPhoto {
    outcome: Result<FoundPhoto, ScanProblem>,
    size: Option<u64>,
    took: Duration,
}

struct FoundPhoto {
    fingerprint: Option<String>,
    hash: String,
    change: Change,
    thumbnail: Result<(), ScanProblem>,
}

/// What a found photo changes in the catalog.
enum Change {
    Nothing,
    /// Only its fingerprint: its contents are those stored.
    Touched(Box<WithId<Photo>>),
    /// Its contents, those of a stored photo before.
    Changed(Box<WithId<Photo>>, PhotoDetails),
    New(PhotoDetails),
}

impl Reading<'_> {
    /// Reads the photo at `path`, and makes its thumbnail if there is none, without writing a row:
    /// on any thread, in any order.
    fn read(&self, path: &Path) -> ReadPhoto {
        let started = Instant::now();
        let mut size = None;
        let outcome = if self.heartbeat.given_up() {
            Err(ScanProblem::Stalled)
        } else {
            self.read_found(path, &mut size)
        };
        ReadPhoto {
            outcome,
            size,
            took: started.elapsed(),
        }
    }

    /// Its file is read only when its fingerprint changed, its details only when its contents did.
    fn read_found(&self, path: &Path, size: &mut Option<u64>) -> Result<FoundPhoto, ScanProblem> {
        let measure = self.measure;
        let file_path = path.to_string_lossy().into_owned();
        // Taken before the file is read: a change while it is read then shows at the next scan.
        let fingerprint = fs::metadata(path)
            .ok()
            .and_then(|metadata| file_fingerprint(&metadata));
        let stored = {
            let _turn = lock(&self.looking_up);
            measure.time(&measure.store, || {
                self.db.search_for_single_row_with_id::<Photo>(
                    &[PhotoColumns::FilePath],
                    &[&file_path],
                    QuerySeparator::And,
                )
            })
        }
        .map_err(|_| ScanProblem::StoreFailed)?;
        let (hash, change) = match stored {
            Some(stored) if fingerprint.is_some() && fingerprint == stored.data.fingerprint => {
                (stored.data.file_hash, Change::Nothing)
            }
            stored => {
                let contents = measure.time(&measure.hash, || {
                    hash_files(&[path.to_path_buf()], self.heartbeat, &mut |read| {
                        measure.hashed(read)
                    })
                })?;
                *size = contents.size;
                let details = || measure.time(&measure.details, || photo_details::read(path));
                let change = match stored {
                    Some(stored) if stored.data.file_hash == contents.hash => {
                        Change::Touched(Box::new(stored))
                    }
                    Some(stored) => Change::Changed(Box::new(stored), details()?),
                    None => Change::New(details()?),
                };
                (contents.hash, change)
            }
        };
        let thumbnail = measure.time(&measure.details, || {
            self.thumbnails
                .make_missing(path, &hash, &self.unpacking, self.heartbeat)
        });
        Ok(FoundPhoto {
            fingerprint,
            hash,
            change,
            thumbnail,
        })
    }
}

/// Stores the photo read at `path` as a new one — or as a moved one, in the row whose file
/// `context` shows gone — or brings its stored row up to date with it.
fn store(
    db: &Database,
    target: &ScanTarget,
    path: &Path,
    photo: &FoundPhoto,
    context: &ScanContext,
    heartbeat: &Heartbeat,
    measure: &Measure,
) -> Result<Stored, ScanProblem> {
    let file_path = path.to_string_lossy();
    let place = Place {
        target,
        path,
        file_path: &file_path,
        fingerprint: photo.fingerprint.clone(),
        hash: &photo.hash,
    };
    match &photo.change {
        Change::Nothing => Ok(Stored::Unchanged),
        Change::Touched(stored) => touch(db, &place, stored, heartbeat, measure),
        Change::Changed(stored, details) => {
            refresh(db, &place, stored, details, heartbeat, measure)
        }
        Change::New(details) => add(db, &place, details, context, heartbeat, measure),
    }
}

/// Gives the stored photo, whose file was only touched, its new fingerprint. A row another write
/// changed since it was read is left as that write made it.
fn touch(
    db: &Database,
    place: &Place,
    stored: &WithId<Photo>,
    heartbeat: &Heartbeat,
    measure: &Measure,
) -> Result<Stored, ScanProblem> {
    transaction(db, heartbeat, measure, |conn| {
        if read_row(conn, stored.id)?.is_some_and(|row| row == stored.data) {
            Database::update_value_with_connection::<Photo>(
                conn,
                PhotoColumns::Fingerprint,
                &place.fingerprint,
                stored.id,
            )?;
        }
        Ok(Stored::Unchanged)
    })
    .map_err(|_| ScanProblem::StoreFailed)
}

/// Writes the `details` of the stored photo's new contents into its row. A row another write
/// changed since it was read is left as that write made it.
fn refresh(
    db: &Database,
    place: &Place,
    stored: &WithId<Photo>,
    details: &PhotoDetails,
    heartbeat: &Heartbeat,
    measure: &Measure,
) -> Result<Stored, ScanProblem> {
    transaction(db, heartbeat, measure, |conn| {
        let Some(row) = read_row(conn, stored.id)?.filter(|row| *row == stored.data) else {
            return Ok(Stored::Unchanged);
        };
        write(conn, Some((stored.id, &row)), place, details)?;
        Ok(Stored::Updated)
    })
    .map_err(|_| ScanProblem::StoreFailed)
}

/// Stores the photo at `place` as a new one: in the row of a photo it is a moved copy of, else in
/// a new one, each in one transaction with its albums.
fn add(
    db: &Database,
    place: &Place,
    details: &PhotoDetails,
    context: &ScanContext,
    heartbeat: &Heartbeat,
    measure: &Measure,
) -> Result<Stored, ScanProblem> {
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
            write(conn, Some((id, &row)), place, details)?;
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
        write(conn, None, place, details)?;
        Ok(Stored::Added)
    })
    .map_err(|_| ScanProblem::StoreFailed)
}

/// The row a new file whose contents hash to `hash` takes over, as `(id, stored path)`: one whose
/// file `context` shows gone, so a copy elsewhere never takes an unplugged drive's photo.
fn moved_from(
    db: &Database,
    hash: &str,
    context: &ScanContext,
) -> Result<Option<(i64, String)>, AppErrors> {
    let rows = db.search_for_multiple_rows_with_id::<Photo>(
        &[PhotoColumns::FileHash],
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

/// Writes the photo at `place` with `details`: into the row `old` — its id, and the row as it is
/// now — else into a new one. The albums the old row leaves empty go.
fn write(
    conn: &Connection,
    old: Option<(i64, &Photo)>,
    place: &Place,
    details: &PhotoDetails,
) -> Result<(), AppErrors> {
    let directory_id = place.target.directory_id;
    let photo = Photo {
        album_id: albums::album_for(conn, directory_id, &place.target.root, place.path)?,
        directory_id,
        file_path: place.file_path.to_string(),
        format: details.format,
        taken_at: details.taken_at.clone(),
        width: i64::from(details.width),
        height: i64::from(details.height),
        camera: details.camera.clone(),
        has_location: details.has_location,
        fingerprint: place.fingerprint.clone(),
        file_hash: place.hash.to_string(),
    };
    let Some((id, row)) = old else {
        Database::insert_with_connection(conn, &photo)?;
        return Ok(());
    };
    Database::update_multiple_values_with_connection::<Photo>(
        conn,
        &[
            PhotoColumns::AlbumId,
            PhotoColumns::DirectoryId,
            PhotoColumns::FilePath,
            PhotoColumns::Format,
            PhotoColumns::TakenAt,
            PhotoColumns::Width,
            PhotoColumns::Height,
            PhotoColumns::Camera,
            PhotoColumns::HasLocation,
            PhotoColumns::Fingerprint,
            PhotoColumns::FileHash,
        ],
        &[
            &photo.album_id,
            &photo.directory_id,
            &photo.file_path,
            &photo.format,
            &photo.taken_at,
            &photo.width,
            &photo.height,
            &photo.camera,
            &photo.has_location,
            &photo.fingerprint,
            &photo.file_hash,
        ],
        id,
    )?;
    albums::remove_emptied(conn, &BTreeSet::from([row.album_id]))?;
    Ok(())
}

/// The photo row `id`, if there still is one.
fn read_row(conn: &Connection, id: i64) -> Result<Option<Photo>, DatabaseError> {
    match Database::get_entry_with_connection::<Photo>(conn, id) {
        Ok(row) => Ok(Some(row)),
        Err(DatabaseError::EntryNotFound) => Ok(None),
        Err(error) => Err(error),
    }
}

/// Whether a photo is stored at `file_path`.
fn stored_at(conn: &Connection, file_path: &str) -> Result<bool, DatabaseError> {
    let stored = Database::search_for_single_row_with_connection::<Photo>(
        conn,
        &[PhotoColumns::FilePath],
        &[&file_path],
        QuerySeparator::And,
    )?;
    Ok(stored.is_some())
}

/// Deletes the photos of the available directories this scan read whose files no walk met, then
/// the albums they leave empty; answers how many photos went.
fn remove_lost(conn: &Connection, context: &ScanContext) -> Result<usize, DatabaseError> {
    let mut removed = 0;
    let mut albums = BTreeSet::new();
    for directory_id in context.available_directories() {
        let photos = Database::search_for_multiple_rows_with_id_with_connection::<Photo>(
            conn,
            &[PhotoColumns::DirectoryId],
            &[&directory_id],
            QuerySeparator::And,
        )?;
        for photo in photos {
            if context.lost(Some(directory_id), &photo.data.file_path) {
                Database::remove_entry_with_connection::<Photo>(conn, photo.id)?;
                albums.insert(photo.data.album_id);
                removed += 1;
            }
        }
    }
    albums::remove_emptied(conn, &albums)?;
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
    use std::{fs::File, time::SystemTime};

    use exif::Tag;
    use image::ImageFormat;

    use super::*;
    use crate::{
        photo_models::PhotoFormat,
        test_support::{
            add_photo_directory, column, exif_block, jpeg, jpeg_claiming, jpeg_with,
            photos_database, root, scan_all, scan_with_photos, scan_with_threads, text,
            TURNED_HEIC,
        },
    };
    use bookserver_core::{
        data_models::scan_model::{ScanFailure, ScanScope},
        error_types::ScanError,
        test_support::{encoded_image, TempDatabase, TempDir},
    };

    /// A photo library's folder and the database it is scanned into.
    struct Library {
        dir: TempDir,
        root: PathBuf,
        temp: TempDatabase,
        directory: i64,
    }

    impl Library {
        fn new() -> Self {
            let dir = TempDir::new();
            let root = root(&dir);
            let temp = photos_database();
            let directory = add_photo_directory(&temp.db, &root);
            Library {
                dir,
                root,
                temp,
                directory,
            }
        }

        /// Writes a file at `relative`; answers its path as a scan finds it.
        fn write(&self, relative: &str, contents: &[u8]) -> PathBuf {
            self.dir.write(relative, contents);
            self.root.join(relative)
        }

        fn scan(&self) -> ScanReport {
            scan_all(&self.temp.db)
        }

        /// The photo stored at `path`, with its id.
        fn photo(&self, path: &Path) -> Option<WithId<Photo>> {
            self.temp
                .db
                .search_for_single_row_with_id(
                    &[PhotoColumns::FilePath],
                    &[&path.to_string_lossy()],
                    QuerySeparator::And,
                )
                .unwrap()
        }

        fn id(&self, path: &Path) -> Option<i64> {
            self.photo(path).map(|photo| photo.id)
        }

        /// The files in the thumbnail folder, by name.
        fn thumbnails(&self) -> Vec<String> {
            let folder = self.temp.db.folder().join("photos_thumbnails");
            let Ok(entries) = fs::read_dir(folder) else {
                return Vec::new();
            };
            let mut names: Vec<String> = entries
                .map(|entry| entry.unwrap().file_name().into_string().unwrap())
                .collect();
            names.sort();
            names
        }

        /// Where the thumbnail of the photo stored at `path` lies.
        fn thumbnail(&self, path: &Path) -> PathBuf {
            let hash = self.photo(path).unwrap().data.file_hash;
            Thumbnails::of(&self.temp.db).path_of(&hash)
        }

        fn stored(&self) -> usize {
            column::<i64>(&self.temp.db, "SELECT id FROM photos_items").len()
        }

        /// The folder names of the albums, by path.
        fn albums(&self) -> Vec<String> {
            let paths: Vec<String> = column(
                &self.temp.db,
                "SELECT path FROM photos_albums ORDER BY path",
            );
            paths
                .iter()
                .map(|path| {
                    let name = Path::new(path).file_name().unwrap();
                    name.to_string_lossy().into_owned()
                })
                .collect()
        }

        fn failure(&self, relative_path: &str, error_key: ScanProblem) -> ScanFailure {
            ScanFailure {
                directory_id: self.directory,
                relative_path: relative_path.to_string(),
                error_key,
            }
        }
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

    #[test]
    fn a_new_photo_is_stored_with_what_its_file_states() {
        let library = Library::new();
        let path = library.write("Trips/1.heic", TURNED_HEIC);

        let report = library.scan();

        assert_eq!(counts(&report), (1, 0, 0, 0, 0), "{report:?}");
        assert!(report.failures.is_empty(), "{:?}", report.failures);
        let photo = library.photo(&path).unwrap().data;
        let album: Vec<i64> = column(&library.temp.db, "SELECT id FROM photos_albums");
        assert!(photo.fingerprint.is_some());
        assert_eq!(
            photo,
            Photo {
                album_id: album[0],
                directory_id: library.directory,
                file_path: path.to_string_lossy().into_owned(),
                format: PhotoFormat::Heic,
                taken_at: "2021-03-04T05:06:07".to_string(),
                width: 48,
                height: 64,
                camera: Some("Testmaker Model 1".to_string()),
                has_location: true,
                fingerprint: photo.fingerprint.clone(),
                file_hash: photo.file_hash.clone(),
            }
        );
    }

    #[test]
    fn a_rescan_reads_no_file_and_changes_nothing() {
        let library = Library::new();
        library.write("a/1.jpg", &jpeg(6, 4));
        library.write("2.jpg", &jpeg(7, 4));
        library.scan();

        let second = library.scan();

        assert_eq!(counts(&second), (0, 0, 2, 0, 0));
        assert_eq!(second.measures.bytes_hashed, 0, "no file was read");
    }

    #[test]
    fn a_touched_photo_is_read_once_more_and_keeps_its_row() {
        let library = Library::new();
        let dated = exif_block(&[text(Tag::DateTimeOriginal, "2021:03:04 05:06:07")]);
        let path = library.write("1.jpg", &jpeg_with(6, 4, dated));
        library.scan();
        let before = library.photo(&path).unwrap();
        File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(SystemTime::now() + Duration::from_secs(60))
            .unwrap();

        let touched = library.scan();
        let after = library.scan();

        assert_eq!(counts(&touched), (0, 0, 1, 0, 0));
        assert!(touched.measures.bytes_hashed > 0);
        let mut stored = library.photo(&path).unwrap();
        assert_ne!(stored.data.fingerprint, before.data.fingerprint);
        stored.data.fingerprint = before.data.fingerprint.clone();
        assert_eq!((stored.id, stored.data), (before.id, before.data));
        assert_eq!(after.measures.bytes_hashed, 0, "its fingerprint was kept");
    }

    #[test]
    fn a_changed_photo_is_read_again_into_its_row() {
        let library = Library::new();
        let path = library.write("a/1.jpg", &jpeg(6, 4));
        library.scan();
        let id = library.id(&path);
        library.write("a/1.jpg", TURNED_HEIC);

        let report = library.scan();

        assert_eq!(counts(&report), (0, 1, 0, 0, 0));
        let changed = library.photo(&path).unwrap();
        assert_eq!(Some(changed.id), id);
        assert_eq!(changed.data.format, PhotoFormat::Heic);
        assert_eq!((changed.data.width, changed.data.height), (48, 64));
        assert!(changed.data.has_location);
        assert_eq!(library.albums(), ["a"], "its album stays");
    }

    #[test]
    fn a_moved_photo_keeps_its_row_and_its_old_album_goes() {
        let library = Library::new();
        let old = library.write("a/1.jpg", &jpeg(6, 4));
        library.scan();
        let id = library.id(&old);
        let new = library.root.join("b/renamed.jpg");
        fs::create_dir_all(new.parent().unwrap()).unwrap();
        fs::rename(&old, &new).unwrap();

        let report = library.scan();

        assert_eq!(counts(&report), (0, 0, 0, 1, 0));
        assert_eq!(library.id(&new), id);
        assert_eq!(library.id(&old), None);
        assert_eq!(library.albums(), ["b"]);
    }

    #[test]
    fn a_renamed_folder_is_a_new_album_of_the_same_photos() {
        let library = Library::new();
        let old = [
            library.write("Trip/1.jpg", &jpeg(6, 4)),
            library.write("Trip/Rome/2.jpg", &jpeg(7, 4)),
        ];
        library.scan();
        let ids = old.map(|path| library.id(&path));
        fs::rename(library.root.join("Trip"), library.root.join("Italy")).unwrap();

        let report = library.scan();

        assert_eq!(counts(&report), (0, 0, 0, 2, 0));
        let new = ["Italy/1.jpg", "Italy/Rome/2.jpg"].map(|path| library.root.join(path));
        assert_eq!(new.map(|path| library.id(&path)), ids);
        assert_eq!(library.albums(), ["Italy", "Rome"]);
    }

    #[test]
    fn a_copy_gets_a_row_of_its_own() {
        let library = Library::new();
        let first = library.write("a/1.jpg", &jpeg(6, 4));
        library.scan();
        let id = library.id(&first);
        let copy = library.write("b/1.jpg", &jpeg(6, 4));

        let report = library.scan();

        assert_eq!(counts(&report), (1, 0, 1, 0, 0));
        assert_eq!(library.id(&first), id);
        assert!(library.id(&copy).is_some_and(|copy| Some(copy) != id));
    }

    #[test]
    fn a_deleted_photo_goes_with_the_album_it_left_empty() {
        let library = Library::new();
        let gone = library.write("a/1.jpg", &jpeg(6, 4));
        let kept = library.write("b/2.jpg", &jpeg(7, 4));
        library.scan();
        fs::remove_file(&gone).unwrap();

        let report = library.scan();

        assert_eq!(counts(&report), (0, 0, 1, 0, 1));
        assert_eq!(library.id(&gone), None);
        assert!(library.id(&kept).is_some());
        assert_eq!(library.albums(), ["b"]);
    }

    #[test]
    fn a_missing_directory_deletes_nothing_and_is_reported() {
        let library = Library::new();
        library.write("a/1.jpg", &jpeg(6, 4));
        library.scan();
        let unplugged = TempDir::new();
        fs::rename(&library.root, unplugged.path()).unwrap();

        let report = library.scan();

        assert_eq!(counts(&report), (0, 0, 0, 0, 0));
        assert_eq!(
            report.failures,
            [library.failure("", ScanProblem::DirectoryMissing)]
        );
        assert_eq!((library.stored(), library.albums().len()), (1, 1));
    }

    #[test]
    fn an_emptied_directory_deletes_nothing_as_an_unplugged_drives_mount_point() {
        let library = Library::new();
        library.write("a/1.jpg", &jpeg(6, 4));
        library.scan();
        fs::remove_dir_all(library.root.join("a")).unwrap();

        let report = library.scan();

        assert_eq!(report.removed, 0);
        assert_eq!((library.stored(), library.albums().len()), (1, 1));
    }

    #[cfg(unix)]
    #[test]
    fn an_unreadable_folder_keeps_its_photos_and_is_reported() {
        use std::os::unix::fs::PermissionsExt;
        let library = Library::new();
        library.write("open/1.jpg", &jpeg(6, 4));
        library.write("locked/2.jpg", &jpeg(7, 4));
        library.scan();
        let locked = library.root.join("locked");
        let set_mode = |mode| {
            fs::set_permissions(&locked, fs::Permissions::from_mode(mode)).unwrap();
        };
        set_mode(0o000);

        let report = library.scan();
        // So that the folder can be deleted again.
        set_mode(0o755);

        assert_eq!(counts(&report), (0, 0, 1, 0, 0));
        assert_eq!(
            report.failures,
            [library.failure("locked", ScanProblem::FolderUnreadable)]
        );
        assert_eq!(library.stored(), 2);
    }

    #[test]
    fn a_scan_of_one_folder_touches_only_that_one() {
        let library = Library::new();
        let inside = library.write("a/1.jpg", &jpeg(6, 4));
        let outside = library.write("b/2.jpg", &jpeg(7, 4));
        library.write("a/3.jpg", &jpeg(8, 4));
        library.scan();
        fs::remove_file(&inside).unwrap();
        fs::remove_file(&outside).unwrap();
        let unseen = library.write("b/4.jpg", &jpeg(9, 4));

        let report = scan_with_photos(
            &library.temp.db,
            &ScanScope::Folders(BTreeSet::from([library.root.join("a")])),
            &Heartbeat::default(),
            &mut |_| {},
        )
        .unwrap();

        assert_eq!(counts(&report), (0, 0, 1, 0, 1));
        assert_eq!(library.id(&inside), None);
        assert!(library.id(&outside).is_some());
        assert_eq!(library.id(&unseen), None);
    }

    #[cfg(unix)]
    #[test]
    fn hidden_files_symlinks_and_other_files_are_never_photos() {
        use std::os::unix::fs::symlink;
        let library = Library::new();
        let outside = TempDir::new();
        let photo = library.write("a.jpg", &jpeg(6, 4));
        for name in [
            ".hidden.jpg",
            "._a.jpg",
            ".Trashes/c.jpg",
            "clip.mov",
            "a.txt",
        ] {
            library.write(name, &jpeg(7, 4));
        }
        let private = outside.write("private.jpg", &jpeg(8, 4));
        symlink(&private, library.root.join("link.jpg")).unwrap();
        symlink(outside.path(), library.root.join("Linked")).unwrap();
        symlink(&library.root, library.root.join("Loop")).unwrap();

        let report = library.scan();

        assert_eq!(counts(&report), (1, 0, 0, 0, 0));
        assert!(report.failures.is_empty(), "{:?}", report.failures);
        assert!(library.id(&photo).is_some());
    }

    #[test]
    fn a_file_that_is_no_picture_or_too_large_is_reported_and_costs_no_other() {
        let library = Library::new();
        library.write("a/huge.jpg", &jpeg_claiming(20_000, 20_000));
        library.write("a/text.jpg", b"only a text file");
        let good = library.write("b/1.jpg", &jpeg(6, 4));

        let report = library.scan();

        assert_eq!(counts(&report), (1, 0, 0, 0, 0));
        assert_eq!(
            report.failures,
            [
                library.failure("a/huge.jpg", ScanProblem::PictureTooLarge),
                library.failure("a/text.jpg", ScanProblem::PictureUnreadable),
            ]
        );
        assert!(library.id(&good).is_some());
        assert_eq!(library.albums(), ["b"], "no album for what wasn't stored");
    }

    #[test]
    fn a_stored_photo_whose_file_turns_unreadable_keeps_its_row() {
        let library = Library::new();
        let path = library.write("1.jpg", &jpeg(6, 4));
        library.scan();
        let before = library.photo(&path).unwrap();
        library.write("1.jpg", b"damaged");

        let damaged = library.scan();

        assert_eq!(counts(&damaged), (0, 0, 0, 0, 0));
        assert_eq!(
            damaged.failures,
            [library.failure("1.jpg", ScanProblem::PictureUnreadable)]
        );
        let kept = library.photo(&path).unwrap();
        assert_eq!((kept.id, kept.data), (before.id, before.data));

        library.write("1.jpg", &jpeg(9, 4));
        assert_eq!(counts(&library.scan()), (0, 1, 0, 0, 0));
        assert_eq!(library.id(&path), Some(before.id));
    }

    #[test]
    fn a_scan_given_up_on_adds_and_removes_nothing() {
        let library = Library::new();
        let lost = library.write("1.jpg", &jpeg(6, 4));
        library.scan();
        fs::remove_file(&lost).unwrap();
        let new = library.write("2.jpg", &jpeg(7, 4));
        let heartbeat = Heartbeat::default();
        heartbeat.give_up();

        let result = scan_with_photos(&library.temp.db, &ScanScope::All, &heartbeat, &mut |_| {});

        assert!(matches!(result, Err(AppErrors::Scan(ScanError::GivenUp))));
        assert!(library.id(&lost).is_some(), "the lost row stays");
        assert_eq!(library.id(&new), None);
    }

    #[test]
    fn a_scan_tells_what_it_found_then_how_far_it_got() {
        let library = Library::new();
        library.write("1.jpg", &jpeg(6, 4));
        library.write("2.jpg", b"no picture");
        let mut heard = Vec::new();

        scan_with_photos(
            &library.temp.db,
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
        let last = ScanProgress {
            added: 1,
            failed: 1,
            ..found
        };
        assert_eq!(heard.last(), Some(&last));
    }

    /// A PNG whose header can be read and whose pixels can't.
    fn damaged() -> Vec<u8> {
        let mut png = encoded_image(ImageFormat::Png, 200, 200);
        png.truncate(png.len() / 2);
        png
    }

    #[test]
    fn each_photo_gets_a_thumbnail_once_and_copies_share_one() {
        let library = Library::new();
        let paths = [
            library.write("a/1.jpg", &jpeg(6, 4)),
            library.write("a/2.heic", TURNED_HEIC),
        ];
        library.write("b/copy.jpg", &jpeg(6, 4));

        library.scan();

        assert_eq!(library.stored(), 3);
        assert_eq!(library.thumbnails().len(), 2);
        let written = paths.map(|path| {
            let thumbnail = library.thumbnail(&path);
            let time = fs::metadata(&thumbnail).unwrap().modified().unwrap();
            (thumbnail, time)
        });
        library.scan();
        for (thumbnail, time) in written {
            let now = fs::metadata(&thumbnail).unwrap().modified().unwrap();
            assert_eq!(now, time, "it wasn't written again");
        }
    }

    #[test]
    fn a_missing_thumbnail_is_made_again_and_its_photo_left_as_it_is() {
        let library = Library::new();
        let path = library.write("1.jpg", &jpeg(6, 4));
        let other = library.write("2.jpg", &jpeg(7, 4));
        library.scan();
        let before = library.photo(&path).unwrap().data;
        fs::write(library.thumbnail(&other), b"kept").unwrap();
        fs::remove_file(library.thumbnail(&path)).unwrap();

        let report = library.scan();

        assert_eq!(counts(&report), (0, 0, 2, 0, 0));
        assert!(library.thumbnail(&path).is_file());
        assert_eq!(library.photo(&path).unwrap().data, before);
        assert_eq!(fs::read(library.thumbnail(&other)).unwrap(), b"kept");
    }

    #[test]
    fn a_moved_photo_keeps_its_thumbnail_and_a_changed_one_gets_another() {
        let library = Library::new();
        let old = library.write("a/1.jpg", &jpeg(6, 4));
        library.scan();
        let first = library.thumbnail(&old);
        fs::write(&first, b"the first").unwrap();
        let new = library.root.join("2.jpg");
        fs::rename(&old, &new).unwrap();

        library.scan();
        assert_eq!(library.thumbnail(&new), first);
        assert_eq!(fs::read(&first).unwrap(), b"the first");

        library.write("2.jpg", &jpeg(9, 4));
        library.scan();
        assert_ne!(library.thumbnail(&new), first);
        assert!(library.thumbnail(&new).is_file());
        assert_eq!(library.thumbnails().len(), 1, "the first one went");
    }

    #[test]
    fn a_thumbnail_goes_with_the_last_photo_of_its_contents() {
        let library = Library::new();
        library.write("keep.jpg", &jpeg(9, 4));
        let copies = ["a.jpg", "b.jpg"].map(|name| library.write(name, &jpeg(6, 4)));
        library.scan();
        let thumbnail = library.thumbnail(&copies[0]);

        fs::remove_file(&copies[0]).unwrap();
        library.scan();
        assert!(thumbnail.is_file(), "a copy still shows it");

        fs::remove_file(&copies[1]).unwrap();
        library.scan();
        assert!(!thumbnail.exists());
        assert_eq!(library.thumbnails().len(), 1);
    }

    #[test]
    fn a_missing_directory_keeps_its_thumbnails_and_a_removed_ones_go_at_the_next_scan() {
        let library = Library::new();
        library.write("a/1.jpg", &jpeg(6, 4));
        library.scan();
        let unplugged = TempDir::new();
        fs::rename(&library.root, unplugged.path()).unwrap();

        library.scan();
        assert_eq!(library.thumbnails().len(), 1);

        library
            .temp
            .db
            .setup_new_transaction(|conn| {
                conn.execute("DELETE FROM directories", []).unwrap();
                Ok(())
            })
            .unwrap();
        library.scan();
        assert!(library.thumbnails().is_empty());
    }

    #[test]
    fn a_write_cut_short_leaves_a_file_the_next_scan_deletes() {
        let library = Library::new();
        let path = library.write("1.jpg", &jpeg(6, 4));
        library.scan();
        let partial = library.thumbnail(&path).with_file_name(".x.jpg.1.partial");
        fs::write(&partial, b"half").unwrap();

        library.scan();

        assert!(!partial.exists());
        assert!(library.thumbnail(&path).is_file());
    }

    #[test]
    fn a_photo_that_cant_be_unpacked_is_stored_reported_and_tried_again() {
        let library = Library::new();
        let path = library.write("1.png", &damaged());
        let good = library.write("2.jpg", &jpeg(6, 4));
        let failure = library.failure("1.png", ScanProblem::ThumbnailFailed);

        let first = library.scan();
        let second = library.scan();

        assert_eq!(counts(&first), (1, 0, 0, 0, 0));
        assert_eq!(first.failures, std::slice::from_ref(&failure));
        assert_eq!(counts(&second), (0, 0, 1, 0, 0));
        assert_eq!(second.failures, [failure]);
        let photo = library.photo(&path).unwrap().data;
        assert_eq!((photo.width, photo.height), (200, 200));
        assert!(library.thumbnail(&good).is_file());
        assert_eq!(library.thumbnails().len(), 1);
    }

    #[test]
    fn a_thumbnail_that_cant_be_written_costs_no_photo() {
        let library = Library::new();
        library.write("1.jpg", &jpeg(6, 4));
        let folder = library.temp.db.folder().join("photos_thumbnails");
        fs::write(&folder, b"a file where the folder belongs").unwrap();

        let report = library.scan();
        assert_eq!(
            report.failures,
            [library.failure("1.jpg", ScanProblem::ThumbnailFailed)]
        );
        assert_eq!(library.stored(), 1);

        fs::remove_file(&folder).unwrap();
        assert!(library.scan().failures.is_empty());
        assert_eq!(library.thumbnails().len(), 1);
    }

    #[test]
    fn a_scan_given_up_on_writes_and_deletes_no_thumbnail() {
        let library = Library::new();
        let path = library.write("1.jpg", &jpeg(6, 4));
        library.scan();
        let thumbnails = Thumbnails::of(&library.temp.db);
        let stray = thumbnails.path_of("stray");
        fs::write(&stray, b"named by no photo").unwrap();
        let heartbeat = Heartbeat::default();
        heartbeat.give_up();

        let made = thumbnails.make_missing(&path, "new", &Unpacking::on(1), &heartbeat);
        let tidied = thumbnails.remove_unnamed(&library.temp.db, &heartbeat);

        assert_eq!(made, Err(ScanProblem::Stalled));
        assert!(!thumbnails.path_of("new").exists());
        assert!(tidied.is_err());
        assert!(stray.is_file());
    }

    /// A photo library scanned by `threads` threads, then changed and scanned again: what both
    /// scans did, and every row and thumbnail they left.
    fn end_state(threads: usize) -> (Vec<ScanReport>, Vec<String>, Vec<String>) {
        let library = Library::new();
        let scan = || {
            let mut report = scan_with_threads(
                threads,
                &library.temp.db,
                &ScanScope::All,
                &Heartbeat::default(),
                &mut |_| {},
            )
            .unwrap();
            report.measures = Default::default();
            report
        };
        // The largest first, so that the photos behind it are read before it is.
        library.write("a.jpg", &jpeg(1500, 1200));
        for n in 1..=20 {
            library.write(&format!("Trip/{n:02}.jpg"), &jpeg(n, 4));
            library.write(&format!("Copies/{n:02}.jpg"), &jpeg(300, 200));
        }
        library.write("Phone/1.heic", TURNED_HEIC);
        library.write("Broken/1.png", &damaged());
        library.write("Broken/2.jpg", b"no picture");
        library.write("Lost.jpg", &jpeg(50, 4));
        let first = scan();

        let at = |name: &str| library.root.join(name);
        fs::copy(at("Lost.jpg"), at("Found a.jpg")).unwrap();
        fs::rename(at("Lost.jpg"), at("Found b.jpg")).unwrap();
        fs::remove_file(at("Trip/03.jpg")).unwrap();
        fs::rename(at("Trip/04.jpg"), at("Copies/moved.jpg")).unwrap();
        library.write("Trip/05.jpg", &jpeg(60, 4));
        let second = scan();

        let rows = column(
            &library.temp.db,
            "SELECT id || ' ' || replace(file_path, (SELECT path FROM directories), '') || ' ' || \
             album_id || ' ' || width || ' ' || file_hash FROM photos_items ORDER BY id",
        );
        (vec![first, second], rows, library.thumbnails())
    }

    #[test]
    fn a_scan_ends_the_same_on_one_thread_and_on_several() {
        let one = end_state(1);

        assert_eq!(counts(&one.0[0]), (43, 0, 0, 0, 0));
        assert_eq!(counts(&one.0[1]), (1, 1, 39, 2, 1));
        assert_eq!(one.0[0].failures.len(), 2);
        for _ in 0..3 {
            assert_eq!(end_state(8), one);
        }
    }
}
