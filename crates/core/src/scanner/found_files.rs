//! What a module's scan reads of the files its walk found, and what tells a stored row whose file
//! is gone apart from one on a drive that isn't there: the rules every module's scanner shares.

use std::{
    collections::{BTreeSet, HashSet},
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use blake3::Hasher;
use tracing::warn;

use crate::{
    data_models::{models::Directory, scan_model::ScanProblem},
    db::Database,
    error_types::AppErrors,
    scanner::{
        heartbeat::Heartbeat,
        scan::{holds_anything, ScanTarget},
    },
};

/// How much of a file is read between two signs of life: a read crawling at 5 KB/s still beats
/// well within the 2 minutes after which a scan counts as stalled.
pub const HASH_CHUNK: usize = 256 * 1024;

/// What a file — or a folder's files, one after another — holds: their BLAKE3 hash, their size
/// summed and when the newest last changed.
#[derive(Debug)]
pub struct Contents {
    pub hash: String,
    pub size: Option<u64>,
    pub modified: Option<SystemTime>,
}

/// Reads `files` whole, in their order, into one hash, beating `heartbeat` after every chunk and
/// telling `hashed` its bytes; `FileUnreadable`, logged, when one can't be opened or read to its
/// end.
pub fn hash_files(
    files: &[PathBuf],
    heartbeat: &Heartbeat,
    hashed: &mut dyn FnMut(usize),
) -> Result<Contents, ScanProblem> {
    let unreadable = |path: &Path, error: io::Error| {
        warn!("{path:?} can't be read: {error}");
        ScanProblem::FileUnreadable
    };
    let mut hasher = Hasher::new();
    let mut size = Some(0);
    let mut modified = None;
    let mut chunk = vec![0; HASH_CHUNK];
    for path in files {
        let mut file = File::open(path).map_err(|error| unreadable(path, error))?;
        let metadata = file.metadata().ok();
        size = size
            .zip(metadata.as_ref().map(|metadata| metadata.len()))
            .map(|(sum, len)| sum + len);
        modified = modified.max(metadata.and_then(|metadata| metadata.modified().ok()));
        loop {
            let read = match file.read(&mut chunk) {
                Ok(0) => break,
                Ok(read) => read,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(unreadable(path, error)),
            };
            hasher.update(&chunk[..read]);
            hashed(read);
            heartbeat.beat();
        }
    }
    Ok(Contents {
        hash: hasher.finalize().to_hex().to_string(),
        size,
        modified,
    })
}

/// A file's size and modification time in nanoseconds, which tell a changed file from an unchanged
/// one without opening it — whole seconds would miss two saves within one. `None` when the system
/// can't tell, which has the file read every time.
pub fn file_fingerprint(metadata: &fs::Metadata) -> Option<String> {
    let modified = metadata.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
    Some(format!("{}:{}", metadata.len(), modified.as_nanos()))
}

/// Why the directory at `root` can't be walked, logged; `None` once it can be listed.
pub fn root_problem(root: &Path) -> Option<ScanProblem> {
    // `walkdir` would report this as its first error, without telling a missing folder apart from
    // one the system keeps it out of.
    let error = fs::read_dir(root).err()?;
    warn!("the directory {root:?} can't be read: {error}");
    Some(match error.kind() {
        io::ErrorKind::NotFound => ScanProblem::DirectoryMissing,
        _ => ScanProblem::DirectoryUnreadable,
    })
}

/// What the walks of one module's scan met: what tells the row of a file moved or deleted apart
/// from one still in place, or on a drive that isn't there.
#[derive(Debug, Default)]
pub struct ScanContext {
    /// Every path the walks met, as it is stored.
    seen: HashSet<String>,
    /// The folders a walk couldn't read; the rows under them stay.
    unreadable: Vec<PathBuf>,
    /// The folders the scan read, each with its directory and whether it was available: its root
    /// read, and — for the whole directory — something found in it. An unplugged drive's empty
    /// mount point is not.
    read: Vec<(i64, PathBuf, bool)>,
}

impl ScanContext {
    /// Adds the walk of `target`: the paths it `found` and the `problems` it met.
    pub fn add<'a>(
        &mut self,
        target: &ScanTarget,
        found: impl IntoIterator<Item = &'a Path>,
        problems: &[(PathBuf, ScanProblem)],
    ) {
        let root_read = !problems.iter().any(|(_, problem)| {
            matches!(
                problem,
                ScanProblem::DirectoryMissing | ScanProblem::DirectoryUnreadable
            )
        });
        let mut found_any = false;
        for path in found {
            found_any = true;
            self.seen.insert(path.to_string_lossy().into_owned());
        }
        // A folder inside the directory was there when the scan began, so the drive is too.
        let available = root_read && (!target.whole() || found_any);
        self.read
            .push((target.directory_id, target.folder.clone(), available));
        self.unreadable.extend(
            problems
                .iter()
                .filter(|(_, problem)| *problem == ScanProblem::FolderUnreadable)
                .map(|(path, _)| path.clone()),
        );
    }

    /// Whether the row stored at `path` in `directory_id` is gone from where this scan looked: it
    /// lies in a folder read and available, no walk met it, and no folder above it went unread.
    pub fn lost(&self, directory_id: Option<i64>, path: &str) -> bool {
        let stored = Path::new(path);
        directory_id.is_some_and(|id| {
            self.read.iter().any(|(read_id, folder, available)| {
                *read_id == id && *available && stored.starts_with(folder)
            })
        }) && !self.seen.contains(path)
            && !self
                .unreadable
                .iter()
                .any(|folder| stored.starts_with(folder))
    }

    /// The directories this scan read a folder of while it was available: the only ones a row can
    /// be lost in.
    pub fn available_directories(&self) -> BTreeSet<i64> {
        self.read
            .iter()
            .filter(|(_, _, available)| *available)
            .map(|(directory_id, _, _)| *directory_id)
            .collect()
    }

    /// Whether the row stored at `path` in `directory_id` lies in a folder this scan read.
    pub fn covers(&self, directory_id: Option<i64>, path: &str) -> bool {
        directory_id.is_some_and(|id| {
            self.read
                .iter()
                .any(|(read_id, folder, _)| *read_id == id && Path::new(path).starts_with(folder))
        })
    }

    /// Whether a new file with the contents of the row stored at `path` in `directory_id` may take
    /// that row over: [`lost`](Self::lost) to this scan, or — outside what it read — its file
    /// missing while its directory still holds something, so a copy elsewhere never takes an
    /// unplugged drive's row.
    pub fn gone(
        &self,
        db: &Database,
        directory_id: Option<i64>,
        path: &str,
    ) -> Result<bool, AppErrors> {
        if self.covers(directory_id, path) {
            return Ok(self.lost(directory_id, path));
        }
        if Path::new(path).exists() {
            return Ok(false);
        }
        match directory_id {
            Some(directory_id) => root_present(db, directory_id),
            None => Ok(true),
        }
    }
}

/// Whether the directory's folder is there and holds something: a drive unplugged leaves its
/// mount point missing or empty.
fn root_present(db: &Database, directory_id: i64) -> Result<bool, AppErrors> {
    let directory = db.read_now(|conn| {
        Ok(Database::get_entry_with_connection::<Directory>(
            conn,
            directory_id,
        )?)
    })?;
    Ok(holds_anything(Path::new(&directory.path)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{TempDatabase, TempDir};

    fn target(directory_id: i64, root: &Path, folder: &Path) -> ScanTarget {
        ScanTarget {
            directory_id,
            root: root.to_path_buf(),
            folder: folder.to_path_buf(),
        }
    }

    fn text(path: &Path) -> String {
        path.to_string_lossy().into_owned()
    }

    fn add_directory(db: &Database, path: &Path) -> i64 {
        db.insert(&Directory {
            path: text(path),
            library_id: None,
            scanned: true,
            created_at: SystemTime::now(),
        })
        .unwrap()
    }

    #[test]
    fn files_are_hashed_in_their_order_in_chunks_with_a_sign_of_life_after_each() {
        let dir = TempDir::new();
        let first: Vec<u8> = (0..HASH_CHUNK * 5 / 2).map(|n| (n % 251) as u8).collect();
        let second = b"the second file".to_vec();
        let files = [dir.write("a", &first), dir.write("b", &second)];
        let heartbeat = Heartbeat::default();
        let mut bytes = 0;

        let contents = hash_files(&files, &heartbeat, &mut |read| bytes += read).unwrap();

        let both = [first.as_slice(), second.as_slice()].concat();
        assert_eq!(contents.hash, blake3::hash(&both).to_hex().to_string());
        assert_eq!(contents.size, Some(both.len() as u64));
        assert!(contents.modified.is_some());
        assert_eq!(bytes, both.len());
        assert!(heartbeat.beats() >= 4, "{} beats", heartbeat.beats());
    }

    #[test]
    fn a_file_that_cant_be_opened_is_unreadable() {
        let dir = TempDir::new();
        let files = [dir.write("a", b"a"), dir.path().join("gone")];

        let hashed = hash_files(&files, &Heartbeat::default(), &mut |_| {});

        assert_eq!(hashed.err(), Some(ScanProblem::FileUnreadable));
    }

    #[test]
    fn a_fingerprint_is_a_files_size_and_its_time_in_nanoseconds() {
        let dir = TempDir::new();
        let path = dir.write("a", b"12345");
        let metadata = fs::metadata(&path).unwrap();
        let nanos = metadata
            .modified()
            .unwrap()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();

        assert_eq!(file_fingerprint(&metadata), Some(format!("5:{nanos}")));
    }

    #[test]
    fn a_root_that_lists_has_no_problem_a_missing_one_is_missing_a_file_unreadable() {
        let dir = TempDir::new();
        let file = dir.write("a file", b"a");

        assert_eq!(root_problem(dir.path()), None);
        assert_eq!(
            root_problem(&dir.path().join("gone")),
            Some(ScanProblem::DirectoryMissing)
        );
        assert_eq!(root_problem(&file), Some(ScanProblem::DirectoryUnreadable));
    }

    #[test]
    fn a_row_is_lost_only_in_a_folder_read_and_available_unmet_and_under_no_unread_folder() {
        let root = Path::new("/music");
        let mut context = ScanContext::default();
        let met = root.join("A/1.flac");
        context.add(
            &target(1, root, root),
            [met.as_path()],
            &[(root.join("Locked"), ScanProblem::FolderUnreadable)],
        );

        assert!(context.lost(Some(1), "/music/A/2.flac"));
        assert!(!context.lost(Some(1), &text(&met)), "met");
        assert!(!context.lost(Some(1), "/music/Locked/1.flac"), "unread");
        assert!(
            !context.lost(Some(2), "/music/A/2.flac"),
            "another directory"
        );
        assert!(!context.lost(None, "/music/A/2.flac"), "in no directory");
        assert!(context.covers(Some(1), "/music/Locked/1.flac"));
        assert!(!context.covers(Some(2), "/music/A/2.flac"));
    }

    #[test]
    fn a_directory_whose_root_wasnt_read_or_whose_whole_walk_met_nothing_loses_no_row() {
        let missing = Path::new("/missing");
        let empty = Path::new("/empty");
        let partly = Path::new("/partly");
        let mut context = ScanContext::default();
        context.add(
            &target(1, missing, missing),
            [],
            &[(missing.to_path_buf(), ScanProblem::DirectoryMissing)],
        );
        context.add(&target(2, empty, empty), [], &[]);
        context.add(&target(3, partly, &partly.join("A")), [], &[]);

        assert!(!context.lost(Some(1), "/missing/1.flac"));
        assert!(
            !context.lost(Some(2), "/empty/1.flac"),
            "an unplugged drive's empty mount point"
        );
        assert!(
            context.lost(Some(3), "/partly/A/1.flac"),
            "a folder inside the directory was there, so the drive is"
        );
        assert!(!context.lost(Some(3), "/partly/B/1.flac"), "not read");
    }

    #[test]
    fn a_row_outside_the_scan_is_gone_only_while_its_file_is_missing_and_its_directory_holds_something(
    ) {
        let temp = TempDatabase::open();
        let present = TempDir::new();
        present.write("other.flac", b"a");
        let kept = present.write("kept.flac", b"a");
        let unplugged = TempDir::new();
        fs::create_dir_all(unplugged.path()).unwrap();
        let present_id = add_directory(&temp.db, present.path());
        let unplugged_id = add_directory(&temp.db, unplugged.path());
        let context = ScanContext::default();
        let gone = |directory_id, path: PathBuf| {
            context.gone(&temp.db, directory_id, &text(&path)).unwrap()
        };

        assert!(gone(Some(present_id), present.path().join("moved.flac")));
        assert!(!gone(Some(present_id), kept), "still there");
        assert!(
            !gone(Some(unplugged_id), unplugged.path().join("1.flac")),
            "its directory holds nothing"
        );
        assert!(gone(None, present.path().join("moved.flac")));
    }

    #[test]
    fn a_row_the_scan_read_is_gone_exactly_when_it_is_lost() {
        let temp = TempDatabase::open();
        let dir = TempDir::new();
        let kept = dir.write("A/kept.flac", b"a");
        let root = dir.path();
        let id = add_directory(&temp.db, root);
        let mut context = ScanContext::default();
        context.add(&target(id, root, root), [kept.as_path()], &[]);

        let lost = text(&root.join("A/lost.flac"));
        assert!(context.gone(&temp.db, Some(id), &lost).unwrap());
        assert!(!context.gone(&temp.db, Some(id), &text(&kept)).unwrap());
    }
}
