//! Which folders the scanner reads, and the ones it leaves to uploads of media files: adding one —
//! with a library of its own when asked — listing them, and removing one with what each module
//! holds of it.

use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::Arc,
    time::SystemTime,
};

use rusqlite::Connection;

use crate::{
    data_models::directory_model::{DirectorySummary, NewDirectory},
    db::Database,
    error_types::{AppErrors, DatabaseError, DirectoryError, LibraryError},
    models::{Directory, LibraryMetadata, LibraryType, WithId},
    modules::{ModuleSwitches, Modules},
    routes::libraries::{check_read, checked_name, has_directories},
};

/// The library a folder is added with: one of its own, by the name the request gives or else the
/// folder's, or one there already is.
enum ItsLibrary {
    Own {
        name: Option<String>,
        library_type: LibraryType,
    },
    Known(i64),
}

/// Adds the folder at `new.path` and answers it. Refused unless the path names an existing folder
/// that is neither added yet nor inside or around another directory, `cover_folder` or the
/// database's folder. Asking for a library of its own for one the scans don't read is 400
/// `invalid_request`; one the scans read is 409 `module_off` while no module that is on would read
/// it (`libraries::check_read`, `ModuleSwitches::reader_is_off`). `new.library_id` gives the folder
/// to a library there already is: 400 `invalid_request` unless its type has one folder
/// (`LibraryType::has_one_folder`), 409 `library_has_directories` once it has it.
pub async fn add_directory(
    db: Arc<Database>,
    modules: Modules,
    switches: ModuleSwitches,
    cover_folder: PathBuf,
    new: NewDirectory,
) -> Result<WithId<DirectorySummary>, AppErrors> {
    if !new.scanned && (new.create_library || new.library_id.is_some()) {
        return Err(AppErrors::InvalidRequest);
    }
    let library = match (new.create_library, new.library_id, new.library_type) {
        (false, None, _) => None,
        (false, Some(library_id), _) => Some(ItsLibrary::Known(library_id)),
        (true, None, Some(library_type)) => Some(ItsLibrary::Own {
            name: new.library_name.as_deref().map(checked_name).transpose()?,
            library_type,
        }),
        (true, _, _) => return Err(AppErrors::InvalidRequest),
    };
    match &library {
        Some(ItsLibrary::Own { library_type, .. }) => {
            check_read(&modules, &switches, *library_type)?;
        }
        Some(ItsLibrary::Known(library_id)) => {
            let library_id = *library_id;
            let library_type = Arc::clone(&db)
                .read(move |conn| Ok(without_folder(conn, library_id)?.library_type))
                .await?;
            check_read(&modules, &switches, library_type)?;
        }
        None if new.scanned && switches.reader_is_off(&modules, None) => {
            return Err(LibraryError::ModuleOff.into());
        }
        None => {}
    }

    let scanned = new.scanned;
    let reserved = [cover_folder, db.folder().to_path_buf()];
    let requested = PathBuf::from(new.path);
    // Resolving paths reads the disk: on the blocking pool, and before the transaction, which
    // would hold the write lock all the while.
    let path = tokio::task::spawn_blocking(move || {
        let path = existing_folder(&requested)?;
        if reserved
            .iter()
            .any(|folder| overlap(Path::new(&path), folder))
        {
            return Err(DirectoryError::Overlaps);
        }
        Ok(path)
    })
    .await
    .map_err(|_| DirectoryError::TaskFailed)??;

    db.transact(move |conn| store(conn, path, scanned, library))
        .await
}

/// Every added folder by path, with the library its series join, its type, and whether the scans
/// read it.
pub async fn all_directories(
    db: Arc<Database>,
) -> Result<Vec<WithId<DirectorySummary>>, AppErrors> {
    db.read(|conn| {
        let mut directories = Database::get_all_entries_with_connection::<Directory>(conn)?;
        directories.sort_by(|one, other| one.data.path.cmp(&other.data.path));
        let types: HashMap<i64, LibraryType> =
            Database::get_all_entries_with_connection::<LibraryMetadata>(conn)?
                .into_iter()
                .map(|library| (library.id, library.data.library_type))
                .collect();
        Ok(directories
            .into_iter()
            .map(|WithId { id, data }| {
                let library_type = data.library_id.and_then(|id| types.get(&id).copied());
                WithId {
                    id,
                    data: DirectorySummary::new(data, library_type),
                }
            })
            .collect())
    })
    .await
}

/// Removes a directory, each module removing its rows of it first (`Module::removing_directory`),
/// all in one transaction; its library and the files stay.
pub async fn remove_directory(
    db: Arc<Database>,
    modules: Modules,
    directory_id: i64,
) -> Result<(), AppErrors> {
    db.transact(move |conn| {
        for module in modules.iter() {
            module.removing_directory(conn, directory_id)?;
        }
        let removed = Database::remove_entry_with_connection::<Directory>(conn, directory_id)?;
        if removed == 0 {
            return Err(DatabaseError::EntryNotFound.into());
        }
        Ok(())
    })
    .await
}

/// `requested` with every symlink resolved, when it is an absolute path naming an existing folder.
// A relative path would name another folder whenever the server starts somewhere else.
fn existing_folder(requested: &Path) -> Result<String, DirectoryError> {
    if !requested.is_absolute() {
        return Err(DirectoryError::NotFound);
    }
    let path = fs::canonicalize(requested).map_err(|_| DirectoryError::NotFound)?;
    if !path.is_dir() {
        return Err(DirectoryError::NotFound);
    }
    // The table stores text, so a path that isn't UTF-8 could only be stored altered.
    path.into_os_string()
        .into_string()
        .map_err(|_| DirectoryError::NotFound)
}

/// Whether one folder lies inside the other, or both are the same; compared by whole names, so
/// `/books-old` is not inside `/books`.
fn overlap(one: &Path, other: &Path) -> bool {
    one.starts_with(other) || other.starts_with(one)
}

/// The library `library_id`, which a folder can still be given to.
fn without_folder(conn: &Connection, library_id: i64) -> Result<LibraryMetadata, AppErrors> {
    let library = Database::get_entry_with_connection::<LibraryMetadata>(conn, library_id)?;
    if !library.library_type.has_one_folder() {
        return Err(AppErrors::InvalidRequest);
    }
    if has_directories(conn, library_id)? {
        return Err(LibraryError::HasDirectories.into());
    }
    Ok(library)
}

/// Stores the directory with its own library, when asked for — unless an added directory is in the
/// way.
fn store(
    conn: &Connection,
    path: String,
    scanned: bool,
    library: Option<ItsLibrary>,
) -> Result<WithId<DirectorySummary>, AppErrors> {
    // Inside the IMMEDIATE transaction, no other request can add a clashing folder between this
    // check and the insert.
    for other in Database::get_all_entries_with_connection::<Directory>(conn)? {
        if other.data.path == path {
            return Err(DirectoryError::Taken.into());
        }
        if overlap(Path::new(&path), Path::new(&other.data.path)) {
            return Err(DirectoryError::Overlaps.into());
        }
    }
    let library = match library {
        None => None,
        Some(ItsLibrary::Known(library_id)) => {
            // Again, inside the transaction: another request may have given it a folder meanwhile.
            let library = without_folder(conn, library_id)?;
            Some((library_id, library.library_type))
        }
        Some(ItsLibrary::Own { name, library_type }) => {
            let name = match name {
                Some(name) => name,
                None => checked_name(&folder_name(&path))?,
            };
            let library = LibraryMetadata {
                name,
                library_type,
                description: None,
                is_sensitive: false,
            };
            Some((
                Database::insert_with_connection(conn, &library)?,
                library_type,
            ))
        }
    };
    let directory = Directory {
        path,
        library_id: library.map(|(id, _)| id),
        scanned,
        created_at: SystemTime::now(),
    };
    let id = Database::insert_with_connection(conn, &directory)?;
    Ok(WithId {
        id,
        data: DirectorySummary::new(directory, library.map(|(_, library_type)| library_type)),
    })
}

/// The last part of a folder's path; the whole path for a drive's root, which has none.
fn folder_name(path: &str) -> String {
    Path::new(path).file_name().map_or_else(
        || path.to_string(),
        |name| name.to_string_lossy().into_owned(),
    )
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;
    use crate::{
        error_types::LibraryError,
        modules::{Module, ModuleId},
        scanner::cover_image_retriever::Covers,
        test_support::{reader, TempDatabase, TempDir},
    };

    /// `path` canonical, as a directory stores it.
    fn real(path: &Path) -> String {
        fs::canonicalize(path)
            .unwrap()
            .into_os_string()
            .into_string()
            .unwrap()
    }

    /// A request for `path`; with `library`, the toggle is on with that type and name.
    fn request(path: &Path, library: Option<(LibraryType, Option<&str>)>) -> NewDirectory {
        NewDirectory {
            path: path.to_string_lossy().into_owned(),
            scanned: true,
            create_library: library.is_some(),
            library_type: library.map(|(library_type, _)| library_type),
            library_name: library.and_then(|(_, name)| name.map(String::from)),
            library_id: None,
        }
    }

    /// A request for `path` that the scans leave alone.
    fn unscanned(path: &Path) -> NewDirectory {
        NewDirectory {
            scanned: false,
            ..request(path, None)
        }
    }

    /// Adds a folder to `temp`'s database, with `temp`'s cover folder.
    async fn add(
        temp: &TempDatabase,
        new: NewDirectory,
    ) -> Result<WithId<DirectorySummary>, AppErrors> {
        let books = reader(ModuleId::Books, &[LibraryType::Books, LibraryType::Comics]);
        add_switched(temp, vec![books], &ModuleSwitches::default(), new).await
    }

    /// `add`, with the modules `readers` switched as `switches` has them.
    async fn add_switched(
        temp: &TempDatabase,
        readers: Vec<Arc<dyn Module>>,
        switches: &ModuleSwitches,
        new: NewDirectory,
    ) -> Result<WithId<DirectorySummary>, AppErrors> {
        let covers = Covers::in_folder(temp.covers.path()).unwrap();
        let modules = Modules::new(readers).unwrap();
        add_directory(
            Arc::clone(&temp.db),
            modules,
            switches.clone(),
            covers.folder,
            new,
        )
        .await
    }

    fn sql<T>(temp: &TempDatabase, run: impl FnOnce(&Connection) -> T) -> T {
        temp.db.setup_new_transaction(|conn| Ok(run(conn))).unwrap()
    }

    fn count(temp: &TempDatabase, table: &str) -> i64 {
        sql(temp, |conn| {
            conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                row.get(0)
            })
            .unwrap()
        })
    }

    #[tokio::test]
    async fn a_folder_added_with_its_toggle_on_gets_its_own_library_named_after_it() {
        let temp = TempDatabase::open();
        let dir = TempDir::new();
        fs::create_dir_all(dir.path().join("Manga")).unwrap();

        let added = add(
            &temp,
            request(&dir.path().join("Manga"), Some((LibraryType::Comics, None))),
        )
        .await
        .unwrap();

        assert_eq!(added.data.path, real(&dir.path().join("Manga")));
        assert!(added.data.scanned);
        assert_eq!(added.data.library_type, Some(LibraryType::Comics));
        let library_id = added.data.library_id.expect("a library of its own");
        let library = temp.db.get_entry::<LibraryMetadata>(library_id).unwrap();
        assert_eq!(library.name, "Manga", "named after the folder");
        assert_eq!(library.library_type, LibraryType::Comics);
        let stored = temp.db.get_entry::<Directory>(added.id).unwrap();
        assert_eq!(stored.library_id, Some(library_id));
    }

    #[tokio::test]
    async fn a_folder_asking_for_a_library_of_a_type_no_module_reads_is_not_added() {
        let temp = TempDatabase::open();
        let dir = TempDir::new();
        fs::create_dir_all(dir.path().join("Music")).unwrap();
        let music = dir.path().join("Music");

        for library_type in [LibraryType::Music, LibraryType::Magazines] {
            let refused = add(&temp, request(&music, Some((library_type, None)))).await;
            assert!(
                matches!(refused, Err(AppErrors::Library(LibraryError::ModuleOff))),
                "{library_type:?}: {refused:?}"
            );
        }
        assert_eq!(count(&temp, "directories"), 0, "nothing is stored");
        assert_eq!(count(&temp, "library"), 0);

        let added = add(&temp, request(&music, None)).await.unwrap();
        assert_eq!(
            added.data.library_id, None,
            "without a library of its own it is books'"
        );
    }

    #[tokio::test]
    async fn a_folder_the_scans_would_hand_a_module_switched_off_is_not_added() {
        let temp = TempDatabase::open();
        let dir = TempDir::new();
        let media = dir.path().join("Media");
        fs::create_dir_all(&media).unwrap();
        let switches = ModuleSwitches::default();
        let add = |new| {
            let readers = vec![
                reader(ModuleId::Books, &[LibraryType::Books, LibraryType::Comics]),
                reader(ModuleId::Music, &[LibraryType::Music]),
            ];
            add_switched(&temp, readers, &switches, new)
        };
        let refused = |result: Result<WithId<DirectorySummary>, AppErrors>| {
            assert!(
                matches!(result, Err(AppErrors::Library(LibraryError::ModuleOff))),
                "{result:?}"
            );
        };

        switches.set(ModuleId::Music, false);
        refused(add(request(&media, Some((LibraryType::Music, None)))).await);
        let books = add(request(&media, Some((LibraryType::Books, None)))).await;
        let books = books.expect("books' is still on");
        remove_directory(Arc::clone(&temp.db), Modules::default(), books.id)
            .await
            .unwrap();
        switches.set(ModuleId::Books, false);
        refused(add(request(&media, None)).await);
        refused(add(request(&media, Some((LibraryType::Comics, None)))).await);
        assert_eq!(count(&temp, "directories"), 0, "nothing is stored");

        let added = add(unscanned(&media)).await;
        assert!(!added.unwrap().data.scanned, "no scan hands it to anyone");
    }

    #[tokio::test]
    async fn a_folder_added_with_its_toggle_off_gets_no_library() {
        let temp = TempDatabase::open();
        let dir = TempDir::new();
        fs::create_dir_all(dir.path().join("Manga")).unwrap();

        let added = add(&temp, request(&dir.path().join("Manga"), None))
            .await
            .unwrap();

        assert_eq!(added.data.library_id, None);
        assert_eq!(count(&temp, "library"), 0, "no library is made");
    }

    #[tokio::test]
    async fn a_folder_added_unscanned_takes_no_library_of_its_own() {
        let temp = TempDatabase::open();
        let dir = TempDir::new();
        let media = dir.path().join("Media");
        fs::create_dir_all(&media).unwrap();

        let with_library = NewDirectory {
            scanned: false,
            ..request(&media, Some((LibraryType::Comics, None)))
        };
        let refused = add(&temp, with_library).await.unwrap_err();
        assert!(matches!(refused, AppErrors::InvalidRequest), "{refused:?}");
        assert_eq!(count(&temp, "library"), 0);
        assert_eq!(count(&temp, "directories"), 0);

        let added = add(&temp, unscanned(&media)).await.unwrap();

        assert!(!added.data.scanned);
        assert_eq!(added.data.library_id, None);
        assert!(!temp.db.get_entry::<Directory>(added.id).unwrap().scanned);
    }

    #[tokio::test]
    async fn an_unscanned_folder_overlaps_as_a_scanned_one_does() {
        let temp = TempDatabase::open();
        let dir = TempDir::new();
        fs::create_dir_all(dir.path().join("Media/Movies")).unwrap();
        fs::create_dir_all(dir.path().join("Books/Plex")).unwrap();
        add(&temp, unscanned(&dir.path().join("Media/Movies")))
            .await
            .unwrap();
        add(&temp, request(&dir.path().join("Books"), None))
            .await
            .unwrap();

        for new in [
            request(&dir.path().join("Media"), None),
            unscanned(&dir.path().join("Books/Plex")),
        ] {
            let path = new.path.clone();
            let refused = add(&temp, new).await.unwrap_err();
            assert!(
                matches!(refused, AppErrors::Directory(DirectoryError::Overlaps)),
                "{path}: {refused:?}"
            );
        }
        assert_eq!(count(&temp, "directories"), 2);
    }

    #[tokio::test]
    async fn a_given_library_name_is_trimmed_and_a_toggle_without_a_type_or_name_is_refused() {
        let temp = TempDatabase::open();
        let dir = TempDir::new();
        dir.write("Manga/Berserk v01.cbz", b"cbz");
        let manga = dir.path().join("Manga");

        for (new, expected) in [
            (
                request(&manga, Some((LibraryType::Comics, Some("   ")))),
                "invalid_name",
            ),
            (
                NewDirectory {
                    library_type: None,
                    ..request(&manga, Some((LibraryType::Comics, None)))
                },
                "invalid_request",
            ),
        ] {
            let refused = add(&temp, new).await.unwrap_err();
            assert!(
                matches!(
                    (&refused, expected),
                    (
                        AppErrors::Library(LibraryError::InvalidName),
                        "invalid_name"
                    ) | (AppErrors::InvalidRequest, "invalid_request")
                ),
                "{expected}: {refused:?}"
            );
        }
        assert_eq!(count(&temp, "directories"), 0);
        assert_eq!(count(&temp, "library"), 0);

        let added = add(
            &temp,
            request(&manga, Some((LibraryType::Books, Some("  My Manga \n")))),
        )
        .await
        .unwrap();
        let library = temp
            .db
            .get_entry::<LibraryMetadata>(added.data.library_id.unwrap())
            .unwrap();
        assert_eq!(library.name, "My Manga");
        assert_eq!(library.library_type, LibraryType::Books);
    }

    #[tokio::test]
    async fn a_relative_or_missing_path_or_a_file_is_not_a_folder_to_add() {
        let temp = TempDatabase::open();
        let dir = TempDir::new();
        let file = dir.write("Manga/Berserk v01.cbz", b"cbz");

        // `src` exists where the tests run, so only the relative-path check refuses it.
        assert!(Path::new("src").is_dir());
        for path in [
            Path::new("src").to_path_buf(),
            Path::new("./src").to_path_buf(),
            dir.path().join("Missing"),
            file,
        ] {
            let refused = add(&temp, request(&path, None)).await.unwrap_err();
            assert!(
                matches!(refused, AppErrors::Directory(DirectoryError::NotFound)),
                "{path:?}: {refused:?}"
            );
        }
        assert_eq!(count(&temp, "directories"), 0);
    }

    #[tokio::test]
    async fn the_same_folder_spelled_another_way_is_taken() {
        let temp = TempDatabase::open();
        let dir = TempDir::new();
        dir.write("Manga/Berserk v01.cbz", b"cbz");
        dir.write("Comics/Saga v01.cbz", b"cbz");
        add(&temp, request(&dir.path().join("Manga"), None))
            .await
            .unwrap();

        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut spellings = vec![
            dir.path().join("Manga/"),
            dir.path().join("Comics/../Manga"),
            Path::new(&real(dir.path())).join("Manga"),
        ];
        #[cfg(unix)]
        {
            let link = dir.path().join("Link");
            std::os::unix::fs::symlink(dir.path().join("Manga"), &link).unwrap();
            spellings.push(link);
        }
        for path in spellings {
            let refused = add(&temp, request(&path, None)).await.unwrap_err();
            assert!(
                matches!(refused, AppErrors::Directory(DirectoryError::Taken)),
                "{path:?}: {refused:?}"
            );
        }
        assert_eq!(count(&temp, "directories"), 1);
    }

    #[tokio::test]
    async fn a_folder_inside_or_around_another_directory_overlaps_but_a_neighbour_does_not() {
        let temp = TempDatabase::open();
        let dir = TempDir::new();
        dir.write("Books/Manga/Berserk v01.cbz", b"cbz");
        dir.write("Books-old/Saga v01.cbz", b"cbz");
        add(&temp, request(&dir.path().join("Books"), None))
            .await
            .unwrap();

        for path in [dir.path().join("Books/Manga"), dir.path().to_path_buf()] {
            let refused = add(&temp, request(&path, None)).await.unwrap_err();
            assert!(
                matches!(refused, AppErrors::Directory(DirectoryError::Overlaps)),
                "{path:?}: {refused:?}"
            );
        }
        add(&temp, request(&dir.path().join("Books-old"), None))
            .await
            .expect("only the first part of the name is the same");
        assert_eq!(count(&temp, "directories"), 2);
    }

    #[tokio::test]
    async fn a_folder_inside_or_around_the_cover_folder_or_the_databases_folder_overlaps() {
        let dir = TempDir::new();
        let elsewhere = TempDir::new();
        fs::create_dir_all(dir.path().join("data")).unwrap();
        let db = Arc::new(
            Database::open(
                &dir.path().join("data/app_data.sqlite"),
                &Modules::default(),
            )
            .unwrap(),
        );
        let covers = Covers::in_folder(&elsewhere.path().join("covers")).unwrap();
        let add = |path: PathBuf| {
            let modules = Modules::default();
            add_directory(
                Arc::clone(&db),
                modules,
                ModuleSwitches::default(),
                covers.folder.clone(),
                request(&path, None),
            )
        };
        for folder in ["data/books", "books"] {
            fs::create_dir_all(dir.path().join(folder)).unwrap();
        }
        fs::create_dir_all(elsewhere.path().join("covers/books")).unwrap();

        for path in [
            dir.path().join("data"),
            dir.path().join("data/books"),
            dir.path().to_path_buf(),
            elsewhere.path().join("covers"),
            elsewhere.path().join("covers/books"),
            elsewhere.path().to_path_buf(),
        ] {
            let refused = add(path.clone()).await.unwrap_err();
            assert!(
                matches!(refused, AppErrors::Directory(DirectoryError::Overlaps)),
                "{path:?}: {refused:?}"
            );
        }
        add(dir.path().join("books"))
            .await
            .expect("beside the database's folder");
    }

    #[tokio::test]
    async fn a_library_of_a_type_with_one_folder_is_given_one_and_no_second() {
        let temp = TempDatabase::open();
        let dir = TempDir::new();
        for name in ["Own", "First", "Second"] {
            fs::create_dir_all(dir.path().join(name)).unwrap();
        }
        let add = |name: &str, new: NewDirectory| {
            let books = reader(ModuleId::Books, &[LibraryType::Books]);
            let reports = reader(ModuleId::Reports, &[LibraryType::Reports]);
            let path = dir.path().join(name).to_string_lossy().into_owned();
            let new = NewDirectory { path, ..new };
            let (temp, switches) = (&temp, ModuleSwitches::default());
            async move { add_switched(temp, vec![books, reports], &switches, new).await }
        };
        let own = request(dir.path(), Some((LibraryType::Reports, None)));
        let own = add("Own", own).await.unwrap().data.library_id.unwrap();
        let [reports, books] = [LibraryType::Reports, LibraryType::Books].map(|library_type| {
            let library = LibraryMetadata {
                name: "Notes".to_string(),
                library_type,
                description: None,
                is_sensitive: false,
            };
            temp.db.insert(&library).unwrap()
        });
        let to = |library_id: i64| NewDirectory {
            library_id: Some(library_id),
            ..request(dir.path(), None)
        };

        let added = add("First", to(reports)).await.unwrap();
        assert_eq!(added.data.library_id, Some(reports));
        for full in [own, reports] {
            let refused = add("Second", to(full)).await;
            assert!(
                matches!(
                    refused,
                    Err(AppErrors::Library(LibraryError::HasDirectories))
                ),
                "{refused:?}"
            );
        }
        for wrong in [
            to(books),
            NewDirectory {
                scanned: false,
                ..to(reports)
            },
            NewDirectory {
                library_id: Some(reports),
                ..request(dir.path(), Some((LibraryType::Reports, None)))
            },
        ] {
            let refused = add("Second", wrong).await;
            assert!(
                matches!(refused, Err(AppErrors::InvalidRequest)),
                "{refused:?}"
            );
        }
        let unknown = add("Second", to(99)).await;
        assert!(matches!(
            unknown,
            Err(AppErrors::Database(DatabaseError::EntryNotFound))
        ));
        assert_eq!(count(&temp, "directories"), 2);
    }

    #[tokio::test]
    async fn the_directories_are_listed_by_path_with_their_libraries_and_whether_they_are_scanned()
    {
        let temp = TempDatabase::open();
        let dir = TempDir::new();
        for folder in ["Novels", "Comics", "Manga"] {
            fs::create_dir_all(dir.path().join(folder)).unwrap();
        }
        let novels = add(&temp, unscanned(&dir.path().join("Novels")))
            .await
            .unwrap();
        let comics = add(
            &temp,
            request(
                &dir.path().join("Comics"),
                Some((LibraryType::Comics, None)),
            ),
        )
        .await
        .unwrap();
        let manga = add(&temp, request(&dir.path().join("Manga"), None))
            .await
            .unwrap();

        let listed = all_directories(Arc::clone(&temp.db)).await.unwrap();

        let found: Vec<_> = listed
            .iter()
            .map(|one| {
                (
                    one.id,
                    one.data.path.as_str(),
                    one.data.library_id,
                    one.data.library_type,
                    one.data.scanned,
                )
            })
            .collect();
        let expected = [&comics, &manga, &novels].map(|one| {
            (
                one.id,
                one.data.path.as_str(),
                one.data.library_id,
                one.data.library_type,
                one.data.scanned,
            )
        });
        assert_eq!(found, expected);
        assert!(!novels.data.scanned);
    }

    /// Each directory a module was asked to remove, and whether its row was still there then.
    type Seen = Arc<Mutex<Vec<(i64, bool)>>>;

    /// A module that writes a row of its own as a directory is removed, notes what it saw, and
    /// fails when told to.
    struct Remover {
        id: ModuleId,
        fails: bool,
        seen: Seen,
    }

    impl Module for Remover {
        fn id(&self) -> ModuleId {
            self.id
        }

        fn library_types(&self) -> &'static [LibraryType] {
            &[]
        }

        fn removing_directory(
            &self,
            conn: &Connection,
            directory_id: i64,
        ) -> Result<(), AppErrors> {
            let present = conn
                .query_row(
                    "SELECT COUNT(*) FROM directories WHERE id = ?1",
                    [directory_id],
                    |row| row.get::<_, i64>(0),
                )
                .unwrap()
                == 1;
            self.seen.lock().unwrap().push((directory_id, present));
            conn.execute(
                "INSERT INTO library (library_name, library_type) VALUES ('Written', 'books')",
                [],
            )
            .unwrap();
            if self.fails {
                return Err(AppErrors::InvalidRequest);
            }
            Ok(())
        }
    }

    /// Books' and video's ids, `fails` the second's, and what each saw.
    fn removers(fails: bool) -> (Modules, [Seen; 2]) {
        let seen = [Arc::default(), Arc::default()];
        let modules = Modules::new(vec![
            Arc::new(Remover {
                id: ModuleId::Books,
                fails: false,
                seen: Arc::clone(&seen[0]),
            }),
            Arc::new(Remover {
                id: ModuleId::Video,
                fails,
                seen: Arc::clone(&seen[1]),
            }),
        ])
        .unwrap();
        (modules, seen)
    }

    #[tokio::test]
    async fn every_module_removes_its_rows_of_a_directory_before_its_row_goes() {
        let temp = TempDatabase::open();
        let dir = TempDir::new();
        for folder in ["Manga", "Comics"] {
            fs::create_dir_all(dir.path().join(folder)).unwrap();
        }
        let manga = add(
            &temp,
            request(&dir.path().join("Manga"), Some((LibraryType::Comics, None))),
        )
        .await
        .unwrap();
        let comics = add(&temp, request(&dir.path().join("Comics"), None))
            .await
            .unwrap();
        let (modules, seen) = removers(false);

        remove_directory(Arc::clone(&temp.db), modules.clone(), manga.id)
            .await
            .unwrap();

        for one in &seen {
            assert_eq!(*one.lock().unwrap(), [(manga.id, true)]);
        }
        let remaining = all_directories(Arc::clone(&temp.db)).await.unwrap();
        assert_eq!(
            remaining.iter().map(|one| one.id).collect::<Vec<_>>(),
            [comics.id]
        );
        assert_eq!(count(&temp, "library"), 3, "its library stays");
        assert!(dir.path().join("Manga").exists(), "the folder stays");

        let unknown = remove_directory(Arc::clone(&temp.db), modules, manga.id)
            .await
            .unwrap_err();
        assert!(matches!(
            unknown,
            AppErrors::Database(DatabaseError::EntryNotFound)
        ));
        assert_eq!(count(&temp, "library"), 3, "nothing written for it stays");
    }

    #[tokio::test]
    async fn a_module_that_fails_keeps_the_directory_and_undoes_the_others_rows() {
        let temp = TempDatabase::open();
        let dir = TempDir::new();
        fs::create_dir_all(dir.path().join("Manga")).unwrap();
        let manga = add(&temp, request(&dir.path().join("Manga"), None))
            .await
            .unwrap();
        let (modules, seen) = removers(true);

        let refused = remove_directory(Arc::clone(&temp.db), modules, manga.id)
            .await
            .unwrap_err();

        assert!(matches!(refused, AppErrors::InvalidRequest), "{refused:?}");
        for one in &seen {
            assert_eq!(one.lock().unwrap().len(), 1, "each module was asked once");
        }
        assert_eq!(count(&temp, "directories"), 1, "the directory stays");
        assert_eq!(
            count(&temp, "library"),
            0,
            "the first module's write is undone"
        );
    }

    #[test]
    fn folders_overlap_by_whole_names_only() {
        let books = Path::new("/srv/books");
        assert!(overlap(books, books));
        assert!(overlap(books, Path::new("/srv/books/manga")));
        assert!(overlap(Path::new("/srv"), books));
        assert!(!overlap(books, Path::new("/srv/books-old")));
        assert!(!overlap(books, Path::new("/srv/comics")));
    }
}
