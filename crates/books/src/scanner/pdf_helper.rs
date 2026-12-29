//! A PDF helper: the server's own binary, started with [`ARGUMENT`], reading PDFs for a scan with a
//! PDFium of its own. PDFium does one call at a time in a process, and a PDF that crashes it ends
//! its process; so each helper is one.

use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom, Write},
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex,
    },
    time::{Duration, Instant},
};

use image::ImageFormat;
use pdfium_render::prelude::*;

use crate::{
    book_errors::BookFileError,
    scanner::{
        file_details::Wanted,
        pdf_messages::{read_request, Answer},
        pdfium::bind_pdfium,
    },
};
use bookserver_core::scanner::lock;

/// What the server starts its own binary with to have it be a helper.
pub const ARGUMENT: &str = "--pdf-helper";

/// How often a helper says that it still reads: well within the time a silent one is given.
const SIGN_OF_LIFE: Duration = Duration::from_secs(1);

/// Runs this process as a helper: answers what is asked on stdin on stdout, until stdin closes, as
/// it does when the server ends. Nothing else may write to stdout.
pub fn run() -> io::Result<()> {
    let answers = Mutex::new(io::stdout());
    let pdfium = match bind_pdfium() {
        Ok(bound) => {
            Answer::Ready(bound.place).write(&mut *lock(&answers))?;
            bound.pdfium
        }
        Err(reason) => return Answer::NoPdfium(reason).write(&mut *lock(&answers)),
    };
    let mut requests = io::stdin().lock();
    while let Some((path, wanted)) = read_request(&mut requests)? {
        read_pdf(&pdfium, &path, wanted, &answers)?;
    }
    Ok(())
}

/// Answers what is `wanted` of the PDF at `path`.
fn read_pdf<W: Write + Send>(
    pdfium: &Pdfium,
    path: &Path,
    wanted: Wanted,
    answers: &Mutex<W>,
) -> io::Result<()> {
    let say = |answer: Answer| answer.write(&mut *lock(answers));
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) => return say(Answer::Unreadable(error.to_string())),
    };
    let failed = AtomicBool::new(false);
    let reader = SignallingReader {
        inner: file,
        answers,
        failed: &failed,
        told: Instant::now(),
    };
    match pdfium.load_pdf_from_reader(reader, None) {
        Ok(document) => {
            if wanted.facts {
                let pages = u32::try_from(document.pages().len()).unwrap_or_default();
                say(Answer::Pages(pages))?;
            }
            if wanted.cover {
                say(match rendered_cover(&document) {
                    Ok(jpeg) => Answer::Cover(jpeg),
                    Err(error) => Answer::Broken(format!("the cover: {error}")),
                })?;
            }
        }
        Err(error) => say(Answer::Broken(format!(
            "the document: {}",
            pdf_error(error)
        )))?,
    }
    // Last, as PDFium doesn't say why it found a document broken.
    say(if failed.load(Ordering::Relaxed) {
        Answer::Unreadable("a read from it failed".to_string())
    } else {
        Answer::Done
    })
}

/// The PDF's first page, rendered as a JPEG.
fn rendered_cover(document: &PdfDocument) -> Result<Vec<u8>, BookFileError> {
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
    Ok(jpeg)
}

fn pdf_error(error: impl std::fmt::Debug) -> BookFileError {
    BookFileError::Pdf(format!("{error:?}"))
}

/// A PDF's file as PDFium reads it: it tells the server now and then that the file still answers,
/// and marks a read the file system fails.
struct SignallingReader<'a, R, W> {
    inner: R,
    answers: &'a Mutex<W>,
    failed: &'a AtomicBool,
    /// When the server was last told.
    told: Instant,
}

impl<R, W> SignallingReader<'_, R, W> {
    fn mark(&self, error: &io::Error) {
        if error.kind() != io::ErrorKind::Interrupted {
            self.failed.store(true, Ordering::Relaxed);
        }
    }
}

impl<R: Read, W: Write> Read for SignallingReader<'_, R, W> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let read = self
            .inner
            .read(buffer)
            .inspect_err(|error| self.mark(error))?;
        if self.told.elapsed() >= SIGN_OF_LIFE {
            Answer::Alive.write(&mut *lock(self.answers))?;
            self.told = Instant::now();
        }
        Ok(read)
    }
}

impl<R: Seek, W> Seek for SignallingReader<'_, R, W> {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        self.inner
            .seek(position)
            .inspect_err(|error| self.mark(error))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Fails every read.
    struct Unplugged;

    impl Read for Unplugged {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(io::Error::other("unplugged"))
        }
    }

    fn reader<'a, R>(
        inner: R,
        answers: &'a Mutex<Vec<u8>>,
        failed: &'a AtomicBool,
        told: Instant,
    ) -> SignallingReader<'a, R, Vec<u8>> {
        SignallingReader {
            inner,
            answers,
            failed,
            told,
        }
    }

    #[test]
    fn a_file_read_for_long_tells_so_once_a_second_at_most() {
        let answers = Mutex::new(Vec::new());
        let failed = AtomicBool::new(false);
        let long_ago = Instant::now().checked_sub(SIGN_OF_LIFE).unwrap();
        let bytes = [7; 100];
        let mut slow = reader(bytes.as_slice(), &answers, &failed, long_ago);

        for _ in 0..3 {
            slow.read_exact(&mut [0; 10]).unwrap();
        }

        let mut alive = Vec::new();
        Answer::Alive.write(&mut alive).unwrap();
        assert_eq!(*lock(&answers), alive);
        assert!(!failed.load(Ordering::Relaxed));
    }

    #[test]
    fn a_read_the_file_system_fails_is_marked() {
        let answers = Mutex::new(Vec::new());
        let failed = AtomicBool::new(false);

        let read = reader(Unplugged, &answers, &failed, Instant::now()).read(&mut [0; 10]);

        assert!(read.is_err());
        assert!(failed.load(Ordering::Relaxed));
    }
}
