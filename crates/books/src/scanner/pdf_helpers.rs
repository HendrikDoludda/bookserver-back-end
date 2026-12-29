//! The server's side of the PDF helpers ([`pdf_helper`]): starting one when a scan has a PDF to
//! read and none is free, asking it, and doing without it once it crashed or stopped answering.

use std::{
    env,
    ffi::OsString,
    io::{self, Read, Write},
    path::Path,
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver},
        Arc, Mutex,
    },
    thread,
    time::Duration,
};

use tracing::{info, warn};

use crate::scanner::{
    file_details::{FileDetails, Wanted},
    pdf_helper,
    pdf_messages::{write_request, Answer},
};
use bookserver_core::{
    data_models::scan_model::ScanProblem,
    scanner::{cover_image_retriever::Picture, heartbeat::Heartbeat, lock, scan_jobs::STALL_LIMIT},
};

/// How long a helper may say nothing before it counts as stuck. A page takes seconds to render, and
/// a file that is read says so every second.
const SILENCE_LIMIT: Duration = Duration::from_secs(60);

// Otherwise the scan would be given up on for one PDF before its helper is.
const _: () = assert!(SILENCE_LIMIT.as_secs() < STALL_LIMIT.as_secs());

/// The most parts of an answer that wait to be read; a helper that says more waits itself.
const WAITING_ANSWERS: usize = 16;

/// The variables a helper is started with, if set: what a system needs to load a library and find
/// its fonts. Never the server's own, as `SMTP_PASSWORD`: a helper reads files anyone may have made.
const KEPT_VARIABLES: [&str; 8] = [
    "PATH",
    "LD_LIBRARY_PATH",
    "DYLD_LIBRARY_PATH",
    "DYLD_FALLBACK_LIBRARY_PATH",
    "SystemRoot",
    "windir",
    "TMPDIR",
    "TEMP",
];

type Start = dyn Fn() -> io::Result<Connection> + Send + Sync;

/// How helpers are started. Its clones start the same.
#[derive(Clone)]
pub struct PdfHelpers {
    /// `None` for no helpers at all: a PDF then gets no cover and no length, but still its row.
    start: Option<Arc<Start>>,
    silence: Duration,
}

/// The two ends of a helper the server holds, and its process.
struct Connection {
    requests: Box<dyn Write + Send>,
    answers: Box<dyn Read + Send>,
    process: Option<Child>,
}

impl PdfHelpers {
    pub fn none() -> Self {
        PdfHelpers {
            start: None,
            silence: SILENCE_LIMIT,
        }
    }

    /// Helpers that are this very binary.
    pub fn of_this_binary() -> io::Result<Self> {
        Ok(PdfHelpers::of(env::current_exe()?))
    }

    /// Helpers that are the server's binary at `binary`.
    pub fn of(binary: impl Into<OsString>) -> Self {
        let binary = binary.into();
        PdfHelpers {
            start: Some(Arc::new(move || started(&binary))),
            silence: SILENCE_LIMIT,
        }
    }

    /// Starts a helper on trial and logs where it found PDFium, or that PDFs get no cover. It takes
    /// as long as the helper: for a thread of its own.
    pub fn try_out(&self) {
        let Some(start) = &self.start else {
            return;
        };
        match Helper::start(start.as_ref(), self.silence) {
            Ok((_, place)) => info!("PDFium loaded from {place}"),
            Err(reason) => warn!("PDFs get no cover: {reason}"),
        }
    }

    /// The helpers of one scan, started as it needs them and ended with it.
    pub fn for_scan(&self) -> PdfReaders<'_> {
        PdfReaders {
            helpers: self,
            idle: Mutex::default(),
            missing: AtomicBool::new(self.start.is_none()),
        }
    }
}

/// The helpers of one scan.
pub struct PdfReaders<'a> {
    helpers: &'a PdfHelpers,
    idle: Mutex<Vec<Helper>>,
    /// No helper can read PDFs: known once one was tried.
    missing: AtomicBool,
}

impl PdfReaders<'_> {
    /// What the PDF at `path` holds, as `wanted`; not `measured` when there is no PDFium. Its Title,
    /// Author and Subject as often name what made the file as the book: none is read. `heartbeat`
    /// hears each sign of the helper's life. `Panicked` when the helper crashed on it, or was
    /// stopped as it said nothing for too long: that costs this PDF only.
    pub fn read(
        &self,
        path: &Path,
        wanted: Wanted,
        heartbeat: &Heartbeat,
    ) -> Result<FileDetails, ScanProblem> {
        let measured = FileDetails {
            measured: true,
            ..FileDetails::default()
        };
        if !wanted.facts && !wanted.cover {
            return Ok(measured);
        }
        let Some(mut helper) = self.lend() else {
            return Ok(FileDetails::default());
        };
        match helper.read(path, wanted, measured, self.helpers.silence, heartbeat) {
            Ok(read) => {
                lock(&self.idle).push(helper);
                read
            }
            Err(error) => {
                warn!("the PDF helper reading {path:?} {error}; the scan goes on");
                Err(ScanProblem::Panicked)
            }
        }
    }

    /// An idle helper, else a new one; `None`, logged once, when none can read PDFs.
    fn lend(&self) -> Option<Helper> {
        if self.missing.load(Ordering::Relaxed) {
            return None;
        }
        loop {
            let idle = lock(&self.idle).pop();
            match idle {
                // One that ended since its last PDF must not cost the next.
                Some(helper) if helper.ended() => {}
                Some(helper) => return Some(helper),
                None => break,
            }
        }
        match Helper::start(self.helpers.start.as_deref()?, self.helpers.silence) {
            Ok((helper, _)) => Some(helper),
            Err(reason) => {
                if !self.missing.swap(true, Ordering::Relaxed) {
                    warn!("this scan gives PDFs no cover: {reason}");
                }
                None
            }
        }
    }
}

/// A helper that found PDFium. Dropped, it is stopped.
struct Helper {
    requests: Box<dyn Write + Send>,
    answers: Receiver<io::Result<Answer>>,
    /// Held for its `Drop`.
    _process: Process,
}

impl Helper {
    /// A new helper, and where it loaded PDFium from; else why it reads no PDFs.
    fn start(start: &Start, silence: Duration) -> Result<(Helper, String), String> {
        let connection =
            start().map_err(|error| format!("a PDF helper can't be started: {error}"))?;
        // Held first: whatever fails below, the process is stopped.
        let process = Process(connection.process);
        let mut from = connection.answers;
        let (sender, answers) = mpsc::sync_channel(WAITING_ANSWERS);
        // A read of a pipe can't be given a time limit; waiting for this thread's word can.
        thread::Builder::new()
            .name("pdf-helper".to_string())
            .spawn(move || loop {
                let answer = Answer::read(&mut from);
                let last = answer.is_err();
                if sender.send(answer).is_err() || last {
                    return;
                }
            })
            .map_err(|error| format!("a PDF helper can't be heard: {error}"))?;
        let helper = Helper {
            requests: connection.requests,
            answers,
            _process: process,
        };
        match helper.answer(silence) {
            Ok(Answer::Ready(place)) => Ok((helper, place)),
            Ok(Answer::NoPdfium(reason)) => Err(reason),
            Ok(_) => Err("the PDF helper said something else than expected".to_string()),
            Err(error) => Err(format!("the PDF helper {error}")),
        }
    }

    /// Asks for the PDF at `path` and adds what is answered to `details`. The outer error, what the
    /// helper did, makes it of no more use.
    fn read(
        &mut self,
        path: &Path,
        wanted: Wanted,
        mut details: FileDetails,
        silence: Duration,
        heartbeat: &Heartbeat,
    ) -> Result<Result<FileDetails, ScanProblem>, String> {
        write_request(&mut self.requests, path, wanted).map_err(|error| ended(&error))?;
        loop {
            let answer = self.answer(silence)?;
            heartbeat.beat();
            match answer {
                Answer::Alive => {}
                Answer::Pages(count) => {
                    details.page_count = Some(i32::try_from(count).map_err(|_| strange())?);
                }
                Answer::Cover(jpeg) => {
                    let picture = Picture::read(jpeg).filter(|picture| picture.extension == "jpg");
                    details.cover = Some(picture.ok_or_else(strange)?);
                }
                Answer::Broken(reason) => warn!("{path:?} can't be read whole: {reason:?}"),
                Answer::Unreadable(reason) => {
                    warn!("{path:?} can't be read: {reason:?}");
                    return Ok(Err(ScanProblem::FileUnreadable));
                }
                Answer::Done => return Ok(Ok(details)),
                Answer::Ready(_) | Answer::NoPdfium(_) => return Err(strange()),
            }
        }
    }

    /// The next answer, waited for `silence` long; else what the helper did instead.
    fn answer(&self, silence: Duration) -> Result<Answer, String> {
        match self.answers.recv_timeout(silence) {
            Ok(Ok(answer)) => Ok(answer),
            Ok(Err(error)) if error.kind() == io::ErrorKind::InvalidData => Err(strange()),
            Ok(Err(error)) => Err(ended(&error)),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                Err(format!("said nothing for {silence:?} and was stopped"))
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => Err("ended".to_string()),
        }
    }

    /// Whether it ended while nothing was asked of it, when it has nothing to say either.
    fn ended(&self) -> bool {
        !matches!(self.answers.try_recv(), Err(mpsc::TryRecvError::Empty))
    }
}

fn strange() -> String {
    "answered what no helper does and was stopped".to_string()
}

fn ended(error: &io::Error) -> String {
    match error.kind() {
        io::ErrorKind::UnexpectedEof => "crashed or was stopped".to_string(),
        _ => format!("can't be reached any more: {error}"),
    }
}

/// A helper's process, stopped once this is dropped.
struct Process(Option<Child>);

impl Drop for Process {
    fn drop(&mut self) {
        let Some(mut child) = self.0.take() else {
            return;
        };
        let _ = child.kill();
        // On a thread of its own: one stuck on a dead share can't even be killed, and would hold up
        // the scan. Unwaited for, an ended process stays in the system's list.
        let _ = thread::Builder::new()
            .name("pdf-helper-end".to_string())
            .spawn(move || child.wait());
    }
}

/// The server's binary, started as a helper.
fn started(binary: &OsString) -> io::Result<Connection> {
    let mut command = Command::new(binary);
    command
        .arg(pdf_helper::ARGUMENT)
        .env_clear()
        .envs(kept(env::vars_os()))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW: a server without a console would open one for each helper.
        command.creation_flags(0x0800_0000);
    }
    let mut child = command.spawn()?;
    let (Some(requests), Some(answers)) = (child.stdin.take(), child.stdout.take()) else {
        return Err(io::Error::other("it has no stdin or stdout"));
    };
    Ok(Connection {
        requests: Box::new(requests),
        answers: Box::new(answers),
        process: Some(child),
    })
}

/// Of the server's `variables`, those a helper gets.
fn kept(
    variables: impl Iterator<Item = (OsString, OsString)>,
) -> impl Iterator<Item = (OsString, OsString)> {
    variables.filter(|(name, _)| {
        KEPT_VARIABLES
            .iter()
            // Windows' names are the same in any case.
            .any(|kept| name.eq_ignore_ascii_case(kept))
    })
}

/// Stand-ins for helpers, for the scanner's tests: threads that talk as a helper's process does.
#[cfg(test)]
pub(crate) mod stand_in {
    use super::*;
    use crate::scanner::pdf_messages::read_request;

    /// What a stand-in's thread answers with.
    pub(crate) type Says<'a> = &'a mut dyn FnMut(Answer);

    /// Helpers that found PDFium and answer each PDF with `read`; one whose `read` answers `false`
    /// ends there. A silent one is given up on after `silence`.
    pub(crate) fn helpers(
        silence: Duration,
        read: impl Fn(&Path, Wanted, Says) -> bool + Send + Sync + 'static,
    ) -> PdfHelpers {
        let read = Arc::new(read);
        speaking(silence, move |mut requests, mut answers| {
            let mut say = |answer: Answer| {
                // The scan may have given up on it.
                let _ = answer.write(&mut answers);
            };
            say(Answer::Ready("a test".to_string()));
            while let Ok(Some((path, wanted))) = read_request(&mut requests) {
                if !read(&path, wanted, &mut say) {
                    return;
                }
            }
        })
    }

    /// Helpers that are `talk`, given their stdin and stdout.
    pub(crate) fn speaking(
        silence: Duration,
        talk: impl Fn(io::PipeReader, io::PipeWriter) + Send + Sync + 'static,
    ) -> PdfHelpers {
        let talk = Arc::new(talk);
        PdfHelpers {
            start: Some(Arc::new(move || {
                let (their_requests, requests) = io::pipe()?;
                let (answers, their_answers) = io::pipe()?;
                let talk = Arc::clone(&talk);
                thread::spawn(move || talk(their_requests, their_answers));
                Ok(Connection {
                    requests: Box::new(requests),
                    answers: Box::new(answers),
                    process: None,
                })
            })),
            silence,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{
        sync::{atomic::AtomicUsize, Barrier},
        time::Instant,
    };

    use image::ImageFormat;

    use super::{
        stand_in::{helpers, speaking},
        *,
    };
    use bookserver_core::test_support::{capture_logs, encoded_image};

    const EVERYTHING: Wanted = Wanted {
        facts: true,
        cover: true,
    };

    /// Far longer than a stand-in takes to answer.
    const PATIENT: Duration = Duration::from_secs(20);

    fn jpeg() -> Vec<u8> {
        encoded_image(ImageFormat::Jpeg, 2, 3)
    }

    fn read(readers: &PdfReaders, name: &str) -> Result<FileDetails, ScanProblem> {
        readers.read(Path::new(name), EVERYTHING, &Heartbeat::default())
    }

    fn of_pages(count: i32) -> Result<FileDetails, ScanProblem> {
        Ok(FileDetails {
            page_count: Some(count),
            measured: true,
            ..FileDetails::default()
        })
    }

    #[test]
    fn a_helper_answers_pages_and_cover_and_its_signs_of_life_are_passed_on() {
        let helpers = helpers(PATIENT, |path, wanted, say| {
            assert_eq!((path, wanted), (Path::new("/Dune.pdf"), EVERYTHING));
            say(Answer::Alive);
            say(Answer::Pages(412));
            say(Answer::Cover(jpeg()));
            say(Answer::Done);
            true
        });
        let heartbeat = Heartbeat::default();

        let details = helpers
            .for_scan()
            .read(Path::new("/Dune.pdf"), EVERYTHING, &heartbeat);

        let expected = FileDetails {
            page_count: Some(412),
            cover: Picture::read(jpeg()),
            measured: true,
            ..FileDetails::default()
        };
        assert_eq!(details, Ok(expected));
        assert_eq!(heartbeat.beats(), 4);
    }

    #[test]
    fn a_free_helper_is_asked_again_and_pdfs_read_at_once_take_one_each() {
        let started = Arc::new(AtomicUsize::new(0));
        let (counted, together) = (Arc::clone(&started), Barrier::new(2));
        let helpers = speaking(PATIENT, move |mut requests, mut answers| {
            counted.fetch_add(1, Ordering::SeqCst);
            Answer::Ready(String::new()).write(&mut answers).unwrap();
            while let Ok(Some((path, _))) =
                crate::scanner::pdf_messages::read_request(&mut requests)
            {
                if path.starts_with("/together") {
                    together.wait();
                }
                Answer::Pages(1).write(&mut answers).unwrap();
                Answer::Done.write(&mut answers).unwrap();
            }
        });
        let readers = helpers.for_scan();

        for name in ["/1.pdf", "/2.pdf", "/3.pdf"] {
            assert_eq!(read(&readers, name), of_pages(1));
        }
        assert_eq!(started.load(Ordering::SeqCst), 1);

        thread::scope(|scope| {
            for name in ["/together/1.pdf", "/together/2.pdf"] {
                let readers = &readers;
                scope.spawn(move || assert_eq!(read(readers, name), of_pages(1)));
            }
        });
        assert_eq!(started.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn a_helper_that_crashes_goes_silent_or_talks_nonsense_costs_its_pdf_only() {
        let helpers = helpers(Duration::from_secs(1), |path, _, say| {
            match path.to_str().unwrap() {
                "/crash.pdf" => {
                    say(Answer::Pages(3));
                    return false;
                }
                "/silent.pdf" => thread::sleep(Duration::from_secs(3)),
                "/greeting.pdf" => say(Answer::Ready("again".to_string())),
                "/no picture.pdf" => say(Answer::Cover(b"<html>".to_vec())),
                "/png.pdf" => say(Answer::Cover(encoded_image(ImageFormat::Png, 2, 3))),
                "/pages.pdf" => say(Answer::Pages(u32::MAX)),
                _ => say(Answer::Pages(5)),
            }
            say(Answer::Done);
            true
        });
        let readers = helpers.for_scan();

        for (name, reason) in [
            ("/crash.pdf", "crashed or was stopped"),
            ("/silent.pdf", "said nothing for 1s"),
            ("/greeting.pdf", "answered what no helper does"),
            ("/no picture.pdf", "answered what no helper does"),
            ("/png.pdf", "answered what no helper does"),
            ("/pages.pdf", "answered what no helper does"),
        ] {
            let mut result = None;
            let logs = capture_logs(|| result = Some(read(&readers, name)));

            assert_eq!(result, Some(Err(ScanProblem::Panicked)), "{name}");
            assert!(logs.contains(reason) && logs.contains(name), "{logs}");
            assert_eq!(read(&readers, "/good.pdf"), of_pages(5), "after {name}");
        }
    }

    #[test]
    fn a_slow_helper_that_shows_signs_of_life_is_waited_for() {
        let helpers = helpers(Duration::from_secs(2), |_, _, say| {
            for _ in 0..8 {
                thread::sleep(Duration::from_millis(400));
                say(Answer::Alive);
            }
            say(Answer::Pages(9));
            say(Answer::Done);
            true
        });
        let started = Instant::now();

        assert_eq!(read(&helpers.for_scan(), "/slow.pdf"), of_pages(9));
        assert!(started.elapsed() > Duration::from_millis(400));
    }

    #[test]
    fn a_helper_that_ended_while_idle_costs_no_pdf() {
        let helpers = speaking(PATIENT, |mut requests, mut answers| {
            Answer::Ready(String::new()).write(&mut answers).unwrap();
            // Each answers one PDF and ends.
            crate::scanner::pdf_messages::read_request(&mut requests).unwrap();
            Answer::Done.write(&mut answers).unwrap();
        });
        let readers = helpers.for_scan();
        assert!(read(&readers, "/1.pdf").is_ok());
        while !lock(&readers.idle)[0].ended() {
            thread::yield_now();
        }

        assert!(read(&readers, "/2.pdf").is_ok());
    }

    #[test]
    fn a_broken_pdf_is_logged_and_an_unreadable_file_reported() {
        let helpers = helpers(PATIENT, |path, _, say| {
            if path == Path::new("/broken.pdf") {
                say(Answer::Broken("the document: no PDF\nat all".to_string()));
                say(Answer::Done);
            } else {
                say(Answer::Unreadable("it is gone".to_string()));
            }
            true
        });
        let readers = helpers.for_scan();
        let mut results = Vec::new();

        let logs = capture_logs(|| {
            results.push(read(&readers, "/broken.pdf"));
            results.push(read(&readers, "/gone.pdf"));
        });

        let measured = FileDetails {
            measured: true,
            ..FileDetails::default()
        };
        assert_eq!(results, [Ok(measured), Err(ScanProblem::FileUnreadable)]);
        assert!(logs.contains(r"no PDF\nat all"), "on one line: {logs}");
        assert_eq!(lock(&readers.idle).len(), 1, "the helper is kept");
    }

    #[test]
    fn without_pdfium_a_pdf_stays_unmeasured_and_one_helper_is_tried_per_scan() {
        let started = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&started);
        let helpers = speaking(PATIENT, move |_, mut answers| {
            counted.fetch_add(1, Ordering::SeqCst);
            let _ = Answer::NoPdfium("PDFium is nowhere".to_string()).write(&mut answers);
        });
        let readers = helpers.for_scan();

        let logs = capture_logs(|| {
            for name in ["/1.pdf", "/2.pdf"] {
                assert_eq!(read(&readers, name), Ok(FileDetails::default()));
            }
        });

        assert_eq!(started.load(Ordering::SeqCst), 1);
        assert_eq!(logs.matches("PDFium is nowhere").count(), 1, "{logs}");
        assert_eq!(
            read(&PdfHelpers::none().for_scan(), "/1.pdf"),
            Ok(FileDetails::default())
        );
    }

    #[test]
    fn a_binary_that_cant_be_started_leaves_pdfs_unmeasured() {
        let helpers = PdfHelpers::of("/no/such/binary");
        let mut result = None;

        let logs = capture_logs(|| result = Some(read(&helpers.for_scan(), "/1.pdf")));

        assert_eq!(result, Some(Ok(FileDetails::default())));
        assert!(logs.contains("can't be started"), "{logs}");
    }

    #[test]
    fn the_trial_logs_where_pdfium_is_or_why_there_is_none() {
        let found = helpers(PATIENT, |_, _, _| true);
        let missing = speaking(PATIENT, |_, mut answers| {
            let _ = Answer::NoPdfium("PDFium is nowhere".to_string()).write(&mut answers);
        });

        let logs = capture_logs(|| found.try_out());
        assert!(logs.contains("PDFium loaded from a test"), "{logs}");
        let logs = capture_logs(|| missing.try_out());
        assert!(
            logs.contains("PDFs get no cover: PDFium is nowhere"),
            "{logs}"
        );
    }

    #[test]
    fn a_helper_gets_none_of_the_servers_settings() {
        let variables = ["SMTP_PASSWORD", "DATA_DIR", "PATH", "SYSTEMROOT", "HOME"]
            .map(|name| (OsString::from(name), OsString::from("value")));

        let names: Vec<OsString> = kept(variables.into_iter()).map(|(name, _)| name).collect();

        assert_eq!(names, ["PATH", "SYSTEMROOT"]);
    }
}
