//! What the server and a PDF helper say to each other over the helper's stdin and stdout: messages
//! of one byte that names their kind, four that count their bytes, and those bytes.

use std::{
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

use crate::scanner::file_details::Wanted;

/// The largest cover an answer may hold: a page of 1000 by 2000 pixels is 6 MB before it is a JPEG.
const MAX_COVER: u32 = 16 * 1024 * 1024;

/// The most bytes of any other message: far beyond the longest path a system takes.
const MAX_TEXT: u32 = 256 * 1024;

/// The most bytes of an error's text that are sent.
const MAX_REASON: usize = 2_000;

/// What a helper says.
#[derive(Debug, PartialEq)]
pub enum Answer {
    /// Its first word: PDFium is loaded, from here.
    Ready(String),
    /// Its first and last word: there is no PDFium, for this reason.
    NoPdfium(String),
    /// It is still reading.
    Alive,
    /// How many pages the PDF has.
    Pages(u32),
    /// Its first page as a JPEG.
    Cover(Vec<u8>),
    /// Something of the PDF can't be read, for this reason: the document, or its cover.
    Broken(String),
    /// The file system failed opening or reading the file. Nothing more follows on it.
    Unreadable(String),
    /// Nothing more follows on this PDF.
    Done,
}

impl Answer {
    pub fn write(&self, to: &mut impl Write) -> io::Result<()> {
        let pages;
        let (kind, bytes): (u8, &[u8]) = match self {
            Answer::Ready(place) => (b'R', cut(place)),
            Answer::NoPdfium(reason) => (b'N', cut(reason)),
            Answer::Alive => (b'A', &[]),
            Answer::Pages(count) => {
                pages = count.to_le_bytes();
                (b'P', &pages)
            }
            Answer::Cover(jpeg) => (b'C', jpeg),
            Answer::Broken(reason) => (b'B', cut(reason)),
            Answer::Unreadable(reason) => (b'U', cut(reason)),
            Answer::Done => (b'D', &[]),
        };
        write_message(to, kind, bytes)
    }

    /// The next answer; an error at the end of `from`, and for anything a helper never says.
    pub fn read(from: &mut impl Read) -> io::Result<Answer> {
        let (kind, bytes) = read_message(from, |kind| match kind {
            b'C' => MAX_COVER,
            _ => MAX_TEXT,
        })?;
        let text = |bytes: Vec<u8>| String::from_utf8_lossy(&bytes).into_owned();
        Ok(match (kind, bytes) {
            (b'R', place) => Answer::Ready(text(place)),
            (b'N', reason) => Answer::NoPdfium(text(reason)),
            (b'A', _) => Answer::Alive,
            (b'P', count) => Answer::Pages(u32::from_le_bytes(
                count.try_into().map_err(|_| nonsense())?,
            )),
            (b'C', jpeg) => Answer::Cover(jpeg),
            (b'B', reason) => Answer::Broken(text(reason)),
            (b'U', reason) => Answer::Unreadable(text(reason)),
            (b'D', _) => Answer::Done,
            _ => return Err(nonsense()),
        })
    }
}

/// Asks a helper for what is `wanted` of the PDF at `path`.
pub fn write_request(to: &mut impl Write, path: &Path, wanted: Wanted) -> io::Result<()> {
    let mut bytes = vec![u8::from(wanted.facts), u8::from(wanted.cover)];
    bytes.extend(path_bytes(path));
    write_message(to, b'?', &bytes)
}

/// The next PDF asked for; `None` once the server closed `from`.
pub fn read_request(from: &mut impl Read) -> io::Result<Option<(PathBuf, Wanted)>> {
    let bytes = match read_message(from, |_| MAX_TEXT) {
        Ok((b'?', bytes)) => bytes,
        Ok(_) => return Err(nonsense()),
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(error) => return Err(error),
    };
    let [facts, cover, path @ ..] = bytes.as_slice() else {
        return Err(nonsense());
    };
    let wanted = Wanted {
        facts: *facts != 0,
        cover: *cover != 0,
    };
    Ok(Some((path_of(path), wanted)))
}

fn write_message(to: &mut impl Write, kind: u8, bytes: &[u8]) -> io::Result<()> {
    let length = u32::try_from(bytes.len()).map_err(|_| nonsense())?;
    to.write_all(&[kind])?;
    to.write_all(&length.to_le_bytes())?;
    to.write_all(bytes)?;
    to.flush()
}

/// The next message's kind and bytes, which `most` bounds by its kind.
fn read_message(from: &mut impl Read, most: impl Fn(u8) -> u32) -> io::Result<(u8, Vec<u8>)> {
    let mut head = [0; 5];
    from.read_exact(&mut head)?;
    let [kind, length @ ..] = head;
    let length = u32::from_le_bytes(length);
    if length > most(kind) {
        return Err(nonsense());
    }
    let mut bytes = Vec::new();
    from.take(length.into()).read_to_end(&mut bytes)?;
    if bytes.len() as u64 != u64::from(length) {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok((kind, bytes))
}

fn nonsense() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "it is no message of a PDF helper",
    )
}

/// The start of `text`, as much as is sent of it.
fn cut(text: &str) -> &[u8] {
    &text.as_bytes()[..text.len().min(MAX_REASON)]
}

// A path as its system holds it: a file's name need not be UTF-8.
#[cfg(unix)]
fn path_bytes(path: &Path) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt;
    path.as_os_str().as_bytes().to_vec()
}

#[cfg(unix)]
fn path_of(bytes: &[u8]) -> PathBuf {
    use std::os::unix::ffi::OsStrExt;
    std::ffi::OsStr::from_bytes(bytes).into()
}

#[cfg(windows)]
fn path_bytes(path: &Path) -> Vec<u8> {
    use std::os::windows::ffi::OsStrExt;
    path.as_os_str()
        .encode_wide()
        .flat_map(u16::to_le_bytes)
        .collect()
}

#[cfg(windows)]
fn path_of(bytes: &[u8]) -> PathBuf {
    use std::os::windows::ffi::OsStringExt;
    let wide: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .collect();
    std::ffi::OsString::from_wide(&wide).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_answer_is_read_as_it_was_written() {
        let answers = [
            Answer::Ready("/srv/libpdfium.so".to_string()),
            Answer::NoPdfium("not there".to_string()),
            Answer::Alive,
            Answer::Pages(70_000),
            Answer::Cover(vec![1; 300_000]),
            Answer::Broken("the cover: no page".to_string()),
            Answer::Unreadable("it is gone".to_string()),
            Answer::Done,
        ];
        let mut sent = Vec::new();
        for answer in &answers {
            answer.write(&mut sent).unwrap();
        }

        let mut from = sent.as_slice();
        for answer in answers {
            assert_eq!(Answer::read(&mut from).unwrap(), answer);
        }
        assert!(Answer::read(&mut from).is_err(), "nothing is left");
    }

    #[test]
    fn a_request_keeps_its_path_whatever_it_holds() {
        #[allow(unused_mut)]
        let mut paths = vec![PathBuf::from("/Books/Ä line\nbreak \"1\".pdf")];
        #[cfg(unix)]
        paths.push(path_of(b"/Books/not UTF-8 \xff.pdf"));
        for path in paths {
            for (facts, cover) in [(true, false), (false, true)] {
                let wanted = Wanted { facts, cover };
                let mut sent = Vec::new();
                write_request(&mut sent, &path, wanted).unwrap();

                let mut from = sent.as_slice();
                assert_eq!(
                    read_request(&mut from).unwrap(),
                    Some((path.clone(), wanted))
                );
                assert_eq!(read_request(&mut from).unwrap(), None, "closed");
            }
        }
    }

    #[test]
    fn what_no_helper_says_is_refused_before_its_length_is_believed() {
        let head = |kind: u8, length: u32| [&[kind][..], &length.to_le_bytes()].concat();
        for (case, sent) in [
            ("another program's text", b"Hello, world".to_vec()),
            ("an unknown kind", head(b'Z', 0)),
            ("a cover past its limit", head(b'C', MAX_COVER + 1)),
            ("a text past its limit", head(b'B', MAX_TEXT + 1)),
            (
                "a page count of 2 bytes",
                [head(b'P', 2), vec![1, 1]].concat(),
            ),
        ] {
            let error = Answer::read(&mut sent.as_slice()).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidData, "{case}");
        }
        let short = [head(b'C', 100), vec![1; 99]].concat();
        let error = Answer::read(&mut short.as_slice()).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof, "cut short");
    }

    #[test]
    fn a_long_reason_is_cut() {
        let mut sent = Vec::new();
        Answer::Broken("ä".repeat(5_000)).write(&mut sent).unwrap();

        let Answer::Broken(reason) = Answer::read(&mut sent.as_slice()).unwrap() else {
            panic!("another answer");
        };
        assert_eq!(reason.chars().count(), MAX_REASON / 2);
    }
}
