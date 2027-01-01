//! The names of the files and folders the server makes in an added directory, and placing a file
//! there: the rules every module that writes shares.

use std::{
    cmp::Ordering,
    ffi::OsStr,
    fs, io,
    path::{Component, Path},
    time::Duration,
};

use crate::scanner::scan;

/// The most bytes a name may take.
// What APFS, ext4 and NTFS all take: NTFS counts 255 UTF-16 units, which 255 bytes of UTF-8 never
// exceed.
pub const MAX_NAME_BYTES: usize = 255;

/// The most bytes a file's whole path may take: its directory's own path, the folders and its name.
// macOS opens no longer path — its limit of 1024 counts the zero byte that ends one — and the limit
// holds on every system, so a library can move to a Mac.
pub const MAX_PATH_BYTES: usize = 1023;

/// How two names sort: `2.jpg` before `10.jpg`, and case only decides between names that differ in
/// nothing else.
pub fn natural_order(a: &str, b: &str) -> Ordering {
    natord::compare_ignore_case(a, b).then_with(|| a.cmp(b))
}

/// Whether `name` may name a folder the server makes or a file it stores: 1 to
/// [`MAX_NAME_BYTES`] bytes; not hidden — no leading `.`, not `@eaDir` in any case — so the scan
/// reads it; without `\ / : * ? " < > |` or a control or bidi character; ending in no space or
/// dot; and none of the device names Windows keeps. The rules hold on every system the server runs
/// on, so a library can move from any one to another.
pub fn is_valid_new_name(name: &str) -> bool {
    (1..=MAX_NAME_BYTES).contains(&name.len())
        && !scan::is_hidden(OsStr::new(name))
        // On a drive that ignores case, a new `@EADIR` would be the NAS's hidden `@eaDir`.
        && !name.eq_ignore_ascii_case("@eaDir")
        && !name.contains(is_forbidden)
        && !name.ends_with([' ', '.'])
        && !is_device_name(name)
}

/// Whether `name` is one plain name on this system — no `.` or `..`, no drive, no path — and one
/// the scan reads, as it isn't hidden.
pub fn is_plain_visible(name: &str) -> bool {
    let mut components = Path::new(name).components();
    let plain = matches!(
        (components.next(), components.next()),
        (Some(Component::Normal(only)), None) if only == name
    );
    plain && !scan::is_hidden(OsStr::new(name))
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

/// Renames `from` over `to` — three tries on Windows, where a virus scanner may hold a new file
/// for a moment.
pub fn rename_over(from: &Path, to: &Path) -> io::Result<()> {
    let tries = if cfg!(windows) { 3 } else { 1 };
    let mut renamed = fs::rename(from, to);
    for _ in 1..tries {
        if renamed.is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
        renamed = fs::rename(from, to);
    }
    renamed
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
            "@EADIR",
            "@eadir",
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
}
