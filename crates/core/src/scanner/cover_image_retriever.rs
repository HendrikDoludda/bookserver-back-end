use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::{OwnedRwLockReadGuard, RwLock, RwLockWriteGuard};
use uuid::Uuid;

use crate::error_types::CoverImageError;

pub const DEFAULT_IMAGE: &str = "example-cover.png";

/// The fallback cover, compiled in so a new cover folder can be given it.
const DEFAULT_IMAGE_BYTES: &[u8] = include_bytes!("../../assets/example-cover.png");

/// The extensions a cover can have; an existing cover is looked for under each.
const COVER_EXTENSIONS: [&str; 4] = ["jpg", "png", "webp", "gif"];

/// Where covers are written and served from.
#[derive(Clone)]
pub struct Covers {
    /// The folder every cover file lies in; a row names a file in it.
    pub folder: PathBuf,
    /// Read-held by each cover written outside a scan until a row names it, write-held by a scan
    /// deleting the covers no row names.
    naming: Arc<RwLock<()>>,
}

/// A cover picture as the file it came from holds it, and the extension of its type.
#[derive(Debug, PartialEq)]
pub struct Picture {
    pub bytes: Vec<u8>,
    pub extension: &'static str,
}

impl Picture {
    /// `bytes` as a cover picture, the extension of its type read from what it holds, whatever its
    /// file is called: a JPEG, PNG, WebP or GIF, the types a cover is kept as; `None` otherwise.
    pub fn read(bytes: Vec<u8>) -> Option<Picture> {
        let extension = match image::guess_format(&bytes) {
            Ok(image::ImageFormat::Jpeg) => "jpg",
            Ok(image::ImageFormat::Png) => "png",
            Ok(image::ImageFormat::WebP) => "webp",
            Ok(image::ImageFormat::Gif) => "gif",
            _ => return None,
        };
        Some(Picture { bytes, extension })
    }
}

/// Proof that a scan deletes no unnamed cover meanwhile: held from writing a cover outside a scan
/// until a row names it. Clones hold it together.
#[derive(Clone)]
pub struct NamingGuard {
    _held: Arc<OwnedRwLockReadGuard<()>>,
}

impl Covers {
    /// Covers in `folder`, which is made if it is missing, and given the fallback cover
    /// ([`DEFAULT_IMAGE`]) if it lacks one; one it has is left as it is.
    // Kept with every symlink resolved: a directory being added is compared with it by real
    // location, which a missing folder doesn't have yet.
    pub fn in_folder(folder: &Path) -> io::Result<Self> {
        fs::create_dir_all(folder)?;
        let folder = fs::canonicalize(folder)?;
        if !folder.join(DEFAULT_IMAGE).exists() {
            write_whole(&folder, DEFAULT_IMAGE, DEFAULT_IMAGE_BYTES)
                .map_err(|_| io::Error::other("writing the fallback cover failed"))?;
        }
        Ok(Covers {
            folder,
            naming: Arc::default(),
        })
    }

    /// Covers in `folder`, which is neither made nor given the fallback cover.
    #[cfg(any(test, feature = "test-support"))]
    pub fn unmade(folder: PathBuf) -> Self {
        Covers {
            folder,
            naming: Arc::default(),
        }
    }

    /// The cover file a row names.
    pub fn path_of(&self, name: &str) -> PathBuf {
        self.folder.join(name)
    }

    /// The name of the cover written for a file that hashes to `hash`, under any extension; `None`
    /// when there is none.
    pub fn existing(&self, hash: &str) -> Option<String> {
        if hash.is_empty() {
            return None;
        }
        COVER_EXTENSIONS
            .iter()
            .map(|extension| format!("{hash}.{extension}"))
            .find(|name| self.folder.join(name).is_file())
    }

    /// Writes `picture`, the cover held by a file that hashes to `hash`, under that hash; answers
    /// its file name. `None` when it can't be written, which is logged.
    pub fn write_picture(&self, hash: &str, picture: &Picture) -> Option<String> {
        // Covers are named by the hash: without one, every such file would share one cover.
        if hash.is_empty() {
            return None;
        }
        write_cover(&self.folder, hash, picture.extension, &picture.bytes)
            .inspect_err(|error| tracing::error!("A cover can't be written: {error}"))
            .ok()
    }

    /// Waits until no scan is deleting unnamed covers, and keeps it so while the guard is held.
    pub async fn hold_naming(&self) -> NamingGuard {
        NamingGuard {
            _held: Arc::new(Arc::clone(&self.naming).read_owned().await),
        }
    }

    /// Waits until every cover written outside a scan is named, and keeps new ones from being
    /// written while the guard is held. Blocks the thread: for the scan's own.
    pub(crate) fn hold_deleting(&self) -> RwLockWriteGuard<'_, ()> {
        self.naming.blocking_write()
    }

    /// Writes `image`, a picture of the type `extension` names, under the hash of its bytes, so
    /// the same picture written twice is one file; answers its file name. For a cover written
    /// outside a scan: `naming` is held until a row names the file.
    pub fn write_named_by_hash(
        &self,
        image: &[u8],
        extension: &str,
        _naming: &NamingGuard,
    ) -> Result<String, CoverImageError> {
        write_cover(
            &self.folder,
            blake3::hash(image).to_hex().as_str(),
            extension,
            image,
        )
    }
}

fn write_cover(
    folder: &Path,
    hash: &str,
    extension: &str,
    data: &[u8],
) -> Result<String, CoverImageError> {
    let name = format!("{hash}.{extension}");
    write_whole(folder, &name, data)?;
    Ok(name)
}

/// Writes `data` to the file `name` in `folder`, made if it is missing, under a temporary name
/// first: the file is whole or absent.
pub fn write_whole(folder: &Path, name: &str, data: &[u8]) -> Result<(), CoverImageError> {
    create_folder(folder)?;
    // Renamed only once whole: a write cut short must not leave a file a later scan takes for a
    // finished cover. Two scans may write the same cover at once, so each has its own temp name.
    let partial = folder.join(format!(".{name}.{}.partial", Uuid::new_v4()));
    let written = fs::write(&partial, data).and_then(|()| fs::rename(&partial, folder.join(name)));
    if written.is_err() {
        let _ = fs::remove_file(&partial);
        return Err(CoverImageError::CoverCreationFailed);
    }
    Ok(())
}

fn create_folder(folder: &Path) -> Result<(), CoverImageError> {
    fs::create_dir_all(folder).map_err(|_| CoverImageError::GeneralError)
}

#[cfg(test)]
mod tests {
    use image::ImageFormat;

    use super::*;
    use crate::test_support::{encoded_image, TempDir};

    #[test]
    fn a_jpeg_png_webp_or_gif_is_a_picture_told_by_its_bytes_and_nothing_else_is() {
        for (format, extension) in [
            (ImageFormat::Jpeg, "jpg"),
            (ImageFormat::Png, "png"),
            (ImageFormat::WebP, "webp"),
            (ImageFormat::Gif, "gif"),
        ] {
            let bytes = encoded_image(format, 2, 2);
            assert_eq!(
                Picture::read(bytes.clone()),
                Some(Picture { bytes, extension }),
                "{format:?}"
            );
        }
        for bytes in [
            encoded_image(ImageFormat::Bmp, 2, 2),
            encoded_image(ImageFormat::Tiff, 2, 2),
            b"ID3 not a picture".to_vec(),
            Vec::new(),
        ] {
            assert_eq!(Picture::read(bytes), None);
        }
    }

    const HASH: &str = "0123abcd";

    fn covers_in(dir: &TempDir) -> Covers {
        Covers::unmade(dir.path().join("covers"))
    }

    fn png() -> Picture {
        Picture {
            bytes: b"a png".to_vec(),
            extension: "png",
        }
    }

    fn files_in(folder: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(folder)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn a_new_cover_folder_gets_the_fallback_cover_and_nothing_else() {
        let dir = TempDir::new();

        let covers = Covers::in_folder(&dir.path().join("covers")).unwrap();

        assert_eq!(files_in(&covers.folder), [DEFAULT_IMAGE]);
        assert_eq!(
            fs::read(covers.path_of(DEFAULT_IMAGE)).unwrap(),
            DEFAULT_IMAGE_BYTES
        );
        assert!(
            image::load_from_memory(DEFAULT_IMAGE_BYTES).is_ok(),
            "the compiled-in fallback is a readable image"
        );
    }

    #[test]
    fn a_fallback_cover_the_folder_has_is_left_as_it_is() {
        let dir = TempDir::new();
        dir.write(&format!("covers/{DEFAULT_IMAGE}"), b"one of its own");

        let covers = Covers::in_folder(&dir.path().join("covers")).unwrap();

        assert_eq!(
            fs::read(covers.path_of(DEFAULT_IMAGE)).unwrap(),
            b"one of its own"
        );
        assert_eq!(files_in(&covers.folder), [DEFAULT_IMAGE]);
    }

    #[test]
    fn a_books_cover_is_named_by_its_files_hash_and_renamed_into_place_once_whole() {
        let books = TempDir::new();
        let covers = covers_in(&books);
        let jpeg = Picture {
            bytes: b"a jpeg".to_vec(),
            extension: "jpg",
        };

        let names = [
            covers.write_picture(HASH, &png()),
            covers.write_picture("4567cdef", &jpeg),
        ];

        assert_eq!(
            names,
            [
                Some("0123abcd.png".to_string()),
                Some("4567cdef.jpg".to_string())
            ]
        );
        assert_eq!(fs::read(covers.path_of("0123abcd.png")).unwrap(), b"a png");
        assert_eq!(
            files_in(&covers.folder),
            ["0123abcd.png", "4567cdef.jpg"],
            "no temporary file is left"
        );
    }

    #[test]
    fn a_temporary_file_left_by_a_write_cut_short_is_not_taken_for_a_cover() {
        let books = TempDir::new();
        let covers = covers_in(&books);
        fs::create_dir_all(&covers.folder).unwrap();
        fs::write(covers.folder.join(".0123abcd.png.1234.partial"), b"half").unwrap();

        assert_eq!(covers.existing(HASH), None);
        assert_eq!(
            covers.write_picture(HASH, &png()).as_deref(),
            Some("0123abcd.png")
        );
        assert_eq!(fs::read(covers.path_of("0123abcd.png")).unwrap(), b"a png");
    }

    #[test]
    fn a_cover_written_before_is_found_under_any_of_its_extensions() {
        let books = TempDir::new();
        let covers = covers_in(&books);
        assert_eq!(covers.existing(HASH), None, "no folder yet");
        fs::create_dir_all(&covers.folder).unwrap();
        fs::write(covers.path_of("0123abcd.webp"), b"extracted before").unwrap();
        fs::write(covers.path_of("0123abcd.bmp"), b"never a cover's type").unwrap();

        assert_eq!(covers.existing(HASH).as_deref(), Some("0123abcd.webp"));
        assert_eq!(covers.existing("4567cdef"), None);
    }

    #[test]
    fn without_a_hash_there_is_no_cover_and_no_file_beside_the_folder() {
        let books = TempDir::new();
        let covers = covers_in(&books);

        assert_eq!(covers.existing(""), None);
        assert_eq!(covers.write_picture("", &png()), None);
        assert!(!covers.folder.exists());
        assert!(!books.path().join("covers.png").exists());
    }
}
