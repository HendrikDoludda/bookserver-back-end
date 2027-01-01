//! What the files uploaded into books' directories are to their scan: the kinds it reads, which of
//! them may lie together in a folder, and the book and the series each becomes part of.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

use rusqlite::Connection;
use serde_json::{Map, Value};

use crate::{
    audio_tracks,
    book_errors::BookFolderError,
    book_models::{BookDatabaseColumns, BookFormat, BookMetadata, BookSeriesMetadata, ParsedName},
    book_pages,
    data_models::upload_model::{BookPreview, FileKind, PreviewSeries},
    scanner::{
        comic_info,
        folder_scanner::{self, parsed_name_at, series_by_title},
    },
};
use bookserver_core::{
    db::Database,
    error_types::{AppErrors, UploadError},
    models::QuerySeparator,
    modules::fields_of,
    routes::uploads::{Folder, FolderRules, Target, Uploads},
};

/// What a file is to the scan, by its name.
#[derive(Debug)]
enum UploadKind {
    /// A PDF, EPUB, CBZ or M4B, which the scan stores as a book of its own.
    Book(BookFormat),
    /// A JPEG, PNG or WebP image, which makes the folder it lies in a book of pages.
    Page,
    /// A folder of pages' `ComicInfo.xml`, which the scan reads with the pages.
    ComicInfo,
    /// An audio file, which makes the folder it lies in — or the book a disc folder is part of —
    /// an audio book of tracks.
    Track,
    /// A `cover` or `folder` image beside tracks: their book's cover, never a page.
    Cover,
}

impl UploadKind {
    /// How a preview names it.
    fn answered(&self) -> FileKind {
        match self {
            UploadKind::Book(_) => FileKind::Book,
            UploadKind::Page => FileKind::Page,
            UploadKind::ComicInfo => FileKind::ComicInfo,
            UploadKind::Track => FileKind::Track,
            UploadKind::Cover => FileKind::Cover,
        }
    }

    /// Whether it makes an audio book, or is part of one.
    fn is_audio(&self) -> bool {
        match self {
            UploadKind::Book(format) => format.is_audio(),
            UploadKind::Track | UploadKind::Cover => true,
            UploadKind::Page | UploadKind::ComicInfo => false,
        }
    }
}

/// What a file named `name` is to the scan, by the scanner's own lists, so an upload is only ever
/// what a scan catalogs: 400 `unsupported_file_type` for a file the scan doesn't read.
fn file_kind(name: &str) -> Result<UploadKind, UploadError> {
    if let Some(format) = folder_scanner::book_format(Path::new(name)) {
        Ok(UploadKind::Book(format))
    } else if audio_tracks::is_track(name) {
        Ok(UploadKind::Track)
    } else if book_pages::page_media_type(name).is_some() {
        Ok(UploadKind::Page)
    } else if name.eq_ignore_ascii_case(comic_info::FILE_NAME) {
        Ok(UploadKind::ComicInfo)
    } else {
        Err(UploadError::UnsupportedFileType)
    }
}

/// Books' part of uploads.
pub struct BookUploads;

impl Uploads for BookUploads {
    fn holds_any(&self, conn: &Connection, directory_id: i64) -> Result<bool, AppErrors> {
        let book = Database::search_for_single_row_with_connection::<BookMetadata>(
            conn,
            &[BookDatabaseColumns::DirectoryId],
            &[&directory_id],
            QuerySeparator::And,
        )?;
        Ok(book.is_some())
    }

    fn rules(&self, into: &Target) -> Box<dyn FolderRules> {
        Box::new(BookFolder::of(into))
    }

    fn previews(
        &self,
        conn: &Connection,
        into: &Target,
        _around: &[PathBuf],
        names: &[String],
    ) -> Result<Vec<Map<String, Value>>, AppErrors> {
        // Many pages are one book, whose series is looked up once.
        let mut found: HashMap<(String, bool), Option<PreviewSeries>> = HashMap::new();
        kinds_of(into, names)?
            .into_iter()
            .zip(names)
            .map(|(kind, name)| {
                let book = book_of(&into.folder, name, &kind);
                let key = (book.title.clone(), kind.is_audio());
                let series = match found.get(&key) {
                    Some(series) => series.clone(),
                    None => {
                        let series = series_of(conn, &key.0, key.1, into.directory_id)?;
                        found.insert(key, series.clone());
                        series
                    }
                };
                Ok(fields_of(&BookPreview {
                    kind: kind.answered(),
                    title: book.title,
                    series,
                    volume: book.volume_number,
                    chapter: book.chapter_number,
                }))
            })
            .collect()
    }
}

/// The series of the directory `directory_id` that a book titled `title` joins, if there is one.
fn series_of(
    conn: &Connection,
    title: &str,
    audio: bool,
    directory_id: i64,
) -> Result<Option<PreviewSeries>, AppErrors> {
    series_by_title(conn, title, audio, directory_id)?
        .map(|id| {
            let series = Database::get_entry_with_connection::<BookSeriesMetadata>(conn, id)?;
            Ok(PreviewSeries {
                id,
                name: series.name,
            })
        })
        .transpose()
}

/// The kind of each of `names`, all of which may go into `into`, once all of them arrived: a cover
/// image is the tracks' beside it, whichever came first.
fn kinds_of(into: &Target, names: &[String]) -> Result<Vec<UploadKind>, AppErrors> {
    let mut folder = BookFolder::of(into);
    for name in names {
        folder.arrived(name);
    }
    names
        .iter()
        .map(|name| match file_kind(name)? {
            UploadKind::Page if folder.tracks && bookserver_audio::is_cover_image(name) => {
                Ok(UploadKind::Cover)
            }
            kind => Ok(kind),
        })
        .collect()
}

/// What a folder holds, as the rules for a file going into it read it.
#[derive(Debug, Default)]
struct BookFolder {
    /// Whether it is the directory's own folder, where images and tracks make no book.
    is_root: bool,
    /// Whether a book file lies directly in it.
    books: bool,
    /// Whether a page image other than a `cover` or `folder` image lies directly in it.
    pages: bool,
    /// Whether a `cover` or `folder` image lies directly in it: a page, unless tracks lie beside it.
    covers: bool,
    /// Whether a track lies directly in it.
    tracks: bool,
}

impl BookFolder {
    fn of(into: &Target) -> Self {
        let mut folder = BookFolder {
            is_root: into.folder.is_root(),
            ..BookFolder::default()
        };
        for name in into.contents.files() {
            folder.arrived(name);
        }
        folder
    }

    /// Whether the scan reads it as a book of pages, once it lies below the root.
    fn holds_pages(&self) -> bool {
        self.pages || (self.covers && !self.tracks)
    }
}

impl FolderRules for BookFolder {
    /// A folder holds book files, a book's pages or its tracks, never two of them, and only a cover
    /// image beside tracks.
    fn check(&self, name: &str) -> Result<(), AppErrors> {
        let refused = match file_kind(name)? {
            // Images and tracks in the root make no book, so a book file may lie beside them there.
            UploadKind::Book(_) if self.is_root => return Ok(()),
            UploadKind::Book(_) if self.tracks => BookFolderError::FolderHoldsTracks,
            UploadKind::Book(_) if self.holds_pages() => BookFolderError::FolderHoldsPages,
            UploadKind::Track if self.is_root => BookFolderError::TracksInRoot,
            UploadKind::Track if self.books => BookFolderError::FolderHoldsBooks,
            UploadKind::Track if self.pages => BookFolderError::FolderHoldsPages,
            UploadKind::Page | UploadKind::ComicInfo if self.is_root => {
                BookFolderError::PagesInRoot
            }
            UploadKind::Page if self.tracks && bookserver_audio::is_cover_image(name) => {
                return Ok(())
            }
            UploadKind::Page | UploadKind::ComicInfo if self.tracks => {
                BookFolderError::FolderHoldsTracks
            }
            UploadKind::Page | UploadKind::ComicInfo if self.books => {
                BookFolderError::FolderHoldsBooks
            }
            _ => return Ok(()),
        };
        Err(refused.into())
    }

    fn arrived(&mut self, name: &str) {
        match file_kind(name) {
            Ok(UploadKind::Book(_)) => self.books = true,
            Ok(UploadKind::Track) => self.tracks = true,
            Ok(UploadKind::Page | UploadKind::Cover) if bookserver_audio::is_cover_image(name) => {
                self.covers = true;
            }
            Ok(UploadKind::Page | UploadKind::Cover) => self.pages = true,
            Ok(UploadKind::ComicInfo) | Err(_) => {}
        }
    }
}

/// The title and numbers of the book a file named `name` of `kind` is part of once in `folder`:
/// a book file is a book of its own, a page or `ComicInfo.xml` part of its folder's, a track or a
/// cover its folder's — or, in a disc folder below another, that folder's.
fn book_of(folder: &Folder, name: &str, kind: &UploadKind) -> ParsedName {
    match kind {
        UploadKind::Book(format) => parsed_name_at(&folder.path().join(name), format),
        UploadKind::Page | UploadKind::ComicInfo => {
            parsed_name_at(&folder.path(), &BookFormat::ImageComic)
        }
        UploadKind::Track | UploadKind::Cover => {
            let path = folder.path();
            // Judged by the name alone: the book folder above may not exist yet.
            let on_disc = folder.names().len() > 1
                && folder
                    .names()
                    .last()
                    .is_some_and(|name| bookserver_audio::is_disc_name(name));
            let book = match path.parent() {
                Some(parent) if on_disc => parent.to_path_buf(),
                _ => path,
            };
            parsed_name_at(&book, &BookFormat::AudioFolder)
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{fs, io, sync::Arc, time::SystemTime};

    use axum::body::Bytes;

    use super::*;
    use crate::test_support::{books_modules, BookFiles};
    use bookserver_audio::test_support::{Silence, Tagging};
    use bookserver_core::{
        data_models::{
            scan_model::ScanScope,
            upload_model::{FilePreview, UploadPreview, UploadPreviewRequest},
        },
        models::Directory,
        routes::uploads::{self, check_names, Contents, Readers, Upload},
        scanner::{
            cover_image_retriever::Covers, folder_watch::FolderWatch, heartbeat::Heartbeat,
            scan_jobs::ScanJobs,
        },
        test_support::{TempDatabase, TempDir},
    };

    fn readers() -> Readers {
        Readers {
            modules: books_modules(),
            ..Readers::default()
        }
    }

    async fn preview(
        db: Arc<Database>,
        directory_id: i64,
        request: UploadPreviewRequest,
    ) -> Result<UploadPreview, AppErrors> {
        uploads::preview(db, readers(), directory_id, request).await
    }

    #[test]
    fn a_file_is_a_book_a_page_or_comic_info_by_its_name_in_any_case() {
        assert!(matches!(
            file_kind("Berserk v01.CBZ"),
            Ok(UploadKind::Book(BookFormat::Cbz))
        ));
        assert!(matches!(
            file_kind("Dune.Epub"),
            Ok(UploadKind::Book(BookFormat::Epub))
        ));
        assert!(matches!(
            file_kind("Report.PDF"),
            Ok(UploadKind::Book(BookFormat::Pdf))
        ));
        assert!(matches!(
            file_kind("Hyperion v01.M4B"),
            Ok(UploadKind::Book(BookFormat::Audio))
        ));
        for name in ["001.jpg", "002.JPEG", "003.png", "004.WebP"] {
            assert!(matches!(file_kind(name), Ok(UploadKind::Page)), "{name}");
        }
        for name in ["ComicInfo.xml", "comicinfo.XML"] {
            assert!(
                matches!(file_kind(name), Ok(UploadKind::ComicInfo)),
                "{name}"
            );
        }
        for name in [
            "Track 01.flac",
            "02.MP3",
            "03.m4a",
            "04.opus",
            "05.ogg",
            "06.wav",
            "07.aiff",
        ] {
            assert!(matches!(file_kind(name), Ok(UploadKind::Track)), "{name}");
        }
    }

    #[test]
    fn a_file_the_scan_does_not_read_is_refused_and_a_bad_name_before_that() {
        for name in [
            "Berserk v01.cbr",
            "Berserk v01.cbz.part",
            "Track 01.wma",
            "Track 01.flac.part",
            "README",
            "cover.gif",
            "Info.xml",
            "notes.txt",
        ] {
            assert!(
                matches!(file_kind(name), Err(UploadError::UnsupportedFileType)),
                "{name}"
            );
        }
        for name in [
            "",
            ".Berserk v01.cbz",
            "Berserk v01.cbz.",
            "CON.cbz",
            "Berserk:v01.cbz",
            "notes.txt ",
        ] {
            assert!(
                checked(&folder_at(&["Berserk"], 1), holding(&[]), &[name])
                    == [Err("invalid_file_name")],
                "{name:?}"
            );
        }
    }

    /// The directory at `dir`, stored as adding it stores it: canonical, in no library.
    fn add_directory(temp: &TempDatabase, dir: &Path) -> i64 {
        temp.db
            .insert(&Directory {
                path: fs::canonicalize(dir)
                    .unwrap()
                    .to_string_lossy()
                    .into_owned(),
                library_id: None,
                scanned: true,
                created_at: SystemTime::now(),
            })
            .unwrap()
    }

    /// A folder of the directory at `/books`: `names` from the root down, the first `existing` of
    /// them there.
    fn folder_at(names: &[&str], existing: usize) -> Folder {
        Folder::at("/books", names, existing)
    }

    /// A folder that holds the files `names`.
    fn holding(names: &[&str]) -> Contents {
        Contents::of_files(names)
    }

    /// Each name's kind as a preview answers it, or its problem's key.
    fn checked(
        folder: &Folder,
        contents: Contents,
        names: &[&str],
    ) -> Vec<Result<FileKind, &'static str>> {
        let names: Vec<String> = names.iter().map(|name| name.to_string()).collect();
        let into = Target {
            directory_id: 1,
            library_type: None,
            folder: folder.clone(),
            contents,
        };
        let checked = check_names(&BookUploads, &into, &names);
        let accepted: Vec<String> = names
            .iter()
            .zip(&checked)
            .filter(|(_, checked)| checked.is_ok())
            .map(|(name, _)| name.clone())
            .collect();
        let mut kinds = kinds_of(&into, &accepted).unwrap().into_iter();
        checked
            .into_iter()
            .map(|checked| match checked {
                Ok(()) => Ok(kinds.next().unwrap().answered()),
                Err(error) => Err(error.key()),
            })
            .collect()
    }

    #[test]
    fn a_name_is_refused_by_the_rules_its_kind_its_length_or_its_folder() {
        let series = folder_at(&["Berserk"], 1);
        let books = || holding(&["Berserk v01.cbz"]);
        // 6 bytes of root and 969 of folders: no room left for the staging file's name.
        let long = ["f", "g", "h", "i"].map(|name| name.repeat(255));
        let deep = folder_at(&[&long[0], &long[1], &long[2], &long[3][..200]], 0);

        assert_eq!(
            checked(
                &series,
                books(),
                &[
                    "CON.cbz",
                    "Berserk v02.cbr",
                    "berserk V01.CBZ",
                    "001.jpg",
                    "ComicInfo.xml"
                ]
            ),
            [
                Err("invalid_file_name"),
                Err("unsupported_file_type"),
                Err("file_taken"),
                Err("folder_holds_books"),
                Err("folder_holds_books"),
            ]
        );
        assert_eq!(
            checked(
                &folder_at(&[], 0),
                holding(&[]),
                &["001.jpg", "ComicInfo.xml"]
            ),
            [Err("pages_in_root"), Err("pages_in_root")]
        );
        assert_eq!(
            checked(
                &folder_at(&["Dune", "v01"], 2),
                holding(&["001.jpg"]),
                &["Dune v01.cbz", "002.jpg", "ComicInfo.xml"]
            ),
            [
                Err("folder_holds_pages"),
                Ok(FileKind::Page),
                Ok(FileKind::ComicInfo)
            ]
        );
        assert_eq!(
            checked(&deep, Contents::default(), &["v01.cbz"]),
            [Err("path_too_long")]
        );
    }

    #[test]
    fn a_track_goes_into_a_folder_of_its_own_beside_tracks_and_their_cover_alone() {
        let book = || folder_at(&["Dune v01"], 1);

        assert_eq!(
            checked(
                &folder_at(&[], 0),
                Contents::default(),
                &["01.flac", "Dune v01.m4b"]
            ),
            [Err("tracks_in_root"), Ok(FileKind::Book)],
            "an .m4b is a book of its own, anywhere"
        );
        assert_eq!(
            checked(&book(), holding(&["Dune v01.cbz"]), &["01.flac"]),
            [Err("folder_holds_books")]
        );
        assert_eq!(
            checked(&book(), holding(&["001.jpg"]), &["01.flac"]),
            [Err("folder_holds_pages")]
        );
        assert_eq!(
            checked(
                &book(),
                holding(&["01.flac"]),
                &[
                    "02.flac",
                    "cover.jpg",
                    "Folder.PNG",
                    "001.jpg",
                    "ComicInfo.xml",
                    "Dune v01.epub",
                    "Dune v01.m4b",
                    "01.FLAC"
                ]
            ),
            [
                Ok(FileKind::Track),
                Ok(FileKind::Cover),
                Ok(FileKind::Cover),
                Err("folder_holds_tracks"),
                Err("folder_holds_tracks"),
                Err("folder_holds_tracks"),
                Err("folder_holds_tracks"),
                Err("file_taken"),
            ]
        );
    }

    #[test]
    fn a_cover_image_without_tracks_is_a_page_and_with_them_their_cover() {
        let book = || folder_at(&["Dune v01"], 1);
        let covered = || holding(&["cover.jpg"]);

        assert_eq!(
            checked(&book(), covered(), &["Dune v01.cbz", "01.flac"]),
            [Err("folder_holds_pages"), Ok(FileKind::Track)],
            "a cover alone makes a book of pages, which tracks may still join"
        );
        assert_eq!(
            checked(
                &book(),
                holding(&["01.flac", "cover.jpg"]),
                &["Dune v01.cbz"]
            ),
            [Err("folder_holds_tracks")]
        );
        assert_eq!(
            checked(&folder_at(&[], 0), holding(&["01.flac"]), &["cover.jpg"]),
            [Err("pages_in_root")],
            "tracks lying in the root make no book to cover"
        );
    }

    #[test]
    fn tracks_and_their_cover_pass_in_either_order_and_the_cover_is_theirs() {
        let new = || folder_at(&["Dune v01"], 0);
        let order = |names: &[&str]| checked(&new(), Contents::default(), names);

        assert_eq!(
            order(&["01.flac", "cover.jpg", "02.flac"]),
            [
                Ok(FileKind::Track),
                Ok(FileKind::Cover),
                Ok(FileKind::Track)
            ]
        );
        assert_eq!(
            order(&["cover.jpg", "01.flac"]),
            [Ok(FileKind::Cover), Ok(FileKind::Track)]
        );
        assert_eq!(
            order(&["cover.jpg", "001.jpg"]),
            [Ok(FileKind::Page), Ok(FileKind::Page)],
            "without tracks, a cover image is a page"
        );
        assert_eq!(
            order(&["01.flac", "001.jpg"]),
            [Ok(FileKind::Track), Err("folder_holds_tracks")]
        );
        assert_eq!(
            order(&["001.jpg", "01.flac"]),
            [Ok(FileKind::Page), Err("folder_holds_pages")]
        );
        assert_eq!(
            order(&["Dune v01.cbz", "01.flac"]),
            [Ok(FileKind::Book), Err("folder_holds_books")]
        );
        assert_eq!(
            order(&["01.flac", "Dune v01.cbz"]),
            [Ok(FileKind::Track), Err("folder_holds_tracks")]
        );
        assert_eq!(
            order(&["cover.jpg", "01.flac", "001.jpg"]),
            [
                Ok(FileKind::Cover),
                Ok(FileKind::Track),
                Err("folder_holds_tracks")
            ]
        );
    }

    #[test]
    fn a_folder_holds_tracks_and_a_cover_by_the_names_of_its_files() {
        let folder = |names: &[&str]| {
            BookFolder::of(&Target {
                directory_id: 1,
                library_type: None,
                folder: folder_at(&["Dune"], 1),
                contents: holding(names),
            })
        };

        let dune = folder(&["01.flac", "cover.jpg"]);
        assert!(dune.tracks && dune.covers && !dune.pages && !dune.books);
        assert!(!dune.holds_pages());
        let covered = folder(&["cover.jpg"]);
        assert!(!covered.tracks && covered.covers);
        assert!(covered.holds_pages(), "a lone cover image is a page");
    }

    #[test]
    fn a_track_is_part_of_its_folders_book_or_on_a_disc_of_the_folder_above() {
        let track = |names: &[&str]| book_of(&folder_at(names, 0), "01.flac", &UploadKind::Track);

        let own = track(&["Audio", "Dune v02"]);
        assert_eq!((own.title.as_str(), own.volume_number), ("Dune", Some(2)));
        for disc in [
            &["Audio", "Dune v02", "CD1"][..],
            &["Audio", "Dune v02", "Disc 2"],
        ] {
            let on_disc = track(disc);
            assert_eq!(
                (on_disc.title.as_str(), on_disc.volume_number),
                ("Dune", Some(2)),
                "{disc:?}"
            );
        }
        let cover = book_of(
            &folder_at(&["Dune v02", "CD1"], 0),
            "cover.jpg",
            &UploadKind::Cover,
        );
        assert_eq!(
            (cover.title.as_str(), cover.volume_number),
            ("Dune", Some(2))
        );
        assert_eq!(
            track(&["CD1"]).title,
            parsed_name_at(Path::new("/books/CD1"), &BookFormat::AudioFolder).title,
            "a disc folder right in the root is a book of its own"
        );
    }

    #[test]
    fn a_book_may_lie_beside_loose_images_in_the_root() {
        assert_eq!(
            checked(
                &folder_at(&[], 0),
                holding(&["cover.jpg", "001.jpg"]),
                &["Berserk v01.cbz"]
            ),
            [Ok(FileKind::Book)]
        );
    }

    #[test]
    fn a_name_counts_against_the_ones_before_it_that_pass() {
        let new = || folder_at(&["Vagabond"], 0);

        assert_eq!(
            checked(
                &new(),
                Contents::default(),
                &["Vagabond v01.cbz", "VAGABOND V01.cbz", "Vagabond v02.cbz"]
            ),
            [Ok(FileKind::Book), Err("file_taken"), Ok(FileKind::Book)],
            "two names alike"
        );
        assert_eq!(
            checked(
                &new(),
                Contents::default(),
                &["Vagabond v01.cbz", "001.jpg"]
            ),
            [Ok(FileKind::Book), Err("folder_holds_books")]
        );
        assert_eq!(
            checked(
                &new(),
                Contents::default(),
                &["001.jpg", "Vagabond v01.cbz"]
            ),
            [Ok(FileKind::Page), Err("folder_holds_pages")]
        );
        assert_eq!(
            checked(
                &new(),
                Contents::default(),
                &["Vagabond v01.cbr", "CON.cbz", "001.jpg", "001.JPG"]
            ),
            [
                Err("unsupported_file_type"),
                Err("invalid_file_name"),
                Ok(FileKind::Page),
                Err("file_taken"),
            ],
            "a refused name takes neither its name nor the folder for books"
        );
    }

    /// Scans every directory, as the scan the watcher starts would.
    async fn scan_now(temp: &TempDatabase, covers: &TempDir) {
        let db = Arc::clone(&temp.db);
        let covers = Covers::unmade(covers.path().to_path_buf());
        // On the blocking pool, as the scan worker runs it: it waits for the covers' lock there.
        tokio::task::spawn_blocking(move || {
            crate::test_support::scan_with_books(
                &db,
                &covers,
                &ScanScope::All,
                &Heartbeat::default(),
                &mut |_| {},
            )
            .unwrap();
        })
        .await
        .unwrap();
    }

    fn request(folder: &str, names: &[&str]) -> UploadPreviewRequest {
        UploadPreviewRequest {
            folder: folder.to_string(),
            names: names.iter().map(|name| name.to_string()).collect(),
        }
    }

    fn series_named(temp: &TempDatabase, name: &str) -> PreviewSeries {
        temp.db
            .read_now(|conn| {
                Ok(conn
                    .query_row(
                        "SELECT id, name FROM series WHERE name = ?1",
                        [name],
                        |row| {
                            Ok(PreviewSeries {
                                id: row.get(0)?,
                                name: row.get(1)?,
                            })
                        },
                    )
                    .unwrap())
            })
            .unwrap()
    }

    fn sql(temp: &TempDatabase, statement: &str) {
        temp.db
            .setup_new_transaction(|conn| {
                conn.execute(statement, []).unwrap();
                Ok(())
            })
            .unwrap();
    }

    fn accepted(
        name: &str,
        kind: FileKind,
        title: &str,
        series: Option<PreviewSeries>,
        volume: Option<i64>,
    ) -> FilePreview {
        FilePreview::Accepted {
            name: name.to_string(),
            fields: fields_of(&BookPreview {
                kind,
                title: title.to_string(),
                series,
                volume,
                chapter: None,
            }),
        }
    }

    /// Every path under `dir`, relative to it.
    fn everything_in(dir: &TempDir) -> Vec<PathBuf> {
        walkdir::WalkDir::new(dir.path())
            .sort_by_file_name()
            .into_iter()
            .map(|entry| {
                entry
                    .unwrap()
                    .path()
                    .strip_prefix(dir.path())
                    .unwrap()
                    .to_path_buf()
            })
            .collect()
    }

    #[tokio::test]
    async fn a_preview_names_the_series_each_book_joins_under_its_current_name() {
        let dir = TempDir::new();
        let other = TempDir::new();
        let covers = TempDir::new();
        let temp = TempDatabase::open();
        dir.write_cbz("Berserk/Berserk v01.cbz", &[("001.jpg", b"berserk")]);
        dir.write("Dune/v01/001.jpg", b"dune");
        other.write_cbz("Vagabond/Vagabond v01.cbz", &[("001.jpg", b"vagabond")]);
        let directory = add_directory(&temp, dir.path());
        add_directory(&temp, other.path());
        scan_now(&temp, &covers).await;
        let berserk = series_named(&temp, "Berserk");
        let dune = series_named(&temp, "Dune");
        sql(
            &temp,
            &format!(
                "UPDATE series SET name = 'Dune (Hardcover)' WHERE id = {}",
                dune.id
            ),
        );
        let before = everything_in(&dir);

        let answer = preview(
            Arc::clone(&temp.db),
            directory,
            request(
                "berserk",
                &["Berserk v02.cbz", "v03.cbz", "Vagabond v02.cbz"],
            ),
        )
        .await
        .unwrap();
        assert_eq!(
            answer.files,
            [
                accepted(
                    "Berserk v02.cbz",
                    FileKind::Book,
                    "Berserk",
                    Some(berserk.clone()),
                    Some(2)
                ),
                accepted(
                    "v03.cbz",
                    FileKind::Book,
                    "Berserk",
                    Some(berserk.clone()),
                    Some(3)
                ),
                accepted(
                    "Vagabond v02.cbz",
                    FileKind::Book,
                    "Vagabond",
                    None,
                    Some(2)
                ),
            ],
            "a typed `berserk` read as the disk spells it; another directory's series left alone"
        );
        assert_eq!(answer.folder, "Berserk");
        assert!(answer.new_folders.is_empty());

        let pages = preview(
            Arc::clone(&temp.db),
            directory,
            request("Dune/v02", &["001.jpg", "ComicInfo.xml"]),
        )
        .await
        .unwrap();
        let renamed = Some(PreviewSeries {
            id: dune.id,
            name: "Dune (Hardcover)".to_string(),
        });
        assert_eq!(
            pages.files,
            [
                accepted("001.jpg", FileKind::Page, "Dune", renamed.clone(), Some(2)),
                accepted(
                    "ComicInfo.xml",
                    FileKind::ComicInfo,
                    "Dune",
                    renamed,
                    Some(2)
                ),
            ],
            "pages answer as their folder's book"
        );
        assert_eq!(pages.folder, "Dune/v02");
        assert_eq!(pages.new_folders, ["v02"]);

        let fresh = preview(
            Arc::clone(&temp.db),
            directory,
            request("Vinland Saga", &["v01.cbz"]),
        )
        .await
        .unwrap();
        assert_eq!(
            fresh.files,
            [accepted(
                "v01.cbz",
                FileKind::Book,
                "Vinland Saga",
                None,
                Some(1)
            )],
            "a title from a new folder"
        );
        assert_eq!(fresh.folder, "Vinland Saga");
        assert_eq!(fresh.new_folders, ["Vinland Saga"]);
        assert_eq!(everything_in(&dir), before, "a preview writes nothing");
    }

    #[tokio::test]
    async fn a_preview_names_each_book_the_series_of_its_own_kind() {
        let dir = TempDir::new();
        let covers = TempDir::new();
        let temp = TempDatabase::open();
        dir.write_cbz("Dune/Dune v01.cbz", &[("001.jpg", b"read")]);
        dir.write("Dune/Dune v02/01.flac", b"heard");
        let directory = add_directory(&temp, dir.path());
        scan_now(&temp, &covers).await;
        sql(
            &temp,
            "UPDATE series SET name = 'Dune (Audio)' WHERE id = \
             (SELECT series FROM books WHERE format = 'audio_folder')",
        );
        let read = series_named(&temp, "Dune");
        let heard = series_named(&temp, "Dune (Audio)");

        let answer = preview(
            Arc::clone(&temp.db),
            directory,
            request("Dune", &["Dune v03.cbz", "Dune v03.m4b"]),
        )
        .await
        .unwrap();

        assert_eq!(
            answer.files,
            [
                accepted("Dune v03.cbz", FileKind::Book, "Dune", Some(read), Some(3)),
                accepted("Dune v03.m4b", FileKind::Book, "Dune", Some(heard), Some(3)),
            ]
        );
    }

    #[tokio::test]
    async fn a_preview_names_a_tracks_book_and_the_audio_series_it_joins() {
        let dir = TempDir::new();
        let covers = TempDir::new();
        let temp = TempDatabase::open();
        dir.write_cbz("Dune/Dune v01.cbz", &[("001.jpg", b"read")]);
        dir.write("Dune/Dune v01 Audio/Dune v01.m4b", b"heard");
        let directory = add_directory(&temp, dir.path());
        scan_now(&temp, &covers).await;
        sql(
            &temp,
            "UPDATE series SET name = 'Dune (Audio)' WHERE id = \
             (SELECT series FROM books WHERE format = 'audio')",
        );
        let heard = series_named(&temp, "Dune (Audio)");

        let answer = preview(
            Arc::clone(&temp.db),
            directory,
            request("Dune/Dune v02/CD1", &["01.flac", "cover.jpg", "002.jpg"]),
        )
        .await
        .unwrap();

        assert_eq!(answer.new_folders, ["Dune v02", "CD1"]);
        assert_eq!(
            answer.files,
            [
                accepted(
                    "01.flac",
                    FileKind::Track,
                    "Dune",
                    Some(heard.clone()),
                    Some(2)
                ),
                accepted("cover.jpg", FileKind::Cover, "Dune", Some(heard), Some(2)),
                FilePreview::Refused {
                    name: "002.jpg".to_string(),
                    problem: "folder_holds_tracks",
                },
            ]
        );
    }

    #[tokio::test]
    async fn a_preview_finds_the_series_a_merge_left_a_title_to() {
        let dir = TempDir::new();
        let covers = TempDir::new();
        let temp = TempDatabase::open();
        dir.write_cbz("Berserk/Berserk v01.cbz", &[("001.jpg", b"berserk")]);
        dir.write_cbz("Deluxe/Berserk Deluxe v01.cbz", &[("001.jpg", b"deluxe")]);
        let directory = add_directory(&temp, dir.path());
        scan_now(&temp, &covers).await;
        let merged = series_named(&temp, "Berserk");
        let kept = series_named(&temp, "Berserk Deluxe");
        // As a merge leaves them: the book moved, the key kept, the merged series gone.
        sql(
            &temp,
            &format!(
                "UPDATE books SET series = {} WHERE series = {}",
                kept.id, merged.id
            ),
        );
        sql(
            &temp,
            &format!(
                "INSERT INTO series_match_keys (series_id, match_key) VALUES ({}, 'berserk')",
                kept.id
            ),
        );
        sql(
            &temp,
            &format!("DELETE FROM series WHERE id = {}", merged.id),
        );

        let answer = preview(
            Arc::clone(&temp.db),
            directory,
            request("Berserk", &["Berserk v02.cbz"]),
        )
        .await
        .unwrap();

        assert_eq!(
            answer.files,
            [accepted(
                "Berserk v02.cbz",
                FileKind::Book,
                "Berserk",
                Some(kept),
                Some(2)
            )]
        );
    }

    /// The id and name of the series of the book stored at `file`.
    fn stored_series(temp: &TempDatabase, file: &Path) -> PreviewSeries {
        temp.db
            .read_now(|conn| {
                Ok(conn
                    .query_row(
                        "SELECT series.id, series.name FROM books JOIN series ON series.id = books.series \
                         WHERE books.file_path = ?1",
                        [file.to_string_lossy()],
                        |row| {
                            Ok(PreviewSeries {
                                id: row.get(0)?,
                                name: row.get(1)?,
                            })
                        },
                    )
                    .unwrap())
            })
            .unwrap()
    }

    #[tokio::test]
    async fn the_series_a_preview_names_is_the_one_a_scan_of_the_file_stores() {
        let dir = TempDir::new();
        let covers = TempDir::new();
        let temp = TempDatabase::open();
        dir.write_cbz("Berserk/Berserk v01.cbz", &[("001.jpg", b"one")]);
        let directory = add_directory(&temp, dir.path());
        scan_now(&temp, &covers).await;

        let answer = preview(
            Arc::clone(&temp.db),
            directory,
            request("BERSERK", &["v02.cbz", "Vagabond v01.cbz"]),
        )
        .await
        .unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        let joined = root.join("Berserk/v02.cbz");
        let started = root.join("Berserk/Vagabond v01.cbz");
        dir.write_cbz("Berserk/v02.cbz", &[("001.jpg", b"two")]);
        dir.write_cbz("Berserk/Vagabond v01.cbz", &[("001.jpg", b"three")]);
        scan_now(&temp, &covers).await;

        let fields = |file: usize| match &answer.files[file] {
            FilePreview::Accepted { fields, .. } => fields,
            refused => panic!("refused: {refused:?}"),
        };
        let stored = stored_series(&temp, &joined);
        assert_eq!(
            fields(0)["series"],
            serde_json::json!({ "id": stored.id, "name": stored.name })
        );
        assert!(fields(1)["series"].is_null(), "a new series");
        assert_eq!(fields(1)["title"], stored_series(&temp, &started).name);
    }

    fn upload_of(directory_id: i64, path: &str, length: usize) -> Upload {
        Upload {
            admin_id: 1,
            directory_id,
            path: path.to_string(),
            length: length as u64,
        }
    }

    #[tokio::test]
    async fn a_track_uploaded_onto_a_disc_is_placed_and_its_book_scanned_as_one() {
        let dir = TempDir::new();
        let covers = TempDir::new();
        let temp = TempDatabase::open();
        dir.write_audio("Dune v01/CD1/01.flac", Silence::Flac, &Tagging::default());
        let scanned = add_directory(&temp, dir.path());
        let root = fs::canonicalize(dir.path()).unwrap();
        let scans = ScanJobs::without_worker();

        let stored = uploads::store(
            Arc::clone(&temp.db),
            readers(),
            FolderWatch::off(),
            scans.clone(),
            upload_of(scanned, "dune v01/CD2/01.flac", Silence::Flac.bytes().len()),
            futures::stream::iter([Ok::<_, io::Error>(Bytes::from_static(
                Silence::Flac.bytes(),
            ))]),
        )
        .await
        .unwrap();

        assert_eq!(stored, "Dune v01/CD2/01.flac");
        let pending = scans.status().pending.expect("a scan waits");
        assert_eq!(pending.scope, ScanScope::folder(root.join("Dune v01/CD2")));
        let db = Arc::clone(&temp.db);
        let covers = Covers::unmade(covers.path().to_path_buf());
        let report = tokio::task::spawn_blocking(move || {
            crate::test_support::scan_with_books(
                &db,
                &covers,
                &pending.scope,
                &Heartbeat::default(),
                &mut |_| {},
            )
            .unwrap()
        })
        .await
        .unwrap();
        assert_eq!((report.added, report.failures.len()), (1, 0));
        let stored_paths: Vec<String> = temp
            .db
            .read_now(|conn| {
                let mut stmt = conn.prepare("SELECT file_path FROM books").unwrap();
                let paths = stmt
                    .query_map([], |row| row.get(0))
                    .unwrap()
                    .collect::<Result<_, _>>()
                    .unwrap();
                Ok(paths)
            })
            .unwrap();
        assert_eq!(
            stored_paths,
            [root.join("Dune v01").to_string_lossy().into_owned()],
            "the scan of the disc stored its book"
        );
    }
}
