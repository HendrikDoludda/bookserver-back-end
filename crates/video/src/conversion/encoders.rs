//! What this computer converts a picture with: the graphics chip's encoder ffmpeg can use, and the
//! way HDR colours become SDR. ffmpeg's lists name what it was built with, not what works here, so
//! each is tried on a small test picture.

use std::{
    ffi::OsString,
    path::PathBuf,
    sync::{Arc, PoisonError, RwLock},
    time::Duration,
};

use serde::Serialize;
use tracing::{debug, info, warn};

use crate::program::Program;

/// How long a trial may take: a graphics driver that hangs is as good as none.
const TRIAL_LIMIT: Duration = Duration::from_secs(20);
/// Far above what a test picture of half a second takes.
const MOST_TRIAL_BYTES: u64 = 16 * 1024 * 1024;

/// A test picture, with HDR's colours once [`HDR_COLOURS`] follows it.
const TEST_PICTURE: &str = "testsrc2=size=640x360:rate=25:duration=0.5";
const HDR_COLOURS: &str =
    "format=p010le,setparams=color_primaries=bt2020:color_trc=smpte2084:colorspace=bt2020nc";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Encoder {
    /// Apple's.
    VideoToolbox,
    /// NVIDIA's.
    Nvenc,
    /// Intel's own.
    QuickSync,
    /// Linux's, for Intel and AMD.
    Vaapi,
    /// The processor, by libx264.
    Software,
}

/// What turns HDR colours into SDR.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToneMapper {
    /// The encoder's own graphics chip.
    Gpu,
    /// ffmpeg's scaler, which maps colours since version 8.
    Swscale,
    /// zimg with ffmpeg's `tonemap`.
    Zscale,
}

/// What was found to work here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ability {
    pub encoder: Encoder,
    /// `None` when HDR can't be converted.
    pub tone_mapper: Option<ToneMapper>,
    /// Whether a Dolby Vision picture without an HDR10, HLG or SDR one in it can be converted.
    pub dolby_vision: bool,
}

impl Encoder {
    /// In the order they are tried.
    const ALL: [Encoder; 5] = [
        Encoder::VideoToolbox,
        Encoder::Nvenc,
        Encoder::QuickSync,
        Encoder::Vaapi,
        Encoder::Software,
    ];

    pub fn is_hardware(self) -> bool {
        self != Encoder::Software
    }

    /// As the log names it.
    fn name(self) -> &'static str {
        match self {
            Encoder::VideoToolbox => "VideoToolbox",
            Encoder::Nvenc => "NVENC",
            Encoder::QuickSync => "Quick Sync",
            Encoder::Vaapi => "VAAPI",
            Encoder::Software => "the processor alone",
        }
    }

    /// The device of ffmpeg's that it is on, and the format its frames have there.
    pub fn device(self) -> Option<(&'static str, &'static str)> {
        match self {
            Encoder::VideoToolbox => Some(("videotoolbox", "videotoolbox_vld")),
            Encoder::Nvenc => Some(("cuda", "cuda")),
            Encoder::QuickSync => Some(("qsv", "qsv")),
            Encoder::Vaapi => Some(("vaapi", "vaapi")),
            Encoder::Software => None,
        }
    }

    /// The arguments that choose it. A part starts at each keyframe asked for, so it may add none
    /// of its own.
    pub fn arguments(self) -> &'static [&'static str] {
        match self {
            Encoder::VideoToolbox => &["-c:v", "h264_videotoolbox", "-profile:v", "high"],
            Encoder::Nvenc => &[
                "-c:v",
                "h264_nvenc",
                "-profile:v",
                "high",
                "-no-scenecut",
                "1",
                "-forced-idr",
                "1",
            ],
            Encoder::QuickSync => &["-c:v", "h264_qsv", "-profile:v", "high", "-forced_idr", "1"],
            Encoder::Vaapi => &["-c:v", "h264_vaapi", "-profile:v", "high"],
            Encoder::Software => &[
                "-c:v",
                "libx264",
                "-profile:v",
                "high",
                "-preset",
                "veryfast",
                "-sc_threshold",
                "0",
            ],
        }
    }

    /// The ways to map HDR colours, the one to prefer first.
    fn tone_mappers(self) -> &'static [ToneMapper] {
        match self {
            // Its chip cuts bright areas off to plain white, which the scaler doesn't.
            Encoder::VideoToolbox => &[ToneMapper::Swscale, ToneMapper::Zscale, ToneMapper::Gpu],
            Encoder::QuickSync | Encoder::Vaapi => {
                &[ToneMapper::Gpu, ToneMapper::Swscale, ToneMapper::Zscale]
            }
            Encoder::Nvenc | Encoder::Software => &[ToneMapper::Swscale, ToneMapper::Zscale],
        }
    }

    /// The filter for frames that stay on its chip: shrunk there to `width` by `height` and, for an
    /// HDR picture, mapped by `tone_mapper`. `None` where the chip can't.
    pub fn filter_on_gpu(
        self,
        width: i64,
        height: i64,
        tone_mapper: Option<ToneMapper>,
    ) -> Option<String> {
        let size = format!("w={width}:h={height}");
        let scaled = |format: &str| match self {
            // It keeps the format of what it gets.
            Encoder::VideoToolbox => Some(format!("scale_vt={size}")),
            Encoder::Nvenc => Some(format!("scale_cuda={size}:format={format}")),
            Encoder::QuickSync => Some(format!("vpp_qsv={size}:format={format}")),
            Encoder::Vaapi => Some(format!("scale_vaapi={size}:format={format}")),
            Encoder::Software => None,
        };
        match tone_mapper {
            None => scaled("nv12"),
            Some(ToneMapper::Gpu) => match self {
                Encoder::VideoToolbox => Some(format!(
                    "scale_vt={size}:color_matrix=bt709:color_primaries=bt709:color_transfer=bt709"
                )),
                Encoder::QuickSync => Some(format!("vpp_qsv={size}:format=nv12:tonemap=1")),
                Encoder::Vaapi => Some(format!(
                    "tonemap_vaapi=format=nv12:matrix=bt709:primaries=bt709:transfer=bt709,\
                     scale_vaapi={size}"
                )),
                Encoder::Nvenc | Encoder::Software => None,
            },
            // Shrunk first, as the processor then has a quarter of a 4K picture to do.
            Some(mapper) => Some(format!(
                "{},hwdownload,format=p010le,{},{}",
                scaled("p010le")?,
                mapper.filter()?,
                self.taken_in()
            )),
        }
    }

    /// The end of a filter whose frames are in the computer's memory: as the encoder takes them.
    pub fn taken_in(self) -> &'static str {
        match self {
            Encoder::Vaapi => "format=nv12,hwupload",
            _ => "format=nv12",
        }
    }
}

impl ToneMapper {
    /// The filter for frames in the computer's memory.
    pub fn filter(self) -> Option<&'static str> {
        match self {
            ToneMapper::Gpu => None,
            ToneMapper::Swscale => Some(
                "scale=out_primaries=bt709:out_transfer=bt709:out_color_matrix=bt709:\
                 intent=perceptual",
            ),
            ToneMapper::Zscale => Some(
                "zscale=transfer=linear:npl=100,format=gbrpf32le,zscale=primaries=bt709,\
                 tonemap=tonemap=hable:desat=0,zscale=transfer=bt709:matrix=bt709:range=tv",
            ),
        }
    }
}

/// The filter that shows a picture only Dolby Vision describes; it reads its colours from it.
pub const DOLBY_VISION_FILTER: &str =
    "libplacebo=colorspace=bt709:color_primaries=bt709:color_trc=bt709:format=yuv420p";

/// ffmpeg, and what it can do on this computer. Its clones are the same.
#[derive(Clone)]
pub struct Converter {
    pub ffmpeg: Program,
    found: Arc<RwLock<Option<Ability>>>,
}

impl Converter {
    /// The ffmpeg in `folder`, as [`Program::of`] finds it. It converts no picture until
    /// [`Self::try_out`] found with what.
    pub fn of(folder: Option<PathBuf>) -> Self {
        Self::with(Program::of("ffmpeg", folder))
    }

    pub fn with(ffmpeg: Program) -> Self {
        Converter {
            ffmpeg,
            found: Arc::default(),
        }
    }

    /// The same ffmpeg, taken to have `ability`.
    #[cfg(test)]
    pub fn able(self, ability: Ability) -> Self {
        *self.found.write().unwrap() = Some(ability);
        self
    }

    /// What was found; `None` before a trial, and when nothing works.
    pub fn ability(&self) -> Option<Ability> {
        *self.found.read().unwrap_or_else(PoisonError::into_inner)
    }

    /// Tries what this computer can do and logs it. It takes seconds: for a thread of its own.
    pub fn try_out(&self) {
        let found = Encoder::ALL
            .into_iter()
            .find(|&encoder| self.works(&trial(encoder, Trial::Plain)))
            .map(|encoder| Ability {
                encoder,
                tone_mapper: encoder
                    .tone_mappers()
                    .iter()
                    .copied()
                    .find(|&mapper| self.works(&trial(encoder, Trial::Hdr(mapper)))),
                dolby_vision: self.works(&trial(encoder, Trial::DolbyVision)),
            });
        match found {
            Some(Ability {
                encoder,
                tone_mapper,
                dolby_vision,
            }) => info!(
                "Pictures can be converted by {}{}{}",
                encoder.name(),
                match tone_mapper {
                    Some(_) => ", HDR too",
                    None => ", but no HDR",
                },
                match dolby_vision {
                    true => " and all Dolby Vision",
                    false => "",
                }
            ),
            None => warn!("No picture can be converted: no working ffmpeg with an H.264 encoder"),
        }
        *self.found.write().unwrap_or_else(PoisonError::into_inner) = found;
    }

    /// Whether ffmpeg, started with `arguments`, writes anything.
    fn works(&self, arguments: &[OsString]) -> bool {
        let answer = self
            .ffmpeg
            .ask(arguments, TRIAL_LIMIT, MOST_TRIAL_BYTES)
            .inspect_err(|failure| debug!("A trial of ffmpeg {failure}"));
        answer.is_ok_and(|written| !written.is_empty())
    }
}

/// What is tried of an encoder.
#[derive(Clone, Copy)]
enum Trial {
    Plain,
    Hdr(ToneMapper),
    DolbyVision,
}

/// The arguments that have `encoder` convert a test picture.
fn trial(encoder: Encoder, trial: Trial) -> Vec<OsString> {
    let taken_in = encoder.taken_in();
    let filter = match trial {
        Trial::Plain => taken_in.to_string(),
        Trial::DolbyVision => format!("{HDR_COLOURS},{DOLBY_VISION_FILTER},{taken_in}"),
        // As a film's frames come, decoded on the chip.
        Trial::Hdr(mapper) => match encoder.filter_on_gpu(320, 180, Some(mapper)) {
            Some(filter) => format!("{HDR_COLOURS},hwupload,{filter}"),
            None => format!(
                "{HDR_COLOURS},{},{taken_in}",
                mapper.filter().unwrap_or("null")
            ),
        },
    };
    let mut arguments = vec!["-hide_banner", "-loglevel", "error", "-nostdin"];
    let device = encoder.device().map(|(device, _)| format!("{device}=gpu"));
    if let Some(device) = &device {
        arguments.extend(["-init_hw_device", device, "-filter_hw_device", "gpu"]);
    }
    arguments.extend(["-f", "lavfi", "-i", TEST_PICTURE, "-vf", &filter]);
    arguments.extend(encoder.arguments());
    arguments.extend(["-b:v", "2M", "-f", "h264", "pipe:1"]);
    arguments.into_iter().map(OsString::from).collect()
}

#[cfg(test)]
mod tests {
    use std::io;

    use super::*;
    use crate::program::{Complaints, Started};
    use bookserver_core::test_support::capture_logs;

    /// An ffmpeg that writes something only for arguments `works` takes, joined by spaces.
    fn ffmpeg(works: impl Fn(&str) -> bool + Send + Sync + 'static) -> Converter {
        Converter::with(Program::standing_in(move |arguments| {
            let asked: Vec<_> = arguments.iter().map(|one| one.to_string_lossy()).collect();
            let written: &[u8] = if works(&asked.join(" ")) {
                b"h264"
            } else {
                b""
            };
            Ok(Started {
                output: Box::new(written),
                complaints: Complaints::default(),
                process: None,
            })
        }))
    }

    #[test]
    fn the_first_encoder_that_works_is_taken() {
        let converter = ffmpeg(|asked| asked.contains("h264_vaapi") || asked.contains("libx264"));
        assert_eq!(converter.ability(), None, "nothing is known before a trial");

        let logs = capture_logs(|| converter.try_out());

        let ability = converter.ability().unwrap();
        assert_eq!(ability.encoder, Encoder::Vaapi);
        assert_eq!(ability.tone_mapper, Some(ToneMapper::Gpu));
        assert!(ability.dolby_vision);
        assert!(logs.contains("VAAPI, HDR too"), "{logs}");
    }

    #[test]
    fn hdr_is_mapped_by_the_first_way_that_works_or_not_at_all() {
        for (missing, expected) in [
            (&[][..], Some(ToneMapper::Swscale)),
            (&["intent="], Some(ToneMapper::Zscale)),
            (&["intent=", "zscale"], Some(ToneMapper::Gpu)),
            (&["setparams"], None),
        ] {
            let converter = ffmpeg(move |asked| {
                asked.contains("h264_videotoolbox")
                    && !missing.iter().any(|one| asked.contains(one))
                    && !asked.contains("libplacebo")
            });
            converter.try_out();

            let ability = converter.ability().unwrap();
            assert_eq!(ability.tone_mapper, expected, "{missing:?}");
            assert!(!ability.dolby_vision);
        }
    }

    #[test]
    fn without_a_graphics_chip_the_processor_converts() {
        let converter = ffmpeg(|asked| asked.contains("libx264"));

        converter.try_out();

        let ability = converter.ability().unwrap();
        assert!(!ability.encoder.is_hardware());
        assert_eq!(ability.tone_mapper, Some(ToneMapper::Swscale));
    }

    #[test]
    fn without_ffmpeg_nothing_is_converted() {
        let none = Converter::with(Program::standing_in(
            |_| Err(io::ErrorKind::NotFound.into()),
        ));

        let logs = capture_logs(|| none.try_out());

        assert_eq!(none.ability(), None);
        assert!(logs.contains("No picture can be converted"), "{logs}");
    }
}

/// With the ffmpeg of this computer, as `docs/commands.md` says.
#[cfg(test)]
mod real_ffmpeg {
    use super::*;

    #[test]
    #[ignore = "needs ffmpeg"]
    fn this_computer_converts_a_picture() {
        let converter = Converter::of(None);

        converter.try_out();

        let ability = converter.ability().expect("an encoder works");
        println!("{ability:?}");
        // Every Mac the server runs on has it.
        #[cfg(target_os = "macos")]
        assert_eq!(ability.encoder, Encoder::VideoToolbox);
    }
}
