//! What a book's file states and holds besides its contents: its title, authors, description,
//! narrator and reading direction, how long it is, and its cover picture — read with one open of its
//! file or folder, an EPUB's package document or a ComicInfo.xml read once.

use std::{
    fmt::{Debug, Display},
    fs::File,
    io::{self, BufReader, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

use image::ImageFormat;
use pdfium_render::prelude::*;
use tracing::warn;
use zip::{result::ZipError, ZipArchive};

use crate::{
    audio_tracks,
    book_errors::{BookFileError, PageError},
    book_models::{BookFormat, ReadingDirection},
    book_pages,
    scanner::{
        authors,
        comic_info::{self, ComicInfo},
        descriptions, epub_package, lengths, titles,
    },
};
use bookserver_audio::tags::{AudioTags, Reading};
use bookserver_core::scanner::found_files::HASH_CHUNK;
use bookserver_core::scanner::{cover_image_retriever::Picture, heartbeat::Heartbeat};

/// What the scan reads besides what a book's file states.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Wanted {
    /// Its length and reading direction: facts of its contents, read when they may have changed —
    /// a new book, a changed hash, stale details — not when the file was only touched.
    pub facts: bool,
    /// Its cover picture.
    pub cover: bool,
}

/// What a book's file states and holds; `None` for what it doesn't, and for what couldn't be read,
/// which is logged.
#[derive(Debug, Default, PartialEq)]
pub struct FileDetails {
    pub title: Option<String>,
    pub author: Option<String>,
    pub description: Option<String>,
    pub narrator: Option<String>,
    pub reading_direction: Option<ReadingDirection>,
    pub page_count: Option<i32>,
    pub word_count: Option<i64>,
    pub duration_ms: Option<i64>,
    pub cover: Option<Picture>,
    /// Whether its length could be read: a PDF's needs PDFium.
    pub measured: bool,
}

/// The file system failed opening or reading a book's file, which is logged: unlike a broken file,
/// the book is read again at the next scan.
#[derive(Debug, PartialEq)]
pub struct Unreadable;

/// What the book of `format` at `path` states and holds, as `wanted`; a PDF's through `pdfium`.
/// Every read beats `heartbeat`.
pub fn read(
    path: &Path,
    format: &BookFormat,
    pdfium: Option<&Pdfium>,
    wanted: Wanted,
    heartbeat: &Heartbeat,
) -> Result<FileDetails, Unreadable> {
    let failed = AtomicBool::new(false);
    let reads = Reads {
        heartbeat,
        failed: &failed,
    };
    let details = match format {
        BookFormat::Epub => epub(path, wanted, &reads),
        BookFormat::Cbz => cbz(path, wanted, &reads),
        BookFormat::ImageComic => image_folder(path, wanted, &reads),
        BookFormat::Pdf => pdf(path, pdfium, wanted, &reads),
        BookFormat::Audio => audio_file(path, wanted, &reads),
        BookFormat::AudioFolder => audio_folder(path, wanted, &reads),
        BookFormat::None => Ok(measured()),
    }?;
    if failed.load(Ordering::Relaxed) {
        warn!("{path:?} can't be read: a read from it failed");
        return Err(Unreadable);
    }
    Ok(details)
}

fn epub(path: &Path, wanted: Wanted, reads: &Reads) -> Result<FileDetails, Unreadable> {
    let Some(mut archive) = logged(path, "archive", ZipArchive::new(reads.open(path)?)) else {
        return Ok(measured());
    };
    let Some(package) = logged(path, "package document", epub_package::read(&mut archive)) else {
        return Ok(measured());
    };
    let mut details = stated(
        package.title.as_deref(),
        package.creators.clone(),
        package.description.as_deref(),
    );
    if wanted.facts {
        if package.fixed_layout {
            details.page_count = i32::try_from(package.reading_order.len()).ok();
        } else {
            details.word_count = word_count(
                path,
                &mut archive,
                &package.reading_order,
                lengths::MAX_BOOK_TEXT_BYTES,
            );
        }
    }
    if wanted.cover {
        details.cover = logged(
            path,
            "cover",
            epub_package::cover_picture(&mut archive, &package),
        )
        .flatten()
        .map(|(bytes, extension)| Picture { bytes, extension });
    }
    Ok(details)
}

/// The words of the chapters `spine` lists, read from `archive` up to `max_bytes` in all; `None`,
/// logged, when one can't be read or they hold more, and when the archive holds none of them.
fn word_count<R: Read + Seek>(
    path: &Path,
    archive: &mut ZipArchive<R>,
    spine: &[String],
    max_bytes: u64,
) -> Option<i64> {
    let mut words = 0;
    let mut left = max_bytes;
    let mut any = false;
    for entry in spine {
        let chapter =
            match book_pages::read_entry(archive, entry, epub_package::MAX_XML_BYTES.min(left)) {
                Ok(chapter) => chapter,
                // A spine item the archive lacks shows nothing in a reader either.
                Err(PageError::Archive(ZipError::FileNotFound)) => continue,
                Err(PageError::PageTooLarge { .. }) if left < epub_package::MAX_XML_BYTES => {
                    logged::<()>(path, "text", Err(BookFileError::TextTooLong(max_bytes)));
                    return None;
                }
                Err(error) => {
                    logged::<()>(path, "text", Err(error));
                    return None;
                }
            };
        left -= chapter.len() as u64;
        words += logged(path, "text", lengths::words_in_document(&chapter))?;
        any = true;
    }
    i64::try_from(words).ok().filter(|_| any)
}

fn cbz(path: &Path, wanted: Wanted, reads: &Reads) -> Result<FileDetails, Unreadable> {
    let Some(mut archive) = logged(path, "archive", ZipArchive::new(reads.open(path)?)) else {
        return Ok(measured());
    };
    let info = logged(path, "ComicInfo.xml", comic_info::in_archive(&mut archive))
        .flatten()
        .unwrap_or_default();
    let direction = info.direction;
    let mut details = stated_by(info);
    let pages = book_pages::archive_pages(&archive);
    if wanted.facts {
        details.reading_direction = direction;
        details.page_count = i32::try_from(pages.len()).ok();
    }
    if let (true, Some((first, _))) = (wanted.cover, pages.first()) {
        let page = book_pages::read_entry(&mut archive, first, book_pages::MAX_PAGE_BYTES)
            .map_err(BookFileError::from)
            .and_then(picture);
        details.cover = logged(path, "cover", page);
    }
    Ok(details)
}

fn image_folder(path: &Path, wanted: Wanted, reads: &Reads) -> Result<FileDetails, Unreadable> {
    let pages = book_pages::folder_pages(path).map_err(|error| unreadable(path, error))?;
    let info = match comic_info::file_in(path).map_err(|error| unreadable(path, error))? {
        Some(file) => match reads.whole(&file, comic_info::MAX_BYTES)? {
            Some(bytes) => logged(path, "ComicInfo.xml", comic_info::parse(&bytes)),
            None => logged(
                path,
                "ComicInfo.xml",
                Err(BookFileError::ComicInfoTooLarge(comic_info::MAX_BYTES)),
            ),
        },
        None => None,
    }
    .unwrap_or_default();
    let direction = info.direction;
    let mut details = stated_by(info);
    if wanted.facts {
        details.reading_direction = direction;
        details.page_count = i32::try_from(pages.len()).ok();
    }
    if let (true, Some(first)) = (wanted.cover, pages.first()) {
        details.cover = logged(path, "cover", image_file(first, reads)?);
    }
    Ok(details)
}

/// The image file at `path` as a cover picture.
fn image_file(path: &Path, reads: &Reads) -> Result<Result<Picture, BookFileError>, Unreadable> {
    Ok(match reads.whole(path, book_pages::MAX_PAGE_BYTES)? {
        Some(bytes) => picture(bytes),
        None => Err(BookFileError::Pages(PageError::PageTooLarge {
            name: path.to_string_lossy().into_owned(),
            max_bytes: book_pages::MAX_PAGE_BYTES,
        })),
    })
}

/// An audio book of one file: its album, else its title, as its title.
fn audio_file(path: &Path, wanted: Wanted, reads: &Reads) -> Result<FileDetails, Unreadable> {
    let Some(tags) = audio(path, first_track(wanted), reads)? else {
        return Ok(measured());
    };
    let mut details = stated_by_tags(&tags, tags.album.as_deref().or(tags.title.as_deref()));
    if wanted.facts {
        details.duration_ms = played(path, tags.length, &[], reads)?;
    }
    details.cover = tags
        .picture
        .and_then(|bytes| logged(path, "cover", picture(bytes)));
    Ok(details)
}

/// An audio book of a folder of tracks: what its first track states, its album as its title, its
/// length summed over every track, and its cover image when its tags hold no picture.
fn audio_folder(path: &Path, wanted: Wanted, reads: &Reads) -> Result<FileDetails, Unreadable> {
    let tracks = audio_tracks::folder_tracks(path).map_err(|error| unreadable(path, error))?;
    let Some((first, others)) = tracks.split_first() else {
        return Ok(measured());
    };
    let tags = audio(first, first_track(wanted), reads)?;
    // A track's own title names the track, not the book.
    let mut details = tags
        .as_ref()
        .map_or_else(measured, |tags| stated_by_tags(tags, tags.album.as_deref()));
    if wanted.facts {
        let first_length = tags.as_ref().and_then(|tags| tags.length);
        details.duration_ms = played(first, first_length, others, reads)?;
    }
    if wanted.cover {
        let tagged = tags
            .and_then(|tags| tags.picture)
            .and_then(|bytes| logged(first, "cover", picture(bytes)));
        details.cover = match tagged {
            Some(cover) => Some(cover),
            None => folder_image(path, reads)?,
        };
    }
    Ok(details)
}

/// How a book's first track is read, its length and pictures as `wanted`.
fn first_track(wanted: Wanted) -> Reading {
    Reading {
        tags: true,
        length: wanted.facts,
        pictures: wanted.cover,
        chapters: false,
    }
}

const LENGTH_ONLY: Reading = Reading {
    tags: false,
    length: true,
    pictures: false,
    chapters: false,
};

/// What the audio file at `path` states, read as `reading`; `None`, logged, when it can't be
/// parsed.
fn audio(path: &Path, reading: Reading, reads: &Reads) -> Result<Option<AudioTags>, Unreadable> {
    // A file's tags and length sit in a few of its bytes, too few for the reader to beat.
    reads.heartbeat.beat();
    let file = BufReader::new(reads.open(path)?);
    Ok(logged(
        path,
        "audio",
        bookserver_audio::tags::read(file, reading),
    ))
}

/// The details `tags` state, `title` as the book's.
fn stated_by_tags(tags: &AudioTags, title: Option<&str>) -> FileDetails {
    FileDetails {
        narrator: authors::joined(tags.narrators.clone()),
        ..stated(title, tags.artists.clone(), tags.comment.as_deref())
    }
}

/// How long a book plays in milliseconds: its `first` track's `first_length`, and each of its
/// `others`' read now; `None`, logged, once one can't be read.
fn played(
    first: &Path,
    first_length: Option<Duration>,
    others: &[PathBuf],
    reads: &Reads,
) -> Result<Option<i64>, Unreadable> {
    let Some(mut total) = known_length(first, first_length) else {
        return Ok(None);
    };
    for track in others {
        let length = audio(track, LENGTH_ONLY, reads)?.and_then(|tags| tags.length);
        let Some(length) = known_length(track, length) else {
            return Ok(None);
        };
        // A broken header can state any length; a sum past the largest is none.
        let Some(sum) = total.checked_add(length) else {
            return Ok(None);
        };
        total = sum;
    }
    Ok(i64::try_from(total.as_millis()).ok())
}

/// `length`, logged when the length of the track at `path` couldn't be read.
fn known_length(path: &Path, length: Option<Duration>) -> Option<Duration> {
    if length.is_none() {
        warn!("the length of {path:?} can't be read, so neither can its book's");
    }
    length
}

/// The cover image `folder` holds, if one is a JPEG, PNG, WebP or GIF.
fn folder_image(folder: &Path, reads: &Reads) -> Result<Option<Picture>, Unreadable> {
    match audio_tracks::folder_cover(folder).map_err(|error| unreadable(folder, error))? {
        Some(image) => Ok(logged(folder, "cover", image_file(&image, reads)?)),
        None => Ok(None),
    }
}

fn pdf(
    path: &Path,
    pdfium: Option<&Pdfium>,
    wanted: Wanted,
    reads: &Reads,
) -> Result<FileDetails, Unreadable> {
    // A PDF's Title, Author and Subject as often name what made the file as the book: none is read.
    let Some(pdfium) = pdfium else {
        return Ok(FileDetails::default());
    };
    let mut details = measured();
    if !wanted.facts && !wanted.cover {
        return Ok(details);
    }
    let document = match pdfium.load_pdf_from_reader(reads.open(path)?, None) {
        Ok(document) => document,
        Err(error) => {
            logged::<()>(path, "document", Err(pdf_error(error)));
            return Ok(details);
        }
    };
    if wanted.facts {
        details.page_count = Some(document.pages().len());
    }
    if wanted.cover {
        details.cover = logged(path, "cover", rendered_cover(&document));
    }
    Ok(details)
}

/// The PDF's first page, rendered as a JPEG.
fn rendered_cover(document: &PdfDocument) -> Result<Picture, BookFileError> {
    let config = PdfRenderConfig::new()
        .set_target_width(1000)
        .set_maximum_height(2000)
        .rotate_if_landscape(PdfPageRenderRotation::Degrees90, true);
    let page = document.pages().get(0).map_err(pdf_error)?;
    let image = page
        .render_with_config(&config)
        .map_err(pdf_error)?
        .as_image()
        .map_err(pdf_error)?
        .into_rgb8();
    let mut jpeg = Vec::new();
    image::DynamicImage::ImageRgb8(image)
        .write_to(&mut io::Cursor::new(&mut jpeg), ImageFormat::Jpeg)
        .map_err(pdf_error)?;
    Ok(Picture {
        bytes: jpeg,
        extension: "jpg",
    })
}

fn pdf_error(error: impl Debug) -> BookFileError {
    BookFileError::Pdf(format!("{error:?}"))
}

/// `bytes` as a cover picture, the extension of its type read from what it holds, whatever its
/// file is called: a JPEG, PNG, WebP or GIF, the types a cover is kept as.
fn picture(bytes: Vec<u8>) -> Result<Picture, BookFileError> {
    let extension = match image::guess_format(&bytes) {
        Ok(ImageFormat::Jpeg) => "jpg",
        Ok(ImageFormat::Png) => "png",
        Ok(ImageFormat::WebP) => "webp",
        Ok(ImageFormat::Gif) => "gif",
        _ => return Err(BookFileError::NoPicture),
    };
    Ok(Picture { bytes, extension })
}

/// Details of a file whose length was read: so far, none.
fn measured() -> FileDetails {
    FileDetails {
        measured: true,
        ..FileDetails::default()
    }
}

/// The details a file states — its title, its authors' names and its description, each as
/// written — tidied.
fn stated(title: Option<&str>, names: Vec<String>, description: Option<&str>) -> FileDetails {
    FileDetails {
        title: title.and_then(titles::tidied),
        author: authors::joined(names),
        description: description.and_then(descriptions::tidied),
        ..measured()
    }
}

fn stated_by(info: ComicInfo) -> FileDetails {
    stated(info.title.as_deref(), info.writers, info.summary.as_deref())
}

/// `result`'s value; `None` when it failed, logged as what of the book at `path` can't be read.
fn logged<T>(path: &Path, what: &str, result: Result<T, impl Display>) -> Option<T> {
    result
        .inspect_err(|error| warn!("the {what} of {path:?} can't be read: {error}"))
        .ok()
}

/// The book at `path` is `Unreadable`, logged with `error`.
fn unreadable(path: &Path, error: impl Display) -> Unreadable {
    warn!("{path:?} can't be read: {error}");
    Unreadable
}

/// How the scan reads a book's files: each read beats `heartbeat`, and one the file system fails
/// marks `failed`.
struct Reads<'a> {
    heartbeat: &'a Heartbeat,
    failed: &'a AtomicBool,
}

impl<'a> Reads<'a> {
    /// The file at `path`, opened.
    fn open(&self, path: &Path) -> Result<BeatingReader<'a, File>, Unreadable> {
        let file = File::open(path).map_err(|error| unreadable(path, error))?;
        Ok(BeatingReader::new(file, self.heartbeat, self.failed))
    }

    /// The file at `path`, read whole; `None` when it holds more than `max_bytes`.
    fn whole(&self, path: &Path, max_bytes: u64) -> Result<Option<Vec<u8>>, Unreadable> {
        let mut bytes = Vec::new();
        // The size a folder lists can change before the read; the read itself is capped.
        self.open(path)?
            .take(max_bytes + 1)
            .read_to_end(&mut bytes)
            .map_err(|error| unreadable(path, error))?;
        Ok((bytes.len() as u64 <= max_bytes).then_some(bytes))
    }
}

/// A book's file read for its details: it beats the scan's heartbeat every `HASH_CHUNK` it reads,
/// as hashing does, and marks a read the file system fails.
struct BeatingReader<'a, R> {
    inner: R,
    heartbeat: &'a Heartbeat,
    failed: &'a AtomicBool,
    /// Read since the last beat.
    unbeaten: usize,
}

impl<'a, R> BeatingReader<'a, R> {
    fn new(inner: R, heartbeat: &'a Heartbeat, failed: &'a AtomicBool) -> Self {
        BeatingReader {
            inner,
            heartbeat,
            failed,
            unbeaten: 0,
        }
    }
}

impl<R: Read> Read for BeatingReader<'_, R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let read = self
            .inner
            .read(buffer)
            .inspect_err(|error| mark(self.failed, error))?;
        self.unbeaten += read;
        if self.unbeaten >= HASH_CHUNK {
            self.heartbeat.beat();
            self.unbeaten = 0;
        }
        Ok(read)
    }
}

impl<R: Seek> Seek for BeatingReader<'_, R> {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        self.inner
            .seek(position)
            .inspect_err(|error| mark(self.failed, error))
    }
}

/// Marks `failed` for `error`, unless it only asks for the read to be tried again.
fn mark(failed: &AtomicBool, error: &io::Error) {
    if error.kind() != io::ErrorKind::Interrupted {
        failed.store(true, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use lofty::{picture::PictureType, tag::ItemKey};

    use super::*;
    use crate::test_support::{package_document, BookFiles};
    use bookserver_audio::test_support::{Silence, Tagging};
    use bookserver_core::test_support::{encoded_image, TempDir};

    const EVERYTHING: Wanted = Wanted {
        facts: true,
        cover: true,
    };

    const STATED_ONLY: Wanted = Wanted {
        facts: false,
        cover: false,
    };

    fn read_as(path: &Path, format: BookFormat, wanted: Wanted) -> Result<FileDetails, Unreadable> {
        read(path, &format, None, wanted, &Heartbeat::default())
    }

    fn png() -> Vec<u8> {
        encoded_image(ImageFormat::Png, 2, 3)
    }

    const DUNE: &str = r#"<dc:title>Dune</dc:title><dc:creator>Frank Herbert</dc:creator>
        <dc:description>&lt;p&gt;Spice.&lt;/p&gt;</dc:description>"#;

    #[test]
    fn a_flowing_epub_states_its_details_and_counts_its_chapters_words() {
        let dir = TempDir::new();
        let epub = dir.write_epub_chapters(
            "Dune.epub",
            DUNE,
            &["<p>Three words <b>here</b>.</p>", "<p>Two more.</p>"],
        );

        let details = read_as(&epub, BookFormat::Epub, EVERYTHING).unwrap();

        assert_eq!(
            details,
            FileDetails {
                title: Some("Dune".to_string()),
                author: Some("Frank Herbert".to_string()),
                description: Some("Spice.".to_string()),
                word_count: Some(5),
                measured: true,
                ..FileDetails::default()
            },
            "no page count, and no cover named"
        );
    }

    const FIXED_LAYOUT: &str = r#"<meta property="rendition:layout">pre-paginated</meta>"#;

    #[test]
    fn a_fixed_layout_epub_has_as_many_pages_as_its_spine_lists_and_no_word_count() {
        let dir = TempDir::new();
        let epub = dir.write_epub_chapters(
            "Cookbook.epub",
            FIXED_LAYOUT,
            &["<p>Words that are not counted.</p>", "", ""],
        );

        let details = read_as(&epub, BookFormat::Epub, EVERYTHING).unwrap();

        assert_eq!((details.page_count, details.word_count), (Some(3), None));
    }

    #[test]
    fn an_epubs_length_leaves_out_what_its_spine_marks_outside_the_reading_order() {
        let dir = TempDir::new();
        let cookbook = dir.write_epub_spine(
            "Cookbook.epub",
            FIXED_LAYOUT,
            &[("", true), ("", false), ("", true), ("", true)],
        );
        let workbook = dir.write_epub_spine(
            "Workbook.epub",
            "",
            &[
                ("<p>Two words.</p>", true),
                ("<p>Answers left out.</p>", false),
                ("<p>Three more words.</p>", true),
            ],
        );

        let pages = read_as(&cookbook, BookFormat::Epub, EVERYTHING).unwrap();
        let words = read_as(&workbook, BookFormat::Epub, EVERYTHING).unwrap();

        assert_eq!((pages.page_count, pages.word_count), (Some(3), None));
        assert_eq!((words.page_count, words.word_count), (None, Some(5)));
    }

    #[test]
    fn a_chapter_the_archive_lacks_is_left_out_and_without_any_there_is_no_count() {
        let dir = TempDir::new();
        let missing_one = dir.write_epub(
            "Missing one.epub",
            "content.opf",
            &package_document("", ""),
            &[],
        );
        let present = dir.write_epub_chapters("Present.epub", "", &["<p>Four words in it.</p>"]);
        let mut archive = book_pages::open_archive(&present).unwrap();
        let spine = ["c0.xhtml".to_string(), "gone.xhtml".to_string()];

        assert_eq!(
            word_count(&present, &mut archive, &spine, lengths::MAX_BOOK_TEXT_BYTES),
            Some(4)
        );
        assert_eq!(
            read_as(&missing_one, BookFormat::Epub, EVERYTHING)
                .unwrap()
                .word_count,
            None,
            "its one chapter is missing"
        );
    }

    #[test]
    fn a_book_whose_chapters_run_past_the_caps_gets_no_count() {
        let dir = TempDir::new();
        let big = format!(
            "<p>{}</p>",
            "word ".repeat(epub_package::MAX_XML_BYTES as usize / 5 + 1)
        );
        let oversized = dir.write_epub_chapters("Big.epub", "", &[&big]);
        let two = dir.write_epub_chapters("Two.epub", "", &["<p>one</p>", "<p>two</p>"]);
        let mut archive = book_pages::open_archive(&two).unwrap();
        let chapter = archive.by_name("c0.xhtml").unwrap().size();
        let spine = ["c0.xhtml".to_string(), "c1.xhtml".to_string()];

        assert_eq!(
            read_as(&oversized, BookFormat::Epub, EVERYTHING)
                .unwrap()
                .word_count,
            None,
            "a chapter past 8 MB"
        );
        assert_eq!(word_count(&two, &mut archive, &spine, chapter * 2), Some(2));
        assert_eq!(
            word_count(&two, &mut archive, &spine, chapter * 2 - 1),
            None,
            "past the total"
        );
    }

    #[test]
    fn only_what_is_wanted_besides_the_stated_details_is_read() {
        let dir = TempDir::new();
        let epub = dir.write_epub_chapters("Dune.epub", DUNE, &["<p>Words.</p>"]);
        let cbz = dir.write_cbz(
            "Berserk v01.cbz",
            &[
                ("001.png", &png()),
                (
                    "ComicInfo.xml",
                    b"<ComicInfo><Title>Black Swordsman</Title><Manga>YesAndRightToLeft</Manga></ComicInfo>",
                ),
            ],
        );

        let epub = read_as(&epub, BookFormat::Epub, STATED_ONLY).unwrap();
        let cbz = read_as(&cbz, BookFormat::Cbz, STATED_ONLY).unwrap();

        assert_eq!(epub.title.as_deref(), Some("Dune"));
        assert_eq!((epub.word_count, epub.page_count), (None, None));
        assert_eq!(cbz.title.as_deref(), Some("Black Swordsman"));
        assert_eq!(
            (cbz.reading_direction, cbz.page_count, cbz.cover),
            (None, None, None)
        );
    }

    #[test]
    fn an_epubs_cover_is_the_picture_its_package_names_and_one_the_app_cant_draw_is_none() {
        let dir = TempDir::new();
        let epub = dir.write_epub(
            "Dune.epub",
            "OEBPS/content.opf",
            &package_document(
                "",
                r#"<item id="front" href="images/front.jpg" media-type="image/jpeg" properties="cover-image"/>"#,
            ),
            &[("OEBPS/images/front.jpg", b"the cover")],
        );
        let svg = dir.write_epub(
            "Emma.epub",
            "OEBPS/content.opf",
            &package_document(
                "",
                r#"<item id="front" href="front.svg" media-type="image/svg+xml" properties="cover-image"/>"#,
            ),
            &[("OEBPS/front.svg", b"<svg/>")],
        );
        let none = dir.write_epub("Plain.epub", "content.opf", &package_document("", ""), &[]);

        assert_eq!(
            read_as(&epub, BookFormat::Epub, EVERYTHING).unwrap().cover,
            Some(Picture {
                bytes: b"the cover".to_vec(),
                extension: "jpg"
            })
        );
        for book in [svg, none] {
            assert_eq!(
                read_as(&book, BookFormat::Epub, EVERYTHING).unwrap().cover,
                None
            );
        }
    }

    #[test]
    fn a_cbz_states_its_comic_info_counts_its_pages_and_takes_its_first_as_its_cover() {
        let dir = TempDir::new();
        let first = png();
        let cbz = dir.write_cbz(
            "Hellboy v01.cbz",
            &[
                ("extras/", b""),
                ("002.jpg", &encoded_image(ImageFormat::Jpeg, 2, 3)),
                ("001.png", &first),
                ("notes.txt", b"not a page"),
                ("__MACOSX/._001.png", b"a copy macOS adds"),
                (
                    "ComicInfo.xml",
                    b"<ComicInfo><Title>Seed of Destruction</Title><Writer>Mike Mignola, John Byrne</Writer>\
                      <Summary>&lt;p&gt;A demon.&lt;/p&gt;</Summary><Manga>No</Manga></ComicInfo>",
                ),
            ],
        );

        let details = read_as(&cbz, BookFormat::Cbz, EVERYTHING).unwrap();

        assert_eq!(
            details,
            FileDetails {
                title: Some("Seed of Destruction".to_string()),
                author: Some("Mike Mignola, John Byrne".to_string()),
                description: Some("A demon.".to_string()),
                reading_direction: Some(ReadingDirection::Ltr),
                page_count: Some(2),
                cover: Some(Picture {
                    bytes: first,
                    extension: "png"
                }),
                measured: true,
                ..FileDetails::default()
            }
        );
    }

    #[test]
    fn an_image_folder_states_its_comic_info_counts_its_pages_and_names_its_cover_by_what_it_holds()
    {
        let dir = TempDir::new();
        let first = png();
        dir.write("Pluto/001.jpg", &first);
        dir.write("Pluto/002.jpg", &encoded_image(ImageFormat::Jpeg, 2, 3));
        dir.write("Pluto/notes.txt", b"not a page");
        dir.write(
            "Pluto/comicinfo.xml",
            b"<ComicInfo><Title>Act 1</Title><Manga>YesAndRightToLeft</Manga></ComicInfo>",
        );

        let details = read_as(
            &dir.path().join("Pluto"),
            BookFormat::ImageComic,
            EVERYTHING,
        )
        .unwrap();

        assert_eq!(details.title.as_deref(), Some("Act 1"));
        assert_eq!(details.reading_direction, Some(ReadingDirection::Rtl));
        assert_eq!(details.page_count, Some(2));
        assert_eq!(
            details.cover,
            Some(Picture {
                bytes: first,
                extension: "png"
            }),
            "a PNG named .jpg is a PNG"
        );
    }

    #[test]
    fn a_first_page_that_is_no_picture_gives_no_cover_and_an_oversized_comic_info_states_nothing() {
        let dir = TempDir::new();
        dir.write("Pluto/001.jpg", b"not a picture");
        dir.write(
            "Pluto/ComicInfo.xml",
            format!(
                "<!--{}--><ComicInfo><Title>Act 1</Title></ComicInfo>",
                "x".repeat(comic_info::MAX_BYTES as usize)
            )
            .as_bytes(),
        );
        let cbz = dir.write_cbz("Monster v01.cbz", &[("001.jpg", b"not a picture")]);

        let folder = read_as(
            &dir.path().join("Pluto"),
            BookFormat::ImageComic,
            EVERYTHING,
        )
        .unwrap();
        let archive = read_as(&cbz, BookFormat::Cbz, EVERYTHING).unwrap();

        assert_eq!(
            (folder.cover, folder.title, folder.page_count),
            (None, None, Some(1))
        );
        assert_eq!((archive.cover, archive.page_count), (None, Some(1)));
        assert!(folder.measured && archive.measured);
    }

    #[test]
    fn a_first_page_is_a_cover_only_as_a_jpeg_png_webp_or_gif_whatever_it_is_called() {
        let dir = TempDir::new();
        for (format, kept) in [
            (ImageFormat::Jpeg, Some("jpg")),
            (ImageFormat::Png, Some("png")),
            (ImageFormat::WebP, Some("webp")),
            (ImageFormat::Gif, Some("gif")),
            (ImageFormat::Bmp, None),
            (ImageFormat::Tiff, None),
        ] {
            let cbz = dir.write_cbz(
                &format!("{format:?}.cbz"),
                &[("001.jpg", &encoded_image(format, 2, 3))],
            );

            let cover = read_as(&cbz, BookFormat::Cbz, EVERYTHING).unwrap().cover;

            assert_eq!(cover.map(|picture| picture.extension), kept, "{format:?}");
        }
    }

    const HOBBIT: Tagging = Tagging {
        items: &[
            (ItemKey::AlbumTitle, "The Hobbit"),
            (ItemKey::TrackTitle, "Chapter 1"),
            (ItemKey::TrackArtist, "J. R. R. Tolkien"),
            (ItemKey::Comment, "<p>There and back again.</p>"),
        ],
        pictures: &[],
        narrators: &["Andy Serkis", " Andy  Serkis "],
    };

    /// A folder of tracks at `name`, each of `tracks` a second of FLAC tagged as given.
    fn tracks(dir: &TempDir, name: &str, tracks: &[(&str, &Tagging)]) -> PathBuf {
        for (track, tagging) in tracks {
            dir.write_audio(&format!("{name}/{track}"), Silence::Flac, tagging);
        }
        dir.path().join(name)
    }

    fn album(album: &'static [(ItemKey, &'static str)]) -> Tagging<'static> {
        Tagging {
            items: album,
            ..Tagging::default()
        }
    }

    #[test]
    fn an_m4b_states_its_tags_and_narrator_and_holds_its_length_and_cover() {
        let dir = TempDir::new();
        let front = png();
        let m4b = dir.write_audio(
            "The Hobbit.m4b",
            Silence::M4b,
            &Tagging {
                pictures: &[(PictureType::CoverFront, &front)],
                ..HOBBIT
            },
        );

        let details = read_as(&m4b, BookFormat::Audio, EVERYTHING).unwrap();

        let length = details.duration_ms.expect("a length");
        assert!((1000..=1200).contains(&length), "{length} ms");
        assert_eq!(
            FileDetails {
                duration_ms: None,
                ..details
            },
            FileDetails {
                title: Some("The Hobbit".to_string()),
                author: Some("J. R. R. Tolkien".to_string()),
                description: Some("There and back again.".to_string()),
                narrator: Some("Andy Serkis".to_string()),
                cover: Some(Picture {
                    bytes: front,
                    extension: "png"
                }),
                measured: true,
                ..FileDetails::default()
            },
            "the narrator once, tidied"
        );
    }

    #[test]
    fn a_single_file_without_an_album_is_titled_by_its_title_and_a_folder_is_not() {
        let dir = TempDir::new();
        let titled = album(&[(ItemKey::TrackTitle, "The Hobbit")]);
        let m4b = dir.write_audio("Hobbit.m4b", Silence::M4b, &titled);
        let folder = tracks(&dir, "Hobbit", &[("1.flac", &titled)]);

        let file = read_as(&m4b, BookFormat::Audio, STATED_ONLY).unwrap();
        let folder = read_as(&folder, BookFormat::AudioFolder, STATED_ONLY).unwrap();

        assert_eq!(file.title.as_deref(), Some("The Hobbit"));
        assert_eq!(folder.title, None, "a track's title names the track");
    }

    #[test]
    fn a_folder_of_tracks_states_its_first_tracks_tags_and_plays_as_long_as_all_of_them() {
        let dir = TempDir::new();
        let other = album(&[
            (ItemKey::AlbumTitle, "Not the first"),
            (ItemKey::AlbumArtist, "Nobody"),
        ]);
        let first = Tagging {
            items: &[
                (ItemKey::AlbumTitle, "Dune"),
                (ItemKey::TrackTitle, "Part One"),
                (ItemKey::AlbumArtist, "Frank Herbert"),
            ],
            narrators: &["Scott Brick"],
            ..Tagging::default()
        };
        let folder = tracks(
            &dir,
            "Dune",
            &[
                ("Track 10.flac", &other),
                ("Track 2.flac", &other),
                ("Track 1.flac", &first),
            ],
        );

        let details = read_as(&folder, BookFormat::AudioFolder, EVERYTHING).unwrap();

        assert_eq!(
            details,
            FileDetails {
                title: Some("Dune".to_string()),
                author: Some("Frank Herbert".to_string()),
                narrator: Some("Scott Brick".to_string()),
                duration_ms: Some(3000),
                measured: true,
                ..FileDetails::default()
            }
        );
    }

    #[test]
    fn a_folder_of_tracks_cover_is_its_first_tracks_picture_else_its_cover_image() {
        let dir = TempDir::new();
        let tagged = png();
        let image = encoded_image(ImageFormat::Jpeg, 2, 3);
        let with_picture = Tagging {
            pictures: &[(PictureType::CoverFront, &tagged)],
            ..Tagging::default()
        };
        let later_picture = tracks(
            &dir,
            "Later",
            &[("1.flac", &Tagging::default()), ("2.flac", &with_picture)],
        );
        let both = tracks(&dir, "Both", &[("1.flac", &with_picture)]);
        let image_only = tracks(&dir, "Image only", &[("1.flac", &Tagging::default())]);
        let neither = tracks(&dir, "Neither", &[("1.flac", &Tagging::default())]);
        for folder in ["Later", "Both", "Image only"] {
            dir.write(&format!("{folder}/cover.jpg"), &image);
        }
        dir.write("Neither/back.jpg", &image);

        let cover = |folder: &Path| {
            read_as(folder, BookFormat::AudioFolder, EVERYTHING)
                .unwrap()
                .cover
                .map(|picture| picture.bytes)
        };

        assert_eq!(cover(&both), Some(tagged));
        assert_eq!(cover(&image_only), Some(image.clone()));
        assert_eq!(
            cover(&later_picture),
            Some(image),
            "only the first track's tags are read"
        );
        assert_eq!(cover(&neither), None);
    }

    #[test]
    fn a_cover_image_that_is_no_picture_gives_no_cover() {
        let dir = TempDir::new();
        let folder = tracks(&dir, "Dune", &[("1.flac", &Tagging::default())]);
        dir.write("Dune/cover.jpg", b"not a picture");

        let details = read_as(&folder, BookFormat::AudioFolder, EVERYTHING).unwrap();

        assert_eq!((details.cover, details.measured), (None, true));
    }

    #[test]
    fn a_track_that_is_no_audio_leaves_its_folder_without_a_length() {
        let dir = TempDir::new();
        let dune = album(&[(ItemKey::AlbumTitle, "Dune")]);
        let later = tracks(&dir, "Later", &[("1.flac", &dune)]);
        dir.write("Later/2.flac", b"not audio");
        let first = tracks(&dir, "First", &[("2.flac", &dune)]);
        dir.write("First/1.flac", b"not audio");
        dir.write("First/cover.png", &png());

        let later = read_as(&later, BookFormat::AudioFolder, EVERYTHING).unwrap();
        let first = read_as(&first, BookFormat::AudioFolder, EVERYTHING).unwrap();

        assert_eq!(later.title.as_deref(), Some("Dune"));
        assert_eq!((later.duration_ms, later.measured), (None, true));
        assert_eq!((first.title, first.duration_ms), (None, None));
        assert!(first.cover.is_some(), "its cover image still counts");
        assert!(first.measured);
    }

    #[test]
    fn an_audio_books_length_and_cover_are_read_only_when_wanted() {
        let dir = TempDir::new();
        let pictured = Tagging {
            pictures: &[(PictureType::CoverFront, &png())],
            ..HOBBIT
        };
        let m4b = dir.write_audio("Hobbit.m4b", Silence::M4b, &pictured);
        let folder = tracks(
            &dir,
            "Hobbit",
            &[("1.flac", &pictured), ("2.flac", &HOBBIT)],
        );
        dir.write("Hobbit/cover.png", &png());

        for (book, format) in [(m4b, BookFormat::Audio), (folder, BookFormat::AudioFolder)] {
            let details = read_as(&book, format, STATED_ONLY).unwrap();

            assert_eq!(details.title.as_deref(), Some("The Hobbit"), "{book:?}");
            assert_eq!(
                (details.duration_ms, details.cover),
                (None, None),
                "{book:?}"
            );
        }
    }

    #[test]
    fn reading_a_folder_of_tracks_beats_once_for_each_track() {
        let dir = TempDir::new();
        let folder = tracks(
            &dir,
            "Dune",
            &[
                ("1.flac", &HOBBIT),
                ("2.flac", &HOBBIT),
                ("3.flac", &HOBBIT),
            ],
        );
        let heartbeat = Heartbeat::default();

        read(
            &folder,
            &BookFormat::AudioFolder,
            None,
            EVERYTHING,
            &heartbeat,
        )
        .unwrap();

        assert!(heartbeat.beats() >= 3, "{} beats", heartbeat.beats());
    }

    #[test]
    fn a_length_past_the_largest_a_book_can_store_is_none() {
        let dir = TempDir::new();
        let track = dir.write_audio("2.flac", Silence::Flac, &Tagging::default());
        let failed = AtomicBool::new(false);
        let heartbeat = Heartbeat::default();
        let reads = Reads {
            heartbeat: &heartbeat,
            failed: &failed,
        };
        let first = dir.path().join("1.flac");
        let past_i64 = Duration::from_millis(i64::MAX as u64 + 1);

        assert_eq!(
            played(
                &first,
                Some(Duration::from_secs(2)),
                std::slice::from_ref(&track),
                &reads
            ),
            Ok(Some(3000))
        );
        assert_eq!(
            played(&first, Some(Duration::MAX), &[track], &reads),
            Ok(None),
            "past what a duration holds"
        );
        assert_eq!(played(&first, Some(past_i64), &[], &reads), Ok(None));
    }

    #[test]
    fn a_pdf_without_pdfium_is_not_opened_and_not_measured() {
        let dir = TempDir::new();
        let gone = dir.path().join("gone.pdf");

        let details = read_as(&gone, BookFormat::Pdf, EVERYTHING);

        assert_eq!(details, Ok(FileDetails::default()));
    }

    #[test]
    fn a_broken_book_is_read_as_far_as_it_goes_and_counts_as_read() {
        let dir = TempDir::new();
        let not_a_zip = dir.write("Broken.cbz", b"plain text");
        let not_an_epub = dir.write("Broken.epub", b"plain text");
        let no_package = dir.write_cbz("Bare.epub", &[("mimetype", b"application/epub+zip")]);
        let not_audio = dir.write("Broken.m4b", b"plain text");
        dir.write("Broken tracks/1.flac", b"plain text");

        for (book, format) in [
            (not_a_zip, BookFormat::Cbz),
            (not_an_epub, BookFormat::Epub),
            (no_package, BookFormat::Epub),
            (not_audio, BookFormat::Audio),
            (dir.path().join("Broken tracks"), BookFormat::AudioFolder),
        ] {
            assert_eq!(
                read_as(&book, format, EVERYTHING),
                Ok(FileDetails {
                    measured: true,
                    ..FileDetails::default()
                }),
                "{book:?}"
            );
        }
    }

    #[test]
    fn a_book_that_cant_be_opened_is_unreadable() {
        let dir = TempDir::new();
        for (path, format) in [
            (dir.path().join("gone.cbz"), BookFormat::Cbz),
            (dir.path().join("gone.epub"), BookFormat::Epub),
            (dir.path().join("gone"), BookFormat::ImageComic),
            (dir.path().join("gone.m4b"), BookFormat::Audio),
            (dir.path().join("gone"), BookFormat::AudioFolder),
        ] {
            assert_eq!(
                read_as(&path, format, STATED_ONLY),
                Err(Unreadable),
                "{path:?}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_book_the_server_may_not_read_is_unreadable() {
        use std::{fs, os::unix::fs::PermissionsExt};
        let dir = TempDir::new();
        let cbz = dir.write_cbz("Closed.cbz", &[("001.png", &png())]);
        dir.write("Pluto/001.png", &png());
        let page = dir.path().join("Pluto/001.png");
        for path in [&cbz, &page] {
            fs::set_permissions(path, fs::Permissions::from_mode(0o000)).unwrap();
        }

        let closed = read_as(&cbz, BookFormat::Cbz, STATED_ONLY);
        let cover = read_as(
            &dir.path().join("Pluto"),
            BookFormat::ImageComic,
            EVERYTHING,
        );

        assert_eq!(closed, Err(Unreadable));
        assert_eq!(cover, Err(Unreadable), "its first page can't be read");
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_of_tracks_whose_later_track_the_server_may_not_read_is_unreadable_for_its_length() {
        use std::{fs, os::unix::fs::PermissionsExt};
        let dir = TempDir::new();
        let folder = tracks(&dir, "Dune", &[("1.flac", &HOBBIT), ("2.flac", &HOBBIT)]);
        fs::set_permissions(folder.join("2.flac"), fs::Permissions::from_mode(0o000)).unwrap();

        assert_eq!(
            read_as(&folder, BookFormat::AudioFolder, EVERYTHING),
            Err(Unreadable)
        );
        assert!(
            read_as(&folder, BookFormat::AudioFolder, STATED_ONLY).is_ok(),
            "only its first track is read for what it states"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_book_whose_read_fails_after_it_opened_is_unreadable() {
        let dir = TempDir::new();
        // A folder opens as a file, then fails every read: as a share that stops answering.
        let folder = dir.path().join("Folder.cbz");
        std::fs::create_dir_all(&folder).unwrap();

        assert_eq!(
            read_as(&folder, BookFormat::Cbz, STATED_ONLY),
            Err(Unreadable)
        );
    }

    #[test]
    fn a_whole_file_is_read_up_to_its_limit_and_none_past_it() {
        let dir = TempDir::new();
        let file = dir.write("ten.txt", b"ten bytes!");
        let failed = AtomicBool::new(false);
        let heartbeat = Heartbeat::default();
        let reads = Reads {
            heartbeat: &heartbeat,
            failed: &failed,
        };

        assert_eq!(reads.whole(&file, 10), Ok(Some(b"ten bytes!".to_vec())));
        assert_eq!(reads.whole(&file, 9), Ok(None));
        assert_eq!(
            reads.whole(&dir.path().join("gone.txt"), 10),
            Err(Unreadable)
        );
    }

    /// A reader whose reads fail with `kind` once `fails_after` bytes are read.
    struct Failing {
        inner: Cursor<Vec<u8>>,
        fails_after: u64,
        kind: io::ErrorKind,
    }

    impl Read for Failing {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            if self.inner.position() >= self.fails_after {
                return Err(io::Error::from(self.kind));
            }
            self.inner.read(buffer)
        }
    }

    #[test]
    fn a_read_the_file_system_fails_marks_the_book_unless_it_is_only_to_be_tried_again() {
        for (kind, marked) in [
            (io::ErrorKind::Other, true),
            (io::ErrorKind::TimedOut, true),
            (io::ErrorKind::Interrupted, false),
        ] {
            let failed = AtomicBool::new(false);
            let heartbeat = Heartbeat::default();
            let mut reader = BeatingReader::new(
                Failing {
                    inner: Cursor::new(vec![1; 10]),
                    fails_after: 4,
                    kind,
                },
                &heartbeat,
                &failed,
            );

            let mut first = [0; 4];
            reader.read_exact(&mut first).unwrap();
            assert!(reader.read(&mut [0; 4]).is_err());

            assert_eq!(failed.load(Ordering::Relaxed), marked, "{kind:?}");
        }
    }

    #[test]
    fn the_reader_beats_once_for_every_256_kb_it_reads() {
        let failed = AtomicBool::new(false);
        let heartbeat = Heartbeat::default();
        let mut reader = BeatingReader::new(
            Cursor::new(vec![0; HASH_CHUNK * 5 / 2]),
            &heartbeat,
            &failed,
        );

        io::copy(&mut reader, &mut io::sink()).unwrap();

        assert_eq!(heartbeat.beats(), 2);
        assert!(!failed.load(Ordering::Relaxed));
    }

    #[test]
    fn reading_a_large_book_beats_the_scans_heartbeat() {
        let dir = TempDir::new();
        // Bytes no compression shrinks, so the archive holds as much as is read.
        let mut state: u32 = 1;
        let noise: Vec<u8> = (0..HASH_CHUNK * 3)
            .map(|_| {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (state >> 24) as u8
            })
            .collect();
        let cbz = dir.write_cbz("Big.cbz", &[("001.png", &noise)]);
        let heartbeat = Heartbeat::default();

        read(&cbz, &BookFormat::Cbz, None, EVERYTHING, &heartbeat).unwrap();

        assert!(heartbeat.beats() >= 2, "{} beats", heartbeat.beats());
    }
}
