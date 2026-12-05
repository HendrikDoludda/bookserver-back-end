//! What admins put into an added directory: the names a folder or a file may take, the kinds of
//! file the scan reads, and how deep a folder may lie.

use std::{
    ffi::OsStr,
    path::{Component, Path},
};

use crate::{
    book_pages,
    error_types::UploadError,
    models::BookFormat,
    scanner::{comic_info, folder_scanner},
};

/// The most bytes a name may take.
// What APFS, ext4 and NTFS all take: NTFS counts 255 UTF-16 units, which 255 bytes of UTF-8 never
// exceed.
pub const MAX_NAME_BYTES: usize = 255;

/// How many folders deep below a directory's root an upload may go.
// Each level is one more folder a request reads and matches; a library nests a few — a publisher,
// a series, a volume.
pub const MAX_DEPTH: usize = 16;

/// How many bytes an upload's folders may take together, the `/`s between them included.
// macOS takes no path over 1024 bytes, so folders past it could never hold a file there.
pub const MAX_FOLDER_BYTES: usize = 1024;

/// What a file is to the scan, by its name.
#[derive(Debug)]
pub enum UploadKind {
    /// A PDF, EPUB or CBZ, which the scan stores as a book of its own.
    Book(BookFormat),
    /// A JPEG, PNG or WebP image, which makes the folder it lies in a book of pages.
    Page,
    /// A folder of pages' `ComicInfo.xml`, which the scan reads with the pages.
    ComicInfo,
}

/// What a file named `name` is to the scan, by the scanner's own lists, so an upload is only ever
/// what a scan catalogs: 400 `invalid_file_name` for a name a new file can't take,
/// `unsupported_file_type` for a file the scan doesn't read.
pub fn file_kind(name: &str) -> Result<UploadKind, UploadError> {
    if !is_valid_new_name(name) {
        return Err(UploadError::InvalidFileName);
    }
    if let Some(format) = folder_scanner::book_format(Path::new(name)) {
        Ok(UploadKind::Book(format))
    } else if book_pages::page_media_type(name).is_some() {
        Ok(UploadKind::Page)
    } else if name.eq_ignore_ascii_case(comic_info::FILE_NAME) {
        Ok(UploadKind::ComicInfo)
    } else {
        Err(UploadError::UnsupportedFileType)
    }
}

/// The folders `folder` names, `/` between them, from the directory's root down — none for the
/// root itself; the empty names a leading, trailing or doubled `/` leaves are skipped. 400
/// `invalid_folder_name` for a name the scan wouldn't read — hidden, `.` or `..`, or no plain name
/// on this system — and past [`MAX_DEPTH`] folders or [`MAX_FOLDER_BYTES`]. That is all an existing
/// folder has to pass; a missing one, which the server would make, must also pass
/// [`is_valid_new_name`].
pub fn folder_names(folder: &str) -> Result<Vec<&str>, UploadError> {
    let names: Vec<&str> = folder.split('/').filter(|name| !name.is_empty()).collect();
    let bytes = names.iter().map(|name| name.len()).sum::<usize>() + names.len().saturating_sub(1);
    if names.len() > MAX_DEPTH
        || bytes > MAX_FOLDER_BYTES
        || !names.iter().all(|name| is_plain_visible(name))
    {
        return Err(UploadError::InvalidFolderName);
    }
    Ok(names)
}

/// Whether `name` may name a folder the server makes or a file it stores: 1 to
/// [`MAX_NAME_BYTES`] bytes; not hidden — no leading `.`, not `@eaDir` — so the scan reads it;
/// without `\ / : * ? " < > |` or a control or bidi character; ending in no space or dot; and none
/// of the device names Windows keeps. The rules hold on every system the server runs on, so a
/// library can move from any one to another.
pub fn is_valid_new_name(name: &str) -> bool {
    (1..=MAX_NAME_BYTES).contains(&name.len())
        && !folder_scanner::is_hidden(OsStr::new(name))
        && !name.contains(is_forbidden)
        && !name.ends_with([' ', '.'])
        && !is_device_name(name)
}

/// Whether `name` is one plain name on this system — no `.` or `..`, no drive, no path — and one
/// the scan reads, as it isn't hidden.
fn is_plain_visible(name: &str) -> bool {
    let mut components = Path::new(name).components();
    let plain = matches!(
        (components.next(), components.next()),
        (Some(Component::Normal(only)), None) if only == name
    );
    plain && !folder_scanner::is_hidden(OsStr::new(name))
}

/// A character no new name may hold: one a system keeps for its paths — `\ / : * ? " < > |` — a
/// control character, or one that turns the direction text runs in, with which a name could pose
/// as another.
fn is_forbidden(c: char) -> bool {
    matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
        || c.is_control()
        || matches!(
            c,
            '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
        )
}

/// Whether `name` is a device name Windows keeps — `CON`, `PRN`, `AUX`, `NUL`, `CONIN$`,
/// `CONOUT$`, or `COM` or `LPT` with a digit or `¹`, `²` or `³` — in any case, whatever follows a
/// dot.
fn is_device_name(name: &str) -> bool {
    // Windows reads such a name up to its first dot, without the spaces before it: `nul .txt` is NUL.
    let device = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end_matches(' ')
        .to_ascii_uppercase();
    match device.as_str() {
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$" => true,
        _ => ["COM", "LPT"].into_iter().any(|port| {
            device.strip_prefix(port).is_some_and(|number| {
                matches!(
                    number,
                    "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                )
            })
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_name_holds_no_character_a_system_keeps_nor_a_control_or_bidi_one() {
        let forbidden = [
            '\\', '/', ':', '*', '?', '"', '<', '>', '|', '\0', '\t', '\u{1F}', '\u{7F}', '\u{85}',
            '\u{061C}', '\u{200E}', '\u{200F}', '\u{202A}', '\u{202E}', '\u{2066}', '\u{2069}',
        ];
        for c in forbidden {
            assert!(!is_valid_new_name(&format!("Berserk{c}v01.cbz")), "{c:?}");
        }
        for name in [
            "Berserk v01.cbz",
            "Ärger",
            "ベルセルク 第1巻",
            "Vol. 1",
            " Berserk",
            "a.b.c",
            "@eaDir2",
            "Saga #12 (2014) [Digital].cbz",
            "Berserk – Deluxe & Co!",
        ] {
            assert!(is_valid_new_name(name), "{name}");
        }
    }

    #[test]
    fn a_new_name_is_not_hidden_and_ends_in_no_space_or_dot() {
        for name in [
            "",
            ".",
            "..",
            ".hidden",
            "._Berserk v01.cbz",
            "@eaDir",
            "Vol. 1.",
            "Berserk ",
            "Berserk v01.cbz.",
        ] {
            assert!(!is_valid_new_name(name), "{name:?}");
        }
    }

    #[test]
    fn a_new_name_is_no_windows_device_in_any_case_and_with_any_extension() {
        for name in [
            "CON",
            "con",
            "Prn",
            "aux.cbz",
            "NUL.tar.gz",
            "nul .txt",
            "CONIN$",
            "conout$.log",
            "COM0",
            "com9.pdf",
            "LPT1",
            "lpt¹",
            "Lpt³.epub",
            "COM²",
        ] {
            assert!(!is_valid_new_name(name), "{name}");
        }
        for name in [
            "CONSOLE",
            "icon.png",
            "con-man.cbz",
            "COM10",
            "LPT",
            "comic.cbz",
            "Nullpunkt.pdf",
            "AUX2",
        ] {
            assert!(is_valid_new_name(name), "{name}");
        }
    }

    #[test]
    fn a_new_name_takes_up_to_255_bytes_however_many_letters_they_are() {
        // "ä" takes two bytes, "ベ" three.
        assert!(is_valid_new_name(&format!("{}a", "ä".repeat(127))));
        assert!(!is_valid_new_name(&"ä".repeat(128)));
        assert!(is_valid_new_name(&"ベ".repeat(85)));
        assert!(!is_valid_new_name(&"ベ".repeat(86)));
        assert!(is_valid_new_name(&"a".repeat(255)));
        assert!(!is_valid_new_name(&"a".repeat(256)));
    }

    #[test]
    fn a_file_is_a_book_a_page_or_comic_info_by_its_name_in_any_case() {
        assert!(matches!(
            file_kind("Berserk v01.CBZ"),
            Ok(UploadKind::Book(BookFormat::Cbz))
        ));
        assert!(matches!(
            file_kind("Dune.Epub"),
            Ok(UploadKind::Book(BookFormat::Epub))
        ));
        assert!(matches!(
            file_kind("Report.PDF"),
            Ok(UploadKind::Book(BookFormat::Pdf))
        ));
        for name in ["001.jpg", "002.JPEG", "003.png", "004.WebP"] {
            assert!(matches!(file_kind(name), Ok(UploadKind::Page)), "{name}");
        }
        for name in ["ComicInfo.xml", "comicinfo.XML"] {
            assert!(
                matches!(file_kind(name), Ok(UploadKind::ComicInfo)),
                "{name}"
            );
        }
    }

    #[test]
    fn a_file_the_scan_does_not_read_is_refused_and_a_bad_name_before_that() {
        for name in [
            "Berserk v01.cbr",
            "Berserk v01.cbz.part",
            "README",
            "cover.gif",
            "Info.xml",
            "notes.txt",
        ] {
            assert!(
                matches!(file_kind(name), Err(UploadError::UnsupportedFileType)),
                "{name}"
            );
        }
        for name in [
            "",
            ".Berserk v01.cbz",
            "Berserk v01.cbz.",
            "CON.cbz",
            "Berserk:v01.cbz",
            "notes.txt ",
        ] {
            assert!(
                matches!(file_kind(name), Err(UploadError::InvalidFileName)),
                "{name:?}"
            );
        }
    }

    #[test]
    fn a_folder_path_names_its_folders_and_an_existing_one_only_has_to_be_visible() {
        assert!(folder_names("").unwrap().is_empty(), "the directory's root");
        assert!(
            folder_names("/").unwrap().is_empty(),
            "the directory's root"
        );
        assert_eq!(
            folder_names("Berserk/Vol. 1.").unwrap(),
            ["Berserk", "Vol. 1."],
            "a folder made elsewhere, ending in a dot, can be chosen"
        );
        assert_eq!(
            folder_names("/Berserk//Vol 2/").unwrap(),
            ["Berserk", "Vol 2"]
        );
        for folder in [
            "..",
            "Berserk/../..",
            "./Berserk",
            ".hidden/Berserk",
            "Berserk/@eaDir",
        ] {
            assert!(
                matches!(folder_names(folder), Err(UploadError::InvalidFolderName)),
                "{folder}"
            );
        }
    }

    #[test]
    fn a_folder_path_goes_16_folders_and_1024_bytes_deep_at_most() {
        let levels = |count: usize| vec!["a"; count].join("/");
        assert_eq!(folder_names(&levels(16)).unwrap().len(), 16);
        assert!(matches!(
            folder_names(&levels(17)),
            Err(UploadError::InvalidFolderName)
        ));

        // Ten names of 100 bytes and one of `last`, with the ten `/` between them.
        let long = |last: usize| {
            let mut names = vec!["a".repeat(100); 10];
            names.push("b".repeat(last));
            names.join("/")
        };
        assert_eq!(long(14).len(), 1024);
        assert_eq!(folder_names(&long(14)).unwrap().len(), 11);
        assert!(matches!(
            folder_names(&long(15)),
            Err(UploadError::InvalidFolderName)
        ));
        assert_eq!(
            folder_names(&format!("/{}/", long(14))).unwrap().len(),
            11,
            "slashes around the path aren't counted"
        );
    }
}
