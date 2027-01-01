//! The parts a converted stream is sent in: where each starts, and the playlist that lists them.
//! They are settled before the first is written, so the player knows the length and can jump.

use std::fmt::Write;

/// How long a part is, or at least is where only the film's own keyframes can start one.
pub const PART_MS: i64 = 6_000;

/// A last part shorter than this joins the one before: the picture may end before the file does,
/// and a part without any would never come.
const SHORTEST_LAST_MS: i64 = 2_000;

/// How far a fragment may start before its part does: a rounded time, not a real difference.
const ROUNDING_MS: i64 = 50;

#[derive(Debug, Clone, PartialEq)]
pub struct Parts {
    /// Where each starts, ascending from 0; never empty.
    starts: Vec<i64>,
    length_ms: i64,
}

impl Parts {
    /// Parts of [`PART_MS`] each of a film of `length_ms`: for a picture converted with a keyframe
    /// at every one.
    pub fn even(length_ms: i64) -> Self {
        let starts = (0..length_ms.max(1)).step_by(PART_MS as usize);
        Self::of(starts.collect(), length_ms)
    }

    /// Parts that start at `keyframes`, the times of some of the film's, [`PART_MS`] apart or
    /// more where they allow it.
    pub fn at_keyframes(keyframes: &[i64], length_ms: i64) -> Self {
        let mut starts = vec![0];
        let mut sorted = keyframes.to_vec();
        sorted.sort_unstable();
        for start in sorted {
            if start >= starts[starts.len() - 1] + PART_MS - ROUNDING_MS {
                starts.push(start);
            }
        }
        Self::of(starts, length_ms)
    }

    fn of(mut starts: Vec<i64>, length_ms: i64) -> Self {
        let length_ms = length_ms.max(1);
        while starts.len() > 1 && starts[starts.len() - 1] > length_ms - SHORTEST_LAST_MS {
            starts.pop();
        }
        Parts { starts, length_ms }
    }

    pub fn count(&self) -> usize {
        self.starts.len()
    }

    /// Where the part `number` starts.
    pub fn start_of(&self, number: usize) -> Option<i64> {
        self.starts.get(number).copied()
    }

    /// The part that what starts at `at_ms` belongs to.
    pub fn part_at(&self, at_ms: i64) -> usize {
        self.starts
            .partition_point(|&start| start <= at_ms + ROUNDING_MS)
            .saturating_sub(1)
    }

    fn length_of(&self, number: usize) -> i64 {
        self.start_of(number + 1).unwrap_or(self.length_ms) - self.starts[number]
    }

    /// The HLS playlist, which names the head `init.mp4` and the parts `parts/<number>.m4s`, both
    /// relative to its own address; newer players go by the endings.
    pub fn playlist(&self) -> String {
        let longest = (0..self.count()).map(|number| self.length_of(number)).max();
        // In whole seconds, and no part may round to more.
        let target = (longest.unwrap_or_default() + 999) / 1000;
        let mut playlist = format!(
            "#EXTM3U\n#EXT-X-VERSION:7\n#EXT-X-TARGETDURATION:{target}\n\
             #EXT-X-PLAYLIST-TYPE:VOD\n#EXT-X-MAP:URI=\"init.mp4\"\n"
        );
        for number in 0..self.count() {
            let length = self.length_of(number);
            let _ = writeln!(
                playlist,
                "#EXTINF:{}.{:03},\nparts/{number}.m4s",
                length / 1000,
                length % 1000
            );
        }
        playlist.push_str("#EXT-X-ENDLIST\n");
        playlist
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_film_is_cut_evenly_and_a_short_rest_joins_the_last_part() {
        for (length, starts) in [
            (20_000, &[0, 6_000, 12_000, 18_000][..]),
            (19_999, &[0, 6_000, 12_000]),
            (12_005, &[0, 6_000]),
            (1_000, &[0]),
            (0, &[0]),
            (-5, &[0]),
        ] {
            assert_eq!(Parts::even(length).starts, starts, "{length}");
        }
    }

    #[test]
    fn a_copied_picture_is_cut_at_its_keyframes_alone() {
        let keyframes = [
            0, 2_000, 5_990, 8_000, 11_000, 30_000, 31_000, 30_000, 59_500,
        ];

        let parts = Parts::at_keyframes(&keyframes, 60_000);

        assert_eq!(parts.starts, [0, 5_990, 30_000]);
        assert_eq!(Parts::at_keyframes(&[], 60_000).starts, [0]);
        // A film whose first keyframe is late still starts at 0.
        assert_eq!(Parts::at_keyframes(&[9_000], 60_000).starts, [0, 9_000]);
    }

    #[test]
    fn what_starts_at_a_time_belongs_to_one_part() {
        let parts = Parts::even(20_000);

        for (at, part) in [
            (-20, 0),
            (0, 0),
            (5_900, 0),
            (5_999, 1),
            (6_000, 1),
            (6_042, 1),
            (18_000, 3),
            (90_000, 3),
        ] {
            assert_eq!(parts.part_at(at), part, "{at}");
        }
        assert_eq!(parts.start_of(3), Some(18_000));
        assert_eq!(parts.start_of(4), None);
    }

    #[test]
    fn the_playlist_lists_every_part_with_its_length() {
        let playlist = Parts::at_keyframes(&[0, 6_006, 16_016], 20_500).playlist();

        assert_eq!(
            playlist,
            "#EXTM3U\n#EXT-X-VERSION:7\n#EXT-X-TARGETDURATION:11\n#EXT-X-PLAYLIST-TYPE:VOD\n\
             #EXT-X-MAP:URI=\"init.mp4\"\n#EXTINF:6.006,\nparts/0.m4s\n#EXTINF:10.010,\nparts/1.m4s\n\
             #EXTINF:4.484,\nparts/2.m4s\n#EXT-X-ENDLIST\n"
        );
    }
}
