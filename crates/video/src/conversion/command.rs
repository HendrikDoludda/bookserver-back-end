//! The arguments ffmpeg converts a video with.

use std::{ffi::OsString, path::PathBuf};

use super::{
    encoders::{Ability, ToneMapper, DOLBY_VISION_FILTER},
    parts::PART_MS,
};
use crate::program;

/// What is made of a video, from any place in it.
#[derive(Debug, Clone, PartialEq)]
pub struct Job {
    pub path: PathBuf,
    /// The picture's number among the file's streams, as every number here.
    pub picture: i64,
    pub picture_as: PictureAs,
    pub sound: Option<(i64, SoundAs)>,
    /// The text subtitles sent along, in the order the player counts them in.
    pub subtitles: Vec<i64>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum PictureAs {
    /// As it is; `hevc` for one in HEVC, which MP4 knows by two names.
    Copied {
        hevc: bool,
    },
    Converted(ConvertedPicture),
}

#[derive(Debug, Clone, PartialEq)]
pub struct ConvertedPicture {
    pub width: i64,
    pub height: i64,
    /// Bits a second.
    pub bitrate: i64,
    pub colours: Colours,
    pub interlaced: bool,
    /// The picture subtitle drawn into it.
    pub burned: Option<Burned>,
    pub ability: Ability,
}

/// A picture subtitle, and the size of the picture it was made for.
#[derive(Debug, Clone, PartialEq)]
pub struct Burned {
    pub stream: i64,
    pub width: i64,
    pub height: i64,
}

/// The colours of a picture as it lies in the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Colours {
    Sdr,
    Hdr,
    /// Right only as Dolby Vision describes them.
    DolbyVision,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SoundAs {
    Copied,
    Aac { channels: i64, bitrate: i64 },
}

impl Job {
    /// The arguments that convert from `start_ms` on, written to ffmpeg's stdout as a fragmented
    /// MP4. A copied picture may start at a keyframe before it. `gpu_reads` has the graphics chip decode the picture too, which not every chip can for
    /// every film.
    pub fn arguments(&self, start_ms: i64, gpu_reads: bool) -> Vec<OsString> {
        let mut arguments = Arguments::default();
        arguments.add(["-hide_banner", "-loglevel", "error", "-nostdin"]);
        let mut filter = None;
        if let PictureAs::Converted(picture) = &self.picture_as {
            let on_gpu = gpu_reads.then(|| picture.filter_on_gpu()).flatten();
            if let Some((device, format)) = picture.ability.encoder.device() {
                arguments.add(["-init_hw_device", &format!("{device}=gpu")]);
                arguments.add(["-filter_hw_device", "gpu"]);
                if gpu_reads {
                    arguments.add(["-hwaccel", device]);
                }
                if on_gpu.is_some() {
                    arguments.add(["-hwaccel_output_format", format]);
                }
            }
            filter = Some(match on_gpu {
                Some(filter) => format!("[0:{}]{filter}[picture]", self.picture),
                None => picture.filter_in_memory(self.picture),
            });
        }
        // Each run's times are the film's own, whatever place it starts at, and count from 0 even
        // in a file whose clock doesn't.
        arguments.add(["-copyts", "-start_at_zero"]);
        if start_ms > 0 {
            let mut start_ms = start_ms;
            if let PictureAs::Copied { .. } = self.picture_as {
                // Times in a file are rounded: asked for exactly, a keyframe may be missed by a
                // thousandth.
                start_ms += 10;
                // Else the sound starts there, later than the picture, and ffmpeg cuts no fragment
                // before it has both.
                arguments.add(["-noaccurate_seek"]);
            }
            let seconds = format!("{}.{:03}", start_ms / 1000, start_ms % 1000);
            arguments.add(["-ss", &seconds]);
        }
        arguments.0.extend(program::input(&self.path));

        // The picture first: its keyframes cut the fragments (`fragments.rs`).
        match (&self.picture_as, &filter) {
            (PictureAs::Converted(picture), Some(filter)) => {
                arguments.add(["-filter_complex", filter, "-map", "[picture]"]);
                arguments.add(picture.ability.encoder.arguments().iter().copied());
                let rate = picture.bitrate.to_string();
                arguments.add(["-b:v", &rate, "-maxrate", &rate]);
                arguments.add(["-bufsize", &(picture.bitrate * 2).to_string()]);
                let keyframes = format!("expr:gte(t,n_forced*{})", PART_MS / 1000);
                arguments.add(["-g", "100000", "-force_key_frames", &keyframes]);
            }
            _ => {
                arguments.add(["-map", &format!("0:{}", self.picture), "-c:v", "copy"]);
                if let PictureAs::Copied { hevc: true } = self.picture_as {
                    arguments.add(["-tag:v", "hvc1"]);
                }
            }
        }
        if let Some((stream, sound_as)) = self.sound {
            arguments.add(["-map", &format!("0:{stream}")]);
            match sound_as {
                SoundAs::Copied => arguments.add(["-c:a", "copy"]),
                SoundAs::Aac { channels, bitrate } => {
                    arguments.add(["-c:a", "aac", "-ac", &channels.to_string()]);
                    arguments.add(["-b:a", &bitrate.to_string()]);
                }
            }
        }
        for stream in &self.subtitles {
            arguments.add(["-map", &format!("0:{stream}")]);
        }
        if !self.subtitles.is_empty() {
            arguments.add(["-c:s", "mov_text"]);
        }
        // Chapters would become a track of their own, and tags are the app's from elsewhere.
        arguments.add(["-map_chapters", "-1", "-map_metadata", "-1"]);
        // Older versions call some sound in MP4 experimental.
        arguments.add(["-strict", "-2", "-max_muxing_queue_size", "4096"]);
        // Without `delay_moov`, `frag_discont` leaves the times counting from the run's start.
        arguments.add([
            "-f",
            "mp4",
            "-movflags",
            "frag_keyframe+delay_moov+default_base_moof+frag_discont+skip_trailer",
            "pipe:1",
        ]);
        arguments.0
    }
}

impl ConvertedPicture {
    /// The filter for frames that stay on the graphics chip; `None` for what it can't do.
    fn filter_on_gpu(&self) -> Option<String> {
        if self.interlaced || self.burned.is_some() {
            return None;
        }
        let tone_mapper = match self.colours {
            Colours::Sdr => None,
            Colours::Hdr => Some(self.ability.tone_mapper?),
            Colours::DolbyVision => return None,
        };
        self.ability
            .encoder
            .filter_on_gpu(self.width, self.height, tone_mapper)
    }

    /// The filter for frames in the computer's memory, from the stream `picture`.
    fn filter_in_memory(&self, picture: i64) -> String {
        let mut filter = String::new();
        let mut frames = format!("[0:{picture}]");
        if self.interlaced {
            filter.push_str(&format!("{frames}bwdif=mode=send_frame[whole];"));
            frames = "[whole]".to_string();
        }
        if let Some(burned) = &self.burned {
            filter.push_str(&format!(
                "[0:{}]scale=w={}:h={}[subtitle];\
                 {frames}[subtitle]overlay=format=auto:eof_action=pass[drawn];",
                burned.stream, burned.width, burned.height
            ));
            frames = "[drawn]".to_string();
        }
        let size = format!(
            "scale=w={}:h={}:force_original_aspect_ratio=decrease:force_divisible_by=2",
            self.width, self.height
        );
        let encoder = self.ability.encoder;
        let taken_in = encoder.taken_in();
        let on_chip = encoder.filter_on_gpu(self.width, self.height, Some(ToneMapper::Gpu));
        let steps = match (self.colours, self.ability.tone_mapper, on_chip) {
            (Colours::Hdr, Some(ToneMapper::Gpu), Some(on_chip)) => {
                format!("format=p010le,hwupload,{on_chip}")
            }
            (Colours::Hdr, Some(mapper), _) => {
                format!("{size},{},{taken_in}", mapper.filter().unwrap_or("null"))
            }
            // It reads the colours' description beside the picture, which nothing may touch before.
            (Colours::DolbyVision, ..) => format!("{DOLBY_VISION_FILTER},{size},{taken_in}"),
            _ => format!("{size},{taken_in}"),
        };
        filter.push_str(&frames);
        filter.push_str(&steps);
        filter.push_str("[picture]");
        filter
    }
}

#[derive(Default)]
struct Arguments(Vec<OsString>);

impl Arguments {
    fn add<'a>(&mut self, arguments: impl IntoIterator<Item = &'a str>) {
        self.0.extend(arguments.into_iter().map(OsString::from));
    }
}

#[cfg(test)]
mod tests {
    use super::{super::encoders::Encoder, *};

    fn able(encoder: Encoder, tone_mapper: Option<ToneMapper>) -> Ability {
        Ability {
            encoder,
            tone_mapper,
            dolby_vision: true,
        }
    }

    fn converted(ability: Ability) -> ConvertedPicture {
        ConvertedPicture {
            width: 1920,
            height: 1080,
            bitrate: 8_000_000,
            colours: Colours::Sdr,
            interlaced: false,
            burned: None,
            ability,
        }
    }

    fn job(picture_as: PictureAs) -> Job {
        Job {
            path: "/films/a.mkv".into(),
            picture: 0,
            picture_as,
            sound: Some((
                2,
                SoundAs::Aac {
                    channels: 6,
                    bitrate: 384_000,
                },
            )),
            subtitles: vec![4, 5],
        }
    }

    fn text(arguments: &[OsString]) -> String {
        let arguments: Vec<_> = arguments.iter().map(|one| one.to_string_lossy()).collect();
        arguments.join(" ")
    }

    #[test]
    fn a_copied_picture_keeps_its_codec_and_starts_at_its_keyframe() {
        let asked = text(&job(PictureAs::Copied { hevc: true }).arguments(6_006, true));

        assert!(asked.contains("-map 0:0 -c:v copy -tag:v hvc1"), "{asked}");
        assert!(asked.contains("-noaccurate_seek -ss 6.016 "), "{asked}");
        assert!(asked.contains("-map 0:2 -c:a aac -ac 6 -b:a 384000"));
        assert!(asked.contains("-map 0:4 -map 0:5 -c:s mov_text"));
        assert!(!asked.contains("hwaccel") && !asked.contains("filter"));
    }

    #[test]
    fn a_video_is_opened_within_the_limits_every_program_gets() {
        let arguments = job(PictureAs::Copied { hevc: false }).arguments(0, true);

        let input = program::input(&PathBuf::from("/films/a.mkv"));
        assert!(arguments.windows(input.len()).any(|some| some == input));
        assert!(!text(&arguments).contains("-ss"), "it starts at the start");
        assert_eq!(arguments.last().unwrap(), "pipe:1", "it writes no file");
    }

    #[test]
    fn a_picture_stays_on_the_chip_unless_the_chip_may_not_read() {
        let picture = converted(able(Encoder::VideoToolbox, Some(ToneMapper::Swscale)));
        let job = job(PictureAs::Converted(picture));

        let (on_gpu, in_memory) = (
            text(&job.arguments(0, true)),
            text(&job.arguments(0, false)),
        );

        assert!(on_gpu.contains("-hwaccel_output_format videotoolbox_vld"));
        assert!(on_gpu.contains("[0:0]scale_vt=w=1920:h=1080[picture]"));
        assert!(!in_memory.contains("-hwaccel"), "{in_memory}");
        assert!(in_memory.contains("[0:0]scale=w=1920:h=1080:"));
        for asked in [on_gpu, in_memory] {
            assert!(asked.contains("-c:v h264_videotoolbox"), "{asked}");
            assert!(asked.contains("-maxrate 8000000 -bufsize 16000000"));
            assert!(asked.contains("-force_key_frames expr:gte(t,n_forced*6)"));
        }
    }

    #[test]
    fn what_the_chip_can_not_do_is_done_in_memory() {
        let picture = ConvertedPicture {
            interlaced: true,
            burned: Some(Burned {
                stream: 3,
                width: 720,
                height: 576,
            }),
            ..converted(able(Encoder::QuickSync, None))
        };

        let asked = text(&job(PictureAs::Converted(picture)).arguments(0, true));

        assert!(asked.contains("-hwaccel qsv") && !asked.contains("-hwaccel_output_format"));
        assert!(
            asked.contains(
                "[0:0]bwdif=mode=send_frame[whole];[0:3]scale=w=720:h=576[subtitle];\
                 [whole][subtitle]overlay=format=auto:eof_action=pass[drawn];\
                 [drawn]scale=w=1920:h=1080:"
            ),
            "{asked}"
        );
    }

    #[test]
    fn every_encoder_maps_hdr_wherever_the_frames_lie() {
        for (encoder, mapper, on_gpu, in_memory) in [
            (
                Encoder::VideoToolbox,
                ToneMapper::Swscale,
                "hwdownload",
                "intent=perceptual",
            ),
            (
                Encoder::VideoToolbox,
                ToneMapper::Gpu,
                "color_transfer=bt709",
                "color_transfer=bt709",
            ),
            (
                Encoder::Nvenc,
                ToneMapper::Zscale,
                "hwdownload",
                "tonemap=hable",
            ),
            (
                Encoder::QuickSync,
                ToneMapper::Gpu,
                "tonemap=1",
                "hwupload,vpp_qsv",
            ),
            (
                Encoder::Vaapi,
                ToneMapper::Gpu,
                "tonemap_vaapi",
                "hwupload,tonemap_vaapi",
            ),
            (
                Encoder::Vaapi,
                ToneMapper::Zscale,
                "nv12,hwupload",
                "nv12,hwupload",
            ),
            (
                Encoder::Software,
                ToneMapper::Zscale,
                "tonemap=hable",
                "tonemap=hable",
            ),
        ] {
            let picture = ConvertedPicture {
                colours: Colours::Hdr,
                ..converted(able(encoder, Some(mapper)))
            };
            let job = job(PictureAs::Converted(picture));
            for (gpu_reads, expected) in [(true, on_gpu), (false, in_memory)] {
                let asked = text(&job.arguments(0, gpu_reads));
                assert!(asked.contains(expected), "{encoder:?} {mapper:?}: {asked}");
            }
        }
    }

    #[test]
    fn dolby_visions_own_colours_are_read_before_anything_changes_the_picture() {
        let picture = ConvertedPicture {
            colours: Colours::DolbyVision,
            ..converted(able(Encoder::Vaapi, None))
        };

        let asked = text(&job(PictureAs::Converted(picture)).arguments(0, true));

        assert!(asked.contains("[0:0]libplacebo="), "{asked}");
        assert!(asked.contains("format=nv12,hwupload[picture]"));
    }
}
