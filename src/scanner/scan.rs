//! A scan as the core runs it: the folders its scope reads, each handed to the scanner of the
//! module its directory belongs to, and the modules' reports joined into one. What a module finds
//! in its folders, and how it stores it, is its own.

use std::{
    collections::HashMap,
    ffi::OsStr,
    fs,
    path::{Path, PathBuf},
};

use rusqlite::Connection;
use tracing::debug;

use crate::{
    data_models::{
        models::{Directory, LibraryMetadata, LibraryType, WithId},
        scan_model::{ScanProgress, ScanReport, ScanScope},
    },
    db::Database,
    error_types::AppErrors,
    modules::{ModuleId, Modules},
    scanner::{cover_image_retriever::Covers, heartbeat::Heartbeat},
};

/// A module's reading of the files in its directories: it walks the folders it is handed, stores
/// what it finds there, and deletes the rows of what is gone.
pub trait Scanner {
    /// Reads `targets` — the folders of the scan inside this module's directories, which may be
    /// none — and answers what it did; `full` when the scan reads every scanned directory, so rows
    /// in none of them can go. `progress` hears how much its walk found, then how far it got after
    /// each item; once the worker gives up on `heartbeat`, it writes nothing more.
    fn scan(
        &self,
        db: &Database,
        covers: &Covers,
        targets: &[ScanTarget],
        full: bool,
        heartbeat: &Heartbeat,
        progress: &mut dyn FnMut(ScanProgress),
    ) -> Result<ScanReport, AppErrors>;
}

/// A folder a scan reads, with the directory it lies in: the directory's own, or one inside it.
#[derive(Debug, Clone, PartialEq)]
pub struct ScanTarget {
    pub directory_id: i64,
    /// The directory's path.
    pub root: PathBuf,
    pub folder: PathBuf,
}

impl ScanTarget {
    /// Whether it is the whole directory.
    pub fn whole(&self) -> bool {
        self.folder == self.root
    }
}

/// Scans the directories `scope` reads — never one added unscanned — through each module's
/// scanner, one module after another in the registry's order, and answers their reports joined.
/// Every scanner runs on every scan, also with no folder to read. `progress` hears each module's
/// progress counted on from the modules' before it; a module's error ends the scan.
pub fn scan(
    db: &Database,
    covers: &Covers,
    modules: &Modules,
    scope: &ScanScope,
    heartbeat: &Heartbeat,
    progress: &mut dyn FnMut(ScanProgress),
) -> Result<ScanReport, AppErrors> {
    let mut directories: Vec<WithId<Directory>> = db.get_all_entries::<Directory>()?;
    directories.retain(|directory| directory.data.scanned);
    let library_types: HashMap<i64, LibraryType> = db
        .get_all_entries::<LibraryMetadata>()?
        .into_iter()
        .map(|library| (library.id, library.data.library_type))
        .collect();
    let module_of: HashMap<i64, ModuleId> = directories
        .iter()
        .filter_map(|directory| {
            let module = module_of(&directory.data, &library_types, modules)?;
            Some((directory.id, module))
        })
        .collect();
    let targets = targets(&directories, scope, heartbeat);
    let full = *scope == ScanScope::All;
    let mut report = ScanReport::default();
    let mut done = ScanProgress::default();
    for module in modules.iter() {
        let Some(scanner) = module.scanner() else {
            continue;
        };
        let own: Vec<ScanTarget> = targets
            .iter()
            .filter(|target| module_of.get(&target.directory_id) == Some(&module.id()))
            .cloned()
            .collect();
        let mut last = done;
        let part = scanner.scan(db, covers, &own, full, heartbeat, &mut |step| {
            last = done + step;
            progress(last);
        })?;
        done = last;
        report.join(part);
    }
    Ok(report)
}

/// The module whose scanner reads `directory`: the one its library's type belongs to, if any.
fn module_of(
    directory: &Directory,
    library_types: &HashMap<i64, LibraryType>,
    modules: &Modules,
) -> Option<ModuleId> {
    match directory.library_id.and_then(|id| library_types.get(&id)) {
        Some(library_type) => modules.owner_of(*library_type).map(|module| module.id()),
        // Every directory was books' before there were modules, and adding one without a library
        // still makes it books'.
        None => Some(ModuleId::Books),
    }
}

/// The folders `scope` reads, each with its directory. A folder in no directory is left out, and
/// so is one that is gone, is a symlink or lies behind one, or is spelled in another case.
fn targets(
    directories: &[WithId<Directory>],
    scope: &ScanScope,
    heartbeat: &Heartbeat,
) -> Vec<ScanTarget> {
    let target = |directory: &WithId<Directory>, folder: PathBuf| ScanTarget {
        directory_id: directory.id,
        root: PathBuf::from(&directory.data.path),
        folder,
    };
    match scope {
        ScanScope::All => directories
            .iter()
            .map(|directory| target(directory, PathBuf::from(&directory.data.path)))
            .collect(),
        ScanScope::Folders(folders) => {
            let mut targets = Vec::new();
            for folder in folders {
                let Some(directory) = directories
                    .iter()
                    .find(|directory| folder.starts_with(&directory.data.path))
                else {
                    continue;
                };
                let root = Path::new(&directory.data.path);
                heartbeat.in_directory(directory.id, root);
                heartbeat.at(folder);
                // The root is stored canonical, so a folder inside it reached without a symlink is
                // canonical too; macOS's canonical form also carries each name's case on disk.
                let plain =
                    folder == root || fs::canonicalize(folder).is_ok_and(|real| real == *folder);
                if !plain {
                    debug!("not scanning {folder:?}: gone, or reached through a symlink");
                    continue;
                }
                targets.push(target(directory, folder.clone()));
            }
            targets
        }
    }
}

/// Whether the folder at `path` holds anything: an unplugged drive leaves its mount point missing
/// or empty.
pub(crate) fn holds_anything(path: &Path) -> bool {
    fs::read_dir(path).is_ok_and(|mut entries| entries.next().is_some())
}

/// A hidden entry, never read: a dot name — macOS's `._` copies and `.Trashes` among them — or
/// the thumbnails a Synology NAS keeps in `@eaDir`.
pub(crate) fn is_hidden(name: &OsStr) -> bool {
    name.as_encoded_bytes().starts_with(b".") || name == "@eaDir"
}

/// A write of the scan: one `IMMEDIATE` transaction that first checks the worker didn't give up on
/// the scan. Checked once the write lock is held, so no write of a scan given up on can come after
/// a write of the next one.
pub fn transaction<T>(
    db: &Database,
    heartbeat: &Heartbeat,
    operation: impl FnOnce(&Connection) -> Result<T, AppErrors>,
) -> Result<T, AppErrors> {
    db.setup_new_transaction(|conn| {
        heartbeat.check()?;
        operation(conn)
    })
}

#[cfg(test)]
mod tests {
    use std::{
        collections::BTreeSet,
        sync::{Arc, Mutex},
        time::SystemTime,
    };

    use super::*;
    use crate::{
        data_models::scan_model::{ScanFailure, ScanProblem},
        error_types::ScanError,
        modules::Module,
        scanner::lock,
        test_support::{TempDatabase, TempDir},
    };

    /// The scans the stubs were handed, in order: the module, its folders, and whether it was full.
    type Calls = Arc<Mutex<Vec<(ModuleId, Vec<ScanTarget>, bool)>>>;

    /// A module owning `types`; with `scans`, a scanner that records each scan it is handed in
    /// `calls`, tells `step` as its progress and answers `answer`.
    struct Stub {
        id: ModuleId,
        types: &'static [LibraryType],
        scans: bool,
        calls: Calls,
        step: ScanProgress,
        answer: fn() -> Result<ScanReport, AppErrors>,
    }

    impl Module for Stub {
        fn id(&self) -> ModuleId {
            self.id
        }

        fn library_types(&self) -> &'static [LibraryType] {
            self.types
        }

        fn scanner(&self) -> Option<&dyn Scanner> {
            if self.scans {
                Some(self)
            } else {
                None
            }
        }
    }

    impl Scanner for Stub {
        fn scan(
            &self,
            _db: &Database,
            _covers: &Covers,
            targets: &[ScanTarget],
            full: bool,
            _heartbeat: &Heartbeat,
            progress: &mut dyn FnMut(ScanProgress),
        ) -> Result<ScanReport, AppErrors> {
            lock(&self.calls).push((self.id, targets.to_vec(), full));
            progress(self.step);
            (self.answer)()
        }
    }

    fn nothing() -> Result<ScanReport, AppErrors> {
        Ok(ScanReport::default())
    }

    fn stub(id: ModuleId, types: &'static [LibraryType], calls: &Calls) -> Stub {
        Stub {
            id,
            types,
            scans: true,
            calls: Arc::clone(calls),
            step: ScanProgress::default(),
            answer: nothing,
        }
    }

    /// `books`, then video — magazines, without a scanner — then `music`; manga is no one's.
    fn registered(books: Stub, music: Stub, calls: &Calls) -> Modules {
        let video = Stub {
            scans: false,
            ..stub(ModuleId::Video, &[LibraryType::Magazines], calls)
        };
        Modules::new(vec![Arc::new(books), Arc::new(video), Arc::new(music)])
            .expect("the stubs register")
    }

    /// Books owning books, and music owning comics.
    fn stubs(calls: &Calls) -> Modules {
        registered(
            stub(ModuleId::Books, &[LibraryType::Books], calls),
            stub(ModuleId::Music, &[LibraryType::Comics], calls),
            calls,
        )
    }

    fn add_library(db: &Database, library_type: LibraryType) -> i64 {
        db.insert(&LibraryMetadata {
            name: format!("{library_type:?}"),
            library_type,
            description: None,
            is_sensitive: false,
        })
        .unwrap()
    }

    fn add_directory(db: &Database, path: &Path, library_id: Option<i64>, scanned: bool) -> i64 {
        db.insert(&Directory {
            path: path.to_string_lossy().into_owned(),
            library_id,
            scanned,
            created_at: SystemTime::now(),
        })
        .unwrap()
    }

    fn canonical(dir: &TempDir) -> PathBuf {
        fs::create_dir_all(dir.path()).unwrap();
        fs::canonicalize(dir.path()).unwrap()
    }

    fn target(directory_id: i64, root: &Path, folder: &Path) -> ScanTarget {
        ScanTarget {
            directory_id,
            root: root.to_path_buf(),
            folder: folder.to_path_buf(),
        }
    }

    fn scan_with(
        temp: &TempDatabase,
        modules: &Modules,
        scope: &ScanScope,
    ) -> Result<ScanReport, AppErrors> {
        let covers = Covers::unmade(temp.covers.path().join("covers"));
        scan(
            &temp.db,
            &covers,
            modules,
            scope,
            &Heartbeat::default(),
            &mut |_| {},
        )
    }

    fn failure(directory_id: i64) -> ScanFailure {
        ScanFailure {
            directory_id,
            relative_path: String::new(),
            error_key: ScanProblem::DirectoryMissing,
        }
    }

    #[test]
    fn each_directory_goes_to_the_module_of_its_librarys_type_and_one_without_a_library_to_books() {
        let temp = TempDatabase::open();
        let calls = Calls::default();
        let modules = stubs(&calls);
        let comics = add_library(&temp.db, LibraryType::Comics);
        let books = add_library(&temp.db, LibraryType::Books);
        let manga = add_library(&temp.db, LibraryType::Manga);
        let magazines = add_library(&temp.db, LibraryType::Magazines);
        let path = Path::new;
        let of_comics = add_directory(&temp.db, path("/media/comics"), Some(comics), true);
        let without = add_directory(&temp.db, path("/media/inbox"), None, true);
        let of_books = add_directory(&temp.db, path("/media/books"), Some(books), true);
        add_directory(&temp.db, path("/media/unscanned"), Some(comics), false);
        add_directory(&temp.db, path("/media/manga"), Some(manga), true);
        add_directory(&temp.db, path("/media/magazines"), Some(magazines), true);

        scan_with(&temp, &modules, &ScanScope::All).unwrap();

        let whole = |id, root: &str| target(id, path(root), path(root));
        assert_eq!(
            *lock(&calls),
            [
                (
                    ModuleId::Books,
                    vec![
                        whole(without, "/media/inbox"),
                        whole(of_books, "/media/books")
                    ],
                    true
                ),
                (
                    ModuleId::Music,
                    vec![whole(of_comics, "/media/comics")],
                    true
                ),
            ],
            "unscanned, no one's type and a module without a scanner: read by none"
        );
    }

    #[test]
    fn a_scan_of_folders_hands_each_module_the_folders_inside_its_directories() {
        let temp = TempDatabase::open();
        let (media, outside) = (TempDir::new(), TempDir::new());
        let root = canonical(&media);
        let comics = add_library(&temp.db, LibraryType::Comics);
        let of_comics = add_directory(&temp.db, &root.join("Comics"), Some(comics), true);
        let without = add_directory(&temp.db, &root.join("Inbox"), None, true);
        media.write("Comics/Saga/1.jpg", b"page");
        media.write("Inbox/Berserk/Berserk v01.cbz", b"cbz");
        outside.write("Pluto/Pluto v01.cbz", b"cbz");
        let calls = Calls::default();

        scan_with(
            &temp,
            &stubs(&calls),
            &ScanScope::Folders(BTreeSet::from([
                root.join("Comics/Saga"),
                root.join("Inbox/Berserk"),
                canonical(&outside).join("Pluto"),
            ])),
        )
        .unwrap();

        assert_eq!(
            *lock(&calls),
            [
                (
                    ModuleId::Books,
                    vec![target(
                        without,
                        &root.join("Inbox"),
                        &root.join("Inbox/Berserk")
                    )],
                    false
                ),
                (
                    ModuleId::Music,
                    vec![target(
                        of_comics,
                        &root.join("Comics"),
                        &root.join("Comics/Saga")
                    )],
                    false
                ),
            ]
        );
    }

    #[test]
    fn every_scanner_runs_on_every_scan_also_with_no_folder_to_read() {
        let temp = TempDatabase::open();
        let calls = Calls::default();
        let modules = stubs(&calls);

        scan_with(&temp, &modules, &ScanScope::All).unwrap();
        scan_with(&temp, &modules, &ScanScope::folder("/nowhere")).unwrap();

        assert_eq!(
            *lock(&calls),
            [
                (ModuleId::Books, vec![], true),
                (ModuleId::Music, vec![], true),
                (ModuleId::Books, vec![], false),
                (ModuleId::Music, vec![], false),
            ]
        );
    }

    #[test]
    fn the_reports_are_joined_and_each_modules_progress_counts_on_from_the_ones_before() {
        let temp = TempDatabase::open();
        let calls = Calls::default();
        let books = Stub {
            step: ScanProgress {
                found: 2,
                added: 2,
                ..ScanProgress::default()
            },
            answer: || {
                Ok(ScanReport {
                    added: 2,
                    failures: vec![failure(1)],
                    ..ScanReport::default()
                })
            },
            ..stub(ModuleId::Books, &[LibraryType::Books], &calls)
        };
        let music = Stub {
            step: ScanProgress {
                found: 1,
                added: 1,
                ..ScanProgress::default()
            },
            answer: || {
                Ok(ScanReport {
                    added: 1,
                    removed: 1,
                    failures: vec![failure(2)],
                    ..ScanReport::default()
                })
            },
            ..stub(ModuleId::Music, &[LibraryType::Comics], &calls)
        };
        let modules = registered(books, music, &calls);
        let covers = Covers::unmade(temp.covers.path().join("covers"));
        let mut heard = Vec::new();

        let report = scan(
            &temp.db,
            &covers,
            &modules,
            &ScanScope::All,
            &Heartbeat::default(),
            &mut |step| heard.push(step),
        )
        .unwrap();

        assert_eq!(
            heard,
            [
                ScanProgress {
                    found: 2,
                    added: 2,
                    ..ScanProgress::default()
                },
                ScanProgress {
                    found: 3,
                    added: 3,
                    ..ScanProgress::default()
                },
            ]
        );
        assert_eq!(
            report,
            ScanReport {
                added: 3,
                removed: 1,
                failures: vec![failure(1), failure(2)],
                ..ScanReport::default()
            }
        );
    }

    #[test]
    fn a_scanners_error_ends_the_scan_before_the_next_module() {
        let temp = TempDatabase::open();
        let calls = Calls::default();
        let books = Stub {
            answer: || Err(AppErrors::Scan(ScanError::GivenUp)),
            ..stub(ModuleId::Books, &[LibraryType::Books], &calls)
        };
        let music = stub(ModuleId::Music, &[LibraryType::Comics], &calls);

        let result = scan_with(&temp, &registered(books, music, &calls), &ScanScope::All);

        assert!(matches!(result, Err(AppErrors::Scan(ScanError::GivenUp))));
        assert_eq!(*lock(&calls), [(ModuleId::Books, vec![], true)]);
    }

    #[test]
    fn a_scan_reads_no_directory_added_unscanned_whole_or_by_a_folder_inside_it() {
        let temp = TempDatabase::open();
        let dir = TempDir::new();
        let root = canonical(&dir);
        let books = add_directory(&temp.db, &root.join("Books"), None, true);
        add_directory(&temp.db, &root.join("Media"), None, false);
        dir.write("Books/Saga v01.cbz", b"cbz");
        dir.write("Media/Movies/Berserk v01.cbz", b"cbz");
        let calls = Calls::default();
        let modules = stubs(&calls);

        for scope in [
            ScanScope::All,
            ScanScope::folder(root.join("Media/Movies")),
            ScanScope::folder(root.join("Media")),
        ] {
            scan_with(&temp, &modules, &scope).unwrap();
        }

        let handed: Vec<Vec<ScanTarget>> = lock(&calls)
            .iter()
            .filter(|(module, _, _)| *module == ModuleId::Books)
            .map(|(_, targets, _)| targets.clone())
            .collect();
        let whole = target(books, &root.join("Books"), &root.join("Books"));
        assert_eq!(handed, [vec![whole], vec![], vec![]]);
    }

    #[test]
    fn a_folder_gone_behind_a_symlink_in_another_case_or_in_no_directory_is_not_read() {
        let temp = TempDatabase::open();
        let (dir, outside) = (TempDir::new(), TempDir::new());
        let root = canonical(&dir);
        let directory = add_directory(&temp.db, &root, None, true);
        dir.write("Manga/Berserk v01.cbz", b"cbz");
        outside.write("Saga v01.cbz", b"cbz");
        outside.write("Sub/Saga v02.cbz", b"cbz");
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut folders = vec![root.join("Gone"), root.join("manga"), canonical(&outside)];
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(outside.path(), root.join("Link")).unwrap();
            folders.extend([root.join("Link"), root.join("Link/Sub")]);
        }
        let calls = Calls::default();
        let modules = stubs(&calls);

        for folder in folders.iter().chain([&root.join("Manga")]) {
            scan_with(&temp, &modules, &ScanScope::folder(folder)).unwrap();
        }

        let handed: Vec<Vec<ScanTarget>> = lock(&calls)
            .iter()
            .filter(|(module, _, _)| *module == ModuleId::Books)
            .map(|(_, targets, _)| targets.clone())
            .collect();
        let mut expected = vec![Vec::new(); folders.len()];
        expected.push(vec![target(directory, &root, &root.join("Manga"))]);
        assert_eq!(handed, expected, "only the folder there as spelled is read");
    }

    #[test]
    fn a_write_of_a_scan_given_up_on_is_never_made() {
        let temp = TempDatabase::open();
        let heartbeat = Heartbeat::default();
        let insert = |path: &'static str| {
            move |conn: &Connection| {
                conn.execute("INSERT INTO directories (path) VALUES (?1)", [path])
                    .unwrap();
                Ok(())
            }
        };

        transaction(&temp.db, &heartbeat, insert("/books")).unwrap();
        heartbeat.give_up();
        let refused = transaction(&temp.db, &heartbeat, insert("/comics"));

        assert!(matches!(refused, Err(AppErrors::Scan(ScanError::GivenUp))));
        assert_eq!(temp.db.get_all_entries::<Directory>().unwrap().len(), 1);
    }
}
