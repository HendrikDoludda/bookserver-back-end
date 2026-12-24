//! What a photo's file states of it — its format, its size as shown, when it was taken, its camera
//! and whether it names a place — read from its header and its EXIF block, no pixel unpacked.

use std::{
    fs::File,
    io::{self, BufReader, Read, Seek, SeekFrom},
    path::Path,
    time::SystemTime,
};

use exif::{Exif, In, Tag, Value};
use image::{metadata::Orientation, ImageDecoder, ImageError, ImageFormat, ImageReader};
use jiff::{
    civil::{date, DateTime},
    Zoned,
};
use tracing::{debug, warn};

use crate::photo_models::PhotoFormat;
use bookserver_core::data_models::scan_model::ScanProblem;

/// The largest picture the server unpacks: twice a phone's 48 megapixels, and 400 MB of memory at
/// 4 bytes a pixel. A small file can claim far more.
pub(super) const MAX_PIXELS: u64 = 100_000_000;

/// The most characters of a camera's name that are kept: far beyond any real one.
const MAX_CAMERA: usize = 200;

#[derive(Debug, PartialEq)]
pub struct PhotoDetails {
    pub format: PhotoFormat,
    /// As shown, once turned upright.
    pub width: u32,
    pub height: u32,
    /// `YYYY-MM-DDTHH:MM:SS`: as the camera's clock showed it, else when the file last changed, by
    /// the server's clock.
    pub taken_at: String,
    pub camera: Option<String>,
    pub has_location: bool,
}

/// A picture's header: its format, its size as shown, and its EXIF block.
struct Header {
    format: PhotoFormat,
    width: u32,
    height: u32,
    exif: Option<Vec<u8>>,
}

/// Whether the scan reads the file at `path` as a photo, by its name.
pub fn is_photo(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            ["jpg", "jpeg", "png", "webp", "gif", "heic", "heif"]
                .iter()
                .any(|photo| extension.eq_ignore_ascii_case(photo))
        })
}

/// What the file at `path` states; a problem, logged, when it is no picture the server reads or
/// one too large to unpack. A missing or broken EXIF block only leaves its facts out.
pub fn read(path: &Path) -> Result<PhotoDetails, ScanProblem> {
    let unreadable = |error: io::Error| {
        warn!("{path:?} can't be read: {error}");
        ScanProblem::FileUnreadable
    };
    let (file, heic) = open(path).map_err(unreadable)?;
    let modified = file.metadata().and_then(|metadata| metadata.modified());
    let header = if heic {
        heic_header(file)
    } else {
        picture_header(file)
    }
    .map_err(|error| match error {
        HeaderError::Io(error) => unreadable(error),
        HeaderError::NoPicture(reason) => {
            warn!("{path:?} is no picture the server reads: {reason}");
            ScanProblem::PictureUnreadable
        }
    })?;
    let pixels = u64::from(header.width) * u64::from(header.height);
    if pixels == 0 {
        warn!("{path:?} is no picture the server reads: it has no pixels");
        return Err(ScanProblem::PictureUnreadable);
    }
    if pixels > MAX_PIXELS {
        warn!("{path:?} has {pixels} pixels, more than the {MAX_PIXELS} the server unpacks");
        return Err(ScanProblem::PictureTooLarge);
    }
    let exif = header.exif.and_then(|block| parse_exif(path, block));
    let exif = exif.as_ref();
    Ok(PhotoDetails {
        format: header.format,
        width: header.width,
        height: header.height,
        taken_at: taken_at(exif.and_then(date_taken), modified.ok()),
        camera: exif.and_then(camera),
        has_location: exif.is_some_and(has_location),
    })
}

/// The file at `path`, and whether its contents are to be read as a HEIC's.
pub(super) fn open(path: &Path) -> io::Result<(File, bool)> {
    let mut file = File::open(path)?;
    let mut start = Vec::new();
    Read::by_ref(&mut file).take(12).read_to_end(&mut start)?;
    file.seek(SeekFrom::Start(0))?;
    // An ISO media file, as HEIC is, starts with a box named `ftyp`.
    Ok((file, start.get(4..8) == Some(b"ftyp")))
}

enum HeaderError {
    Io(io::Error),
    NoPicture(String),
}

impl HeaderError {
    fn from_io(error: io::Error) -> Self {
        match error.kind() {
            // The file ends, or goes wrong, before its header does.
            io::ErrorKind::UnexpectedEof | io::ErrorKind::InvalidData => {
                HeaderError::NoPicture(error.to_string())
            }
            _ => HeaderError::Io(error),
        }
    }
}

impl From<ImageError> for HeaderError {
    fn from(error: ImageError) -> Self {
        match error {
            ImageError::IoError(error) => HeaderError::from_io(error),
            other => HeaderError::NoPicture(other.to_string()),
        }
    }
}

impl From<heifer::ReadError> for HeaderError {
    fn from(error: heifer::ReadError) -> Self {
        match error {
            heifer::ReadError::Io(error) => HeaderError::from_io(error),
            other => HeaderError::NoPicture(other.to_string()),
        }
    }
}

/// The header of a JPEG, PNG, WebP or GIF, told by what the file holds.
fn picture_header(file: File) -> Result<Header, HeaderError> {
    let reader = ImageReader::new(BufReader::new(file))
        .with_guessed_format()
        .map_err(HeaderError::from_io)?;
    let format = match reader.format() {
        Some(ImageFormat::Jpeg) => PhotoFormat::Jpeg,
        Some(ImageFormat::Png) => PhotoFormat::Png,
        Some(ImageFormat::WebP) => PhotoFormat::WebP,
        Some(ImageFormat::Gif) => PhotoFormat::Gif,
        other => return Err(HeaderError::NoPicture(format!("its format is {other:?}"))),
    };
    let mut decoder = reader.into_decoder()?;
    let (width, height) = decoder.dimensions();
    let exif = decoder.exif_metadata().unwrap_or_default();
    let (width, height) = match decoder.orientation() {
        Ok(
            Orientation::Rotate90
            | Orientation::Rotate270
            | Orientation::Rotate90FlipH
            | Orientation::Rotate270FlipH,
        ) => (height, width),
        _ => (width, height),
    };
    Ok(Header {
        format,
        width,
        height,
        exif,
    })
}

/// The header of a HEIC. Its container says how the picture is turned, and `heifer` answers the
/// size after that; the orientation its EXIF repeats must not turn it again.
fn heic_header(file: File) -> Result<Header, HeaderError> {
    let mut reader = BufReader::new(file);
    let info = heifer::read_info_reader(&mut reader)?;
    if !info.has_primary_image || info.kind == heifer::FileKind::Avif {
        return Err(HeaderError::NoPicture(format!(
            "it holds {:?}, not a HEIC picture",
            info.kind
        )));
    }
    reader
        .seek(SeekFrom::Start(0))
        .map_err(HeaderError::from_io)?;
    let exif = heifer::read_metadata_reader(&mut reader)
        .ok()
        .and_then(|metadata| metadata.exif);
    Ok(Header {
        format: PhotoFormat::Heic,
        width: info.width,
        height: info.height,
        exif,
    })
}

/// The EXIF `block` of the photo at `path`, as much of it as can be read.
fn parse_exif(path: &Path, block: Vec<u8>) -> Option<Exif> {
    exif::Reader::new()
        .continue_on_error(true)
        .read_raw(block)
        .or_else(|error| error.distill_partial_result(|_| {}))
        .inspect_err(|error| debug!("the EXIF of {path:?} can't be read: {error}"))
        .ok()
}

/// The date a photo is stored with: the one it `stated`, else when its file was last `modified`,
/// else the start of 1970.
fn taken_at(stated: Option<DateTime>, modified: Option<SystemTime>) -> String {
    stated
        .or_else(|| local_time(modified?))
        // Not `unwrap_or_default`: jiff's default date is in year 0.
        .unwrap_or_else(|| date(1970, 1, 1).at(0, 0, 0, 0))
        .strftime("%Y-%m-%dT%H:%M:%S")
        .to_string()
}

fn date_taken(exif: &Exif) -> Option<DateTime> {
    let Value::Ascii(texts) = &exif.get_field(Tag::DateTimeOriginal, In::PRIMARY)?.value else {
        return None;
    };
    let stated = exif::DateTime::from_ascii(texts.first()?).ok()?;
    DateTime::new(
        stated.year.try_into().ok()?,
        stated.month.try_into().ok()?,
        stated.day.try_into().ok()?,
        stated.hour.try_into().ok()?,
        stated.minute.try_into().ok()?,
        stated.second.try_into().ok()?,
        0,
    )
    .ok()
}

/// `time` by the server's clock; `None` in a year the stored form's four digits can't hold.
fn local_time(time: SystemTime) -> Option<DateTime> {
    let local = Zoned::try_from(time).ok()?.datetime();
    (0..=9999).contains(&local.year()).then_some(local)
}

/// The camera's make and model, the make left out where the model repeats it.
fn camera(exif: &Exif) -> Option<String> {
    let make = text(exif, Tag::Make);
    let model = text(exif, Tag::Model);
    let name = match (make, model) {
        (Some(make), Some(model)) => {
            let repeated = model.to_lowercase().starts_with(&make.to_lowercase());
            if repeated {
                model
            } else {
                format!("{make} {model}")
            }
        }
        (make, model) => make.or(model)?,
    };
    Some(name.chars().take(MAX_CAMERA).collect())
}

/// The text of `tag`, control characters read as spaces, trimmed; `None` for a blank one.
fn text(exif: &Exif, tag: Tag) -> Option<String> {
    let Value::Ascii(texts) = &exif.get_field(tag, In::PRIMARY)?.value else {
        return None;
    };
    let text: String = String::from_utf8_lossy(texts.first()?)
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_string())
}

fn has_location(exif: &Exif) -> bool {
    [Tag::GPSLatitude, Tag::GPSLongitude]
        .into_iter()
        .all(|tag| exif.get_field(tag, In::PRIMARY).is_some())
}

#[cfg(test)]
mod tests {
    use std::{
        path::PathBuf,
        time::{Duration, UNIX_EPOCH},
    };

    use bookserver_core::test_support::{capture_logs, encoded_image, TempDir};
    use exif::Field;
    use jiff::tz::TimeZone;

    use super::*;
    use crate::test_support::{
        degrees, exif_block, jpeg, jpeg_claiming, jpeg_with, orientation, png_with, text as field,
        webp_with, PLAIN_HEIC, TURNED_HEIC,
    };

    /// What a file named `name` holding `contents` states.
    fn details(name: &str, contents: &[u8]) -> Result<PhotoDetails, ScanProblem> {
        read(&TempDir::new().write(name, contents))
    }

    /// What a JPEG with these EXIF fields states.
    fn stated(fields: &[Field]) -> PhotoDetails {
        details("1.jpg", &jpeg_with(6, 4, exif_block(fields))).unwrap()
    }

    /// A file holding `contents`, last changed at 10:00 on 1 May 2020 by the server's clock.
    fn write_dated(dir: &TempDir, contents: &[u8]) -> PathBuf {
        let path = dir.write("1.jpg", contents);
        let time = date(2020, 5, 1)
            .at(10, 0, 0, 0)
            .to_zoned(TimeZone::system())
            .unwrap();
        File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(time.into())
            .unwrap();
        path
    }

    #[test]
    fn a_photo_is_told_by_its_extension_in_any_case() {
        for name in [
            "a.jpg", "a.JPEG", "a.png", "a.WebP", "a.gif", "a.HEIC", "a.heif",
        ] {
            assert!(is_photo(Path::new(name)), "{name}");
        }
        for name in [
            "a.mov",
            "a.mp4",
            "a.dng",
            "a.avif",
            "a.txt",
            "jpg",
            "a.jpg.part",
        ] {
            assert!(!is_photo(Path::new(name)), "{name}");
        }
    }

    #[test]
    fn each_format_states_its_format_and_size() {
        for (name, contents, format) in [
            (
                "1.jpg",
                encoded_image(ImageFormat::Jpeg, 6, 4),
                PhotoFormat::Jpeg,
            ),
            (
                "1.png",
                encoded_image(ImageFormat::Png, 6, 4),
                PhotoFormat::Png,
            ),
            (
                "1.webp",
                encoded_image(ImageFormat::WebP, 6, 4),
                PhotoFormat::WebP,
            ),
            (
                "1.gif",
                encoded_image(ImageFormat::Gif, 6, 4),
                PhotoFormat::Gif,
            ),
        ] {
            let read = details(name, &contents).unwrap();
            assert_eq!((read.format, read.width, read.height), (format, 6, 4));
            assert_eq!((read.camera, read.has_location), (None, false), "{name}");
        }
        let heic = details("1.heic", PLAIN_HEIC).unwrap();
        assert_eq!(
            (heic.format, heic.width, heic.height),
            (PhotoFormat::Heic, 64, 48)
        );
        assert_eq!((heic.camera, heic.has_location), (None, false));
    }

    #[test]
    fn a_wrong_extension_changes_nothing_of_what_a_file_holds() {
        let jpeg = details("1.png", &jpeg(6, 4)).unwrap();
        let heic = details("1.jpg", PLAIN_HEIC).unwrap();
        let png = details("1.heic", &encoded_image(ImageFormat::Png, 6, 4)).unwrap();

        assert_eq!(jpeg.format, PhotoFormat::Jpeg);
        assert_eq!(heic.format, PhotoFormat::Heic);
        assert_eq!(png.format, PhotoFormat::Png);
    }

    #[test]
    fn a_picture_turned_by_90_degrees_has_its_sides_swapped() {
        for turn in 1..=8 {
            let read = stated(&[orientation(turn)]);
            let expected = if turn >= 5 { (4, 6) } else { (6, 4) };
            assert_eq!((read.width, read.height), expected, "orientation {turn}");
        }
    }

    #[test]
    fn png_and_webp_state_their_exif_too() {
        let block = exif_block(&[
            field(Tag::DateTimeOriginal, "2021:03:04 05:06:07"),
            orientation(6),
        ]);
        for contents in [png_with(6, 4, block.clone()), webp_with(6, 4, block)] {
            let read = details("1.png", &contents).unwrap();
            assert_eq!(read.taken_at, "2021-03-04T05:06:07", "{:?}", read.format);
            assert_eq!((read.width, read.height), (4, 6), "{:?}", read.format);
        }
    }

    #[test]
    fn a_turned_heic_is_turned_once_and_states_its_exif() {
        assert_eq!(
            details("1.heic", TURNED_HEIC),
            Ok(PhotoDetails {
                format: PhotoFormat::Heic,
                width: 48,
                height: 64,
                taken_at: "2021-03-04T05:06:07".to_string(),
                camera: Some("Testmaker Model 1".to_string()),
                has_location: true,
            })
        );
    }

    #[test]
    fn a_missing_broken_or_impossible_date_is_the_files_own() {
        let dir = TempDir::new();
        let date = |text| exif_block(&[field(Tag::DateTimeOriginal, text)]);
        for (case, contents) in [
            ("no EXIF", jpeg(6, 4)),
            ("no date", jpeg_with(6, 4, exif_block(&[orientation(1)]))),
            ("blank", jpeg_with(6, 4, date("    :  :     :  :  "))),
            ("zeros", jpeg_with(6, 4, date("0000:00:00 00:00:00"))),
            ("no text", jpeg_with(6, 4, date("yesterday"))),
            ("30 February", jpeg_with(6, 4, date("2021:02:30 10:00:00"))),
            ("25 o'clock", jpeg_with(6, 4, date("2021:02:03 25:00:00"))),
            (
                "no EXIF at all",
                jpeg_with(6, 4, b"not an EXIF block".to_vec()),
            ),
        ] {
            let read = read(&write_dated(&dir, &contents)).unwrap();
            assert_eq!(read.taken_at, "2020-05-01T10:00:00", "{case}");
        }
    }

    #[test]
    fn a_block_cut_short_costs_a_photo_only_what_was_cut() {
        let mut block = exif_block(&[
            field(Tag::Make, "Testmaker"),
            field(Tag::DateTimeOriginal, "2021:03:04 05:06:07"),
        ]);
        for length in (0..block.len()).rev() {
            block.truncate(length);
            let read = details("1.jpg", &jpeg_with(6, 4, block.clone())).unwrap();
            assert_eq!((read.width, read.height), (6, 4), "{length} bytes");
        }
    }

    #[test]
    fn a_file_dated_before_1970_keeps_its_date() {
        let early = local_time(UNIX_EPOCH - Duration::from_secs(400 * 24 * 60 * 60)).unwrap();
        assert_eq!(early.year(), 1968);
    }

    #[test]
    fn a_year_beyond_four_digits_is_no_date() {
        let far = UNIX_EPOCH + Duration::from_secs(9000 * 366 * 24 * 60 * 60);
        assert_eq!(local_time(far), None);
        assert_eq!(taken_at(None, Some(far)), "1970-01-01T00:00:00");
    }

    #[test]
    fn a_photo_without_any_date_is_stored_at_the_start_of_1970() {
        assert_eq!(taken_at(None, None), "1970-01-01T00:00:00");
    }

    #[test]
    fn a_camera_is_its_make_and_model_without_the_make_twice() {
        for (make, model, expected) in [
            (Some("Apple"), Some("iPhone 15"), Some("Apple iPhone 15")),
            (Some("Canon"), Some("Canon EOS R5"), Some("Canon EOS R5")),
            (Some("NIKON"), Some("Nikon Z6"), Some("Nikon Z6")),
            (Some("Apple"), None, Some("Apple")),
            (None, Some("iPhone 15"), Some("iPhone 15")),
            (Some("  "), Some(" X100\t\n"), Some("X100")),
            (Some("a\u{7}b"), None, Some("a b")),
            (None, None, None),
        ] {
            let mut fields = vec![orientation(1)];
            fields.extend(make.map(|make| field(Tag::Make, make)));
            fields.extend(model.map(|model| field(Tag::Model, model)));
            assert_eq!(stated(&fields).camera.as_deref(), expected);
        }
        let long = stated(&[field(Tag::Model, &"x".repeat(5000))]);
        assert_eq!(long.camera.map(|name| name.len()), Some(MAX_CAMERA));
    }

    #[test]
    fn a_place_needs_both_coordinates_and_is_never_logged() {
        let latitude = || degrees(Tag::GPSLatitude, 12);
        let longitude = || degrees(Tag::GPSLongitude, 77);

        assert!(!stated(&[latitude()]).has_location);
        assert!(!stated(&[longitude()]).has_location);
        let logs = capture_logs(|| assert!(stated(&[latitude(), longitude()]).has_location));
        assert_eq!(logs, "");
    }

    #[test]
    fn what_is_no_picture_is_reported_as_unreadable() {
        let cut_heic = &PLAIN_HEIC[..40];
        let cut_jpeg = &jpeg(6, 4)[..10];
        let bmp = encoded_image(ImageFormat::Bmp, 6, 4);
        for (case, contents) in [
            ("a text", b"only a text file" as &[u8]),
            ("nothing", b""),
            ("three bytes", b"abc"),
            ("a cut HEIC", cut_heic),
            ("a cut JPEG", cut_jpeg),
            ("a video", b"\0\0\0\x14ftypqt  \0\0\0\0qt  "),
            ("a BMP", &bmp),
            ("no pixels", &jpeg_claiming(0, 8)),
        ] {
            let read = details("1.jpg", contents);
            assert_eq!(read, Err(ScanProblem::PictureUnreadable), "{case}");
        }
    }

    #[test]
    fn a_header_claiming_over_100_megapixels_is_too_large() {
        let at_most = details("1.jpg", &jpeg_claiming(10_000, 10_000)).unwrap();
        assert_eq!((at_most.width, at_most.height), (10_000, 10_000));

        for (width, height) in [(10_001, 10_000), (65_535, 65_535)] {
            assert_eq!(
                details("1.jpg", &jpeg_claiming(width, height)),
                Err(ScanProblem::PictureTooLarge),
                "{width} x {height}"
            );
        }
    }

    #[test]
    fn a_missing_file_is_unreadable_rather_than_no_picture() {
        let missing = TempDir::new().path().join("1.jpg");
        assert_eq!(read(&missing), Err(ScanProblem::FileUnreadable));
    }
}
