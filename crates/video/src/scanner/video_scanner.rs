//! Video's scanner: each movie's or show's folder the core hands it walked once, each video in it
//! asked about through ffprobe, several at once, then stored in a transaction of its own with the
//! movie or the episodes its name says it is, the files no walk met deleted where the drive is
//! surely there, and the pictures beside them copied.

use std::{
    collections::HashMap,
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, Instant},
};

use blake3::Hasher;
use rusqlite::Connection;
use tracing::{info, warn};

use crate::{
    database_related_scripts::db_video::{self, WorkFiles},
    scanner::{
        ffprobe::{Ffprobe, Probed},
        names::{self, EpisodeName, Episodes, MovieName, WorkName},
        pictures::{self, Beside},
        subtitles::{self, Subtitle},
    },
    video_models::{
        Episode, EpisodeColumns, Movie, Season, SeasonColumns, Show, Track, VideoFile,
        VideoFileColumns, Work, WorkColumns,
    },
};
use bookserver_core::{
    data_models::{
        models::{Directory, LibraryMetadata, LibraryType, QuerySeparator, WithId},
        scan_model::{ScanFailure, ScanProblem, ScanProgress, ScanReport},
    },
    db::Database,
    error_types::{AppErrors, DatabaseError},
    scanner::{
        cover_image_retriever::Covers,
        file_scan::{record_ahead, walk, Stored, Walk},
        found_files::{file_fingerprint, ScanContext},
        heartbeat::Heartbeat,
        lock,
        measure::Measure,
        read_ahead::threads_for,
        scan::{self, ScanTarget},
    },
};

/// How much of a video's start and of its end its hash covers: a film of 60 GB is never read whole.
const HASHED_END: u64 = 1024 * 1024;

/// Scans `targets` — video's folders of the scan, as [`scan::Scanner::scan`] hands them over — and
/// answers what it did and where its time went. Without a working `ffprobe` nothing is read and
/// nothing deleted. `progress` hears how many videos the walk found, then how far the scan got
/// after each. `heartbeat` hears every step; once the worker gives up on the scan, it writes
/// nothing more. Up to `threads` threads read videos at once, while this one stores them in the
/// order the walk found them.
pub fn scan(
    db: &Database,
    covers: &Covers,
    ffprobe: &Ffprobe,
    targets: &[ScanTarget],
    threads: usize,
    heartbeat: &Heartbeat,
    progress: &mut dyn FnMut(ScanProgress),
) -> Result<ScanReport, AppErrors> {
    let mut report = ScanReport::default();
    if targets.is_empty() {
        return Ok(report);
    }
    if let Err(reason) = ffprobe.version() {
        warn!("Movies and shows aren't scanned: {reason}");
        report.failures = targets
            .iter()
            .map(|target| {
                let problem = ScanProblem::FfprobeMissing;
                ScanFailure::at(target.directory_id, &target.root, &target.folder, problem)
            })
            .collect();
        return Ok(report);
    }

    let started = Instant::now();
    let measure = Measure::default();
    let latest_year = names::latest_year();
    let looking_up = Mutex::new(());
    // Every folder is walked before any video is read, so the progress knows how many there are.
    let mut parts = Vec::new();
    for target in widened(targets) {
        heartbeat.in_directory(target.directory_id, &target.root);
        let kind = Kind::of(db, target.directory_id)?;
        parts.push(measure.time(&measure.walk, || Part::walked(target, kind, heartbeat)));
    }
    let found = parts.iter().map(|part| part.videos.len()).sum();
    progress(ScanProgress {
        found,
        ..ScanProgress::default()
    });
    let mut context = ScanContext::default();
    for part in &parts {
        let videos = part.videos.iter().map(PathBuf::as_path);
        context.add(&part.target, videos, &part.problems);
    }
    for part in &parts {
        let target = &part.target;
        heartbeat.in_directory(target.directory_id, &target.root);
        measure.read_by(threads_for(threads, part.videos.len()));
        let reading = Reading {
            db,
            ffprobe,
            part,
            latest_year,
            heartbeat,
            measure: &measure,
            looking_up: &looking_up,
        };
        let storing = Storing {
            db,
            target,
            context: &context,
            heartbeat,
            measure: &measure,
        };
        let walk = Walk {
            files: part.videos.clone(),
            problems: part.problems.clone(),
        };
        record_ahead(
            &mut report,
            target,
            walk,
            threads,
            |path| reading.read(path),
            // Told by this thread alone: a stalled scan is stuck at the video it waits for.
            |path| heartbeat.at(path),
            |path, read| {
                if heartbeat.given_up() {
                    return Err(ScanProblem::Stalled);
                }
                let began = Instant::now();
                let stored = read.outcome.and_then(|video| storing.store(path, &video));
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
                    read.took + began.elapsed(),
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
    report.removed = measure.time(&measure.store, || {
        scan::transaction(db, heartbeat, |conn| Ok(remove_lost(conn, &context)?))
    })?;
    for part in &parts {
        heartbeat.in_directory(part.target.directory_id, &part.target.root);
        let unread: Vec<PathBuf> = part.problems.iter().map(|(path, _)| path.clone()).collect();
        let beside = Beside {
            pictures: &part.pictures,
            unread: &unread,
        };
        measure.time(&measure.details, || {
            pictures::refresh(db, covers, &part.target, &beside, heartbeat)
        })?;
    }
    report.measures = measure.finish();
    log_ended(&report, found, started.elapsed());
    Ok(report)
}

/// The log line a scan that ran to its end leaves: what it did, and where its time went.
fn log_ended(report: &ScanReport, found: usize, took: Duration) {
    let measures = &report.measures;
    info!(
        "a scan of {found} videos ended in {took:.1?}: {} added, {} updated, {} unchanged, \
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

// === What is read ============================================================

/// `targets`, each widened to the movie's or show's whole folder, the first below its directory: a
/// change in `Season 1` may concern the poster above it. Each folder is there once.
fn widened(targets: &[ScanTarget]) -> Vec<ScanTarget> {
    let mut wide: Vec<ScanTarget> = Vec::new();
    for target in targets {
        let first = target
            .folder
            .strip_prefix(&target.root)
            .ok()
            .and_then(|below| below.iter().next());
        let folder = match first {
            Some(first) => target.root.join(first),
            None => target.root.clone(),
        };
        let target = ScanTarget {
            folder,
            ..target.clone()
        };
        if !wide.contains(&target) {
            wide.push(target);
        }
    }
    let whole: Vec<i64> = wide
        .iter()
        .filter(|target| target.whole())
        .map(|target| target.directory_id)
        .collect();
    wide.retain(|target| target.whole() || !whole.contains(&target.directory_id));
    wide
}

/// What a directory's library holds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Kind {
    Movies,
    Shows,
}

impl Kind {
    fn of(db: &Database, directory_id: i64) -> Result<Kind, AppErrors> {
        let library_id = db.get_entry::<Directory>(directory_id)?.library_id;
        let library_type = match library_id {
            Some(id) => Some(db.get_entry::<LibraryMetadata>(id)?.library_type),
            None => None,
        };
        Ok(Kind::of_library(library_type))
    }

    pub(crate) fn of_library(library_type: Option<LibraryType>) -> Kind {
        match library_type {
            Some(LibraryType::Shows) => Kind::Shows,
            _ => Kind::Movies,
        }
    }
}

/// Whether the scan of the directory at `root` reads the file at `path`, by its name alone.
pub(crate) fn is_read(root: &Path, path: &Path) -> bool {
    let is_ours =
        names::is_video(path) || subtitles::is_subtitle(path) || pictures::is_picture(path);
    is_ours && !names::is_left_out(path.strip_prefix(root).unwrap_or(path))
}

/// What the walk of a target found.
struct Part {
    target: ScanTarget,
    kind: Kind,
    videos: Vec<PathBuf>,
    subtitles: HashMap<PathBuf, Vec<Subtitle>>,
    pictures: Vec<PathBuf>,
    problems: Vec<(PathBuf, ScanProblem)>,
}

impl Part {
    fn walked(target: ScanTarget, kind: Kind, heartbeat: &Heartbeat) -> Part {
        let wanted = |path: &Path| is_read(&target.root, path);
        let walk = walk(&target.root, &target.folder, wanted, heartbeat);
        let (videos, beside): (Vec<_>, Vec<_>) = walk
            .files
            .into_iter()
            .partition(|path| names::is_video(path));
        let (pictures, subtitles): (Vec<_>, Vec<_>) = beside
            .into_iter()
            .partition(|path| pictures::is_picture(path));
        Part {
            subtitles: subtitles::by_video(&target.root, &videos, &subtitles),
            target,
            kind,
            videos,
            pictures,
            problems: walk.problems,
        }
    }
}

/// What the threads that read videos share.
struct Reading<'a> {
    db: &'a Database,
    ffprobe: &'a Ffprobe,
    part: &'a Part,
    latest_year: i64,
    heartbeat: &'a Heartbeat,
    measure: &'a Measure,
    /// Held by a thread while it looks a video up: together the threads take one of the pool's few
    /// connections, and leave the others to requests.
    looking_up: &'a Mutex<()>,
}

/// What a thread read of a found video, and what reading it took.
struct ReadVideo {
    outcome: Result<FoundVideo, ScanProblem>,
    size: Option<u64>,
    took: Duration,
}

/// What a found video changes in the catalog.
enum FoundVideo {
    Nothing,
    /// The file of the row it has, changed since.
    Changed(Box<WithId<VideoFile>>, Box<Contents>),
    New(Box<Contents>),
}

/// A video as it is now.
struct Contents {
    name: Name,
    fingerprint: Option<String>,
    size: u64,
    hash: String,
    probed: Probed,
    /// Its own tracks, then the subtitle files beside it.
    tracks: Vec<Track>,
}

enum Name {
    Movie(MovieName),
    Episode(EpisodeName),
}

impl Reading<'_> {
    /// Reads the video at `path` without writing a row: on any thread, in any order.
    fn read(&self, path: &Path) -> ReadVideo {
        let started = Instant::now();
        let mut size = None;
        let outcome = if self.heartbeat.given_up() {
            Err(ScanProblem::Stalled)
        } else {
            self.read_found(path, &mut size)
        };
        ReadVideo {
            outcome,
            size,
            took: started.elapsed(),
        }
    }

    /// The file is opened only when its fingerprint changed.
    fn read_found(&self, path: &Path, size: &mut Option<u64>) -> Result<FoundVideo, ScanProblem> {
        let measure = self.measure;
        let name = self.named(path)?;
        let subtitles = self
            .part
            .subtitles
            .get(path)
            .map(Vec::as_slice)
            .unwrap_or_default();
        // Taken before the file is read: a change while it is read then shows at the next scan.
        let fingerprint = fingerprint(path, subtitles);
        let stored = {
            let _turn = lock(self.looking_up);
            measure.time(&measure.store, || {
                self.db.search_for_single_row_with_id::<VideoFile>(
                    &[VideoFileColumns::FilePath],
                    &[&path.to_string_lossy()],
                    QuerySeparator::And,
                )
            })
        }
        .map_err(|_| ScanProblem::StoreFailed)?;
        let is_unchanged = |stored: &WithId<VideoFile>| {
            fingerprint.is_some() && fingerprint == stored.data.fingerprint
        };
        if stored.as_ref().is_some_and(is_unchanged) {
            return Ok(FoundVideo::Nothing);
        }
        let (bytes, hash) = measure
            .time(&measure.hash, || {
                short_hash(path, &mut |read| measure.hashed(read))
            })
            .map_err(|error| {
                warn!("{path:?} can't be read: {error}");
                ScanProblem::FileUnreadable
            })?;
        *size = Some(bytes);
        self.heartbeat.beat();
        let mut probed = measure.time(&measure.details, || self.ffprobe.read(path))?;
        self.heartbeat.beat();
        let mut tracks = std::mem::take(&mut probed.tracks);
        tracks.extend(subtitles.iter().map(|subtitle| subtitle.track.clone()));
        let contents = Box::new(Contents {
            name,
            fingerprint,
            size: bytes,
            hash,
            probed,
            tracks,
        });
        Ok(match stored {
            Some(stored) => FoundVideo::Changed(Box::new(stored), contents),
            None => FoundVideo::New(contents),
        })
    }

    fn named(&self, path: &Path) -> Result<Name, ScanProblem> {
        let relative = path.strip_prefix(&self.part.target.root).unwrap_or(path);
        match self.part.kind {
            Kind::Movies => Ok(Name::Movie(names::movie(relative, self.latest_year))),
            Kind::Shows => names::episode(relative, self.latest_year)
                .map(Name::Episode)
                .ok_or(ScanProblem::EpisodeNotRecognised),
        }
    }
}

/// The video's own fingerprint, with those of the subtitle files beside it.
fn fingerprint(path: &Path, subtitles: &[Subtitle]) -> Option<String> {
    let of = |path: &Path| file_fingerprint(&fs::metadata(path).ok()?);
    let own = of(path)?;
    if subtitles.is_empty() {
        return Some(own);
    }
    let mut hasher = Hasher::new();
    for file in subtitles.iter().flat_map(|subtitle| &subtitle.files) {
        hasher.update(format!("{}|{}\n", file.to_string_lossy(), of(file)?).as_bytes());
    }
    Some(format!("{own}+{}", hasher.finalize().to_hex()))
}

/// The size of the file at `path`, and the hash of its size, its start and its end, telling
/// `hashed` the bytes read.
fn short_hash(path: &Path, hashed: &mut dyn FnMut(usize)) -> io::Result<(u64, String)> {
    let mut file = File::open(path)?;
    let size = file.metadata()?.len();
    let mut hasher = Hasher::new();
    hasher.update(&size.to_le_bytes());
    let mut bytes = Vec::new();
    for start in [0, size.saturating_sub(HASHED_END).max(HASHED_END)] {
        file.seek(SeekFrom::Start(start))?;
        bytes.clear();
        (&mut file).take(HASHED_END).read_to_end(&mut bytes)?;
        hasher.update(&bytes);
        hashed(bytes.len());
    }
    Ok((size, hasher.finalize().to_hex().to_string()))
}

// === What is stored ==========================================================

/// The movie or show a stored file played until now.
struct Old {
    id: i64,
    /// Whether no other file of it is in place: then the row goes along with this one.
    is_alone: bool,
}

struct Storing<'a> {
    db: &'a Database,
    target: &'a ScanTarget,
    context: &'a ScanContext,
    heartbeat: &'a Heartbeat,
    measure: &'a Measure,
}

impl Storing<'_> {
    /// Stores the video read at `path` as a new one — or as a moved one, in the row whose file the
    /// scan shows gone — or brings its stored row up to date with it.
    fn store(&self, path: &Path, video: &FoundVideo) -> Result<Stored, ScanProblem> {
        self.measure
            .time(&self.measure.store, || match video {
                FoundVideo::Nothing => Ok(Stored::Unchanged),
                FoundVideo::Changed(stored, contents) => self.refresh(path, stored, contents),
                FoundVideo::New(contents) => self.add(path, contents),
            })
            .map_err(|_| ScanProblem::StoreFailed)
    }

    /// Writes the new `contents` of the `stored` video into its row. A row another write changed
    /// since it was read is left as that write made it.
    fn refresh(
        &self,
        path: &Path,
        stored: &WithId<VideoFile>,
        contents: &Contents,
    ) -> Result<Stored, AppErrors> {
        let old = self.old(stored, contents)?;
        scan::transaction(self.db, self.heartbeat, |conn| {
            if read_row(conn, stored.id)?.is_none_or(|row| row != stored.data) {
                return Ok(Stored::Unchanged);
            }
            self.write(conn, path, contents, Some(stored.id), old.as_ref())?;
            Ok(Stored::Updated)
        })
    }

    /// Stores the video at `path` in the row of one it is the moved file of, else in a new one.
    fn add(&self, path: &Path, contents: &Contents) -> Result<Stored, AppErrors> {
        if let Some(moved) = self.moved_from(&contents.hash)? {
            let old = self.old(&moved, contents)?;
            let taken = scan::transaction(self.db, self.heartbeat, |conn| {
                let is_as_read = read_row(conn, moved.id)?.is_some_and(|row| row == moved.data);
                if !is_as_read || stored_at(conn, path)? {
                    return Ok(false);
                }
                self.write(conn, path, contents, Some(moved.id), old.as_ref())?;
                Ok(true)
            })?;
            if taken {
                return Ok(Stored::Moved);
            }
        }
        scan::transaction(self.db, self.heartbeat, |conn| {
            // Another scan may have stored it since it was looked up.
            if stored_at(conn, path)? {
                return Ok(Stored::Unchanged);
            }
            self.write(conn, path, contents, None, None)?;
            Ok(Stored::Added)
        })
    }

    /// The row a new file that hashes to `hash` takes over: one whose file the scan shows gone, so
    /// a copy elsewhere never takes an unplugged drive's video.
    fn moved_from(&self, hash: &str) -> Result<Option<WithId<VideoFile>>, AppErrors> {
        let rows = self.db.search_for_multiple_rows_with_id::<VideoFile>(
            &[VideoFileColumns::FileHash],
            &[&hash],
            QuerySeparator::And,
        )?;
        for row in rows {
            if self.is_gone(row.data.directory_id, &row.data.file_path)? {
                return Ok(Some(row));
            }
        }
        Ok(None)
    }

    fn is_gone(&self, directory_id: i64, path: &str) -> Result<bool, AppErrors> {
        self.context.gone(self.db, Some(directory_id), path)
    }

    /// The movie or show `file` plays, when `contents` is one of the same kind. Found before the
    /// transaction that needs it: whether a file is gone is asked of the disk.
    fn old(&self, file: &WithId<VideoFile>, contents: &Contents) -> Result<Option<Old>, AppErrors> {
        match &contents.name {
            Name::Movie(_) => self.old_work::<Movie>(file),
            Name::Episode(_) => self.old_work::<Show>(file),
        }
    }

    fn old_work<W: WorkFiles>(&self, file: &WithId<VideoFile>) -> Result<Option<Old>, AppErrors> {
        let found = self.db.read_now(|conn| {
            let Some(id) = db_video::work_of_file::<W>(conn, file.id)? else {
                return Ok(None);
            };
            Ok(Some((id, db_video::files_of_work::<W>(conn, id)?)))
        })?;
        let Some((id, files)) = found else {
            return Ok(None);
        };
        for (directory_id, path) in files {
            if path != file.data.file_path && !self.is_gone(directory_id, &path)? {
                return Ok(Some(Old {
                    id,
                    is_alone: false,
                }));
            }
        }
        Ok(Some(Old { id, is_alone: true }))
    }

    /// Writes the video at `path` with all it holds into the row `row`, else into a new one.
    fn write(
        &self,
        conn: &Connection,
        path: &Path,
        contents: &Contents,
        row: Option<i64>,
        old: Option<&Old>,
    ) -> Result<(), DatabaseError> {
        let directory_id = self.target.directory_id;
        let (movie_id, episodes, version) = match &contents.name {
            Name::Movie(name) => {
                let movie = place::<Movie>(conn, directory_id, &name.movie, old)?;
                (Some(movie), Vec::new(), &name.version)
            }
            Name::Episode(name) => {
                let show = place::<Show>(conn, directory_id, &name.show, old)?;
                (None, place_episodes(conn, show, name)?, &name.version)
            }
        };
        let file = VideoFile {
            directory_id,
            movie_id,
            file_path: path.to_string_lossy().into_owned(),
            version: version.clone(),
            container: contents.probed.container,
            size: i64::try_from(contents.size).unwrap_or(i64::MAX),
            duration_ms: contents.probed.duration_ms,
            bitrate: contents.probed.bitrate,
            fingerprint: contents.fingerprint.clone(),
            file_hash: contents.hash.clone(),
        };
        let id = match row {
            Some(id) => {
                update_file(conn, id, &file)?;
                id
            }
            None => Database::insert_with_connection(conn, &file)?,
        };
        db_video::set_episodes(conn, id, &episodes)?;
        db_video::set_tracks(conn, id, &contents.tracks)?;
        db_video::set_chapters(conn, id, &contents.probed.chapters)
    }
}

/// The movie or show `name` in the directory `directory_id`: the one stored by its key; else the
/// `old` one, renamed, when no other file holds it back; else a new one.
fn place<W: WorkFiles>(
    conn: &Connection,
    directory_id: i64,
    name: &WorkName,
    old: Option<&Old>,
) -> Result<i64, DatabaseError> {
    let match_key = name.match_key();
    let stored = Database::search_for_single_row_with_id_with_connection::<W>(
        conn,
        &[WorkColumns::DirectoryId, WorkColumns::MatchKey],
        &[&directory_id, &match_key],
        QuerySeparator::And,
    )?;
    let renamed = old.filter(|old| old.is_alone).map(|old| old.id);
    match (stored, renamed) {
        (Some(stored), renamed) if renamed != Some(stored.id) => {
            let work: Work = stored.data.into();
            Database::update_multiple_values_with_connection::<W>(
                conn,
                &[
                    WorkColumns::TmdbId,
                    WorkColumns::TvdbId,
                    WorkColumns::ImdbId,
                ],
                &[
                    &name.tmdb_id.or(work.tmdb_id),
                    &name.tvdb_id.or(work.tvdb_id),
                    &name.imdb_id.as_ref().or(work.imdb_id.as_ref()),
                ],
                stored.id,
            )?;
            Ok(stored.id)
        }
        (_, Some(id)) => {
            Database::update_multiple_values_with_connection::<W>(
                conn,
                &[
                    WorkColumns::DirectoryId,
                    WorkColumns::Title,
                    WorkColumns::Year,
                    WorkColumns::MatchKey,
                    WorkColumns::TmdbId,
                    WorkColumns::TvdbId,
                    WorkColumns::ImdbId,
                ],
                &[
                    &directory_id,
                    &name.title,
                    &name.year,
                    &match_key,
                    &name.tmdb_id,
                    &name.tvdb_id,
                    &name.imdb_id,
                ],
                id,
            )?;
            Ok(id)
        }
        (_, None) => Database::insert_with_connection(
            conn,
            &W::from(Work {
                directory_id,
                title: name.title.clone(),
                year: name.year,
                match_key,
                tmdb_id: name.tmdb_id,
                tvdb_id: name.tvdb_id,
                imdb_id: name.imdb_id.clone(),
                poster_image: None,
                backdrop_image: None,
                pictures_fingerprint: None,
            }),
        ),
    }
}

/// The episodes of the show `show_id` that `name` names, in its order, those not stored yet made.
fn place_episodes(
    conn: &Connection,
    show_id: i64,
    name: &EpisodeName,
) -> Result<Vec<i64>, DatabaseError> {
    let season = Database::search_for_single_row_with_id_with_connection::<Season>(
        conn,
        &[SeasonColumns::ShowId, SeasonColumns::Number],
        &[&show_id, &name.season],
        QuerySeparator::And,
    )?;
    let season_id = match season {
        Some(season) => season.id,
        None => Database::insert_with_connection(
            conn,
            &Season {
                show_id,
                number: name.season,
                poster_image: None,
                pictures_fingerprint: None,
            },
        )?,
    };
    let known: Vec<(Option<i64>, Option<String>)> = match &name.episodes {
        Episodes::Numbers(numbers) => numbers.iter().map(|number| (Some(*number), None)).collect(),
        Episodes::Aired(day) => vec![(None, Some(day.clone()))],
    };
    let is_alone = known.len() == 1;
    known
        .into_iter()
        .map(|(number, aired_on)| {
            let stored = match &aired_on {
                Some(day) => Database::search_for_single_row_with_id_with_connection::<Episode>(
                    conn,
                    &[EpisodeColumns::SeasonId, EpisodeColumns::AiredOn],
                    &[&season_id, day],
                    QuerySeparator::And,
                ),
                None => Database::search_for_single_row_with_id_with_connection::<Episode>(
                    conn,
                    &[EpisodeColumns::SeasonId, EpisodeColumns::Number],
                    &[&season_id, &number],
                    QuerySeparator::And,
                ),
            }?;
            let Some(stored) = stored else {
                return Database::insert_with_connection(
                    conn,
                    &Episode {
                        season_id,
                        number,
                        aired_on,
                        title: name.title.clone(),
                        still_image: None,
                        pictures_fingerprint: None,
                    },
                );
            };
            // The title of a file of several episodes says less than that of one's own file.
            if name.title.is_some() && (is_alone || stored.data.title.is_none()) {
                Database::update_value_with_connection::<Episode>(
                    conn,
                    EpisodeColumns::Title,
                    &name.title,
                    stored.id,
                )?;
            }
            Ok(stored.id)
        })
        .collect()
}

fn update_file(conn: &Connection, id: i64, file: &VideoFile) -> Result<(), DatabaseError> {
    Database::update_multiple_values_with_connection::<VideoFile>(
        conn,
        &[
            VideoFileColumns::DirectoryId,
            VideoFileColumns::MovieId,
            VideoFileColumns::FilePath,
            VideoFileColumns::Version,
            VideoFileColumns::Container,
            VideoFileColumns::Size,
            VideoFileColumns::DurationMs,
            VideoFileColumns::Bitrate,
            VideoFileColumns::Fingerprint,
            VideoFileColumns::FileHash,
        ],
        &[
            &file.directory_id,
            &file.movie_id,
            &file.file_path,
            &file.version,
            &file.container,
            &file.size,
            &file.duration_ms,
            &file.bitrate,
            &file.fingerprint,
            &file.file_hash,
        ],
        id,
    )
    .map(drop)
}

/// The file row `id`, if there still is one.
fn read_row(conn: &Connection, id: i64) -> Result<Option<VideoFile>, DatabaseError> {
    match Database::get_entry_with_connection::<VideoFile>(conn, id) {
        Ok(row) => Ok(Some(row)),
        Err(DatabaseError::EntryNotFound) => Ok(None),
        Err(error) => Err(error),
    }
}

/// Whether a video is stored at `path`.
fn stored_at(conn: &Connection, path: &Path) -> Result<bool, DatabaseError> {
    let stored = Database::search_for_single_row_with_connection::<VideoFile>(
        conn,
        &[VideoFileColumns::FilePath],
        &[&path.to_string_lossy()],
        QuerySeparator::And,
    )?;
    Ok(stored.is_some())
}

/// Deletes the files of the available directories this scan read that no walk met, then what no
/// file plays any more; answers how many files went.
fn remove_lost(conn: &Connection, context: &ScanContext) -> Result<usize, DatabaseError> {
    let mut removed = 0;
    for directory_id in context.available_directories() {
        let files = Database::search_for_multiple_rows_with_id_with_connection::<VideoFile>(
            conn,
            &[VideoFileColumns::DirectoryId],
            &[&directory_id],
            QuerySeparator::And,
        )?;
        for file in files {
            if context.lost(Some(directory_id), &file.data.file_path) {
                Database::remove_entry_with_connection::<VideoFile>(conn, file.id)?;
                removed += 1;
            }
        }
    }
    db_video::remove_emptied(conn)?;
    Ok(removed)
}

#[cfg(test)]
mod tests {
    use bookserver_core::{
        data_models::scan_model::ScanScope,
        models::LibraryType::{Movies, Shows},
        scanner::heartbeat::Heartbeat,
        test_support::TempDir,
    };

    use super::*;
    use crate::{
        scanner::ffprobe::stand_in,
        test_support::{scanned_by, ScannedFolder},
    };

    const FILES: &str = "SELECT id, movie_id, version FROM video_files ORDER BY file_path";
    const MOVIES: &str = "SELECT id, title, year FROM video_movies ORDER BY id";
    const SHOWS: &str = "SELECT id, title, year FROM video_shows ORDER BY id";
    /// Season, number, day, title and id.
    const EPISODES: &str = "SELECT seasons.number, episodes.number, aired_on, title, episodes.id \
        FROM video_episodes AS episodes JOIN video_seasons AS seasons ON seasons.id = season_id \
        ORDER BY seasons.number, episodes.number, aired_on";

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

    fn failures(report: &ScanReport) -> Vec<(&str, ScanProblem)> {
        report
            .failures
            .iter()
            .map(|failure| (failure.relative_path.as_str(), failure.error_key))
            .collect()
    }

    #[test]
    fn a_new_movie_is_stored_with_what_its_file_holds() {
        let folder = ScannedFolder::of(Movies);
        folder.write("Heat (1995) {tmdb-949}/Heat (1995) - 4K.mkv", "heat");

        let report = folder.scan();

        assert_eq!(counts(&report), (1, 0, 0, 0, 0), "{report:?}");
        assert!(report.failures.is_empty());
        assert_eq!(
            folder.rows("SELECT title, year, match_key, tmdb_id FROM video_movies"),
            ["Heat|1995|heat (1995)|949"]
        );
        assert_eq!(
            folder.rows("SELECT version, container, size, duration_ms, bitrate FROM video_files"),
            ["4K|matroska|4|60000|8000"]
        );
        assert_eq!(
            folder.rows("SELECT kind, stream_index, codec FROM video_tracks ORDER BY stream_index"),
            ["video|0|hevc", "audio|1|aac"]
        );
        assert_eq!(
            folder.rows("SELECT position, start_ms, title FROM video_chapters"),
            ["0|0|-"]
        );
    }

    #[test]
    fn a_shows_files_become_its_seasons_and_episodes() {
        let folder = ScannedFolder::of(Shows);
        folder.write("Lost (2004)/Season 1/Lost S01E01-E02 - Pilot.mkv", "1");
        folder.write("Lost (2004)/Season 1/Lost S01E03 - Tabula Rasa.mkv", "2");
        folder.write("Lost (2004)/Specials/S00E01.mkv", "3");
        folder.write("News/News 2019-05-01.mkv", "4");

        let report = folder.scan();

        assert_eq!(report.added, 4, "{report:?}");
        assert_eq!(folder.rows(SHOWS), ["1|Lost|2004", "2|News|-"]);
        assert_eq!(
            folder.rows(EPISODES),
            [
                "0|1|-|-|4",
                "1|1|-|Pilot|1",
                "1|2|-|Pilot|2",
                "1|3|-|Tabula Rasa|3",
                "2019|-|2019-05-01|-|5"
            ]
        );
        assert_eq!(
            folder.rows("SELECT episode_id FROM video_file_episodes ORDER BY file_id, position"),
            ["1", "2", "3", "4", "5"]
        );
    }

    #[test]
    fn a_rescan_opens_no_file_and_changes_nothing() {
        let folder = ScannedFolder::of(Movies);
        folder.write("Heat (1995)/Heat.mkv", "heat");
        folder.write("Heat (1995)/Heat.en.srt", "1");
        folder.scan();
        folder.asked();

        let second = folder.scan();

        assert_eq!(counts(&second), (0, 0, 1, 0, 0));
        assert_eq!((folder.asked(), second.measures.bytes_hashed), (0, 0));
    }

    #[test]
    fn a_changed_file_is_read_again_into_its_row() {
        let folder = ScannedFolder::of(Movies);
        folder.write("Heat (1995)/Heat.mkv", "heat");
        folder.scan();
        let before = (folder.rows(FILES), folder.rows(MOVIES));
        folder.write("Heat (1995)/Heat.mkv", "a better heat");

        let report = folder.scan();

        assert_eq!(counts(&report), (0, 1, 0, 0, 0));
        assert_eq!((folder.rows(FILES), folder.rows(MOVIES)), before);
        assert_eq!(folder.rows("SELECT size FROM video_files"), ["13"]);
        let tracks = folder.rows("SELECT COUNT(*) FROM video_tracks");
        assert_eq!(tracks, ["2"], "replaced, not added to");
    }

    #[test]
    fn versions_of_a_movie_share_its_row_and_a_replaced_one_keeps_it() {
        let folder = ScannedFolder::of(Movies);
        folder.write("Heat (1995)/Heat (1995) - 1080p.mkv", "1");
        folder.scan();
        folder.write("Heat (1995)/Heat (1995) - 4K.mkv", "2");

        let second = folder.scan();

        assert_eq!(counts(&second), (1, 0, 1, 0, 0));
        assert_eq!(folder.rows(MOVIES), ["1|Heat|1995"]);
        assert_eq!(folder.rows(FILES), ["1|1|1080p", "2|1|4K"]);

        folder.remove("Heat (1995)/Heat (1995) - 1080p.mkv");
        folder.remove("Heat (1995)/Heat (1995) - 4K.mkv");
        folder.write("Heat (1995)/Heat (1995) - 8K.mkv", "3");

        let replaced = folder.scan();

        assert_eq!(counts(&replaced), (1, 0, 0, 0, 2));
        assert_eq!(folder.rows(MOVIES), ["1|Heat|1995"]);
    }

    #[test]
    fn a_renamed_movies_folder_renames_its_row() {
        let folder = ScannedFolder::of(Movies);
        folder.write("Haet (1995)/Heat.mkv", "1");
        folder.write("Haet (1995)/Heat - 4K.mkv", "2");
        folder.scan();
        folder.rename("Haet (1995)", "Heat (1995) {tmdb-949}");

        let report = folder.scan();

        assert_eq!(counts(&report), (0, 0, 0, 2, 0));
        assert_eq!(
            folder.rows("SELECT id, title, match_key, tmdb_id FROM video_movies"),
            ["1|Heat|heat (1995)|949"]
        );
        assert_eq!(
            folder.rows("SELECT id FROM video_files ORDER BY id"),
            ["1", "2"]
        );
    }

    #[test]
    fn a_renamed_shows_folder_keeps_the_show_its_seasons_and_its_episodes() {
        let folder = ScannedFolder::of(Shows);
        for episode in 1..=3 {
            let path = format!("Lsot/Season 1/S01E0{episode}.mkv");
            folder.write(&path, episode.to_string());
        }
        folder.scan();
        let before = folder.rows(EPISODES);
        folder.rename("Lsot", "Lost (2004)");

        // As the folder watch hands it over: the old folder is gone, so only the new one is read.
        let moved = folder.scan_folders(&["Lsot", "Lost (2004)"]);
        let after = folder.scan();

        assert_eq!(counts(&moved), (0, 0, 0, 3, 0));
        assert_eq!(counts(&after), (0, 0, 3, 0, 0));
        assert_eq!(folder.rows(SHOWS), ["1|Lost|2004"]);
        assert_eq!(folder.rows(EPISODES), before);
    }

    #[test]
    fn a_file_moved_out_of_a_movie_with_others_makes_a_movie_of_its_own() {
        let folder = ScannedFolder::of(Movies);
        folder.write("Heat (1995)/Heat.mkv", "1");
        folder.write("Heat (1995)/Heat - 2.mkv", "2");
        folder.scan();
        folder.rename("Heat (1995)/Heat - 2.mkv", "Ronin (1998)/Ronin.mkv");

        let report = folder.scan();

        assert_eq!(counts(&report), (0, 0, 1, 1, 0));
        assert_eq!(folder.rows(MOVIES), ["1|Heat|1995", "2|Ronin|1998"]);
    }

    #[test]
    fn a_copy_is_a_file_of_its_own() {
        let folder = ScannedFolder::of(Movies);
        folder.write("Heat (1995)/Heat.mkv", "1");
        folder.scan();
        folder.write("Copy (1995)/Copy.mkv", "1");

        assert_eq!(counts(&folder.scan()), (1, 0, 1, 0, 0));
        assert_eq!(folder.rows(MOVIES), ["1|Heat|1995", "2|Copy|1995"]);
    }

    #[test]
    fn a_deleted_file_takes_what_nothing_else_plays_with_it() {
        let folder = ScannedFolder::of(Shows);
        folder.write("Lost/S01E01.mkv", "1");
        folder.write("Lost/S02E01.mkv", "2");
        folder.write("News/S01E01.mkv", "3");
        folder.scan();
        folder.remove("Lost/S02E01.mkv");
        folder.remove("News/S01E01.mkv");

        let report = folder.scan();

        assert_eq!(counts(&report), (0, 0, 1, 0, 2));
        assert_eq!(folder.rows(SHOWS), ["1|Lost|-"]);
        assert_eq!(folder.rows("SELECT number FROM video_seasons"), ["1"]);
        assert_eq!(folder.rows("SELECT id FROM video_episodes"), ["1"]);
        assert_eq!(folder.rows("SELECT COUNT(*) FROM video_tracks"), ["2"]);
    }

    #[test]
    fn an_unplugged_drive_loses_nothing() {
        let folder = ScannedFolder::of(Movies);
        folder.write("Heat (1995)/Heat.mkv", "1");
        folder.scan();
        fs::remove_dir_all(folder.root.join("Heat (1995)")).unwrap();

        let empty = folder.scan();
        fs::remove_dir(&folder.root).unwrap();
        let gone = folder.scan();

        assert_eq!((empty.removed, gone.removed), (0, 0));
        assert_eq!(failures(&gone), [("", ScanProblem::DirectoryMissing)]);
        assert_eq!(folder.rows(MOVIES), ["1|Heat|1995"]);
    }

    #[test]
    fn without_ffprobe_each_folder_is_reported_and_no_row_goes() {
        let folder = ScannedFolder::of(Movies);
        folder.write("Heat (1995)/Heat.mkv", "1");
        folder.write("Ronin (1998)/Ronin.mkv", "2");
        folder.scan();
        folder.remove("Heat (1995)/Heat.mkv");

        let report = folder.scan_by(&scanned_by(stand_in::missing()), &ScanScope::All);

        assert_eq!(counts(&report), (0, 0, 0, 0, 0));
        assert_eq!(failures(&report), [("", ScanProblem::FfprobeMissing)]);
        assert_eq!(folder.rows(MOVIES).len(), 2);
    }

    #[test]
    fn a_file_that_cannot_be_stored_is_reported_and_costs_itself_alone() {
        let folder = ScannedFolder::of(Shows);
        folder.write("Lost/Making of.mkv", "1");
        folder.write("Lost/S01E01.mkv", "broken");
        folder.write("Lost/S01E02.mkv", "2");

        let report = folder.scan();

        assert_eq!(
            failures(&report),
            [
                ("Lost/Making of.mkv", ScanProblem::EpisodeNotRecognised),
                ("Lost/S01E01.mkv", ScanProblem::VideoUnreadable),
            ]
        );
        assert_eq!(report.added, 1);
        assert_eq!(folder.rows(EPISODES), ["1|2|-|-|1"]);
    }

    #[test]
    fn a_stored_video_that_breaks_keeps_its_row() {
        let folder = ScannedFolder::of(Movies);
        folder.write("Heat (1995)/Heat.mkv", "1");
        folder.scan();
        folder.write("Heat (1995)/Heat.mkv", "broken");

        let report = folder.scan();

        assert_eq!(report.failures.len(), 1);
        assert_eq!(folder.rows(MOVIES), ["1|Heat|1995"]);
    }

    #[test]
    fn extras_and_samples_are_no_movies() {
        let folder = ScannedFolder::of(Movies);
        folder.write("Heat (1995)/Heat.mkv", "1");
        folder.write("Heat (1995)/sample.mkv", "2");
        folder.write("Heat (1995)/Trailers/Teaser.mkv", "3");

        assert_eq!(folder.scan().added, 1);
    }

    #[test]
    fn a_subtitle_beside_a_video_is_a_track_of_it_while_it_is_there() {
        const SUBTITLES: &str = "SELECT language, is_forced, codec FROM video_tracks \
            WHERE file_path IS NOT NULL ORDER BY file_path";
        let folder = ScannedFolder::of(Movies);
        folder.write("Heat (1995)/Heat.mkv", "1");
        folder.scan();
        folder.write("Heat (1995)/Heat.de.forced.srt", "a");
        folder.write("Heat (1995)/Subs/English.ass", "b");

        let added = folder.scan();

        assert_eq!(counts(&added), (0, 1, 0, 0, 0));
        assert_eq!(folder.rows(SUBTITLES), ["de|1|subrip", "en|0|ass"]);

        folder.remove("Heat (1995)/Subs/English.ass");
        // The change lies in a folder inside the movie's, which is read whole.
        let removed = folder.scan_folders(&["Heat (1995)/Subs"]);

        assert_eq!(counts(&removed), (0, 1, 0, 0, 0));
        assert_eq!(folder.rows(SUBTITLES), ["de|1|subrip"]);
    }

    #[test]
    fn two_movies_of_one_name_in_two_directories_are_two() {
        let folder = ScannedFolder::of(Movies);
        folder.write("Heat (1995)/Heat.mkv", "1");
        let other = TempDir::new();
        other.write("Heat (1995)/Heat.mkv", b"2");
        let root = fs::canonicalize(other.path()).unwrap();
        crate::test_support::add_directory(&folder.temp.db, &root, Movies);

        assert_eq!(folder.scan().added, 2);
        assert_eq!(folder.rows(MOVIES), ["1|Heat|1995", "2|Heat|1995"]);
    }

    #[test]
    fn several_threads_store_what_one_does() {
        let of = |threads| {
            let folder = ScannedFolder::of(Shows);
            for episode in 1..=30 {
                let path = format!("Lost/Season 1/S01E{episode:02}.mkv");
                folder.write(&path, episode.to_string());
            }
            let target = ScanTarget {
                directory_id: folder.directory,
                root: folder.root.clone(),
                folder: folder.root.clone(),
            };
            let ffprobe = stand_in::answering(Duration::from_secs(20), |_| {
                br#"{"format":{"format_name":"avi"},"streams":[{"index":0,"codec_type":"video","codec_name":"mpeg4"}]}"#.to_vec()
            });
            let mut told = Vec::new();
            let report = scan(
                &folder.temp.db,
                &folder.covers,
                &ffprobe,
                &[target],
                threads,
                &Heartbeat::default(),
                &mut |progress| told.push(progress),
            )
            .unwrap();
            assert_eq!(report.added, 30);
            assert_eq!(
                told.last().map(|last| (last.found, last.added)),
                Some((30, 30))
            );
            folder.rows(EPISODES)
        };

        assert_eq!(of(1), of(4));
    }

    #[test]
    fn a_scan_given_up_on_writes_nothing() {
        let folder = ScannedFolder::of(Movies);
        folder.write("Heat (1995)/Heat.mkv", "1");
        let target = ScanTarget {
            directory_id: folder.directory,
            root: folder.root.clone(),
            folder: folder.root.clone(),
        };
        let heartbeat = Heartbeat::default();
        heartbeat.give_up();
        let ffprobe = stand_in::answering(Duration::from_secs(20), |_| Vec::new());

        let scanned = scan(
            &folder.temp.db,
            &folder.covers,
            &ffprobe,
            &[target],
            1,
            &heartbeat,
            &mut |_| {},
        );

        assert!(scanned.is_err());
        assert!(folder.rows(MOVIES).is_empty());
    }

    #[test]
    fn a_change_deep_in_a_folder_reads_the_first_folder_below_the_directory_once() {
        let target = |directory_id, folder: &str| ScanTarget {
            directory_id,
            root: PathBuf::from("/shows"),
            folder: PathBuf::from(folder),
        };

        assert_eq!(
            widened(&[
                target(1, "/shows/Lost/Season 1"),
                target(1, "/shows/Lost"),
                target(1, "/shows/News"),
                target(2, "/shows/Lost/Season 1"),
                target(2, "/shows"),
            ]),
            [
                target(1, "/shows/Lost"),
                target(1, "/shows/News"),
                target(2, "/shows")
            ]
        );
    }

    #[test]
    fn a_hash_covers_the_size_the_start_and_the_end() {
        let dir = TempDir::new();
        let end = HASHED_END as usize;
        let hash = |bytes: &[u8]| {
            let path = dir.write("a", bytes);
            let mut read = 0;
            let (size, hash) = short_hash(&path, &mut |bytes| read += bytes).unwrap();
            assert_eq!(size, bytes.len() as u64);
            assert_eq!(read, bytes.len().min(2 * end), "no byte is read twice");
            hash
        };
        let long = vec![0; 3 * end];
        let changed = |at: usize| {
            let mut bytes = long.clone();
            bytes[at] = 1;
            hash(&bytes)
        };

        assert_ne!(hash(&long), changed(0));
        assert_ne!(hash(&long), changed(3 * end - 1));
        assert_eq!(hash(&long), changed(end + end / 2), "the middle isn't read");
        assert_ne!(hash(&long), hash(&long[1..]));
        assert_ne!(hash(b""), hash(b"a"));
        hash(&long[..end + 10]);
    }
}
