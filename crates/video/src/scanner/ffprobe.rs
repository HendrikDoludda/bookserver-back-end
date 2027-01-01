//! What a video file holds, as ffprobe tells it: a program of ffmpeg's the admin installs, started
//! for each file. A video is a file anyone may have made, so it is told what it may open.

use std::{
    collections::HashMap,
    env,
    ffi::OsString,
    fmt,
    io::{self, Read},
    path::{Path, PathBuf},
    process::Stdio,
    sync::{mpsc, Arc},
    thread,
    time::Duration,
};

use serde::Deserialize;
use tracing::{info, warn};

use crate::{
    languages,
    video_models::{Chapter, Container, Hdr, Track, TrackKind, TrackSource},
};
use bookserver_core::{
    child_process::{self, Process},
    config::program_name,
    data_models::scan_model::ScanProblem,
    scanner::scan_jobs::STALL_LIMIT,
};

/// How long ffprobe may take for a file: it reads the start of it, which takes a slow share
/// seconds.
const LIMIT: Duration = Duration::from_secs(60);

// Otherwise the scan would be given up on for one file before its ffprobe is.
const _: () = assert!(LIMIT.as_secs() < STALL_LIMIT.as_secs());

/// Far above what a film with every track and chapter answers, some 100 KB.
const MAX_ANSWER: u64 = 8 * 1024 * 1024;

/// The formats ffprobe may take a file for, by ffmpeg's names. A playlist is none of them,
/// whatever its file is called: it could name any file or address to open.
const FORMATS: &str = "matroska,webm,mov,mp4,m4a,3gp,3g2,mj2,avi,mpegts";

const MOST_TRACKS: usize = 256;
const MOST_CHAPTERS: usize = 2_000;
const MOST_TEXT_CHARS: usize = 500;

/// Where a Mac keeps what Homebrew installs, which a server started from the Dock doesn't have on
/// its `PATH`.
const USUAL_FOLDERS: [&str; 2] = ["/opt/homebrew/bin", "/usr/local/bin"];

/// A started ffprobe: what it says, and its process.
struct Answering {
    answer: Box<dyn Read + Send>,
    process: Option<std::process::Child>,
}

type Start = dyn Fn(&[OsString]) -> io::Result<Answering> + Send + Sync;

/// How ffprobe is started. Its clones start the same.
#[derive(Clone)]
pub struct Ffprobe {
    start: Arc<Start>,
    limit: Duration,
}

/// What a video file holds.
#[derive(Debug, Clone, PartialEq)]
pub struct Probed {
    pub container: Container,
    pub duration_ms: Option<i64>,
    pub bitrate: Option<i64>,
    pub tracks: Vec<Track>,
    pub chapters: Vec<Chapter>,
}

/// Why ffprobe gave no answer.
#[derive(Debug)]
enum Failure {
    NotStarted(io::Error),
    Unheard(io::Error),
    TooSlow(Duration),
    TooLong,
}

impl fmt::Display for Failure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Failure::NotStarted(error) => write!(formatter, "can't be started: {error}"),
            Failure::Unheard(error) => write!(formatter, "can't be heard: {error}"),
            Failure::TooSlow(limit) => write!(formatter, "took over {limit:?} and was stopped"),
            Failure::TooLong => write!(formatter, "answered over {MAX_ANSWER} bytes"),
        }
    }
}

impl Ffprobe {
    /// The ffprobe in `folder`, the one the admin set, else the first on the `PATH` or in
    /// [`USUAL_FOLDERS`]; looked for each time, so one installed later is found.
    pub fn of(folder: Option<PathBuf>) -> Self {
        Ffprobe {
            start: Arc::new(move |arguments| {
                let program = match &folder {
                    Some(folder) => folder.join(program_name("ffprobe")),
                    None => first_in(&searched_folders()).ok_or(io::ErrorKind::NotFound)?,
                };
                started(&program, arguments)
            }),
            limit: LIMIT,
        }
    }

    /// The version of a working ffprobe, else why there is none.
    pub fn version(&self) -> Result<String, String> {
        let answer = self
            .run(&["-version".into()])
            .map_err(|failure| format!("ffprobe {failure}"))?;
        let answer = String::from_utf8_lossy(&answer);
        answer
            .strip_prefix("ffprobe version ")
            .and_then(|rest| rest.split_whitespace().next())
            .map(str::to_string)
            // One whose libraries are gone starts, and ends without a word.
            .ok_or_else(|| "ffprobe starts, but doesn't work".to_string())
    }

    /// Logs the ffprobe found, or that no video is scanned. It takes as long as ffprobe: for a
    /// thread of its own.
    pub fn try_out(&self) {
        match self.version() {
            Ok(version) => info!("ffprobe {version} found"),
            Err(reason) => warn!("Movies and shows aren't scanned: {reason}"),
        }
    }

    /// What the video at `path` holds. `VideoUnreadable`, logged, for a file that is no video, and
    /// for one ffprobe crashed on or took too long over.
    pub fn read(&self, path: &Path) -> Result<Probed, ScanProblem> {
        let answer = self.run(&arguments(path)).map_err(|failure| {
            warn!("ffprobe on {path:?} {failure}");
            match failure {
                Failure::NotStarted(_) => ScanProblem::FfprobeMissing,
                _ => ScanProblem::VideoUnreadable,
            }
        })?;
        parse(&answer).map_err(|reason| {
            warn!("{path:?} is no video ffprobe reads: {reason}");
            ScanProblem::VideoUnreadable
        })
    }

    /// Everything ffprobe says to `arguments`.
    fn run(&self, arguments: &[OsString]) -> Result<Vec<u8>, Failure> {
        let Answering { answer, process } = (self.start)(arguments).map_err(Failure::NotStarted)?;
        // Held to the end: whatever fails below, the process is stopped.
        let _process = Process::new(process);
        let (sender, heard) = mpsc::sync_channel(1);
        // A read of a pipe can't be given a time limit; waiting for this thread's word can.
        thread::Builder::new()
            .name("ffprobe".to_string())
            .spawn(move || {
                let mut said = Vec::new();
                let read = answer.take(MAX_ANSWER + 1).read_to_end(&mut said);
                let _ = sender.send(read.map(|_| said));
            })
            .map_err(Failure::Unheard)?;
        match heard.recv_timeout(self.limit) {
            Ok(Ok(said)) if said.len() as u64 > MAX_ANSWER => Err(Failure::TooLong),
            Ok(Ok(said)) => Ok(said),
            Ok(Err(error)) => Err(Failure::Unheard(error)),
            Err(_) => Err(Failure::TooSlow(self.limit)),
        }
    }
}

/// The folders ffprobe is looked for in, in order.
fn searched_folders() -> Vec<PathBuf> {
    let path = env::var_os("PATH").unwrap_or_default();
    env::split_paths(&path)
        // An empty or relative entry means the working directory, where anyone may have put one.
        .filter(|folder| folder.is_absolute())
        .chain(USUAL_FOLDERS.iter().map(PathBuf::from))
        .collect()
}

fn first_in(folders: &[PathBuf]) -> Option<PathBuf> {
    folders
        .iter()
        .map(|folder| folder.join(program_name("ffprobe")))
        .find(|program| program.is_file())
}

fn started(program: &Path, arguments: &[OsString]) -> io::Result<Answering> {
    let mut child = child_process::command(program)
        .args(arguments)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        // Unread, a full pipe would stop it; `-show_error` has it say what failed on its stdout.
        .stderr(Stdio::null())
        .spawn()?;
    let answer = child.stdout.take().ok_or(io::ErrorKind::BrokenPipe)?;
    Ok(Answering {
        answer: Box::new(answer),
        process: Some(child),
    })
}

/// What ffprobe is asked about the video at `path`.
fn arguments(path: &Path) -> Vec<OsString> {
    let mut arguments: Vec<OsString> = [
        "-v",
        "quiet",
        "-protocol_whitelist",
        "file",
        "-format_whitelist",
        FORMATS,
        // The name every version knows it by.
        "-of",
        "json",
        "-show_error",
        "-show_format",
        "-show_streams",
        "-show_chapters",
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

// === The answer ==============================================================

#[derive(Deserialize)]
struct Answer {
    error: Option<AnsweredError>,
    format: Option<AnsweredFormat>,
    #[serde(default)]
    streams: Vec<Stream>,
    #[serde(default)]
    chapters: Vec<AnsweredChapter>,
}

#[derive(Deserialize)]
struct AnsweredError {
    string: Option<String>,
}

#[derive(Deserialize)]
struct AnsweredFormat {
    format_name: String,
    duration: Option<String>,
    bit_rate: Option<String>,
}

#[derive(Deserialize)]
struct Stream {
    index: i64,
    codec_type: Option<String>,
    codec_name: Option<String>,
    profile: Option<String>,
    width: Option<i64>,
    height: Option<i64>,
    avg_frame_rate: Option<String>,
    field_order: Option<String>,
    color_transfer: Option<String>,
    channels: Option<i64>,
    #[serde(default)]
    disposition: Disposition,
    #[serde(default)]
    tags: HashMap<String, String>,
    #[serde(default)]
    side_data_list: Vec<SideData>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Disposition {
    default: u8,
    forced: u8,
    hearing_impaired: u8,
    attached_pic: u8,
}

#[derive(Deserialize)]
struct SideData {
    dv_profile: Option<i64>,
    dv_bl_signal_compatibility_id: Option<i64>,
}

#[derive(Deserialize)]
struct AnsweredChapter {
    start_time: Option<String>,
    #[serde(default)]
    tags: HashMap<String, String>,
}

/// What `answer`, ffprobe's JSON, says of a video; else why it is none.
fn parse(answer: &[u8]) -> Result<Probed, String> {
    let answer: Answer = serde_json::from_slice(answer)
        .map_err(|error| format!("its answer breaks off: {error}"))?;
    if let Some(error) = answer.error {
        return Err(error.string.unwrap_or_else(|| "an error".to_string()));
    }
    let format = answer.format.ok_or("it names no format")?;
    let container = container(&format.format_name)
        .ok_or_else(|| format!("its format is {}", format.format_name))?;
    let tracks: Vec<Track> = answer
        .streams
        .iter()
        .filter_map(track)
        .take(MOST_TRACKS)
        .collect();
    if !tracks.iter().any(|track| track.kind == TrackKind::Video) {
        return Err("it holds no picture".to_string());
    }
    let chapters = answer
        .chapters
        .iter()
        .filter_map(|chapter| {
            Some(Chapter {
                start_ms: millis(chapter.start_time.as_deref()?)?,
                title: tag(&chapter.tags, "title"),
            })
        })
        .take(MOST_CHAPTERS)
        .collect();
    Ok(Probed {
        container,
        duration_ms: format.duration.as_deref().and_then(millis),
        bitrate: format
            .bit_rate
            .and_then(|rate| rate.parse().ok())
            .filter(|&rate| rate > 0),
        tracks,
        chapters,
    })
}

/// The container ffmpeg's format `name` is, which may be several names joined by commas.
fn container(name: &str) -> Option<Container> {
    name.split(',').find_map(|name| match name {
        "matroska" | "webm" => Some(Container::Matroska),
        "mov" | "mp4" => Some(Container::Mp4),
        "avi" => Some(Container::Avi),
        "mpegts" => Some(Container::MpegTs),
        _ => None,
    })
}

/// The track `stream` is; `None` for a cover picture, a font, data, or a codec ffprobe can't name.
fn track(stream: &Stream) -> Option<Track> {
    let kind = match stream.codec_type.as_deref()? {
        "video" if stream.disposition.attached_pic == 0 => TrackKind::Video,
        "audio" => TrackKind::Audio,
        "subtitle" => TrackKind::Subtitle,
        _ => return None,
    };
    if stream.index < 0 {
        return None;
    }
    let mut track = Track::new(
        kind,
        TrackSource::Stream(stream.index),
        stream.codec_name.clone()?,
    );
    track.profile = stream.profile.as_deref().and_then(text);
    track.language = tag(&stream.tags, "language").and_then(|tag| languages::of_tag(&tag));
    track.title = tag(&stream.tags, "title");
    track.is_default = stream.disposition.default != 0;
    track.is_forced = stream.disposition.forced != 0;
    track.is_hearing_impaired = stream.disposition.hearing_impaired != 0;
    let positive = |number: Option<i64>| number.filter(|&number| number > 0);
    match kind {
        TrackKind::Video => {
            track.width = positive(stream.width);
            track.height = positive(stream.height);
            track.frame_rate = stream.avg_frame_rate.as_deref().and_then(ratio);
            track.interlaced = matches!(
                stream.field_order.as_deref(),
                Some("tt" | "bb" | "tb" | "bt")
            );
            let dolby_vision = stream
                .side_data_list
                .iter()
                .find(|data| data.dv_profile.is_some());
            track.dolby_vision_profile = dolby_vision.and_then(|data| data.dv_profile);
            track.dolby_vision_compatibility =
                dolby_vision.and_then(|data| data.dv_bl_signal_compatibility_id);
            track.hdr = match stream.color_transfer.as_deref() {
                // Without Dolby Vision, profile 5's picture shows in wrong colours: it is no HDR10.
                _ if track.dolby_vision_profile == Some(5) => None,
                Some("smpte2084") => Some(Hdr::Hdr10),
                Some("arib-std-b67") => Some(Hdr::Hlg),
                _ => None,
            };
        }
        TrackKind::Audio => track.channels = positive(stream.channels),
        TrackKind::Subtitle => {}
    }
    Some(track)
}

/// The tag `name` of `tags`, in any case: each container spells them its own way.
fn tag(tags: &HashMap<String, String>, name: &str) -> Option<String> {
    tags.iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .and_then(|(_, value)| text(value))
}

/// `raw` trimmed and cut to [`MOST_TEXT_CHARS`]; `None` for a blank one.
fn text(raw: &str) -> Option<String> {
    let text: String = raw.trim().chars().take(MOST_TEXT_CHARS).collect();
    (!text.is_empty()).then_some(text)
}

/// `seconds`, such as `5400.123000`, in milliseconds.
fn millis(seconds: &str) -> Option<i64> {
    let seconds: f64 = seconds.parse().ok()?;
    (seconds.is_finite() && seconds >= 0.0).then(|| (seconds * 1000.0).round() as i64)
}

/// The value of a ratio such as `24000/1001`; `None` for `0/0`, which stands for unknown.
fn ratio(ratio: &str) -> Option<f64> {
    let (above, below) = ratio.split_once('/')?;
    let value = above.parse::<f64>().ok()? / below.parse::<f64>().ok()?;
    (value.is_finite() && value > 0.0).then_some(value)
}

/// Stand-ins for ffprobe, for the scanner's tests: threads that answer as its process does.
#[cfg(test)]
pub(crate) mod stand_in {
    use std::io::Write;

    use super::*;

    /// An ffprobe that answers each file with `answer`, given its path, and is stopped after
    /// `limit`.
    pub(crate) fn answering(
        limit: Duration,
        answer: impl Fn(&Path) -> Vec<u8> + Send + Sync + 'static,
    ) -> Ffprobe {
        let answer = Arc::new(answer);
        Ffprobe {
            start: Arc::new(move |arguments| {
                let (said, mut says) = io::pipe()?;
                let asked = arguments.last().cloned().unwrap_or_default();
                let answer = Arc::clone(&answer);
                thread::spawn(move || {
                    let answer = match asked.to_string_lossy().strip_prefix("file:") {
                        Some(path) => answer(Path::new(path)),
                        None => b"ffprobe version 7.1 Copyright".to_vec(),
                    };
                    // The scan may have given up on it.
                    let _ = says.write_all(&answer);
                });
                Ok(Answering {
                    answer: Box::new(said),
                    process: None,
                })
            }),
            limit,
        }
    }

    /// No ffprobe at all.
    pub(crate) fn missing() -> Ffprobe {
        Ffprobe {
            start: Arc::new(|_| Err(io::ErrorKind::NotFound.into())),
            limit: LIMIT,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use serde_json::{json, Value};

    use super::{
        stand_in::{answering, missing},
        *,
    };
    use bookserver_core::test_support::{capture_logs, TempDir};

    /// Far longer than a stand-in takes to answer.
    const PATIENT: Duration = Duration::from_secs(20);

    fn answer_of(streams: Value) -> Value {
        json!({
            "streams": streams,
            "chapters": [],
            "format": {
                "filename": "file:/a.mkv",
                "format_name": "matroska,webm",
                "duration": "5400.123400",
                "bit_rate": "79000000"
            }
        })
    }

    fn picture(more: Value) -> Value {
        let mut stream = json!({
            "index": 0, "codec_type": "video", "codec_name": "hevc", "profile": "Main 10",
            "width": 3840, "height": 2160, "avg_frame_rate": "24000/1001",
            "disposition": { "default": 1, "forced": 0, "attached_pic": 0 }
        });
        stream
            .as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        stream
    }

    fn parsed(answer: &Value) -> Result<Probed, String> {
        parse(answer.to_string().as_bytes())
    }

    /// The picture's track of a file whose picture has `more`.
    fn picture_track(more: Value) -> Track {
        parsed(&answer_of(json!([picture(more)])))
            .unwrap()
            .tracks
            .remove(0)
    }

    #[test]
    fn a_film_is_read_with_its_tracks_and_chapters() {
        let mut answer = answer_of(json!([
            picture(json!({})),
            {
                "index": 1, "codec_type": "audio", "codec_name": "truehd", "channels": 8,
                "disposition": { "default": 1 },
                "tags": { "language": "eng", "title": " Atmos " }
            },
            {
                "index": 2, "codec_type": "subtitle", "codec_name": "hdmv_pgs_subtitle",
                "disposition": { "default": 0, "forced": 1, "hearing_impaired": 1 },
                "tags": { "LANGUAGE": "ger" }
            },
            {
                "index": 3, "codec_type": "video", "codec_name": "mjpeg",
                "disposition": { "attached_pic": 1 }
            },
            { "index": 4, "codec_type": "attachment", "codec_name": "ttf" },
            { "index": 5, "codec_type": "audio" }
        ]));
        answer["chapters"] = json!([
            { "id": 1, "start_time": "0.000000", "tags": { "title": "Opening" } },
            { "id": 2, "start_time": "61.5004" }
        ]);

        let probed = parsed(&answer).unwrap();

        assert_eq!(probed.container, Container::Matroska);
        assert_eq!(probed.duration_ms, Some(5_400_123));
        assert_eq!(probed.bitrate, Some(79_000_000));
        let film = Track {
            profile: Some("Main 10".to_string()),
            width: Some(3840),
            height: Some(2160),
            frame_rate: Some(24_000.0 / 1_001.0),
            is_default: true,
            ..Track::new(TrackKind::Video, TrackSource::Stream(0), "hevc".to_string())
        };
        let sound = Track {
            language: Some("en".to_string()),
            title: Some("Atmos".to_string()),
            channels: Some(8),
            is_default: true,
            ..Track::new(
                TrackKind::Audio,
                TrackSource::Stream(1),
                "truehd".to_string(),
            )
        };
        let subtitle = Track {
            language: Some("de".to_string()),
            is_forced: true,
            is_hearing_impaired: true,
            ..Track::new(
                TrackKind::Subtitle,
                TrackSource::Stream(2),
                "hdmv_pgs_subtitle".to_string(),
            )
        };
        assert_eq!(
            probed.tracks,
            [film, sound, subtitle],
            "no cover, font or unknown codec"
        );
        let chapter = |start_ms, title: Option<&str>| Chapter {
            start_ms,
            title: title.map(str::to_string),
        };
        assert_eq!(
            probed.chapters,
            [chapter(0, Some("Opening")), chapter(61_500, None)]
        );
    }

    #[test]
    fn hdr_is_read_from_the_pictures_transfer_and_dolby_vision_from_its_record() {
        let dolby_vision = |profile: i64, compatibility: i64, transfer: &str| {
            picture_track(json!({
                "color_transfer": transfer,
                "side_data_list": [
                    { "side_data_type": "Mastering display metadata" },
                    {
                        "side_data_type": "DOVI configuration record",
                        "dv_profile": profile,
                        "dv_bl_signal_compatibility_id": compatibility
                    }
                ]
            }))
        };
        let looks = |track: Track| {
            (
                track.hdr,
                track.dolby_vision_profile,
                track.dolby_vision_compatibility,
            )
        };

        let plain = |transfer: &str| looks(picture_track(json!({ "color_transfer": transfer })));
        assert_eq!(plain("smpte2084"), (Some(Hdr::Hdr10), None, None));
        assert_eq!(plain("arib-std-b67"), (Some(Hdr::Hlg), None, None));
        assert_eq!(plain("bt709"), (None, None, None));
        assert_eq!(looks(picture_track(json!({}))), (None, None, None));
        assert_eq!(
            looks(dolby_vision(8, 1, "smpte2084")),
            (Some(Hdr::Hdr10), Some(8), Some(1))
        );
        assert_eq!(
            looks(dolby_vision(8, 4, "arib-std-b67")),
            (Some(Hdr::Hlg), Some(8), Some(4))
        );
        assert_eq!(
            looks(dolby_vision(5, 0, "smpte2084")),
            (None, Some(5), Some(0)),
            "profile 5 is no HDR10 to a device without Dolby Vision"
        );
    }

    #[test]
    fn an_interlaced_picture_is_told_by_its_field_order() {
        for (order, interlaced) in [("progressive", false), ("tt", true), ("bt", true)] {
            let track = picture_track(json!({ "field_order": order }));
            assert_eq!(track.interlaced, interlaced, "{order}");
        }
    }

    #[test]
    fn numbers_that_make_no_sense_are_left_out() {
        let mut answer = answer_of(json!([picture(
            json!({ "width": 0, "height": -1, "avg_frame_rate": "0/0" })
        )]));
        answer["format"]["duration"] = json!("nan");
        answer["format"]["bit_rate"] = json!("-5");
        answer["chapters"] = json!([{ "start_time": "-1.0" }, { "start_time": "x" }, {}]);

        let probed = parsed(&answer).unwrap();

        let track = &probed.tracks[0];
        assert_eq!(
            (track.width, track.height, track.frame_rate),
            (None, None, None)
        );
        assert_eq!((probed.duration_ms, probed.bitrate), (None, None));
        assert!(probed.chapters.is_empty());
    }

    #[test]
    fn a_file_with_endless_tracks_chapters_and_names_is_cut() {
        let mut streams = vec![picture(json!({ "tags": { "title": "x".repeat(5_000) } }))];
        for index in 1..400 {
            streams.push(json!({ "index": index, "codec_type": "audio", "codec_name": "aac" }));
        }
        let mut answer = answer_of(json!(streams));
        answer["chapters"] = (0..3_000)
            .map(|second| json!({ "start_time": second.to_string() }))
            .collect();

        let probed = parsed(&answer).unwrap();

        assert_eq!(probed.tracks.len(), MOST_TRACKS);
        assert_eq!(probed.chapters.len(), MOST_CHAPTERS);
        let title = probed.tracks[0].title.as_ref().unwrap();
        assert_eq!(title.chars().count(), MOST_TEXT_CHARS);
    }

    #[test]
    fn each_container_is_told_from_ffmpegs_name_for_it() {
        for (name, expected) in [
            ("matroska,webm", Some(Container::Matroska)),
            ("mov,mp4,m4a,3gp,3g2,mj2", Some(Container::Mp4)),
            ("avi", Some(Container::Avi)),
            ("mpegts", Some(Container::MpegTs)),
            ("hls", None),
            ("concat", None),
            ("", None),
        ] {
            assert_eq!(container(name), expected, "{name}");
        }
    }

    #[test]
    fn what_is_no_video_says_why() {
        let error = json!({ "error": { "code": -1094995529, "string": "Invalid data found" } });
        assert_eq!(parsed(&error).unwrap_err(), "Invalid data found");

        let mut playlist = answer_of(json!([picture(json!({}))]));
        playlist["format"]["format_name"] = json!("hls");
        assert_eq!(parsed(&playlist).unwrap_err(), "its format is hls");

        let song = answer_of(json!([
            { "index": 0, "codec_type": "audio", "codec_name": "aac" },
            {
                "index": 1, "codec_type": "video", "codec_name": "png",
                "disposition": { "attached_pic": 1 }
            }
        ]));
        assert_eq!(parsed(&song).unwrap_err(), "it holds no picture");

        for broken in ["", "{", "[]", "{}", "ffprobe crashed"] {
            assert!(parse(broken.as_bytes()).is_err(), "{broken:?}");
        }
    }

    #[test]
    fn a_video_is_asked_about_with_limits_before_its_path_and_the_path_as_one_argument() {
        let path = Path::new("/films/-i http:evil %d.mkv");

        let arguments = arguments(path);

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
    fn a_video_is_read_through_ffprobe() {
        let ffprobe = answering(PATIENT, |path| {
            assert_eq!(path, Path::new("/a.mkv"));
            answer_of(json!([picture(json!({}))])).to_string().into()
        });

        assert_eq!(ffprobe.version().as_deref(), Ok("7.1"));
        let probed = ffprobe.read(Path::new("/a.mkv")).unwrap();
        assert_eq!(probed.tracks.len(), 1);
    }

    #[test]
    fn an_ffprobe_that_hangs_is_given_up_on_and_costs_its_video_alone() {
        let limit = Duration::from_millis(200);
        let ffprobe = answering(limit, |path| {
            if path == Path::new("/stuck.mkv") {
                thread::sleep(Duration::from_secs(10));
            }
            answer_of(json!([picture(json!({}))])).to_string().into()
        });
        let started = Instant::now();

        let mut read = None;
        let logs = capture_logs(|| read = Some(ffprobe.read(Path::new("/stuck.mkv"))));

        assert_eq!(read.unwrap(), Err(ScanProblem::VideoUnreadable));
        assert!(started.elapsed() < Duration::from_secs(5));
        assert!(
            logs.contains("stuck.mkv") && logs.contains("stopped"),
            "{logs}"
        );
    }

    #[test]
    fn an_answer_without_an_end_is_not_kept_in_memory() {
        let ffprobe = answering(PATIENT, |_| vec![b' '; MAX_ANSWER as usize + 4096]);

        let mut read = None;
        let logs = capture_logs(|| read = Some(ffprobe.read(Path::new("/a.mkv"))));

        assert_eq!(read.unwrap(), Err(ScanProblem::VideoUnreadable));
        assert!(logs.contains("answered over"), "{logs}");
    }

    #[test]
    fn a_missing_ffprobe_is_told_from_an_unreadable_video() {
        assert!(missing().version().is_err());
        assert_eq!(
            missing().read(Path::new("/a.mkv")),
            Err(ScanProblem::FfprobeMissing)
        );
        let logs = capture_logs(|| missing().try_out());
        assert!(logs.contains("Movies and shows aren't scanned"), "{logs}");
    }

    #[test]
    fn a_set_folder_is_the_only_one_ffprobe_is_taken_from() {
        let dir = TempDir::new();

        // No program lies there, though one may well be on this computer's `PATH`.
        let read = Ffprobe::of(Some(dir.path().to_path_buf())).read(Path::new("/a.mkv"));

        assert_eq!(read, Err(ScanProblem::FfprobeMissing));
    }

    #[test]
    fn the_first_folder_that_holds_ffprobe_is_taken_and_never_a_relative_one() {
        let dir = TempDir::new();
        let program = dir.write(&format!("b/{}", program_name("ffprobe")), b"");
        dir.write(&format!("c/{}", program_name("ffprobe")), b"");
        let folders = ["a", "b", "c"].map(|name| dir.path().join(name));

        assert_eq!(first_in(&folders), Some(program));
        assert_eq!(first_in(&folders[..1]), None);
        assert!(searched_folders().iter().all(|folder| folder.is_absolute()));
    }

    // Like an ffprobe whose libraries an update removed.
    #[cfg(unix)]
    #[test]
    fn an_ffprobe_that_starts_but_ends_without_a_word_does_not_work() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TempDir::new();
        let program = dir.write("ffprobe", b"#!/bin/sh\nexit 134\n");
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let ffprobe = Ffprobe::of(Some(dir.path().to_path_buf()));

        assert_eq!(
            ffprobe.version().unwrap_err(),
            "ffprobe starts, but doesn't work"
        );
    }
}

/// With the ffmpeg and the ffprobe of this computer, which these tests need: run them by name, as
/// `docs/commands.md` says.
#[cfg(test)]
mod real_ffprobe {
    use std::{net::TcpListener, process::Command};

    use super::*;
    use bookserver_core::test_support::TempDir;

    /// A film of one second with a picture, sound, a subtitle and a chapter, at `name` in `dir`.
    fn film(dir: &TempDir, name: &str, more: &[&str]) -> PathBuf {
        let texts = dir.write("texts.srt", b"1\n00:00:00,000 --> 00:00:01,000\nHello\n");
        let chapters = dir.write(
            "chapters.txt",
            b";FFMETADATA1\n[CHAPTER]\nTIMEBASE=1/1000\nSTART=0\nEND=1000\ntitle=Opening\n",
        );
        let path = dir.path().join(name);
        let mut output = OsString::from("file:");
        output.push(&path);
        let ffprobe = first_in(&searched_folders()).expect("ffprobe is installed");
        let made = Command::new(ffprobe.with_file_name(program_name("ffmpeg")))
            .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
            .arg("testsrc=size=64x48:rate=25:duration=1")
            .args(["-f", "lavfi", "-i", "anullsrc=r=8000:cl=mono", "-i"])
            .arg(&texts)
            .arg("-i")
            .arg(&chapters)
            .args(["-map", "0:v", "-map", "1:a", "-map_metadata", "3"])
            .args([
                "-c:v",
                "mpeg4",
                "-c:a",
                "aac",
                "-metadata:s:a:0",
                "language=ger",
            ])
            .args(["-t", "1"])
            .args(more)
            .arg(output)
            .output()
            .expect("ffmpeg starts");
        let error = String::from_utf8_lossy(&made.stderr);
        assert!(made.status.success(), "{name}: {error}");
        path
    }

    #[test]
    #[ignore = "needs ffmpeg"]
    fn a_film_in_each_container_is_read() {
        let dir = TempDir::new();
        let ffprobe = Ffprobe::of(None);
        ffprobe.version().expect("ffprobe works");

        for (name, container) in [
            ("a.mkv", Container::Matroska),
            ("a.mp4", Container::Mp4),
            ("a.mov", Container::Mp4),
            ("a.avi", Container::Avi),
            ("a.ts", Container::MpegTs),
        ] {
            let probed = ffprobe.read(&film(&dir, name, &[])).expect(name);

            assert_eq!(probed.container, container, "{name}");
            let length = probed.duration_ms.expect(name);
            assert!((900..=1_200).contains(&length), "{name}: {length} ms");
            let picture = &probed.tracks[0];
            assert_eq!(
                (picture.width, picture.height),
                (Some(64), Some(48)),
                "{name}"
            );
            assert_eq!(probed.tracks[1].codec, "aac", "{name}");
        }
    }

    #[test]
    #[ignore = "needs ffmpeg"]
    fn languages_chapters_and_subtitles_are_read() {
        let dir = TempDir::new();
        let more = ["-map", "2:s", "-c:s", "srt", "-disposition:s:0", "forced"];

        let probed = Ffprobe::of(None).read(&film(&dir, "a.mkv", &more)).unwrap();

        let [picture, sound, subtitle] = probed.tracks.as_slice() else {
            panic!("{:?}", probed.tracks);
        };
        assert_eq!((picture.frame_rate, picture.hdr), (Some(25.0), None));
        assert_eq!(sound.language.as_deref(), Some("de"));
        assert_eq!(
            (subtitle.codec.as_str(), subtitle.is_forced),
            ("subrip", true)
        );
        let opening = Chapter {
            start_ms: 0,
            title: Some("Opening".to_string()),
        };
        assert_eq!(probed.chapters, [opening]);
    }

    #[test]
    #[ignore = "needs ffmpeg"]
    fn each_kind_of_hdr_is_read() {
        let dir = TempDir::new();
        for (transfer, hdr) in [("smpte2084", Hdr::Hdr10), ("arib-std-b67", Hdr::Hlg)] {
            // Set on the frames: ffmpeg 9 ignores `-color_trc` where they say otherwise.
            let marked = format!("setparams=color_trc={transfer}");
            let film = film(&dir, "a.mkv", &["-vf", &marked, "-c:v", "ffv1"]);

            let probed = Ffprobe::of(None).read(&film).unwrap();

            assert_eq!(probed.tracks[0].hdr, Some(hdr), "{transfer}");
        }
    }

    #[test]
    #[ignore = "needs ffmpeg"]
    fn a_name_is_never_an_option_an_address_or_a_pattern() {
        let dir = TempDir::new();
        let mut names = vec!["-i.mkv", "%d.mkv", "a b'c&d.mkv", "ä.mkv"];
        if cfg!(not(windows)) {
            names.extend(["a:b.mkv", "http:a.mkv", "a\"b|c?.mkv"]);
        }
        for name in names {
            let probed = Ffprobe::of(None).read(&film(&dir, name, &[]));
            assert!(probed.is_ok(), "{name}");
        }
    }

    // As the core stores every directory: on Windows such a path starts with `\\?\`.
    #[test]
    #[ignore = "needs ffmpeg"]
    fn a_canonical_path_is_read() {
        let dir = TempDir::new();
        let path = std::fs::canonicalize(film(&dir, "a.mkv", &[])).unwrap();

        assert!(Ffprobe::of(None).read(&path).is_ok());
    }

    #[test]
    #[ignore = "needs ffmpeg"]
    fn a_playlist_posing_as_a_video_opens_nothing() {
        let dir = TempDir::new();
        let film = film(&dir, "a.mkv", &[]);
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        server.set_nonblocking(true).unwrap();
        let address = format!("http://{}/a.ts", server.local_addr().unwrap());
        let film = film.to_string_lossy();
        let hls = |of: &str| {
            format!("#EXTM3U\n#EXT-X-TARGETDURATION:1\n#EXTINF:1,\n{of}\n#EXT-X-ENDLIST\n")
        };

        for (name, posing) in [
            ("address.mkv", hls(&address)),
            ("address.ts", hls(&address)),
            ("film.mp4", hls(&film)),
            (
                "joined.mkv",
                format!("ffconcat version 1.0\nfile '{film}'\n"),
            ),
            ("noise.mkv", "no video".repeat(1_000)),
            ("empty.mkv", String::new()),
        ] {
            let path = dir.write(name, posing.as_bytes());
            let read = Ffprobe::of(None).read(&path);
            assert_eq!(read, Err(ScanProblem::VideoUnreadable), "{name}");
        }
        let error = server.accept().expect_err("no one came");
        assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
    }
}
