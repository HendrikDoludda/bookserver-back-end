//! The chapters an MP4 audio book states — its QuickTime chapter track, else its Nero `chpl` list —
//! found by seeking from atom header to atom header, so whatever a file claims, the server reads
//! only a few small atoms of it whole.

use std::io::{self, Read, Seek, SeekFrom};

use super::tags::{chapter_name, Chapter, MAX_CHAPTERS};

/// The most bytes one atom read whole may hold.
// A chapter track's tables take a few bytes a chapter, and `chpl` at most 255 titles of 255 bytes.
const MAX_ATOM_BYTES: u64 = 1024 * 1024;

/// The most bytes of one chapter title's sample that are read.
// Its length, 500 characters of up to 4 bytes each, and the `encd` atom some writers add.
const MAX_SAMPLE_BYTES: u64 = 2 + 4 * 500 + 12;

/// The most atoms read inside one atom.
// A real file has a handful in each; a crafted one could hold millions of empty ones.
const MAX_CHILDREN: usize = 1024;

/// The time unit of a `chpl` chapter's start: 100 ns.
const NERO_UNITS_PER_MS: u64 = 10_000;

/// An atom: its four-letter type, and where its body starts and it ends in the file.
#[derive(Debug, Clone, Copy)]
struct Atom {
    kind: [u8; 4],
    body: u64,
    end: u64,
}

/// The chapters the MP4 file `reader` holds states, by their start; none when it states none. An
/// atom that runs past its container, or one read whole that is too large, is an error.
pub fn read<R: Read + Seek>(reader: &mut R) -> io::Result<Vec<Chapter>> {
    let length = reader.seek(SeekFrom::End(0))?;
    let Some(moov) = first_of(atoms(reader, 0, length), b"moov")? else {
        return Ok(Vec::new());
    };
    let parts = children(reader, &moov)?;
    let from_track = chapter_track(reader, &parts, length);
    if matches!(&from_track, Ok(chapters) if !chapters.is_empty()) {
        return from_track;
    }
    match nero_chapters(reader, &parts) {
        Ok(chapters) if chapters.is_empty() => from_track,
        from_list => from_list,
    }
}

/// The chapters of the text track a track of `parts` names in its `tref/chap`.
fn chapter_track<R: Read + Seek>(
    reader: &mut R,
    parts: &[Atom],
    length: u64,
) -> io::Result<Vec<Chapter>> {
    let mut named = Vec::new();
    let mut tracks = Vec::new();
    for trak in parts.iter().filter(|atom| &atom.kind == b"trak") {
        let inside = children(reader, trak)?;
        if let Some(tkhd) = find(&inside, b"tkhd") {
            tracks.push((track_id(&whole(reader, &tkhd)?)?, *trak));
        }
        if let Some(tref) = find(&inside, b"tref") {
            for reference in children(reader, &tref)? {
                // A file names one chapter track; keeping only the first list keeps what is held
                // to one atom's cap.
                if named.is_empty() && &reference.kind == b"chap" {
                    let ids = whole(reader, &reference)?;
                    named = ids
                        .as_chunks()
                        .0
                        .iter()
                        .map(|id| u32::from_be_bytes(*id))
                        .collect();
                }
            }
        }
    }
    let Some(trak) = named
        .iter()
        .find_map(|id| tracks.iter().find(|(track, _)| track == id))
        .map(|(_, trak)| *trak)
    else {
        return Ok(Vec::new());
    };
    let mdia = required(reader, &trak, b"mdia")?;
    let mdhd = required(reader, &mdia, b"mdhd")?;
    let timescale = timescale(&whole(reader, &mdhd)?)?;
    let minf = required(reader, &mdia, b"minf")?;
    let stbl = required(reader, &minf, b"stbl")?;
    let tables = children(reader, &stbl)?;
    let table = |kind: &[u8; 4]| find(&tables, kind).ok_or_else(|| malformed("a table is missing"));
    let starts = starts(&whole(reader, &table(b"stts")?)?)?;
    let sizes = sizes(&whole(reader, &table(b"stsz")?)?, starts.len())?;
    let chunks = match find(&tables, b"co64") {
        Some(co64) => chunk_offsets(&whole(reader, &co64)?, 8)?,
        None => chunk_offsets(&whole(reader, &table(b"stco")?)?, 4)?,
    };
    let offsets = sample_offsets(&whole(reader, &table(b"stsc")?)?, &chunks, &sizes)?;
    let mut chapters = Vec::with_capacity(offsets.len());
    for ((start, size), offset) in starts.iter().zip(&sizes).zip(&offsets) {
        chapters.push(Chapter {
            start_ms: in_ms(*start, timescale),
            name: title_at(reader, *offset, *size, length)?,
        });
    }
    chapters.sort_by_key(|chapter| chapter.start_ms);
    Ok(chapters)
}

/// The chapters the `chpl` in the `udta` of `parts` lists; none without one.
fn nero_chapters<R: Read + Seek>(reader: &mut R, parts: &[Atom]) -> io::Result<Vec<Chapter>> {
    let Some(udta) = find(parts, b"udta") else {
        return Ok(Vec::new());
    };
    match within(reader, &udta, b"chpl")? {
        Some(chpl) => nero_list(&whole(reader, &chpl)?),
        None => Ok(Vec::new()),
    }
}

/// The atoms one after another from one place in a file to another, each read from its header
/// alone: at most [`MAX_CHILDREN`], and none after one that is malformed.
struct Atoms<'r, R> {
    reader: &'r mut R,
    at: u64,
    end: u64,
    read: usize,
}

fn atoms<R>(reader: &mut R, start: u64, end: u64) -> Atoms<'_, R> {
    Atoms {
        reader,
        at: start,
        end,
        read: 0,
    }
}

impl<R: Read + Seek> Iterator for Atoms<'_, R> {
    type Item = io::Result<Atom>;

    fn next(&mut self) -> Option<io::Result<Atom>> {
        if self.end.saturating_sub(self.at) < 8 {
            return None;
        }
        let atom = self.header();
        self.at = match &atom {
            Ok(atom) => atom.end,
            Err(_) => self.end,
        };
        Some(atom)
    }
}

impl<R: Read + Seek> Atoms<'_, R> {
    /// The atom whose header starts where the last one ended.
    fn header(&mut self) -> io::Result<Atom> {
        if self.read == MAX_CHILDREN {
            return Err(malformed("an atom holds too many atoms"));
        }
        self.read += 1;
        let at = self.at;
        self.reader.seek(SeekFrom::Start(at))?;
        let mut header = [0; 8];
        self.reader.read_exact(&mut header)?;
        let kind = [header[4], header[5], header[6], header[7]];
        let (body, size) = match u32_at(&header, 0) {
            0 => (at + 8, self.end - at),
            1 => {
                let mut large = [0; 8];
                self.reader.read_exact(&mut large)?;
                (at + 16, u64::from_be_bytes(large))
            }
            size => (at + 8, u64::from(size)),
        };
        let end = at
            .checked_add(size)
            .filter(|end| *end <= self.end && body <= *end)
            .ok_or_else(|| malformed("an atom runs past the atom holding it"))?;
        Ok(Atom { kind, body, end })
    }
}

/// Every atom inside `atom`.
fn children<R: Read + Seek>(reader: &mut R, atom: &Atom) -> io::Result<Vec<Atom>> {
    atoms(reader, atom.body, atom.end).collect()
}

/// The first of `atoms` of `kind`: those after it are never read.
fn first_of<R: Read + Seek>(mut atoms: Atoms<'_, R>, kind: &[u8; 4]) -> io::Result<Option<Atom>> {
    atoms
        .find(|atom| atom.as_ref().map_or(true, |atom| &atom.kind == kind))
        .transpose()
}

/// The first atom of `kind` inside `atom`.
fn within<R: Read + Seek>(reader: &mut R, atom: &Atom, kind: &[u8; 4]) -> io::Result<Option<Atom>> {
    first_of(atoms(reader, atom.body, atom.end), kind)
}

/// The first atom of `kind` inside `atom`, which must hold one.
fn required<R: Read + Seek>(reader: &mut R, atom: &Atom, kind: &[u8; 4]) -> io::Result<Atom> {
    within(reader, atom, kind)?.ok_or_else(|| malformed("an atom is missing"))
}

fn find(atoms: &[Atom], kind: &[u8; 4]) -> Option<Atom> {
    atoms.iter().find(|atom| &atom.kind == kind).copied()
}

/// The body of `atom`, refused above [`MAX_ATOM_BYTES`].
fn whole<R: Read + Seek>(reader: &mut R, atom: &Atom) -> io::Result<Vec<u8>> {
    let size = atom.end - atom.body;
    if size > MAX_ATOM_BYTES {
        return Err(malformed("an atom is too large to read"));
    }
    reader.seek(SeekFrom::Start(atom.body))?;
    let mut bytes = vec![0; size as usize];
    reader.read_exact(&mut bytes)?;
    Ok(bytes)
}

/// The id a track header names its track by.
fn track_id(tkhd: &[u8]) -> io::Result<u32> {
    // After the version and flags: two times of 8 bytes in version 1, else of 4.
    let at = if tkhd.first() == Some(&1) { 20 } else { 12 };
    checked_u32(tkhd, at)
}

/// The time units a second of the track's media holds.
fn timescale(mdhd: &[u8]) -> io::Result<u64> {
    let at = if mdhd.first() == Some(&1) { 20 } else { 12 };
    match checked_u32(mdhd, at)? {
        0 => Err(malformed("a track has no time scale")),
        timescale => Ok(u64::from(timescale)),
    }
}

/// Each sample's start in the track's time units, from its `stts` durations, at most
/// [`MAX_CHAPTERS`].
fn starts(stts: &[u8]) -> io::Result<Vec<u64>> {
    let mut starts = Vec::new();
    let mut time: u64 = 0;
    for entry in entries(stts, 8)? {
        let (count, delta) = (u32_at(entry, 0), u64::from(u32_at(entry, 4)));
        for _ in 0..count {
            if starts.len() == MAX_CHAPTERS {
                return Ok(starts);
            }
            starts.push(time);
            time = time.saturating_add(delta);
        }
    }
    Ok(starts)
}

/// The sizes of the first `count` samples, from `stsz`: one size for all, or each its own.
fn sizes(stsz: &[u8], count: usize) -> io::Result<Vec<u64>> {
    let fixed = checked_u32(stsz, 4)?;
    if fixed != 0 {
        return Ok(vec![u64::from(fixed); count]);
    }
    Ok(stsz
        .get(12..)
        .unwrap_or_default()
        .as_chunks()
        .0
        .iter()
        .take(count)
        .map(|size| u64::from(u32::from_be_bytes(*size)))
        .collect())
}

/// Each chunk's offset in the file, from `stco` (4 bytes each) or `co64` (8).
fn chunk_offsets(table: &[u8], width: usize) -> io::Result<Vec<u64>> {
    Ok(entries(table, width)?
        .map(|offset| match width {
            8 => u64::from_be_bytes(offset.try_into().unwrap_or_default()),
            _ => u64::from(u32_at(offset, 0)),
        })
        .collect())
}

/// Each sample's offset in the file, for as many samples as `sizes` holds: the chunks of `chunks`
/// filled in order with as many samples each as `stsc` gives the chunk.
fn sample_offsets(stsc: &[u8], chunks: &[u64], sizes: &[u64]) -> io::Result<Vec<u64>> {
    // Each entry: the first chunk it counts from, and its samples per chunk.
    let runs: Vec<(u32, u32)> = entries(stsc, 12)?
        .map(|entry| (u32_at(entry, 0), u32_at(entry, 4)))
        .collect();
    let mut offsets = Vec::with_capacity(sizes.len());
    let mut run = 0;
    for (number, &chunk) in (1u32..).zip(chunks) {
        while runs.get(run + 1).is_some_and(|next| next.0 <= number) {
            run += 1;
        }
        let per_chunk = runs
            .get(run)
            .filter(|first| first.0 <= number)
            .ok_or_else(|| malformed("a chunk has no samples per chunk"))?
            .1;
        let mut offset = chunk;
        for _ in 0..per_chunk {
            let Some(size) = sizes.get(offsets.len()) else {
                return Ok(offsets);
            };
            offsets.push(offset);
            offset = offset.saturating_add(*size);
        }
        if offsets.len() == sizes.len() {
            break;
        }
    }
    Ok(offsets)
}

/// The name a chapter's text sample of `size` bytes at `offset` holds: a 2-byte length, then UTF-8,
/// or UTF-16 after a byte order mark. None for a sample that lies past the end of the file.
fn title_at<R: Read + Seek>(
    reader: &mut R,
    offset: u64,
    size: u64,
    length: u64,
) -> io::Result<Option<String>> {
    if offset.checked_add(size).is_none_or(|end| end > length) {
        return Ok(None);
    }
    reader.seek(SeekFrom::Start(offset))?;
    let mut sample = Vec::new();
    reader
        .take(size.min(MAX_SAMPLE_BYTES))
        .read_to_end(&mut sample)?;
    let [high, low, ..] = sample[..] else {
        return Ok(None);
    };
    let stated = usize::from(u16::from_be_bytes([high, low]));
    let text = &sample[2..sample.len().min(2 + stated)];
    let decoded = match text {
        [0xFE, 0xFF, rest @ ..] => utf16(rest, u16::from_be_bytes),
        [0xFF, 0xFE, rest @ ..] => utf16(rest, u16::from_le_bytes),
        _ => String::from_utf8_lossy(text).into_owned(),
    };
    Ok(chapter_name(&decoded))
}

fn utf16(bytes: &[u8], unit: fn([u8; 2]) -> u16) -> String {
    char::decode_utf16(bytes.as_chunks().0.iter().map(|pair| unit(*pair)))
        .map(|decoded| decoded.unwrap_or(char::REPLACEMENT_CHARACTER))
        .collect()
}

/// The chapters a Nero `chpl` atom lists: after its version, flags — and in version 1 four more
/// bytes — a count of one byte, then each chapter's start in 100 ns and its title of a counted
/// length.
fn nero_list(chpl: &[u8]) -> io::Result<Vec<Chapter>> {
    let mut at = if chpl.first().is_some_and(|version| *version != 0) {
        8
    } else {
        4
    };
    let count = *chpl
        .get(at)
        .ok_or_else(|| malformed("a chapter list is cut short"))?;
    at += 1;
    let mut chapters = Vec::new();
    for _ in 0..count {
        let Some(start) = chpl.get(at..at + 8) else {
            break;
        };
        let start = u64::from_be_bytes(start.try_into().unwrap_or_default());
        let Some(&size) = chpl.get(at + 8) else {
            break;
        };
        let title = chpl
            .get(at + 9..at + 9 + usize::from(size))
            .unwrap_or_default();
        chapters.push(Chapter {
            start_ms: start / NERO_UNITS_PER_MS,
            name: chapter_name(&String::from_utf8_lossy(title)),
        });
        at += 9 + usize::from(size);
    }
    chapters.sort_by_key(|chapter| chapter.start_ms);
    Ok(chapters)
}

/// The entries of `width` bytes a table atom holds after its version, flags and count, as many as
/// both the count and its bytes hold.
fn entries(table: &[u8], width: usize) -> io::Result<impl Iterator<Item = &[u8]>> {
    let count = checked_u32(table, 4)? as usize;
    Ok(table
        .get(8..)
        .unwrap_or_default()
        .chunks_exact(width)
        .take(count))
}

/// `time` in a track's `timescale` units, in milliseconds.
fn in_ms(time: u64, timescale: u64) -> u64 {
    let ms = u128::from(time) * 1000 / u128::from(timescale);
    u64::try_from(ms).unwrap_or(u64::MAX)
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_be_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

fn checked_u32(bytes: &[u8], at: usize) -> io::Result<u32> {
    bytes
        .get(at..at + 4)
        .map(|word| u32_at(word, 0))
        .ok_or_else(|| malformed("an atom is cut short"))
}

fn malformed(problem: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, problem.to_string())
}

#[cfg(test)]
mod tests {
    use std::{fs::File, io::BufReader, io::Cursor};

    use super::*;
    use crate::test_support::Chaptered;
    use bookserver_core::test_support::TempDir;

    /// Where the first sample in a built file's `mdat` starts: right after its header.
    const MDAT_BODY: u32 = 8;

    fn chapters_in(file: &[u8]) -> io::Result<Vec<Chapter>> {
        read(&mut Cursor::new(file))
    }

    fn named(chapters: &[(u64, Option<&str>)]) -> Vec<Chapter> {
        chapters
            .iter()
            .map(|(start_ms, name)| Chapter {
                start_ms: *start_ms,
                name: name.map(str::to_string),
            })
            .collect()
    }

    fn atom(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let size = u32::try_from(8 + body.len()).unwrap();
        [&size.to_be_bytes()[..], kind, body].concat()
    }

    /// `atom` with a 64-bit size.
    fn large_atom(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let size = u64::try_from(16 + body.len()).unwrap();
        [&1u32.to_be_bytes()[..], kind, &size.to_be_bytes(), body].concat()
    }

    fn words(words: &[u32]) -> Vec<u8> {
        words.iter().flat_map(|word| word.to_be_bytes()).collect()
    }

    /// A table atom's body: version and flags, its count, then its entries.
    fn table(count: u32, entries: &[u32]) -> Vec<u8> {
        words(&[[0, count].as_slice(), entries].concat())
    }

    /// A file whose `mdat` holds `mdat`, followed by a `moov` holding `parts`.
    fn file(mdat: &[u8], parts: &[Vec<u8>]) -> Vec<u8> {
        [atom(b"mdat", mdat), atom(b"moov", &parts.concat())].concat()
    }

    /// A version 0 track header of track `id`.
    fn tkhd(id: u32) -> Vec<u8> {
        atom(b"tkhd", &words(&[0, 0, 0, id, 0]))
    }

    /// The sound track, which names track `chapters` its chapter track.
    fn sound_trak(chapters: u32) -> Vec<u8> {
        let tref = atom(b"tref", &atom(b"chap", &words(&[chapters])));
        atom(b"trak", &[tkhd(1), tref].concat())
    }

    /// Text track `id`, counting `timescale` units a second, whose sample table holds `tables`.
    fn text_trak(id: u32, timescale: u32, tables: &[Vec<u8>]) -> Vec<u8> {
        let mdhd = atom(b"mdhd", &words(&[0, 0, 0, timescale, 0]));
        let minf = atom(b"minf", &atom(b"stbl", &tables.concat()));
        atom(
            b"trak",
            &[tkhd(id), atom(b"mdia", &[mdhd, minf].concat())].concat(),
        )
    }

    /// A chapter's text sample: the length of `text`, `text`, and the `encd` atom Apple adds.
    fn sample(text: &[u8]) -> Vec<u8> {
        let stated = u16::try_from(text.len()).unwrap().to_be_bytes();
        [&stated[..], text, &atom(b"encd", &words(&[0x100]))].concat()
    }

    /// The sample tables of a chapter track that lasts each of `lengths` in turn, its samples of
    /// `sizes` one a chunk from the start of the `mdat`.
    fn tables(lengths: &[u32], sizes: &[u32]) -> Vec<Vec<u8>> {
        let count = u32::try_from(lengths.len()).unwrap();
        let stts: Vec<u32> = lengths.iter().flat_map(|length| [1, *length]).collect();
        let offsets: Vec<u32> = sizes
            .iter()
            .scan(MDAT_BODY, |at, size| {
                let offset = *at;
                *at += size;
                Some(offset)
            })
            .collect();
        vec![
            atom(b"stts", &table(count, &stts)),
            atom(b"stsz", &[words(&[0, 0, count]), words(sizes)].concat()),
            atom(b"stsc", &table(1, &[1, 1, 1])),
            atom(b"stco", &table(count, &offsets)),
        ]
    }

    /// A file whose chapter track, in milliseconds, holds each sample for its length.
    fn chapter_file(chapters: &[(u32, Vec<u8>)]) -> Vec<u8> {
        let lengths: Vec<u32> = chapters.iter().map(|(length, _)| *length).collect();
        let sizes: Vec<u32> = chapters
            .iter()
            .map(|(_, sample)| u32::try_from(sample.len()).unwrap())
            .collect();
        let mdat: Vec<u8> = chapters
            .iter()
            .flat_map(|(_, sample)| sample.clone())
            .collect();
        file(
            &mdat,
            &[sound_trak(2), text_trak(2, 1000, &tables(&lengths, &sizes))],
        )
    }

    /// A `udta` holding a `chpl` of `version` that lists `chapters`, their starts in 100 ns.
    fn nero(version: u8, chapters: &[(u64, &str)]) -> Vec<u8> {
        let mut body = vec![version, 0, 0, 0];
        if version != 0 {
            body.extend([0; 4]);
        }
        body.push(u8::try_from(chapters.len()).unwrap());
        for (start, title) in chapters {
            body.extend(start.to_be_bytes());
            body.push(u8::try_from(title.len()).unwrap());
            body.extend(title.as_bytes());
        }
        atom(b"udta", &atom(b"chpl", &body))
    }

    #[test]
    fn an_m4bs_chapter_track_gives_each_chapters_start_and_name() {
        assert_eq!(
            chapters_in(Chaptered::M4b.bytes()).unwrap(),
            Chaptered::chapters()
        );
    }

    #[test]
    fn a_chapter_track_is_read_through_its_sample_tables_a_blank_title_none() {
        let file = chapter_file(&[
            (1500, sample(b"Opening")),
            (2500, sample(b"  ")),
            (1000, sample("Arrakis — Dune".as_bytes())),
        ]);

        assert_eq!(
            chapters_in(&file).unwrap(),
            named(&[
                (0, Some("Opening")),
                (1500, None),
                (4000, Some("Arrakis — Dune")),
            ])
        );
    }

    #[test]
    fn a_chapter_tracks_starts_count_in_its_own_time_scale_and_a_version_1_header_is_read() {
        let samples = [sample(b"One"), sample(b"Two")];
        let sizes = samples
            .each_ref()
            .map(|sample| u32::try_from(sample.len()).unwrap());
        // Version 1: the times before the track id and the time scale take 8 bytes each.
        let tkhd = atom(b"tkhd", &words(&[1 << 24, 0, 0, 0, 0, 2, 0]));
        let mdhd = atom(b"mdhd", &words(&[1 << 24, 0, 0, 0, 0, 600, 0, 0]));
        let minf = atom(
            b"minf",
            &atom(b"stbl", &tables(&[900, 900], &sizes).concat()),
        );
        let text = atom(
            b"trak",
            &[tkhd, atom(b"mdia", &[mdhd, minf].concat())].concat(),
        );

        let file = file(&samples.concat(), &[sound_trak(2), text]);

        assert_eq!(
            chapters_in(&file).unwrap(),
            named(&[(0, Some("One")), (1500, Some("Two"))])
        );
    }

    #[test]
    fn samples_fill_their_chunks_as_stsc_says_at_the_offsets_co64_gives() {
        let samples = [sample(b"One"), sample(b"Two"), sample(b"Three")];
        let sizes = samples
            .each_ref()
            .map(|sample| u32::try_from(sample.len()).unwrap());
        // Chunk 1 holds the first sample, chunk 2 the other two, after a gap of 5 bytes.
        let mdat = [&samples[0][..], &[0; 5], &samples[1], &samples[2]].concat();
        let second = u64::from(MDAT_BODY + sizes[0] + 5);
        let co64 = [
            words(&[0, 2]),
            u64::from(MDAT_BODY).to_be_bytes().to_vec(),
            second.to_be_bytes().to_vec(),
        ]
        .concat();
        let tables = [
            atom(b"stts", &table(1, &[3, 1000])),
            atom(b"stsz", &[words(&[0, 0, 3]), words(&sizes)].concat()),
            atom(b"stsc", &table(2, &[1, 1, 1, 2, 2, 1])),
            atom(b"co64", &co64),
        ];

        let file = file(&mdat, &[sound_trak(2), text_trak(2, 1000, &tables)]);

        assert_eq!(
            chapters_in(&file).unwrap(),
            named(&[(0, Some("One")), (1000, Some("Two")), (2000, Some("Three"))])
        );
    }

    #[test]
    fn a_title_in_utf16_after_either_byte_order_mark_is_read() {
        let utf16 = |unit: fn(u16) -> [u8; 2], mark: [u8; 2]| -> Vec<u8> {
            let units = "Arrakis — Dune".encode_utf16().flat_map(unit);
            mark.into_iter().chain(units).collect()
        };
        let file = chapter_file(&[
            (1000, sample(&utf16(u16::to_be_bytes, [0xFE, 0xFF]))),
            (1000, sample(&utf16(u16::to_le_bytes, [0xFF, 0xFE]))),
        ]);

        assert_eq!(
            chapters_in(&file).unwrap(),
            named(&[(0, Some("Arrakis — Dune")), (1000, Some("Arrakis — Dune"))])
        );
    }

    #[test]
    fn a_long_title_keeps_its_first_500_characters_however_wide_they_are() {
        let file = chapter_file(&[
            (1000, sample("a".repeat(10_000).as_bytes())),
            (1000, sample("é".repeat(10_000).as_bytes())),
            (1000, sample("𝄞".repeat(10_000).as_bytes())),
        ]);

        let names: Vec<_> = chapters_in(&file)
            .unwrap()
            .into_iter()
            .map(|chapter| chapter.name)
            .collect();

        assert_eq!(
            names,
            ["a", "é", "𝄞"].map(|letter| Some(letter.repeat(500)))
        );
    }

    #[test]
    fn a_title_keeps_what_its_sample_holds_and_a_sample_past_the_end_of_the_file_none() {
        // States 200 bytes but holds 7, the next sample right after it.
        let short = [&[0, 200][..], b"Opening"].concat();
        let mut file = chapter_file(&[(1000, short), (1000, sample(b"Arrakis"))]);
        let stco = file.windows(4).position(|kind| kind == b"stco").unwrap();
        // The second sample's offset, after the table's version, flags, count and first offset.
        let second = stco + 4 + 4 + 4 + 4;
        file[second..second + 4].copy_from_slice(&1_000_000u32.to_be_bytes());

        assert_eq!(
            chapters_in(&file).unwrap(),
            named(&[(0, Some("Opening")), (1000, None)])
        );
    }

    #[test]
    fn a_sample_no_file_could_hold_has_no_name_and_the_others_keep_theirs() {
        let opening = sample(b"Opening");
        let size = u32::try_from(opening.len()).unwrap();
        // Past the largest offset a file can be read at.
        let co64 = [
            words(&[0, 2]),
            u64::from(MDAT_BODY).to_be_bytes().to_vec(),
            (u64::MAX - 1).to_be_bytes().to_vec(),
        ]
        .concat();
        let tables = [
            atom(b"stts", &table(1, &[2, 1000])),
            atom(b"stsz", &words(&[0, size, 2])),
            atom(b"stsc", &table(1, &[1, 1, 1])),
            atom(b"co64", &co64),
        ];
        let dir = TempDir::new();
        let path = dir.write(
            "Dune.m4b",
            &file(&opening, &[sound_trak(2), text_trak(2, 1000, &tables)]),
        );

        let chapters = read(&mut BufReader::new(File::open(path).unwrap())).unwrap();

        assert_eq!(chapters, named(&[(0, Some("Opening")), (1000, None)]));
    }

    #[test]
    fn the_first_list_of_chapter_tracks_names_the_one_read_by_its_first_track_there() {
        let (first, second) = (sample(b"First"), sample(b"Second"));
        let sizes = [&first, &second].map(|sample| u32::try_from(sample.len()).unwrap());
        let lists = [atom(b"chap", &words(&[7, 2])), atom(b"chap", &words(&[3]))];
        let sound = atom(b"trak", &[tkhd(1), atom(b"tref", &lists.concat())].concat());

        let file = file(
            &[first, second].concat(),
            &[
                sound,
                text_trak(2, 1000, &tables(&[1000], &sizes[..1])),
                text_trak(3, 1000, &tables(&[1000, 1000], &sizes)),
            ],
        );

        assert_eq!(chapters_in(&file).unwrap(), named(&[(0, Some("First"))]));
    }

    #[test]
    fn a_count_of_millions_gives_at_most_the_cap() {
        let tables = [
            atom(b"stts", &table(1, &[4_000_000, 1])),
            atom(b"stsz", &words(&[0, 2, 4_000_000])),
            atom(b"stsc", &table(1, &[1, 4_000_000, 1])),
            atom(b"stco", &table(1, &[MDAT_BODY])),
        ];
        let file = file(&[0; 4000], &[sound_trak(2), text_trak(2, 1000, &tables)]);

        let chapters = chapters_in(&file).unwrap();

        assert_eq!(chapters.len(), MAX_CHAPTERS);
        assert_eq!(chapters.last().unwrap().start_ms, 1999);
        assert!(chapters.iter().all(|chapter| chapter.name.is_none()));
    }

    #[test]
    fn a_64_bit_size_and_a_size_of_0_running_to_the_end_are_followed() {
        let sample = sample(b"Opening");
        let size = u32::try_from(sample.len()).unwrap();
        let parts = [sound_trak(2), text_trak(2, 1000, &tables(&[1000], &[size]))].concat();
        let expected = named(&[(0, Some("Opening"))]);

        let large = [atom(b"mdat", &sample), large_atom(b"moov", &parts)].concat();
        let mut to_the_end = [atom(b"mdat", &sample), atom(b"moov", &parts)].concat();
        to_the_end[sample.len() + 8..][..4].copy_from_slice(&[0; 4]);

        assert_eq!(chapters_in(&large).unwrap(), expected);
        assert_eq!(chapters_in(&to_the_end).unwrap(), expected);
    }

    #[test]
    fn without_a_chapter_track_the_nero_list_gives_the_chapters_in_either_version() {
        for version in [0, 1] {
            let file = file(
                &[],
                &[nero(
                    version,
                    &[(15_000_000, "Arrakis"), (0, " Opening "), (30_000_000, "")],
                )],
            );

            assert_eq!(
                chapters_in(&file).unwrap(),
                named(&[(0, Some("Opening")), (1500, Some("Arrakis")), (3000, None)]),
                "version {version}"
            );
        }
    }

    #[test]
    fn a_nero_list_shorter_than_its_count_gives_what_it_holds_and_one_without_a_count_fails() {
        let list = |body: &[u8]| file(&[], &[atom(b"udta", &atom(b"chpl", body))]);
        let entry = |start: u64, title: &str| -> Vec<u8> {
            let size = u8::try_from(title.len()).unwrap();
            [&start.to_be_bytes()[..], &[size], title.as_bytes()].concat()
        };
        // Version 0, no flags, and a count of 255.
        let head = [0, 0, 0, 0, 255];
        let opening = entry(0, "Opening");
        let arrakis = entry(10_000_000, "Arrakis");

        let whole = list(&[&head[..], &opening, &arrakis].concat());
        let cut_title = list(&[&head[..], &opening, &arrakis[..arrakis.len() - 3]].concat());
        let cut_start = list(&[&head[..], &opening, &arrakis[..5]].concat());

        assert_eq!(
            chapters_in(&whole).unwrap(),
            named(&[(0, Some("Opening")), (1000, Some("Arrakis"))])
        );
        assert_eq!(
            chapters_in(&cut_title).unwrap(),
            named(&[(0, Some("Opening")), (1000, None)])
        );
        assert_eq!(
            chapters_in(&cut_start).unwrap(),
            named(&[(0, Some("Opening"))])
        );
        assert!(chapters_in(&list(&[0, 0, 0, 0])).is_err());
    }

    #[test]
    fn the_chapter_track_wins_over_the_nero_list_which_serves_when_the_track_fails() {
        let list = nero(0, &[(0, "From the list")]);
        let sample = sample(b"From the track");
        let size = u32::try_from(sample.len()).unwrap();
        let broken = vec![atom(b"stts", &table(1, &[1, 1000]))];

        let both = file(
            &sample,
            &[
                sound_trak(2),
                text_trak(2, 1000, &tables(&[1000], &[size])),
                list.clone(),
            ],
        );
        let missing_track = file(
            &sample,
            &[
                sound_trak(7),
                text_trak(2, 1000, &tables(&[1000], &[size])),
                list.clone(),
            ],
        );
        let missing_tables = file(
            &sample,
            &[sound_trak(2), text_trak(2, 1000, &broken), list.clone()],
        );
        let no_timescale = file(
            &sample,
            &[
                sound_trak(2),
                text_trak(2, 0, &tables(&[1000], &[size])),
                list,
            ],
        );

        assert_eq!(
            chapters_in(&both).unwrap(),
            named(&[(0, Some("From the track"))])
        );
        for file in [missing_track, missing_tables, no_timescale] {
            assert_eq!(
                chapters_in(&file).unwrap(),
                named(&[(0, Some("From the list"))])
            );
        }
    }

    #[test]
    fn a_file_stating_no_chapters_gives_none_and_a_broken_track_without_a_list_an_error() {
        let sample = sample(b"Opening");
        let size = u32::try_from(sample.len()).unwrap();
        let missing_track = file(
            &sample,
            &[sound_trak(7), text_trak(2, 1000, &tables(&[1000], &[size]))],
        );
        let no_timescale = file(
            &sample,
            &[sound_trak(2), text_trak(2, 0, &tables(&[1000], &[size]))],
        );

        assert!(chapters_in(&[]).unwrap().is_empty());
        assert!(chapters_in(&atom(b"ftyp", b"M4B ")).unwrap().is_empty());
        assert!(chapters_in(&file(&sample, &[sound_trak(2)]))
            .unwrap()
            .is_empty());
        assert!(chapters_in(&missing_track).unwrap().is_empty());
        assert!(chapters_in(&no_timescale).is_err());
    }

    #[test]
    fn the_moov_is_found_past_what_comes_before_it_and_what_follows_is_never_read() {
        let sample = sample(b"Opening");
        let size = u32::try_from(sample.len()).unwrap();
        let moov = atom(
            b"moov",
            &[sound_trak(2), text_trak(2, 1000, &tables(&[1000], &[size]))].concat(),
        );
        let fragments = atom(b"moof", &[]).repeat(MAX_CHILDREN * 2);
        let file = [
            atom(b"mdat", &sample),
            atom(b"ftyp", b"M4B "),
            atom(b"free", &[0; 100]),
            moov,
            fragments,
        ]
        .concat();

        assert_eq!(chapters_in(&file).unwrap(), named(&[(0, Some("Opening"))]));
    }

    #[test]
    fn an_atom_past_its_container_or_shorter_than_its_header_is_an_error() {
        let moov = atom(b"moov", &atom(b"udta", &[]));
        let mut past = moov.clone();
        past[3] += 1;
        let mut inner_past = moov.clone();
        inner_past[8 + 3] += 1;
        let mut short = moov.clone();
        short[8..12].copy_from_slice(&4u32.to_be_bytes());
        let mut large_short = large_atom(b"moov", &[]);
        large_short[8..16].copy_from_slice(&15u64.to_be_bytes());
        let mut large_past = large_atom(b"moov", &[]);
        large_past[8..16].copy_from_slice(&u64::MAX.to_be_bytes());

        let mut reader = Cursor::new(past.as_slice());
        let mut walk = atoms(&mut reader, 0, u64::try_from(past.len()).unwrap());
        assert!(walk.next().unwrap().is_err());
        assert!(walk.next().is_none());
        for (name, file) in [
            ("past", past),
            ("inner past", inner_past),
            ("short", short),
            ("large short", large_short),
            ("large past", large_past),
        ] {
            assert!(chapters_in(&file).is_err(), "{name}");
        }
    }

    #[test]
    fn an_atom_read_whole_above_the_cap_is_an_error() {
        let limit = usize::try_from(MAX_ATOM_BYTES).unwrap();
        let under = file(&[], &[atom(b"udta", &atom(b"chpl", &vec![0; limit]))]);
        let over = file(&[], &[atom(b"udta", &atom(b"chpl", &vec![0; limit + 1]))]);

        assert!(chapters_in(&under).unwrap().is_empty());
        assert!(chapters_in(&over).is_err());
    }

    #[test]
    fn an_atom_holding_more_atoms_than_the_cap_is_an_error() {
        let free = atom(b"free", &[]);
        let full = file(&[], &[free.repeat(MAX_CHILDREN)]);
        let over = file(&[], &[free.repeat(MAX_CHILDREN + 1)]);

        assert!(chapters_in(&full).unwrap().is_empty());
        assert!(chapters_in(&over).is_err());
    }

    #[test]
    fn no_cut_or_changed_byte_of_a_real_file_panics() {
        let file = Chaptered::M4b.bytes();
        let mut readable = 0;
        for end in 0..file.len() {
            readable += usize::from(chapters_in(&file[..end]).is_ok());
        }
        for at in 0..file.len() {
            for byte in [0x00, 0x01, 0x7F, 0xFF] {
                let mut changed = file.to_vec();
                changed[at] = byte;
                if let Ok(chapters) = chapters_in(&changed) {
                    assert!(chapters.len() <= MAX_CHAPTERS);
                    readable += 1;
                }
            }
        }

        assert!(readable > 0);
    }
}
