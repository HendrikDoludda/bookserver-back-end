//! ffmpeg's output taken apart: a fragmented MP4, which is a head that describes the tracks, then
//! fragments, each a `moof` box of facts and an `mdat` box of data that starts at a keyframe.

use std::io::{self, Read, Write};

/// Above any head and any fragment's facts; what claims more isn't what ffmpeg writes.
const MOST_FACTS: u64 = 8 * 1024 * 1024;
/// Above the data between two keyframes of any film.
const MOST_DATA: u64 = 2 * 1024 * 1024 * 1024;

/// The fragments read from `from`, in order.
pub struct Fragments<R> {
    from: R,
    head: Vec<u8>,
    /// How many units of time the picture's track counts in a second.
    timescale: u32,
    /// The data of the fragment last read, still to be taken.
    data_left: u64,
}

/// A fragment without its data, which [`Fragments::write_data`] takes next.
#[derive(Debug, PartialEq)]
pub struct Fragment {
    /// When its first picture shows.
    pub start_ms: i64,
    facts: Vec<u8>,
    data_header: Vec<u8>,
}

/// A box's name, its header as it was written, and how much follows it.
struct BoxHeader {
    name: [u8; 4],
    bytes: Vec<u8>,
    content: u64,
}

impl<R: Read> Fragments<R> {
    /// Reads `from` up to the end of its head, which ffmpeg writes with the first fragment.
    pub fn read(mut from: R) -> io::Result<Self> {
        let mut head = Vec::new();
        loop {
            let header = next_box(&mut from)?.ok_or_else(|| broken("it ends before its head"))?;
            let (name, content) = (header.name, take_facts(&mut from, &header)?);
            head.extend(header.bytes);
            head.extend(&content);
            if name == *b"moov" {
                let timescale = picture_timescale(&content)
                    .filter(|&timescale| timescale > 0)
                    .ok_or_else(|| broken("its head names no picture"))?;
                return Ok(Fragments {
                    from,
                    head,
                    timescale,
                    data_left: 0,
                });
            }
        }
    }

    /// What a player needs before any fragment.
    pub fn head(&self) -> &[u8] {
        &self.head
    }

    /// The next fragment; `None` at the end. Data not taken from the one before is skipped.
    pub fn next_fragment(&mut self) -> io::Result<Option<Fragment>> {
        self.write_data(&mut io::sink())?;
        loop {
            let Some(header) = next_box(&mut self.from)? else {
                return Ok(None);
            };
            let content = take_facts(&mut self.from, &header)?;
            // Any other box at this level says nothing a player needs.
            if header.name != *b"moof" {
                continue;
            }
            let start = picture_start(&content)
                .ok_or_else(|| broken("a fragment doesn't say when it starts"))?;
            let data = next_box(&mut self.from)?
                .filter(|header| header.name == *b"mdat" && header.content <= MOST_DATA)
                .ok_or_else(|| broken("a fragment has no data"))?;
            self.data_left = data.content;
            let mut facts = header.bytes;
            facts.extend(content);
            let start_ms = u128::from(start) * 1000 / u128::from(self.timescale);
            return Ok(Some(Fragment {
                start_ms: i64::try_from(start_ms).map_err(|_| broken("a fragment starts never"))?,
                facts,
                data_header: data.bytes,
            }));
        }
    }

    /// Writes `fragment`, the one last read, to `to`, its data straight from the pipe.
    pub fn write(&mut self, fragment: &Fragment, to: &mut impl Write) -> io::Result<()> {
        to.write_all(&fragment.facts)?;
        to.write_all(&fragment.data_header)?;
        self.write_data(to)
    }

    fn write_data(&mut self, to: &mut impl Write) -> io::Result<()> {
        let wanted = std::mem::take(&mut self.data_left);
        let written = io::copy(&mut (&mut self.from).take(wanted), to)?;
        if written < wanted {
            return Err(broken("a fragment breaks off"));
        }
        Ok(())
    }
}

fn broken(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what.to_string())
}

/// The next box's header; `None` when nothing follows.
fn next_box(from: &mut impl Read) -> io::Result<Option<BoxHeader>> {
    let mut bytes = Vec::with_capacity(16);
    from.take(8).read_to_end(&mut bytes)?;
    if bytes.is_empty() {
        return Ok(None);
    }
    let (Some(size), Some(name)) = (number(&bytes, 0, 4), bytes.get(4..8)) else {
        return Err(broken("a box breaks off"));
    };
    let name = name.try_into().unwrap_or_default();
    let size = match size {
        // A size of 1 says that the real one follows, for a box over 4 GB.
        1 => {
            from.take(8).read_to_end(&mut bytes)?;
            number(&bytes, 8, 8)
        }
        size => Some(size),
    };
    let content = size
        .and_then(|size| size.checked_sub(bytes.len() as u64))
        .ok_or_else(|| broken("a box has no sensible size"))?;
    Ok(Some(BoxHeader {
        name,
        bytes,
        content,
    }))
}

/// The whole content of a box of facts.
fn take_facts(from: &mut impl Read, header: &BoxHeader) -> io::Result<Vec<u8>> {
    if header.content > MOST_FACTS {
        return Err(broken("a box of facts is too large"));
    }
    let mut content = Vec::new();
    from.take(header.content).read_to_end(&mut content)?;
    if (content.len() as u64) < header.content {
        return Err(broken("a box breaks off"));
    }
    Ok(content)
}

/// The number in the `length` bytes of `bytes` from `at`.
fn number(bytes: &[u8], at: usize, length: usize) -> Option<u64> {
    let bytes = bytes.get(at..at.checked_add(length)?)?;
    Some(
        bytes
            .iter()
            .fold(0, |number, &byte| number << 8 | u64::from(byte)),
    )
}

/// The contents of the boxes named `name` directly inside `content`.
fn boxes<'a>(content: &'a [u8], name: &'a [u8; 4]) -> impl Iterator<Item = &'a [u8]> {
    let mut rest = content;
    std::iter::from_fn(move || {
        let size = usize::try_from(number(rest, 0, 4)?).ok()?;
        let (one, after) = rest.split_at_checked(size)?;
        rest = after;
        Some((one.get(4..8)?, one.get(8..)?))
    })
    .filter_map(move |(found, content)| (found == name).then_some(content))
}

/// The time units a second has in the first track, which is the picture's.
fn picture_timescale(moov: &[u8]) -> Option<u32> {
    let track = boxes(moov, b"trak").next()?;
    let media = boxes(track, b"mdia").next()?;
    let header = boxes(media, b"mdhd").next()?;
    // Version 1 has longer dates before it.
    let at = if *header.first()? == 1 { 20 } else { 12 };
    number(header, at, 4)?.try_into().ok()
}

/// When the picture's part of a fragment starts, in its track's units. ffmpeg numbers tracks from
/// 1, the picture first.
fn picture_start(moof: &[u8]) -> Option<u64> {
    let picture = boxes(moof, b"traf").find(|track| {
        boxes(track, b"tfhd")
            .next()
            .is_some_and(|header| number(header, 4, 4) == Some(1))
    })?;
    let time = boxes(picture, b"tfdt").next()?;
    let length = if *time.first()? == 1 { 8 } else { 4 };
    number(time, 4, length)
}

/// ffmpeg's output, made by hand.
#[cfg(test)]
pub(crate) mod made {
    pub(crate) fn a_box(name: &[u8; 4], content: &[u8]) -> Vec<u8> {
        let mut made = (content.len() as u32 + 8).to_be_bytes().to_vec();
        made.extend(name);
        made.extend(content);
        made
    }

    /// A head whose picture counts 1000 units a second, and its sound 48000.
    pub(crate) fn head() -> Vec<u8> {
        let track = |timescale: u32| {
            let mut header = vec![0; 12];
            header.extend(timescale.to_be_bytes());
            header.extend([0; 8]);
            a_box(b"trak", &a_box(b"mdia", &a_box(b"mdhd", &header)))
        };
        let tracks = [track(1000), track(48_000)].concat();
        [a_box(b"ftyp", b"iso5"), a_box(b"moov", &tracks)].concat()
    }

    /// A fragment whose picture starts at `start_ms`, holding `data`.
    pub(crate) fn fragment(start_ms: u64, data: &[u8]) -> Vec<u8> {
        let track = |number: u32, start: u64| {
            let mut header = vec![0; 4];
            header.extend(number.to_be_bytes());
            let mut time = vec![1, 0, 0, 0];
            time.extend(start.to_be_bytes());
            a_box(
                b"traf",
                &[a_box(b"tfhd", &header), a_box(b"tfdt", &time)].concat(),
            )
        };
        let tracks = [track(2, start_ms * 48), track(1, start_ms)].concat();
        [a_box(b"moof", &tracks), a_box(b"mdat", data)].concat()
    }
}

#[cfg(test)]
mod tests {
    use super::{made::*, *};

    /// The start of each fragment of `output` and what is written of it, and how it ends.
    fn taken(output: &[u8]) -> (Vec<(i64, Vec<u8>)>, io::Result<()>) {
        let mut taken = Vec::new();
        let mut fragments = match Fragments::read(output) {
            Ok(fragments) => fragments,
            Err(error) => return (taken, Err(error)),
        };
        loop {
            let mut written = Vec::new();
            let fragment = match fragments.next_fragment() {
                Ok(Some(fragment)) => fragment,
                Ok(None) => return (taken, Ok(())),
                Err(error) => return (taken, Err(error)),
            };
            if let Err(error) = fragments.write(&fragment, &mut written) {
                return (taken, Err(error));
            }
            taken.push((fragment.start_ms, written));
        }
    }

    #[test]
    fn a_stream_is_its_head_and_its_fragments_byte_by_byte() {
        let (one, two) = (fragment(6_000, b"first"), fragment(12_012, b"second"));
        let output = [head(), one.clone(), two.clone()].concat();

        assert_eq!(Fragments::read(&output[..]).unwrap().head(), head());
        let (fragments, end) = taken(&output);

        assert_eq!(fragments, [(6_000, one), (12_012, two)]);
        end.unwrap();
    }

    #[test]
    fn a_fragment_not_written_is_skipped() {
        let output = [head(), fragment(0, b"first"), fragment(6_000, b"second")].concat();
        let mut fragments = Fragments::read(&output[..]).unwrap();

        fragments.next_fragment().unwrap();

        assert_eq!(fragments.next_fragment().unwrap().unwrap().start_ms, 6_000);
    }

    #[test]
    fn other_boxes_between_fragments_are_left_out() {
        let one = fragment(0, b"first");
        let output = [
            head(),
            a_box(b"sidx", b"index"),
            one.clone(),
            a_box(b"mfra", b"end"),
        ]
        .concat();

        let (fragments, end) = taken(&output);

        assert_eq!(fragments, [(0, one)]);
        end.unwrap();
    }

    #[test]
    fn a_box_with_a_long_size_is_read() {
        let mut data = 1u32.to_be_bytes().to_vec();
        data.extend(b"mdat");
        data.extend(21u64.to_be_bytes());
        data.extend(b"large");
        let facts_of = fragment(0, b"");
        let facts = &facts_of[..facts_of.len() - 8];

        let (fragments, end) = taken(&[&head(), facts, &data].concat());

        assert_eq!(fragments, [(0, [facts, &data].concat())]);
        end.unwrap();
    }

    #[test]
    fn output_cut_anywhere_gives_its_whole_fragments_and_an_error() {
        let one = fragment(0, b"first");
        let whole = [head(), one.clone()].concat();
        let output = [whole.clone(), fragment(6_000, b"second")].concat();

        for end in 0..output.len() {
            let (fragments, ended) = taken(&output[..end]);
            if end < whole.len() {
                assert!(fragments.is_empty(), "{end}");
            } else {
                assert_eq!(fragments, [(0, one.clone())], "{end}");
            }
            // Between two fragments, an end looks like any other.
            let between = end == head().len() || end == whole.len();
            assert_eq!(ended.is_ok(), between, "{end}");
        }
    }

    #[test]
    fn what_is_no_stream_is_an_error_and_takes_no_memory() {
        let huge = |name: &[u8; 4]| [&0xffff_fff0u32.to_be_bytes()[..], name].concat();
        for output in [
            b"ffmpeg: something else entirely".to_vec(),
            vec![0; 64],
            huge(b"moov"),
            a_box(b"moov", b""),
            a_box(b"moov", &a_box(b"trak", &[0xff; 30])),
            [head(), huge(b"moof")].concat(),
            [head(), a_box(b"moof", b"")].concat(),
            [head(), a_box(b"moof", &a_box(b"traf", b"short"))].concat(),
            [
                head(),
                fragment(0, b"")[..fragment(0, b"").len() - 8].to_vec(),
                huge(b"mdat"),
            ]
            .concat(),
        ] {
            assert!(taken(&output).1.is_err(), "{output:?}");
        }
    }
}
