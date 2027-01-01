//! Whether a file is played as it is or converted, and into what.

use std::collections::BTreeSet;

use super::{
    command::{Burned, Colours, ConvertedPicture, SoundAs},
    encoders::Ability,
};
use crate::{
    data_models::conversion_model::{Pictures, PlaybackRequest, Reason},
    video_models::{Track, TrackKind, TrackSource, VideoFile},
};
use bookserver_core::models::WithId;

/// The codecs of a picture that a stream takes as it is.
const COPIED_PICTURES: [&str; 6] = ["h264", "hevc", "av1", "vp9", "mpeg4", "mpeg2video"];
/// And those of sound.
const COPIED_SOUNDS: [&str; 7] = ["aac", "ac3", "eac3", "mp3", "flac", "alac", "opus"];
/// The subtitles that are text, which a stream carries whatever they were.
const TEXT_SUBTITLES: [&str; 6] = ["subrip", "ass", "ssa", "webvtt", "mov_text", "text"];
/// Those that are pictures, which only the picture can carry.
const PICTURE_SUBTITLES: [&str; 3] = ["hdmv_pgs_subtitle", "dvd_subtitle", "dvb_subtitle"];

/// More would be a file made to cause work.
const MOST_SUBTITLES: usize = 64;

/// The most bits a second of any converted picture: beyond it H.264 in 1080p looks no better.
const MOST_BITRATE: i64 = 20_000_000;
/// The least, where a picture is still one.
const LEAST_BITRATE: i64 = 300_000;

/// The bits a second a connection takes before a fifth of them may go to surround sound.
const SURROUND_FROM: i64 = 4_000_000;

/// The box a picture is shrunk into, by the bits a second it gets at least.
const SIZES: [(i64, i64, i64); 3] = [
    (7_000_000, 1920, 1080),
    (1_700_000, 1280, 720),
    (0, 854, 480),
];

/// What a file is played as.
#[derive(Debug, Clone, PartialEq)]
pub struct Decision {
    pub way: Way,
    /// Why it is converted.
    pub reasons: BTreeSet<Reason>,
    /// What stays in the way.
    pub unmet: BTreeSet<Reason>,
    /// Whether the picture could be converted, asked for or not.
    pub converts_picture: bool,
    /// Whether the sound could be.
    pub converts_sound: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Way {
    AsItIs,
    Stream(Stream),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Stream {
    /// The picture's number among the file's streams.
    pub picture: i64,
    /// `None` for one copied.
    pub converted: Option<ConvertedPicture>,
    pub sound: Option<(i64, SoundAs)>,
    /// The tracks of the text subtitles in it, and their numbers among the file's streams.
    pub subtitles: Vec<(i64, i64)>,
    /// The track drawn into the picture.
    pub drawn: Option<i64>,
}

/// A track inside the file.
struct Inside<'a> {
    id: i64,
    stream: i64,
    track: &'a Track,
}

/// How `request` is met for `file` with its `tracks`, by a server that converts `pictures` and has
/// `ability`; `None` converts nothing. What the request names must be tracks of the file.
pub fn decide(
    file: &VideoFile,
    tracks: &[WithId<Track>],
    request: &PlaybackRequest,
    pictures: Pictures,
    ability: Option<Ability>,
) -> Decision {
    let inside: Vec<Inside> = tracks
        .iter()
        .filter_map(|track| match track.data.source {
            TrackSource::Stream(stream) => Some(Inside {
                id: track.id,
                stream,
                track: &track.data,
            }),
            TrackSource::File(_) => None,
        })
        .collect();
    let of = |id: Option<i64>, kind: TrackKind| {
        inside
            .iter()
            .find(|one| Some(one.id) == id && one.track.kind == kind)
    };
    let picture = inside.iter().find(|one| one.track.kind == TrackKind::Video);
    let sound = of(request.audio_track_id, TrackKind::Audio);
    let subtitle = of(request.subtitle_track_id, TrackKind::Subtitle);

    let device = &request.device;
    let plays = |codecs: &[String], codec: &str| codecs.iter().any(|one| one == codec);
    let mut wanted = BTreeSet::new();
    let mut want = |reason, holds: bool| {
        if holds {
            wanted.insert(reason);
        }
    };
    want(
        Reason::Container,
        !plays(&device.containers, file.container.as_str()),
    );
    want(
        Reason::VideoCodec,
        picture.is_some_and(|one| !plays(&device.video_codecs, &one.track.codec)),
    );
    want(
        Reason::AudioCodec,
        sound.is_some_and(|one| !plays(&device.audio_codecs, &one.track.codec)),
    );
    want(
        Reason::Bitrate,
        request
            .max_bitrate
            .is_some_and(|most| bitrate_of(file).is_some_and(|bitrate| bitrate > most)),
    );
    want(
        Reason::Subtitle,
        subtitle.is_some_and(|one| !plays(&device.subtitle_codecs, &one.track.codec)),
    );
    want(Reason::Device, request.convert);

    // Without a length the stream's parts can't be told beforehand.
    let ability = ability.filter(|_| file.duration_ms.is_some_and(|length| length > 0));
    let convertible = picture.and_then(|one| {
        let able = ability.filter(|ability| converts(pictures, ability, one.track))?;
        Some((one, able))
    });
    // Sound alone is converted only beside a picture the stream and the device take as it is.
    let converts_sound = convertible.is_some()
        || (ability.is_some()
            && picture.is_some_and(|one| is_one_of(&COPIED_PICTURES, one.track))
            && !wanted.contains(&Reason::VideoCodec));
    let as_it_is = |unmet: BTreeSet<Reason>| Decision {
        way: Way::AsItIs,
        reasons: BTreeSet::new(),
        unmet,
        converts_picture: convertible.is_some(),
        converts_sound,
    };
    let (Some(picture), Some(_)) = (picture, ability) else {
        return as_it_is(wanted);
    };
    if wanted.is_empty() {
        return as_it_is(wanted);
    }

    let drawable = subtitle.filter(|one| is_one_of(&PICTURE_SUBTITLES, one.track));
    let needs_new_picture = [Reason::VideoCodec, Reason::Bitrate, Reason::Device]
        .iter()
        .any(|reason| wanted.contains(reason))
        || !is_one_of(&COPIED_PICTURES, picture.track)
        // No stream carries such a subtitle beside the picture.
        || drawable.is_some();
    let converted = convertible.filter(|_| needs_new_picture);
    if converted.is_none() {
        // The file's own picture it is, and what only another could mend stays as it is.
        let mendable = [Reason::Container, Reason::AudioCodec];
        let worth_it = mendable.iter().any(|reason| wanted.contains(reason));
        if !worth_it
            || wanted.contains(&Reason::VideoCodec)
            || !is_one_of(&COPIED_PICTURES, picture.track)
        {
            return as_it_is(wanted);
        }
    }

    let mut unmet = BTreeSet::new();
    if converted.is_none() {
        for reason in [Reason::Bitrate, Reason::Device] {
            if wanted.remove(&reason) {
                unmet.insert(reason);
            }
        }
        if drawable.is_some() {
            wanted.remove(&Reason::Subtitle);
            unmet.insert(Reason::Subtitle);
        }
    } else if drawable.is_some() {
        wanted.insert(Reason::Subtitle);
    }
    let sound = sound.map(|one| {
        let copied = request.max_bitrate.is_none()
            && is_one_of(&COPIED_SOUNDS, one.track)
            && !wanted.contains(&Reason::AudioCodec);
        let sound_as = match copied {
            true => SoundAs::Copied,
            false => aac(one.track.channels, request.max_bitrate),
        };
        (one.stream, sound_as)
    });
    let converted = converted.map(|(one, ability)| {
        let sound_takes = match sound {
            Some((_, SoundAs::Aac { bitrate, .. })) => bitrate,
            _ => 0,
        };
        picture_of(
            file,
            one.track,
            request.max_bitrate,
            sound_takes,
            drawable.map(|one| one.stream),
            ability,
        )
    });
    Decision {
        way: Way::Stream(Stream {
            picture: picture.stream,
            sound,
            subtitles: inside
                .iter()
                .filter(|one| one.track.kind == TrackKind::Subtitle)
                .filter(|one| is_one_of(&TEXT_SUBTITLES, one.track))
                .map(|one| (one.id, one.stream))
                .take(MOST_SUBTITLES)
                .collect(),
            drawn: drawable.filter(|_| converted.is_some()).map(|one| one.id),
            converted,
        }),
        reasons: wanted,
        unmet,
        converts_picture: convertible.is_some(),
        converts_sound,
    }
}

fn is_one_of(codecs: &[&str], track: &Track) -> bool {
    codecs.contains(&track.codec.as_str())
}

/// The whole file's bits a second, worked out where it doesn't say.
fn bitrate_of(file: &VideoFile) -> Option<i64> {
    file.bitrate.or_else(|| {
        let length = file.duration_ms.filter(|&length| length > 0)?;
        Some(file.size.saturating_mul(8_000) / length)
    })
}

/// Whether a server that converts `pictures` with `ability` converts this one.
fn converts(pictures: Pictures, ability: &Ability, picture: &Track) -> bool {
    let (Some(width), Some(height)) = (picture.width, picture.height) else {
        return false;
    };
    let allowed = match pictures {
        Pictures::Off => false,
        // 1088 is how some files of 1080 lines count them.
        Pictures::Hd => width.max(height) <= 1920 && width.min(height) <= 1088,
        Pictures::All => true,
    };
    allowed
        && match colours_of(picture) {
            Colours::Sdr => true,
            Colours::Hdr => ability.tone_mapper.is_some(),
            Colours::DolbyVision => ability.dolby_vision,
        }
}

fn colours_of(picture: &Track) -> Colours {
    match (picture.hdr, picture.dolby_vision_profile) {
        (Some(_), _) => Colours::Hdr,
        // 2 says that without Dolby Vision it is an SDR picture.
        (None, Some(_)) if picture.dolby_vision_compatibility != Some(2) => Colours::DolbyVision,
        _ => Colours::Sdr,
    }
}

/// AAC in at most 5.1, which every device plays; in stereo where `max_bitrate` leaves the picture
/// too little beside more.
fn aac(channels: Option<i64>, max_bitrate: Option<i64>) -> SoundAs {
    let narrow = max_bitrate.is_some_and(|most| most < SURROUND_FROM);
    let (channels, bitrate) = match channels {
        Some(1) => (1, 96_000),
        Some(3..) if !narrow => (6, 384_000),
        _ => (2, if narrow { 128_000 } else { 192_000 }),
    };
    SoundAs::Aac { channels, bitrate }
}

fn picture_of(
    file: &VideoFile,
    track: &Track,
    max_bitrate: Option<i64>,
    sound_takes: i64,
    subtitle: Option<i64>,
    ability: Ability,
) -> ConvertedPicture {
    let mut bitrate = MOST_BITRATE;
    if let Some(most) = max_bitrate {
        bitrate = bitrate.min(most - sound_takes);
    }
    if let Some(original) = bitrate_of(file) {
        // Newer codecs say the same in half the bits of H.264; more than that adds nothing.
        bitrate = bitrate.min(original.saturating_mul(2));
    }
    let bitrate = bitrate.max(LEAST_BITRATE);
    let (width, height) = (track.width.unwrap_or(2), track.height.unwrap_or(2));
    let (box_width, box_height) = SIZES
        .iter()
        .find(|(least, ..)| bitrate >= *least)
        .map_or((854, 480), |&(_, width, height)| (width, height));
    let (shown_width, shown_height) = within(width, height, box_width, box_height);
    ConvertedPicture {
        width: shown_width,
        height: shown_height,
        bitrate,
        colours: colours_of(track),
        interlaced: track.interlaced,
        burned: subtitle.map(|stream| Burned {
            stream,
            width,
            height,
        }),
        ability,
    }
}

/// `width` by `height` shrunk into a box, upright for an upright picture, never enlarged; even, as
/// H.264 needs them.
fn within(width: i64, height: i64, box_width: i64, box_height: i64) -> (i64, i64) {
    let (box_width, box_height) = match height > width {
        true => (box_height, box_width),
        false => (box_width, box_height),
    };
    let scale = (box_width as f64 / width as f64)
        .min(box_height as f64 / height as f64)
        .min(1.0);
    let even = |length: i64| (((length as f64 * scale) / 2.0).round() as i64 * 2).max(2);
    (even(width), even(height))
}

#[cfg(test)]
mod tests {
    use super::{
        super::encoders::{Encoder, ToneMapper},
        *,
    };
    use crate::{
        data_models::conversion_model::Device,
        video_models::{Container, Hdr},
    };

    const ABLE: Ability = Ability {
        encoder: Encoder::VideoToolbox,
        tone_mapper: Some(ToneMapper::Swscale),
        dolby_vision: false,
    };

    /// A film in H.264 and 1080p with 8 Mbit/s: its tracks 10 to 15 are the streams 0 to 5, the
    /// picture, sound in AC3 and in TrueHD, and a text, a picture and a styled subtitle; 16 is a
    /// file beside it.
    fn film() -> (VideoFile, Vec<WithId<Track>>) {
        let file = VideoFile {
            directory_id: 1,
            movie_id: None,
            file_path: "/films/a.mkv".to_string(),
            version: None,
            container: Container::Matroska,
            size: 6_000_000_000,
            duration_ms: Some(6_000_000),
            bitrate: Some(8_000_000),
            fingerprint: None,
            file_hash: String::new(),
        };
        let mut tracks: Vec<WithId<Track>> = [
            (TrackKind::Video, "h264"),
            (TrackKind::Audio, "ac3"),
            (TrackKind::Audio, "truehd"),
            (TrackKind::Subtitle, "subrip"),
            (TrackKind::Subtitle, "hdmv_pgs_subtitle"),
            (TrackKind::Subtitle, "ass"),
        ]
        .into_iter()
        .zip(0..)
        .map(|((kind, codec), stream)| WithId {
            id: 10 + stream,
            data: Track::new(kind, TrackSource::Stream(stream), codec.to_string()),
        })
        .collect();
        tracks[0].data.width = Some(1920);
        tracks[0].data.height = Some(1080);
        tracks[1].data.channels = Some(6);
        tracks[2].data.channels = Some(8);
        let beside = TrackSource::File("/films/a.srt".to_string());
        tracks.push(WithId {
            id: 16,
            data: Track::new(TrackKind::Subtitle, beside, "subrip".to_string()),
        });
        (file, tracks)
    }

    /// As an Android phone asks: it plays neither TrueHD nor picture subtitles.
    fn phone() -> PlaybackRequest {
        let names = |names: &[&str]| names.iter().map(|name| name.to_string()).collect();
        PlaybackRequest {
            device: Device {
                containers: names(&["matroska", "mp4"]),
                video_codecs: names(&["h264", "hevc"]),
                audio_codecs: names(&["aac", "ac3"]),
                subtitle_codecs: names(&["subrip", "ass"]),
            },
            audio_track_id: Some(11),
            subtitle_track_id: None,
            max_bitrate: None,
            convert: false,
        }
    }

    struct Case {
        file: VideoFile,
        tracks: Vec<WithId<Track>>,
        request: PlaybackRequest,
        pictures: Pictures,
        ability: Option<Ability>,
    }

    /// The film on the phone, once `change` is made to them.
    fn decided(change: impl FnOnce(&mut Case)) -> Decision {
        let (file, tracks) = film();
        let mut case = Case {
            file,
            tracks,
            request: phone(),
            pictures: Pictures::Hd,
            ability: Some(ABLE),
        };
        change(&mut case);
        decide(
            &case.file,
            &case.tracks,
            &case.request,
            case.pictures,
            case.ability,
        )
    }

    fn stream(decision: &Decision) -> &Stream {
        match &decision.way {
            Way::Stream(stream) => stream,
            Way::AsItIs => panic!("as it is: {decision:?}"),
        }
    }

    fn picture(decision: &Decision) -> &ConvertedPicture {
        stream(decision).converted.as_ref().expect("converted")
    }

    fn set(reasons: &[Reason]) -> BTreeSet<Reason> {
        reasons.iter().copied().collect()
    }

    #[test]
    fn what_the_device_plays_is_sent_as_it_is() {
        for decision in [
            decided(|_| {}),
            decided(|case| case.request.max_bitrate = Some(8_000_000)),
            decided(|case| case.request.audio_track_id = None),
            decided(|case| case.request.subtitle_track_id = Some(13)),
            decided(|case| case.request.subtitle_track_id = Some(16)),
        ] {
            assert_eq!(decision.way, Way::AsItIs);
            assert!(decision.reasons.is_empty() && decision.unmet.is_empty());
            assert!(decision.converts_picture && decision.converts_sound);
        }
    }

    #[test]
    fn only_the_container_is_changed_where_nothing_else_is_wrong() {
        let decision = decided(|case| case.file.container = Container::MpegTs);

        assert_eq!(decision.reasons, set(&[Reason::Container]));
        let stream = stream(&decision);
        assert_eq!(stream.converted, None);
        assert_eq!(stream.sound, Some((1, SoundAs::Copied)));
        assert_eq!(stream.subtitles, [(13, 3), (15, 5)], "every text, in order");
    }

    #[test]
    fn sound_the_device_does_not_play_is_converted_alone_even_where_no_picture_is() {
        for pictures in Pictures::ALL {
            let decision = decided(|case| {
                case.request.audio_track_id = Some(12);
                case.pictures = pictures;
            });

            assert_eq!(decision.reasons, set(&[Reason::AudioCodec]));
            assert_eq!(stream(&decision).converted, None, "{pictures:?}");
            let aac = SoundAs::Aac {
                channels: 6,
                bitrate: 384_000,
            };
            assert_eq!(stream(&decision).sound, Some((2, aac)), "7.1 becomes 5.1");
            assert_eq!(decision.converts_picture, pictures != Pictures::Off);
            assert!(decision.converts_sound);
        }
    }

    #[test]
    fn a_slow_connection_gets_a_smaller_picture_within_its_bits() {
        for (most, width, height) in [
            (7_900_000, 1920, 1080),
            (4_000_000, 1280, 720),
            (2_000_000, 1280, 720),
            (1_000_000, 854, 480),
            (1, 854, 480),
        ] {
            let decision = decided(|case| case.request.max_bitrate = Some(most));

            assert_eq!(decision.reasons, set(&[Reason::Bitrate]));
            let picture = picture(&decision);
            assert_eq!((picture.width, picture.height), (width, height), "{most}");
            let Some((_, SoundAs::Aac { channels, bitrate })) = stream(&decision).sound else {
                panic!("sound counts towards the limit too");
            };
            assert_eq!(channels, if most < 4_000_000 { 2 } else { 6 });
            assert!(picture.bitrate + bitrate <= most.max(LEAST_BITRATE + bitrate));
        }
    }

    #[test]
    fn a_file_that_does_not_state_its_bitrate_is_measured_by_its_size() {
        let at = |most: i64| {
            decided(|case| {
                case.file.bitrate = None;
                case.request.max_bitrate = Some(most);
            })
        };

        assert_eq!(at(8_000_000).way, Way::AsItIs);
        assert_eq!(at(7_999_999).reasons, set(&[Reason::Bitrate]));
    }

    #[test]
    fn a_picture_the_device_does_not_play_is_converted_and_never_enlarged() {
        let decision = decided(|case| {
            case.tracks[0].data.codec = "vc1".to_string();
            case.tracks[0].data.width = Some(719);
            case.tracks[0].data.height = Some(405);
            case.tracks[0].data.interlaced = true;
            case.file.bitrate = Some(4_000_000);
        });

        assert_eq!(decision.reasons, set(&[Reason::VideoCodec]));
        let picture = picture(&decision);
        assert_eq!(
            (picture.width, picture.height),
            (720, 406),
            "only made even"
        );
        assert_eq!(picture.bitrate, 8_000_000, "twice the original's");
        assert!(picture.interlaced);
        assert_eq!(stream(&decision).sound, Some((1, SoundAs::Copied)));
    }

    #[test]
    fn a_slow_device_gets_another_picture_or_an_honest_no() {
        let decision = decided(|case| case.request.convert = true);
        assert_eq!(decision.reasons, set(&[Reason::Device]));
        assert!(stream(&decision).converted.is_some());

        let decision = decided(|case| {
            case.request.convert = true;
            case.pictures = Pictures::Off;
        });
        assert_eq!(decision.way, Way::AsItIs);
        assert_eq!(decision.unmet, set(&[Reason::Device]));
        assert!(!decision.converts_picture);
    }

    #[test]
    fn the_admin_says_up_to_which_size_pictures_are_converted() {
        for (width, height, pictures, converted) in [
            (1920, 1080, Pictures::Hd, true),
            (1920, 1088, Pictures::Hd, true),
            (1080, 1920, Pictures::Hd, true),
            (3840, 1600, Pictures::Hd, false),
            (3840, 2160, Pictures::All, true),
            (640, 480, Pictures::Off, false),
        ] {
            let decision = decided(|case| {
                case.tracks[0].data.width = Some(width);
                case.tracks[0].data.height = Some(height);
                case.pictures = pictures;
                case.request.max_bitrate = Some(4_000_000);
            });

            let is_converted = matches!(decision.way, Way::Stream(_));
            assert_eq!(is_converted, converted, "{width}x{height} {pictures:?}");
            assert_eq!(decision.converts_picture, converted);
            if !converted {
                assert_eq!(decision.unmet, set(&[Reason::Bitrate]));
            }
        }
    }

    #[test]
    fn a_picture_subtitle_is_drawn_in_where_the_device_or_the_stream_does_not_show_it() {
        let decision = decided(|case| case.request.subtitle_track_id = Some(14));
        assert_eq!(decision.reasons, set(&[Reason::Subtitle]));
        assert_eq!(stream(&decision).drawn, Some(14));
        let burned = picture(&decision).burned.clone().unwrap();
        assert_eq!(
            (burned.stream, burned.width, burned.height),
            (4, 1920, 1080)
        );

        // A Mac shows it from the file, but no stream carries it.
        let mac = |case: &mut Case| {
            case.request.subtitle_track_id = Some(14);
            let shown = &mut case.request.device.subtitle_codecs;
            shown.push("hdmv_pgs_subtitle".to_string());
        };
        assert_eq!(decided(mac).way, Way::AsItIs);
        let decision = decided(|case| {
            mac(case);
            case.request.audio_track_id = Some(12);
        });
        assert_eq!(stream(&decision).drawn, Some(14));
        assert_eq!(
            decision.reasons,
            set(&[Reason::AudioCodec, Reason::Subtitle])
        );
    }

    #[test]
    fn where_no_picture_is_converted_the_rest_still_is() {
        let decision = decided(|case| {
            case.pictures = Pictures::Off;
            case.request.audio_track_id = Some(12);
            case.request.subtitle_track_id = Some(14);
            case.request.max_bitrate = Some(2_000_000);
        });

        assert_eq!(decision.reasons, set(&[Reason::AudioCodec]));
        assert_eq!(decision.unmet, set(&[Reason::Bitrate, Reason::Subtitle]));
        assert_eq!(stream(&decision).converted, None);
        assert_eq!(stream(&decision).drawn, None);
    }

    #[test]
    fn a_picture_that_can_neither_be_shown_nor_converted_is_left_to_the_device() {
        let decision = decided(|case| {
            case.tracks[0].data.codec = "vc1".to_string();
            case.pictures = Pictures::Off;
            case.request.audio_track_id = Some(12);
        });

        assert_eq!(decision.way, Way::AsItIs);
        assert_eq!(
            decision.unmet,
            set(&[Reason::VideoCodec, Reason::AudioCodec])
        );
        assert!(!decision.converts_sound);
    }

    #[test]
    fn a_picture_no_stream_takes_is_converted_though_the_device_plays_it() {
        let vp8 = |case: &mut Case| {
            case.tracks[0].data.codec = "vp8".to_string();
            case.request.device.video_codecs.push("vp8".to_string());
            case.request.audio_track_id = Some(12);
        };
        let decision = decided(vp8);
        assert!(stream(&decision).converted.is_some() && decision.converts_sound);
        let decision = decided(|case| {
            vp8(case);
            case.pictures = Pictures::Off;
        });
        assert_eq!(decision.way, Way::AsItIs);
        assert_eq!(decision.unmet, set(&[Reason::AudioCodec]));
        assert!(!decision.converts_sound);
    }

    #[test]
    fn hdr_is_converted_only_where_its_colours_can_be() {
        let hdr = |ability: Ability, hdr, profile, compatibility| {
            decided(|case| {
                let picture = &mut case.tracks[0].data;
                picture.hdr = hdr;
                picture.dolby_vision_profile = profile;
                picture.dolby_vision_compatibility = compatibility;
                case.request.max_bitrate = Some(4_000_000);
                case.ability = Some(ability);
            })
        };
        let no_hdr = Ability {
            tone_mapper: None,
            ..ABLE
        };
        let all = Ability {
            dolby_vision: true,
            ..ABLE
        };

        for (kind, profile, compatibility) in [
            (Some(Hdr::Hdr10), None, None),
            (Some(Hdr::Hlg), None, None),
            (Some(Hdr::Hdr10), Some(8), Some(1)),
        ] {
            let decision = hdr(ABLE, kind, profile, compatibility);
            assert_eq!(picture(&decision).colours, Colours::Hdr);
            let decision = hdr(no_hdr, kind, profile, compatibility);
            assert_eq!(decision.way, Way::AsItIs);
        }
        assert_eq!(hdr(ABLE, None, Some(5), Some(0)).way, Way::AsItIs);
        let decision = hdr(all, None, Some(5), Some(0));
        assert_eq!(picture(&decision).colours, Colours::DolbyVision);
        let decision = hdr(no_hdr, None, Some(8), Some(2));
        assert_eq!(picture(&decision).colours, Colours::Sdr);
    }

    #[test]
    fn nothing_is_converted_without_ffmpeg_or_a_known_length() {
        for decision in [
            decided(|case| {
                case.ability = None;
                case.request.audio_track_id = Some(12);
            }),
            decided(|case| {
                case.file.duration_ms = None;
                case.request.audio_track_id = Some(12);
            }),
        ] {
            assert_eq!(decision.way, Way::AsItIs);
            assert_eq!(decision.unmet, set(&[Reason::AudioCodec]));
            assert!(!decision.converts_picture && !decision.converts_sound);
        }
    }

    #[test]
    fn a_wide_and_an_upright_picture_keep_their_shape() {
        assert_eq!(within(3840, 1600, 1920, 1080), (1920, 800));
        assert_eq!(within(2160, 3840, 1920, 1080), (1080, 1920));
        assert_eq!(within(1440, 1080, 1280, 720), (960, 720));
        assert_eq!(within(1, 1, 1280, 720), (2, 2));
    }
}
