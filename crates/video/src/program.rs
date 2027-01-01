//! Finding and starting ffmpeg's programs, which the admin installs. They read files anyone may
//! have made, so each is told what it may open.

use std::{
    collections::VecDeque,
    env,
    ffi::OsString,
    fmt,
    io::{self, Read},
    path::{Path, PathBuf},
    process::{Child, Stdio},
    sync::{mpsc, Arc, Mutex, PoisonError},
    thread,
    time::Duration,
};

use bookserver_core::{
    child_process::{self, Process},
    config::program_name,
};

/// The formats a file may be taken for, by ffmpeg's names. A playlist is none of them, whatever
/// its file is called: it could name any file or address to open.
pub const FORMATS: &str = "matroska,webm,mov,mp4,m4a,3gp,3g2,mj2,avi,mpegts";

/// Where a Mac keeps what Homebrew installs, which a server started from the Dock doesn't have on
/// its `PATH`.
const USUAL_FOLDERS: [&str; 2] = ["/opt/homebrew/bin", "/usr/local/bin"];

/// As much of a program's last words as is kept for the log.
const MOST_ERROR_BYTES: usize = 2_000;

/// A started program: what it writes, what it complains of, and its process.
pub struct Started {
    pub output: Box<dyn Read + Send>,
    pub complaints: Complaints,
    /// `None` for a test's stand-in, which is a thread.
    pub process: Option<Child>,
}

/// The end of what a program says went wrong.
#[derive(Clone, Default)]
pub struct Complaints(Arc<Mutex<VecDeque<u8>>>);

impl Complaints {
    /// Reads `from` to its end on a thread of its own: unread, a full pipe would stop the program.
    fn hear(mut from: impl Read + Send + 'static) -> io::Result<Self> {
        let complaints = Complaints::default();
        let heard = complaints.clone();
        thread::Builder::new()
            .name("ffmpeg-complaints".to_string())
            .spawn(move || {
                let mut buffer = [0; 1024];
                while let Ok(read @ 1..) = from.read(&mut buffer) {
                    heard.add(&buffer[..read]);
                }
            })?;
        Ok(complaints)
    }

    fn add(&self, said: &[u8]) {
        let mut kept = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        kept.extend(said);
        let surplus = kept.len().saturating_sub(MOST_ERROR_BYTES);
        kept.drain(..surplus);
    }

    /// What was said so far, on one line.
    pub fn text(&self) -> String {
        let said: Vec<u8> = self
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .copied()
            .collect();
        let said = String::from_utf8_lossy(&said);
        said.split_whitespace().collect::<Vec<_>>().join(" ")
    }
}

type Start = dyn Fn(&[OsString]) -> io::Result<Started> + Send + Sync;

/// One of ffmpeg's programs. Its clones start the same.
#[derive(Clone)]
pub struct Program(Arc<Start>);

/// Why a program gave no answer.
#[derive(Debug)]
pub enum Failure {
    NotStarted(io::Error),
    Unheard(io::Error),
    TooSlow(Duration),
    TooLong(u64),
}

impl fmt::Display for Failure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Failure::NotStarted(error) => write!(formatter, "can't be started: {error}"),
            Failure::Unheard(error) => write!(formatter, "can't be heard: {error}"),
            Failure::TooSlow(limit) => write!(formatter, "took over {limit:?} and was stopped"),
            Failure::TooLong(most) => write!(formatter, "answered over {most} bytes"),
        }
    }
}

impl Program {
    /// The program `name` in `folder`, the one the admin set, else the first on the `PATH` or in
    /// [`USUAL_FOLDERS`]; looked for each time, so one installed later is found.
    pub fn of(name: &'static str, folder: Option<PathBuf>) -> Self {
        Program(Arc::new(move |arguments| {
            let program = match &folder {
                Some(folder) => folder.join(program_name(name)),
                None => first_in(&searched_folders(), name).ok_or(io::ErrorKind::NotFound)?,
            };
            started(&program, arguments)
        }))
    }

    /// A program that is the function `start`.
    #[cfg(test)]
    pub fn standing_in(
        start: impl Fn(&[OsString]) -> io::Result<Started> + Send + Sync + 'static,
    ) -> Self {
        Program(Arc::new(start))
    }

    pub fn start(&self, arguments: &[OsString]) -> io::Result<Started> {
        (self.0)(arguments)
    }

    /// Everything the program writes, started with `arguments`; it is stopped after `limit`, and
    /// an answer over `most` bytes is dropped.
    pub fn ask(
        &self,
        arguments: &[OsString],
        limit: Duration,
        most: u64,
    ) -> Result<Vec<u8>, Failure> {
        let Started {
            output, process, ..
        } = self.start(arguments).map_err(Failure::NotStarted)?;
        // Held to the end: whatever fails below, the process is stopped.
        let _process = Process::new(process);
        let (sender, heard) = mpsc::sync_channel(1);
        // A read of a pipe can't be given a time limit; waiting for this thread's word can.
        thread::Builder::new()
            .name("ffmpeg-answer".to_string())
            .spawn(move || {
                let mut said = Vec::new();
                let read = output.take(most + 1).read_to_end(&mut said);
                let _ = sender.send(read.map(|_| said));
            })
            .map_err(Failure::Unheard)?;
        match heard.recv_timeout(limit) {
            Ok(Ok(said)) if said.len() as u64 > most => Err(Failure::TooLong(most)),
            Ok(Ok(said)) => Ok(said),
            Ok(Err(error)) => Err(Failure::Unheard(error)),
            Err(_) => Err(Failure::TooSlow(limit)),
        }
    }
}

/// The arguments that open the video at `path`: local files alone, in [`FORMATS`] alone.
pub fn input(path: &Path) -> Vec<OsString> {
    let mut arguments: Vec<OsString> = [
        "-protocol_whitelist",
        "file",
        "-format_whitelist",
        FORMATS,
        "-i",
    ]
    .map(OsString::from)
    .into();
    // Behind `file:` no name is taken for an option or an address.
    let mut input = OsString::from("file:");
    input.push(plain(path));
    arguments.push(input);
    arguments
}

/// `path` without the `\\?\` a canonical path starts with on Windows, which ffmpeg, putting it
/// there itself, doesn't read.
fn plain(path: &Path) -> OsString {
    if cfg!(windows) {
        let text = path.to_string_lossy();
        if let Some(share) = text.strip_prefix(r"\\?\UNC\") {
            return format!(r"\\{share}").into();
        }
        if let Some(local) = text.strip_prefix(r"\\?\") {
            return local.into();
        }
    }
    path.into()
}

/// The folders a program is looked for in, in order.
pub(crate) fn searched_folders() -> Vec<PathBuf> {
    let path = env::var_os("PATH").unwrap_or_default();
    env::split_paths(&path)
        // An empty or relative entry means the working directory, where anyone may have put one.
        .filter(|folder| folder.is_absolute())
        .chain(USUAL_FOLDERS.iter().map(PathBuf::from))
        .collect()
}

pub(crate) fn first_in(folders: &[PathBuf], name: &str) -> Option<PathBuf> {
    folders
        .iter()
        .map(|folder| folder.join(program_name(name)))
        .find(|program| program.is_file())
}

fn started(program: &Path, arguments: &[OsString]) -> io::Result<Started> {
    let mut child = child_process::command(program)
        .args(arguments)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    // Held until both pipes are in hand: an error in between still stops the process.
    let (output, errors) = (child.stdout.take(), child.stderr.take());
    let complaints = match (&output, errors) {
        (Some(_), Some(errors)) => Complaints::hear(errors),
        _ => Err(io::ErrorKind::BrokenPipe.into()),
    };
    match (output, complaints) {
        (Some(output), Ok(complaints)) => Ok(Started {
            output: Box::new(output),
            complaints,
            process: Some(child),
        }),
        (_, complaints) => {
            drop(Process::new(Some(child)));
            Err(complaints
                .err()
                .unwrap_or_else(|| io::ErrorKind::BrokenPipe.into()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bookserver_core::test_support::TempDir;

    #[test]
    fn a_video_is_opened_with_limits_and_its_path_as_one_argument() {
        let arguments = input(Path::new("/films/-i http:evil %d.mkv"));

        let at = |name: &str| arguments.iter().position(|one| one == name).unwrap();
        assert_eq!(arguments[at("-protocol_whitelist") + 1], "file");
        assert_eq!(arguments[at("-format_whitelist") + 1], FORMATS);
        assert_eq!(at("-i") + 2, arguments.len(), "its path comes last");
        assert_eq!(
            arguments[at("-i") + 1],
            "file:/films/-i http:evil %d.mkv",
            "whole, and behind the protocol"
        );
        for playlist in ["hls", "concat", "dash", "image2"] {
            assert!(!FORMATS.split(',').any(|format| format == playlist));
        }
    }

    #[test]
    fn the_first_folder_that_holds_the_program_is_taken_and_never_a_relative_one() {
        let dir = TempDir::new();
        let program = dir.write(&format!("b/{}", program_name("ffprobe")), b"");
        dir.write(&format!("c/{}", program_name("ffprobe")), b"");
        let folders = ["a", "b", "c"].map(|name| dir.path().join(name));

        assert_eq!(first_in(&folders, "ffprobe"), Some(program));
        assert_eq!(first_in(&folders, "ffmpeg"), None);
        assert_eq!(first_in(&folders[..1], "ffprobe"), None);
        assert!(searched_folders().iter().all(|folder| folder.is_absolute()));
    }

    #[test]
    fn only_the_end_of_endless_complaints_is_kept() {
        let complaints = Complaints::default();

        complaints.add(&vec![b'x'; 10_000]);
        complaints.add(b"\n the  reason\n");

        let text = complaints.text();
        assert!(text.len() <= MOST_ERROR_BYTES);
        assert!(text.ends_with("x the reason"), "{text}");
    }

    #[cfg(unix)]
    #[test]
    fn what_a_program_writes_and_complains_of_is_heard_apart() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TempDir::new();
        let program = dir.write("ffmpeg", b"#!/bin/sh\necho \"film $1\"\necho oh no >&2\n");
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();

        let mut started = Program::of("ffmpeg", Some(dir.path().to_path_buf()))
            .start(&["a.mkv".into()])
            .unwrap();
        let _process = Process::new(started.process.take());

        let mut output = String::new();
        started.output.read_to_string(&mut output).unwrap();
        assert_eq!(output, "film a.mkv\n");
        let waited = std::time::Instant::now();
        while started.complaints.text().is_empty() && waited.elapsed() < Duration::from_secs(20) {
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(started.complaints.text(), "oh no");
    }
}
