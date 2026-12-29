//! Books' test fixtures: book files, the providers' stand-in, and books' state and app.

use std::{fs, io::Write, path::PathBuf, sync::Arc, time::Duration};

use axum::Router;
use zip::{write::SimpleFileOptions, ZipWriter};

pub use bookserver_core::test_support::{ProviderStub, StubRequest};

use crate::{
    book_module::{BooksModule, BooksState},
    metadata::{metadata_jobs::MetadataJobs, provider_keys::ProviderKeyCipher, MetadataProviders},
};
use bookserver_audio::test_support::{write_audio, Silence, Tagging};
use bookserver_core::{
    app_state::CoreState,
    data_models::scan_model::{ScanProgress, ScanReport, ScanScope},
    db::Database,
    error_types::AppErrors,
    modules::{Module, ModuleSwitches, Modules},
    routes::email_helper::Mailer,
    scanner::{cover_image_retriever::Covers, heartbeat::Heartbeat},
    test_support::{unused_port, TempDatabase, TempDir},
};

pub fn test_provider_keys() -> ProviderKeyCipher {
    ProviderKeyCipher::from_signing_key(&[7; 32])
}

/// Books' part of [`TempDatabase`].
pub trait BooksDatabase {
    /// Books' state: [`TempDatabase::core_state`], its scan worker reading through books' scanner,
    /// and metadata providers at a port nothing listens on, naming the core state's contact — a
    /// test that looks something up gives its own.
    fn state(&self, mailer: Mailer) -> BooksState;
}

impl BooksDatabase for TempDatabase {
    fn state(&self, mailer: Mailer) -> BooksState {
        let core = self.core_state_scanned_by(mailer, books_modules());
        let nowhere = format!("http://127.0.0.1:{}", unused_port());
        BooksState {
            metadata: MetadataProviders::sharing(
                &nowhere,
                &nowhere,
                core.contact.clone(),
                Duration::from_secs(5),
            ),
            core,
            provider_keys: test_provider_keys(),
            metadata_jobs: MetadataJobs::new(),
        }
    }
}

/// Books, its providers at a port nothing listens on.
pub fn books_module() -> Arc<dyn Module> {
    books_module_reading_with(1)
}

fn books_module_reading_with(scan_threads: usize) -> Arc<dyn Module> {
    let metadata = MetadataProviders::at(
        &format!("http://127.0.0.1:{}", unused_port()),
        Duration::from_secs(5),
    );
    Arc::new(
        BooksModule::new(test_provider_keys(), metadata, MetadataJobs::new())
            .with_scan_threads(scan_threads),
    )
}

/// Books alone ([`books_module`]), for tests that call the core's library code with books' part.
pub fn books_modules() -> Modules {
    Modules::new(vec![books_module()]).expect("books registers")
}

/// The core's scan of `scope`, books registered: how books' scanner tests run a scan. It reads one
/// book at a time.
pub fn scan_with_books(
    db: &Database,
    covers: &Covers,
    scope: &ScanScope,
    heartbeat: &Heartbeat,
    progress: &mut dyn FnMut(ScanProgress),
) -> Result<ScanReport, AppErrors> {
    scan_with_threads(1, db, covers, scope, heartbeat, progress)
}

/// [`scan_with_books`], reading up to `threads` books at once.
pub fn scan_with_threads(
    threads: usize,
    db: &Database,
    covers: &Covers,
    scope: &ScanScope,
    heartbeat: &Heartbeat,
    progress: &mut dyn FnMut(ScanProgress),
) -> Result<ScanReport, AppErrors> {
    bookserver_core::scanner::scan::scan(
        db,
        covers,
        &Modules::new(vec![books_module_reading_with(threads)]).expect("books registers"),
        &ModuleSwitches::default(),
        scope,
        heartbeat,
        progress,
    )
}

/// The core with books alone, as books' route tests call it.
pub fn books_app(state: BooksState) -> Router {
    let BooksState {
        core,
        provider_keys,
        metadata,
        metadata_jobs,
    } = state;
    let books = BooksModule::new(provider_keys, metadata, metadata_jobs);
    let modules = Modules::new(vec![Arc::new(books)]).expect("books registers");
    bookserver_core::routes::api_routes::app(CoreState { modules, ..core })
}

/// Book files written into a [`TempDir`].
pub trait BookFiles {
    /// Writes a CBZ to `relative` inside the folder, holding `entries` in this order; an entry
    /// name ending in `/` is a folder entry. Answers the archive's path.
    fn write_cbz(&self, relative: &str, entries: &[(&str, &[u8])]) -> PathBuf;

    /// Writes an EPUB to `relative` whose `container.xml` names the package document at `package`,
    /// holding `document`; `files` follow. Answers the book's path.
    fn write_epub(
        &self,
        relative: &str,
        package: &str,
        document: &str,
        files: &[(&str, &[u8])],
    ) -> PathBuf;

    /// Writes an EPUB to `relative` whose package document states `metadata` and whose spine lists
    /// a chapter for each of `bodies`, in order, holding that body. Answers the book's path.
    fn write_epub_chapters(&self, relative: &str, metadata: &str, bodies: &[&str]) -> PathBuf;

    /// [`BookFiles::write_epub_chapters`], each chapter with whether it stands in the reading order:
    /// one whose flag is false is marked `linear="no"`.
    fn write_epub_spine(
        &self,
        relative: &str,
        metadata: &str,
        chapters: &[(&str, bool)],
    ) -> PathBuf;

    /// Writes `silence` to `relative` inside the folder, tagged as `tagging` says. Answers the
    /// file's path.
    fn write_audio(&self, relative: &str, silence: Silence, tagging: &Tagging) -> PathBuf;
}

impl BookFiles for TempDir {
    fn write_cbz(&self, relative: &str, entries: &[(&str, &[u8])]) -> PathBuf {
        let path = self.write(relative, b"");
        let mut archive = ZipWriter::new(fs::File::create(&path).expect("create the archive"));
        for (name, contents) in entries {
            if name.ends_with('/') {
                archive
                    .add_directory(*name, SimpleFileOptions::default())
                    .expect("add a folder entry");
            } else {
                archive
                    .start_file(*name, SimpleFileOptions::default())
                    .expect("start an entry");
                archive.write_all(contents).expect("write an entry");
            }
        }
        archive.finish().expect("finish the archive");
        path
    }

    fn write_epub(
        &self,
        relative: &str,
        package: &str,
        document: &str,
        files: &[(&str, &[u8])],
    ) -> PathBuf {
        let container = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
  <rootfiles>
    <rootfile full-path="{package}" media-type="application/oebps-package+xml"/>
  </rootfiles>
</container>"#
        );
        let mut entries = vec![
            ("mimetype", b"application/epub+zip".as_slice()),
            ("META-INF/container.xml", container.as_bytes()),
            (package, document.as_bytes()),
        ];
        entries.extend_from_slice(files);
        self.write_cbz(relative, &entries)
    }

    fn write_epub_chapters(&self, relative: &str, metadata: &str, bodies: &[&str]) -> PathBuf {
        let chapters: Vec<(&str, bool)> = bodies.iter().map(|body| (*body, true)).collect();
        self.write_epub_spine(relative, metadata, &chapters)
    }

    fn write_epub_spine(
        &self,
        relative: &str,
        metadata: &str,
        chapters: &[(&str, bool)],
    ) -> PathBuf {
        let items: String = (0..chapters.len())
            .map(|n| {
                format!(r#"<item id="c{n}" href="c{n}.xhtml" media-type="application/xhtml+xml"/>"#)
            })
            .collect();
        let spine: String = chapters
            .iter()
            .enumerate()
            .map(|(n, (_, linear))| {
                let marked = if *linear { "" } else { r#" linear="no""# };
                format!(r#"<itemref idref="c{n}"{marked}/>"#)
            })
            .collect();
        let package = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="id">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">{metadata}</metadata>
  <manifest>{items}</manifest>
  <spine>{spine}</spine>
</package>"#
        );
        let files: Vec<(String, String)> = chapters
            .iter()
            .enumerate()
            .map(|(n, (body, _))| {
                let xhtml = format!(
                    r#"<html xmlns="http://www.w3.org/1999/xhtml"><head><title>Chapter {n}</title></head><body>{body}</body></html>"#
                );
                (format!("c{n}.xhtml"), xhtml)
            })
            .collect();
        let files: Vec<(&str, &[u8])> = files
            .iter()
            .map(|(name, xhtml)| (name.as_str(), xhtml.as_bytes()))
            .collect();
        self.write_epub(relative, "content.opf", &package, &files)
    }

    fn write_audio(&self, relative: &str, silence: Silence, tagging: &Tagging) -> PathBuf {
        write_audio(self.path(), relative, silence, tagging)
    }
}

/// An EPUB's package document listing `metadata` and `manifest`, besides one chapter. It states no
/// title unless `metadata` holds one.
pub fn package_document(metadata: &str, manifest: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<package xmlns="http://www.idpf.org/2007/opf" xmlns:opf="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="id">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
    <dc:identifier id="id">urn:uuid:4f3c2b1a</dc:identifier>
    {metadata}
  </metadata>
  <manifest>
    <item id="chapter" href="chapter.xhtml" media-type="application/xhtml+xml"/>
    {manifest}
  </manifest>
  <spine>
    <itemref idref="chapter"/>
  </spine>
</package>"#
    )
}

/// A series with plain SQL, as the scanner leaves one; answers its id.
pub fn scanned_series(temp: &TempDatabase, name: &str) -> i64 {
    temp.db
        .setup_new_transaction(|conn| {
            conn.execute("INSERT INTO series (name) VALUES (?1)", [name])
                .unwrap();
            Ok(conn.last_insert_rowid())
        })
        .unwrap()
}

/// A book of `series` with plain SQL, as the scanner writes one.
pub fn scanned_book(temp: &TempDatabase, series: i64, file_path: &str) {
    temp.db
        .setup_new_transaction(|conn| {
            conn.execute(
                "INSERT INTO books (title, author, format, language, tags, file_path, series) \
                 VALUES ('Berserk', 'Unknown Author', 'cbz', 'Unknown', '', ?1, ?2)",
                rusqlite::params![file_path, series],
            )
            .unwrap();
            Ok(())
        })
        .unwrap();
}
