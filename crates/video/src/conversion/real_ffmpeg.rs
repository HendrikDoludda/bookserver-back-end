//! Conversions by the ffmpeg of this computer, which these tests need: run them by name, as
//! `docs/commands.md` says.

use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    time::Duration,
};

use super::{
    command::{Burned, Colours, ConvertedPicture, Job, PictureAs, SoundAs},
    encoders::Converter,
    fragments::Fragments,
    parts::{Parts, PART_MS},
};
use crate::{program::Program, scanner::ffprobe::Ffprobe};
use bookserver_core::test_support::TempDir;

const PATIENT: Duration = Duration::from_secs(60);

fn run(arguments: &[&str]) -> Vec<u8> {
    let arguments: Vec<OsString> = ["-v", "error", "-nostdin", "-y"]
        .iter()
        .chain(arguments)
        .map(OsString::from)
        .collect();
    Program::of("ffmpeg", None)
        .ask(&arguments, PATIENT, 1 << 30)
        .expect("ffmpeg runs")
}

/// A film of 20 s at 23.976 frames a second, with a keyframe each 2 s, sound and a subtitle; its
/// name's ending says in what.
fn film(dir: &TempDir, name: &str, more: &[&str]) -> PathBuf {
    let texts = dir.write("texts.srt", b"1\n00:00:13,000 --> 00:00:15,000\nHello\n");
    let path = dir.path().join(name);
    let mut arguments = vec![
        "-f",
        "lavfi",
        "-i",
        "testsrc2=size=640x360:rate=24000/1001:duration=20",
        "-f",
        "lavfi",
        "-i",
        "sine=duration=20",
        "-i",
        texts.to_str().unwrap(),
    ];
    arguments.extend(["-map", "0:v", "-map", "1:a", "-g", "48", "-c:a", "aac"]);
    // Else it has colours no graphics chip reads.
    arguments.extend(["-pix_fmt", "yuv420p"]);
    arguments.extend(more);
    arguments.push(path.to_str().unwrap());
    run(&arguments);
    path
}

fn converted(path: &Path, more: impl FnOnce(&mut ConvertedPicture)) -> Job {
    let converter = Converter::of(None);
    converter.try_out();
    let mut picture = ConvertedPicture {
        width: 320,
        height: 180,
        bitrate: 1_000_000,
        colours: Colours::Sdr,
        interlaced: false,
        burned: None,
        ability: converter.ability().expect("an encoder works"),
    };
    more(&mut picture);
    Job {
        path: path.to_path_buf(),
        picture: 0,
        picture_as: PictureAs::Converted(picture),
        sound: Some((
            1,
            SoundAs::Aac {
                channels: 2,
                bitrate: 128_000,
            },
        )),
        subtitles: Vec::new(),
    }
}

/// The head of what ffmpeg makes of `job` from `start_ms` on, and each fragment with its start.
fn output(job: &Job, start_ms: i64, gpu_reads: bool) -> (Vec<u8>, Vec<(i64, Vec<u8>)>) {
    let mut started = Program::of("ffmpeg", None)
        .start(&job.arguments(start_ms, gpu_reads))
        .unwrap();
    let mut fragments = Fragments::read(&mut started.output)
        .unwrap_or_else(|error| panic!("{error}: {}", started.complaints.text()));
    let mut made = Vec::new();
    while let Some(fragment) = fragments.next_fragment().unwrap() {
        let mut bytes = Vec::new();
        fragments.write(&fragment, &mut bytes).unwrap();
        made.push((fragment.start_ms, bytes));
    }
    (fragments.head().to_vec(), made)
}

/// One line for each of `entries` ffprobe finds in `stream`.
fn told(dir: &TempDir, stream: &[u8], entries: &str, which: &str) -> Vec<String> {
    let path = dir.write("stream.mp4", stream);
    let arguments = ["-v", "error", "-of", "csv=p=0", "-select_streams", which];
    let arguments: Vec<OsString> = arguments
        .iter()
        .chain(&["-show_entries", entries, path.to_str().unwrap()])
        .map(OsString::from)
        .collect();
    let answer = Program::of("ffprobe", None)
        .ask(&arguments, PATIENT, 1 << 30)
        .unwrap();
    String::from_utf8(answer)
        .unwrap()
        .lines()
        .map(|line| line.trim_end_matches(',').to_string())
        .collect()
}

/// The brightness, 0 to 255, of the top and the bottom half of the picture at `second`.
fn halves(dir: &TempDir, stream: &[u8], second: &str) -> (u8, u8) {
    let path = dir.write("stream.mp4", stream);
    let input = path.to_str().unwrap();
    let scale = "scale=w=1:h=2:flags=area,format=gray";
    let frame = run(&[
        "-i",
        input,
        "-ss",
        second,
        "-frames:v",
        "1",
        "-vf",
        scale,
        "-f",
        "rawvideo",
        "-",
    ]);
    (frame[0], frame[1])
}

#[test]
#[ignore = "needs ffmpeg"]
fn a_converted_picture_has_one_fragment_for_each_part_wherever_it_starts() {
    let dir = TempDir::new();
    let parts = Parts::even(20_000);
    for name in ["a.mkv", "a.mp4", "a.ts"] {
        let job = converted(&film(&dir, name, &[]), |_| {});
        for gpu_reads in [true, false] {
            // A jump in a recording lands between keyframes, where a graphics chip gives up; the
            // conversion is then started again without it.
            if gpu_reads && name == "a.ts" {
                continue;
            }
            for first in [0, 2] {
                let (_, fragments) = output(&job, parts.start_of(first).unwrap(), gpu_reads);

                let of: Vec<_> = fragments.iter().map(|one| parts.part_at(one.0)).collect();
                let expected: Vec<_> = (first..parts.count()).collect();
                assert_eq!(of, expected, "{name} {gpu_reads} {:?}", fragments[0].0);
            }
        }
    }
}

#[test]
#[ignore = "needs ffmpeg"]
fn two_runs_make_one_stream_without_a_gap() {
    let dir = TempDir::new();
    let job = converted(&film(&dir, "a.mkv", &[]), |_| {});

    let (head, first) = output(&job, 0, true);
    let (other_head, second) = output(&job, 2 * PART_MS, true);

    assert_eq!(head, other_head, "one head serves both");
    let joined: Vec<u8> = [&head, &first[0].1, &first[1].1, &second[0].1, &second[1].1]
        .into_iter()
        .flatten()
        .copied()
        .collect();
    let mut times: Vec<f64> = told(&dir, &joined, "packet=pts_time", "v")
        .iter()
        .map(|time| time.parse().unwrap())
        .collect();
    times.sort_by(f64::total_cmp);
    assert!(times.len() > 470, "{}", times.len());
    for pair in times.windows(2) {
        let between = pair[1] - pair[0];
        assert!((0.03..0.09).contains(&between), "{pair:?}");
    }
}

#[test]
#[ignore = "needs ffmpeg"]
fn a_copied_picture_is_cut_at_the_keyframes_found() {
    let dir = TempDir::new();
    for (name, more) in [
        ("a.mkv", &[][..]),
        ("a.mp4", &[]),
        ("a.avi", &["-c:v", "mpeg4"]),
        // A recording's clock starts anywhere.
        ("a.ts", &["-output_ts_offset", "1000"]),
    ] {
        let path = film(&dir, name, more);
        let keyframes = Ffprobe::of(None).keyframes(&path, 0, PART_MS, 20_000);
        let parts = Parts::at_keyframes(&keyframes.expect(name), 20_000);
        assert_eq!(parts.count(), 3, "{name}: {parts:?}");
        let job = Job {
            picture_as: PictureAs::Copied { hevc: false },
            ..converted(&path, |_| {})
        };

        for first in 0..parts.count() {
            let start = parts.start_of(first).unwrap();
            let (_, fragments) = output(&job, start, true);

            // It may start at a keyframe before the one asked for.
            let mut of: Vec<_> = fragments.iter().map(|one| parts.part_at(one.0)).collect();
            of.retain(|&part| part >= first);
            of.dedup();
            let starts = |one: &(i64, Vec<u8>)| (one.0 - start).abs() <= 50;
            assert!(fragments.iter().any(starts), "{name}: none at {start}");
            assert_eq!(of, (first..parts.count()).collect::<Vec<_>>(), "{name}");
        }
    }
}

#[test]
#[ignore = "needs ffmpeg"]
fn text_subtitles_are_in_the_stream_at_their_times() {
    let dir = TempDir::new();
    let path = film(&dir, "a.mkv", &["-map", "2:s", "-c:s", "ass"]);
    let job = Job {
        subtitles: vec![2],
        ..converted(&path, |_| {})
    };

    let (head, fragments) = output(&job, 2 * PART_MS, true);

    assert_eq!(fragments.len(), 2);
    let stream = [&head[..], &fragments[0].1, &fragments[1].1].concat();
    let texts = told(&dir, &stream, "packet=pts_time,duration_time,size", "s");
    // An empty one, 2 bytes long, stands for no text.
    let shown: Vec<_> = texts.iter().filter(|one| !one.ends_with(",2")).collect();
    assert_eq!(shown, ["13.000000,2.000000,7"], "{texts:?}");
}

#[test]
#[ignore = "needs ffmpeg"]
fn hdr_becomes_sdr_wherever_it_is_read() {
    let dir = TempDir::new();
    let hdr = "format=yuv420p10le,setparams=color_primaries=bt2020:color_trc=smpte2084:\
               colorspace=bt2020nc";
    let path = film(
        &dir,
        "a.mkv",
        &["-vf", hdr, "-c:v", "libx265", "-pix_fmt", "yuv420p10le"],
    );
    let job = converted(&path, |picture| picture.colours = Colours::Hdr);

    for gpu_reads in [true, false] {
        let (head, fragments) = output(&job, 0, gpu_reads);

        let stream = [&head[..], &fragments[0].1].concat();
        let facts = "stream=pix_fmt,color_space,color_transfer,color_primaries";
        let told = told(&dir, &stream, facts, "v");
        assert_eq!(told, ["yuv420p,bt709,bt709,bt709"], "{gpu_reads}");
    }
}

/// A Blu-ray's subtitle stream: a white box over the lower half of 640 by 360, from 7 s to 9 s.
fn picture_subtitle() -> Vec<u8> {
    let segment = |second: u32, kind: u8, content: &[u8]| {
        let mut made = b"PG".to_vec();
        made.extend((second * 90_000).to_be_bytes());
        made.extend([0; 4]);
        made.push(kind);
        made.extend((content.len() as u16).to_be_bytes());
        made.extend(content);
        made
    };
    let shown = |objects: &[u8]| {
        let mut content = vec![2, 0x80, 1, 0x68, 0x10, 0, 1, 0x80, 0, 0];
        content.push(u8::from(!objects.is_empty()));
        content.extend(objects);
        content
    };
    let window = [1, 0, 0, 0, 0, 180, 2, 0x80, 0, 180];
    let mut lines = Vec::new();
    for _ in 0..180 {
        // 640 pixels of colour 1, and the line's end.
        lines.extend([0, 0xc0 | 2, 0x80, 1, 0, 0]);
    }
    let mut object = vec![0, 0, 0, 0xc0];
    object.extend(&(lines.len() as u32 + 4).to_be_bytes()[1..]);
    object.extend([2, 0x80, 0, 180]);
    object.extend(lines);
    [
        segment(7, 0x16, &shown(&[0, 0, 0, 0, 0, 0, 0, 180])),
        segment(7, 0x17, &window),
        segment(7, 0x14, &[0, 0, 1, 235, 128, 128, 255]),
        segment(7, 0x15, &object),
        segment(7, 0x80, &[]),
        segment(9, 0x16, &shown(&[])),
        segment(9, 0x17, &window),
        segment(9, 0x80, &[]),
    ]
    .concat()
}

#[test]
#[ignore = "needs ffmpeg"]
fn a_picture_subtitle_is_drawn_into_the_picture_while_it_shows() {
    let dir = TempDir::new();
    let texts = dir.write("texts.sup", &picture_subtitle());
    let plain = film(&dir, "plain.mkv", &["-vf", "drawbox=color=black:t=fill"]);
    let path = dir.path().join("a.mkv");
    let [plain, texts, made] = [&plain, &texts, &path].map(|path| path.to_str().unwrap());
    // Else its first time would become 0.
    run(&[
        "-copyts", "-i", plain, "-i", texts, "-map", "0", "-map", "1", "-c", "copy", made,
    ]);
    let job = converted(&path, |picture| {
        picture.burned = Some(Burned {
            stream: 2,
            width: 640,
            height: 360,
        });
    });

    for gpu_reads in [true, false] {
        let (head, fragments) = output(&job, 0, gpu_reads);

        assert_eq!(
            fragments.len(),
            4,
            "the subtitle's end doesn't end the film"
        );
        let mut stream = head;
        fragments.iter().for_each(|one| stream.extend(&one.1));
        let (top, bottom) = halves(&dir, &stream, "8");
        assert!(top < 30 && bottom > 200, "{top} {bottom}");
        let (_, after) = halves(&dir, &stream, "11");
        assert!(after < 30, "{after}");
    }
}

#[test]
#[ignore = "needs ffmpeg"]
fn an_interlaced_picture_is_converted() {
    let dir = TempDir::new();
    let more = [
        "-vf",
        "interlace",
        "-flags",
        "+ilme+ildct",
        "-c:v",
        "mpeg2video",
    ];
    let path = film(&dir, "a.ts", &more);
    let job = converted(&path, |picture| picture.interlaced = true);

    assert_eq!(output(&job, 0, true).1.len(), 4);
}

#[test]
#[ignore = "needs ffmpeg"]
fn a_playlist_posing_as_a_film_is_not_converted() {
    let dir = TempDir::new();
    let film = film(&dir, "film.mkv", &[]);
    let posing = format!(
        "#EXTM3U\n#EXT-X-TARGETDURATION:20\n#EXTINF:20,\n{}\n#EXT-X-ENDLIST\n",
        film.display()
    );
    let job = converted(&dir.write("a.mkv", posing.as_bytes()), |_| {});

    let started = Program::of("ffmpeg", None).start(&job.arguments(0, false));

    assert!(Fragments::read(started.unwrap().output).is_err());
}
