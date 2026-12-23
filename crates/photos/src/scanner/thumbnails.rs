//! The small picture of each photo that lists show: a JPEG named by the hash of the photo's file, in
//! a folder of its own in the data folder.

use std::{
    collections::HashSet,
    error::Error,
    fs::{self, File},
    io::{self, BufReader},
    path::{Path, PathBuf},
};

use image::{
    codecs::jpeg::JpegEncoder, imageops::FilterType, metadata::Orientation, DynamicImage,
    ImageDecoder, ImageEncoder, ImageReader, RgbImage, RgbaImage,
};
use tracing::{info, warn};

use crate::scanner::photo_details::{self, MAX_PIXELS};
use bookserver_core::{
    data_models::scan_model::ScanProblem,
    database_related_scripts::db::logged,
    db::Database,
    error_types::{AppErrors, DatabaseError},
    scanner::{cover_image_retriever::write_whole, heartbeat::Heartbeat},
};

const FOLDER: &str = "photos_thumbnails";

/// The most pixels on a thumbnail's longer side: a tile of a phone's grid, sharp at 3 pixels a
/// point.
const LONGER_SIDE: u32 = 512;

const QUALITY: u8 = 80;

/// The most memory a picture is unpacked into: `MAX_PIXELS` at 4 bytes each.
const MAX_BYTES: u64 = MAX_PIXELS * 4;

/// The threads a HEIC is unpacked on: few enough that a small server still answers meanwhile.
const HEIC_THREADS: usize = 4;

/// The largest colour profile copied into a thumbnail; a camera's or phone's is under 4 KB.
const MAX_PROFILE_BYTES: usize = 64 * 1024;

/// Where the thumbnails lie.
pub struct Thumbnails {
    folder: PathBuf,
}

impl Thumbnails {
    /// The thumbnails of the photos `db` stores.
    pub fn of(db: &Database) -> Self {
        Thumbnails {
            folder: db.folder().join(FOLDER),
        }
    }

    pub fn folder(&self) -> &Path {
        &self.folder
    }

    /// The thumbnail of a photo whose file hashes to `hash`.
    pub fn path_of(&self, hash: &str) -> PathBuf {
        self.folder.join(name_of(hash))
    }

    /// Makes the thumbnail of the photo at `path`, whose file hashes to `hash`, unless there is
    /// one; a problem, logged, when it can't be made. Nothing is written once the worker gave up
    /// on the scan.
    pub fn make_missing(
        &self,
        path: &Path,
        hash: &str,
        heartbeat: &Heartbeat,
    ) -> Result<(), ScanProblem> {
        if self.path_of(hash).is_file() {
            return Ok(());
        }
        let failed = |error: Box<dyn Error>| {
            warn!("no thumbnail of {path:?} can be made: {error}");
            ScanProblem::ThumbnailFailed
        };
        let thumbnail = thumbnail(path).map_err(failed)?;
        heartbeat.beat();
        if heartbeat.given_up() {
            return Err(ScanProblem::Stalled);
        }
        write_whole(&self.folder, &name_of(hash), &thumbnail).map_err(|error| failed(error.into()))
    }

    /// Deletes every file in the folder that isn't the thumbnail of a photo `db` stores.
    // Only a scan writes thumbnails, and scans run one at a time, so none is waiting for its row.
    pub fn remove_unnamed(
        &self,
        db: &Database,
        heartbeat: &Heartbeat,
    ) -> Result<(), Box<dyn Error>> {
        let entries = match fs::read_dir(&self.folder) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            entries => entries?,
        };
        let named = names(db)?;
        let mut removed = 0;
        for entry in entries {
            let entry = entry?;
            let kept = entry
                .file_name()
                .to_str()
                .is_some_and(|name| named.contains(name));
            if !kept && entry.file_type()?.is_file() {
                heartbeat.check()?;
                fs::remove_file(entry.path())?;
                removed += 1;
            }
        }
        if removed > 0 {
            info!("{removed} thumbnails of photos no longer stored were deleted");
        }
        Ok(())
    }
}

fn name_of(hash: &str) -> String {
    format!("{hash}.jpg")
}

/// The name of every stored photo's thumbnail.
fn names(db: &Database) -> Result<HashSet<String>, AppErrors> {
    db.read_now(|conn| {
        let mut hashes = conn
            .prepare("SELECT DISTINCT file_hash FROM photos_items")
            .map_err(logged(
                "reading",
                "photos_items",
                DatabaseError::TaskPreparationFailure,
            ))?;
        let names = hashes
            .query_map([], |row| Ok(name_of(&row.get::<_, String>(0)?)))
            .and_then(|rows| rows.collect())
            .map_err(logged(
                "reading",
                "photos_items",
                DatabaseError::QueryFailure,
            ))?;
        Ok(names)
    })
}

/// A photo made small, and the colour profile its pixels are in; `None` for sRGB.
struct Small {
    picture: RgbImage,
    profile: Option<Vec<u8>>,
}

/// The photo at `path` as a small, upright JPEG without its EXIF, so without its place.
fn thumbnail(path: &Path) -> Result<Vec<u8>, Box<dyn Error>> {
    let (file, heic) = photo_details::open(path)?;
    let Small { picture, profile } = if heic {
        small_heic(file)?
    } else {
        small_picture(file)?
    };
    let mut bytes = Vec::new();
    let mut encoder = JpegEncoder::new_with_quality(&mut bytes, QUALITY);
    if let Some(profile) = profile {
        encoder.set_icc_profile(profile)?;
    }
    encoder.encode_image(&picture)?;
    Ok(bytes)
}

/// A HEIC, small, its colours sRGB; `heifer` turns it as its container says.
fn small_heic(file: File) -> Result<Small, Box<dyn Error>> {
    let decode = heifer::Options::new()
        .with_max_threads(HEIC_THREADS)
        .with_max_pixels(MAX_PIXELS)
        .with_fallback_to_coded_color(true);
    let options = heifer::PreviewOptions::new(LONGER_SIDE, LONGER_SIDE)
        .with_decode_options(decode)
        .with_max_canvas_pixels(MAX_PIXELS);
    let small = heifer::decode_reader_preview_rgba8(BufReader::new(file), &options)?;
    let picture = RgbaImage::from_raw(small.width, small.height, small.data)
        .ok_or("its pixels don't fill its size")?;
    Ok(Small {
        picture: on_white(DynamicImage::ImageRgba8(picture)).into_rgb8(),
        profile: None,
    })
}

/// A JPEG, PNG, WebP or GIF, small and turned upright.
fn small_picture(file: File) -> Result<Small, Box<dyn Error>> {
    let mut decoder = ImageReader::new(BufReader::new(file))
        .with_guessed_format()?
        .into_decoder()?;
    let (width, height) = decoder.dimensions();
    if u64::from(width) * u64::from(height) > MAX_PIXELS || decoder.total_bytes() > MAX_BYTES {
        return Err(format!("{width} x {height} pixels are too many to unpack").into());
    }
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let profile = decoder
        .icc_profile()
        .ok()
        .flatten()
        .filter(|profile| fits_rgb(profile));
    let picture = DynamicImage::from_decoder(decoder)?;
    // Before it is shrunk, which would mix the unseen colour of clear pixels into their neighbours.
    let mut small = shrunk(on_white(picture));
    small.apply_orientation(orientation);
    Ok(Small {
        picture: small.into_rgb8(),
        profile,
    })
}

/// Whether `profile` describes RGB, as a thumbnail's pixels are — a grey or a CMYK photo's
/// describes the pixels it had — and is of a sane size.
fn fits_rgb(profile: &[u8]) -> bool {
    profile.get(16..20) == Some(b"RGB ") && profile.len() <= MAX_PROFILE_BYTES
}

/// `picture` with what shows through it white: a JPEG has no transparency.
// In place: a copy of the largest picture would take another 300 MB.
fn on_white(picture: DynamicImage) -> DynamicImage {
    if !picture.color().has_alpha() {
        return picture;
    }
    let mut picture = picture.into_rgba8();
    for pixel in picture.pixels_mut() {
        let [red, green, blue, alpha] = pixel.0.map(u32::from);
        let blend = |colour: u32| ((colour * alpha + 255 * (255 - alpha) + 127) / 255) as u8;
        pixel.0 = [blend(red), blend(green), blend(blue), 255];
    }
    DynamicImage::ImageRgba8(picture)
}

/// `picture` with at most [`LONGER_SIDE`] pixels on its longer side, never enlarged.
fn shrunk(picture: DynamicImage) -> DynamicImage {
    let longer = picture.width().max(picture.height());
    if longer <= LONGER_SIDE {
        picture
    } else if longer < 2 * LONGER_SIDE {
        // `thumbnail` gives each pixel to one of the result's: jagged when they are nearly as many.
        picture.resize(LONGER_SIDE, LONGER_SIDE, FilterType::Triangle)
    } else {
        picture.thumbnail(LONGER_SIDE, LONGER_SIDE)
    }
}

#[cfg(test)]
mod tests {
    use bookserver_core::test_support::{encoded_image, TempDir};
    use exif::Tag;
    use image::{
        codecs::{png::PngEncoder, webp::WebPEncoder},
        ExtendedColorType, ImageFormat, Rgb, Rgba,
    };

    use super::*;
    use crate::test_support::{
        degrees, exif_block, jpeg_claiming, orientation, text, PLAIN_HEIC, TURNED_HEIC,
    };

    /// The thumbnail of a file holding `contents`, as written and unpacked.
    fn made(contents: &[u8]) -> (Vec<u8>, RgbImage) {
        let bytes = thumbnail(&TempDir::new().write("photo", contents)).unwrap();
        assert_eq!(image::guess_format(&bytes).unwrap(), ImageFormat::Jpeg);
        let picture = image::load_from_memory(&bytes).unwrap().into_rgb8();
        (bytes, picture)
    }

    /// 40 by 20 pixels, blue but for its top left quarter, which is red.
    fn marked() -> RgbImage {
        RgbImage::from_fn(40, 20, |x, y| {
            Rgb(if x < 20 && y < 10 {
                [255, 0, 0]
            } else {
                [0, 0, 255]
            })
        })
    }

    /// `picture` through `encoder`, with the EXIF block and the colour profile given.
    fn encode(
        mut encoder: impl ImageEncoder,
        picture: &RgbImage,
        exif: Option<Vec<u8>>,
        profile: Option<Vec<u8>>,
    ) {
        if let Some(exif) = exif {
            encoder.set_exif_metadata(exif).unwrap();
        }
        if let Some(profile) = profile {
            encoder.set_icc_profile(profile).unwrap();
        }
        let (width, height) = picture.dimensions();
        encoder
            .write_image(picture, width, height, ExtendedColorType::Rgb8)
            .unwrap();
    }

    fn jpeg_of(picture: &RgbImage, exif: Option<Vec<u8>>, profile: Option<Vec<u8>>) -> Vec<u8> {
        let mut bytes = Vec::new();
        encode(JpegEncoder::new(&mut bytes), picture, exif, profile);
        bytes
    }

    /// Whether each corner is red: top left, top right, bottom left, bottom right.
    fn red_corners(picture: &RgbImage) -> [bool; 4] {
        let (right, bottom) = (picture.width() - 4, picture.height() - 4);
        [(3, 3), (right, 3), (3, bottom), (right, bottom)].map(|(x, y)| {
            let Rgb([red, _, blue]) = *picture.get_pixel(x, y);
            red > 200 && blue < 60
        })
    }

    /// A colour profile's first bytes, for pixels in `space`, of `length` bytes.
    fn profile(space: &[u8; 4], length: usize) -> Vec<u8> {
        let mut profile = vec![7; length];
        profile[16..20].copy_from_slice(space);
        profile
    }

    fn profile_of(jpeg: &[u8]) -> Option<Vec<u8>> {
        ImageReader::with_format(io::Cursor::new(jpeg), ImageFormat::Jpeg)
            .into_decoder()
            .unwrap()
            .icc_profile()
            .unwrap()
    }

    #[test]
    fn every_format_gets_a_jpeg_of_at_most_512_pixels_a_side() {
        for format in [
            ImageFormat::Jpeg,
            ImageFormat::Png,
            ImageFormat::WebP,
            ImageFormat::Gif,
        ] {
            for (width, height, expected) in [
                (2048, 1024, (512, 256)),
                (1000, 2000, (256, 512)),
                (600, 300, (512, 256)),
                (513, 513, (512, 512)),
                (512, 100, (512, 100)),
                (30, 20, (30, 20)),
                (3000, 1, (512, 1)),
            ] {
                let (_, small) = made(&encoded_image(format, width, height));
                assert_eq!(small.dimensions(), expected, "{format:?} {width}x{height}");
            }
        }
        assert_eq!(made(PLAIN_HEIC).1.dimensions(), (64, 48));
    }

    #[test]
    fn each_exif_orientation_is_turned_upright() {
        let [top_left, top_right, bottom_left, bottom_right] = [
            [true, false, false, false],
            [false, true, false, false],
            [false, false, true, false],
            [false, false, false, true],
        ];
        for (turn, red) in [
            (1, top_left),
            (2, top_right),
            (3, bottom_right),
            (4, bottom_left),
            (5, top_left),
            (6, top_right),
            (7, bottom_right),
            (8, bottom_left),
        ] {
            let exif = exif_block(&[orientation(turn)]);
            let (_, small) = made(&jpeg_of(&marked(), Some(exif.clone()), None));
            let size = if turn >= 5 { (20, 40) } else { (40, 20) };
            assert_eq!(small.dimensions(), size, "orientation {turn}");
            assert_eq!(red_corners(&small), red, "orientation {turn}");

            let [mut png, mut webp] = [Vec::new(), Vec::new()];
            let encoder = PngEncoder::new(&mut png);
            encode(encoder, &marked(), Some(exif.clone()), None);
            let encoder = WebPEncoder::new_lossless(&mut webp);
            encode(encoder, &marked(), Some(exif), None);
            assert_eq!(red_corners(&made(&png).1), red, "a PNG, {turn}");
            assert_eq!(red_corners(&made(&webp).1), red, "a WebP, {turn}");
        }
    }

    #[test]
    fn a_turned_heic_is_turned_once() {
        let upright = made(PLAIN_HEIC).1;
        let turned = made(TURNED_HEIC).1;

        assert_eq!(turned.dimensions(), (48, 64));
        // Both fixtures hold one picture; the second is shown turned to the right by 90°.
        let expected = image::imageops::rotate90(&upright);
        for (is, should) in turned.iter().zip(expected.iter()) {
            assert!(is.abs_diff(*should) < 60, "{is} is far from {should}");
        }
    }

    #[test]
    fn what_shows_through_a_picture_is_white() {
        let clear = RgbaImage::from_fn(1200, 40, |x, _| {
            Rgba(match x {
                0..400 => [0, 0, 0, 0],
                400..800 => [0, 0, 0, 255],
                _ => [0, 0, 0, 128],
            })
        });
        let dir = TempDir::new();
        let path = dir.write("1.png", b"");
        clear.save(&path).unwrap();

        let (_, small) = made(&fs::read(&path).unwrap());

        for (x, expected) in [(50, 255_u8), (256, 0), (450, 127)] {
            for channel in small.get_pixel(x, 8).0 {
                assert!(channel.abs_diff(expected) < 6, "{channel} at {x}");
            }
        }
    }

    #[test]
    fn a_colour_profile_of_rgb_pixels_is_kept_and_any_other_left_out() {
        let kept = profile(b"RGB ", 600);
        let (bytes, _) = made(&jpeg_of(&marked(), None, Some(kept.clone())));
        assert_eq!(profile_of(&bytes), Some(kept));

        for other in [
            profile(b"GRAY", 600),
            profile(b"CMYK", 600),
            profile(b"RGB ", MAX_PROFILE_BYTES + 1),
            vec![1, 2, 3],
        ] {
            let (bytes, _) = made(&jpeg_of(&marked(), None, Some(other)));
            assert_eq!(profile_of(&bytes), None);
        }
    }

    #[test]
    fn a_thumbnail_holds_no_exif_and_so_no_place() {
        let exif = exif_block(&[
            text(Tag::Make, "Testmaker"),
            degrees(Tag::GPSLatitude, 12),
            degrees(Tag::GPSLongitude, 77),
        ]);
        let photo = jpeg_of(&marked(), Some(exif), None);
        for contents in [photo.as_slice(), TURNED_HEIC] {
            let holds = |bytes: &[u8], text: &[u8]| bytes.windows(text.len()).any(|at| at == text);
            assert!(holds(contents, b"Testmaker"));
            let (bytes, _) = made(contents);
            assert!(!holds(&bytes, b"Exif") && !holds(&bytes, b"Testmaker"));
        }
    }

    #[test]
    fn what_cant_be_unpacked_or_is_too_large_is_an_error() {
        let png = encoded_image(ImageFormat::Png, 200, 200);
        for (case, contents) in [
            ("no picture", b"only a text file" as &[u8]),
            ("a cut PNG", &png[..png.len() / 2]),
            ("a cut HEIC", &PLAIN_HEIC[..PLAIN_HEIC.len() - 60]),
            ("too many pixels", &jpeg_claiming(10_001, 10_000)),
        ] {
            let path = TempDir::new();
            let path = path.write("photo", contents);
            assert!(thumbnail(&path).is_err(), "{case}");
        }
    }
}
