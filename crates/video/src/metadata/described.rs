//! Movies and shows as a source describes them, whichever it is, and how its texts are cleaned
//! before they are kept.

use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::video_models::{CreditKind, ShowStatus, Source};

/// The most of a cast that is kept: a long-running film's has hundreds.
pub(super) const MOST_ACTORS: usize = 20;
pub(super) const MOST_STUDIOS: usize = 5;
/// Far above any description a source has.
pub(super) const MOST_CHARS: usize = 10_000;

/// A source's entry: two sources may use one number for different titles.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EntryId {
    pub source: Source,
    /// Its number there.
    pub id: i64,
}

impl EntryId {
    pub fn tmdb(id: i64) -> EntryId {
        EntryId {
            source: Source::Tmdb,
            id,
        }
    }

    pub fn tvmaze(id: i64) -> EntryId {
        EntryId {
            source: Source::TvMaze,
            id,
        }
    }
}

impl std::fmt::Display for EntryId {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}'s entry {}", self.source.as_str(), self.id)
    }
}

/// Where a picture lies on its source's image host: each source's addresses have a form of their
/// own, which tells them apart.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PicturePath(String);

impl PicturePath {
    /// `raw`, when it has the form of `source`'s.
    pub fn of(source: Source, raw: &str) -> Option<PicturePath> {
        static TMDB: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"^/[A-Za-z0-9_-]{1,100}\.(jpg|jpeg|png|webp)$").expect("a pattern")
        });
        static TVMAZE: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(
                r"^/uploads/images/[a-z_]{1,40}/[0-9]{1,12}/[0-9]{1,12}\.(jpg|jpeg|png|webp)$",
            )
            .expect("a pattern")
        });
        let form = match source {
            Source::Tmdb => &TMDB,
            Source::TvMaze => &TVMAZE,
        };
        form.is_match(raw).then(|| PicturePath(raw.to_string()))
    }

    /// `raw`, as [`PicturePath::as_str`] gave it.
    pub fn parse(raw: &str) -> Option<PicturePath> {
        Source::ALL
            .into_iter()
            .find_map(|source| PicturePath::of(source, raw))
    }

    pub fn source(&self) -> Source {
        match self.0.starts_with("/uploads/") {
            true => Source::TvMaze,
            false => Source::Tmdb,
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// An entry a search finds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Hit {
    /// Its number at the source that found it.
    pub id: i64,
    pub title: String,
    pub original_title: Option<String>,
    pub year: Option<i64>,
    pub overview: Option<String>,
    pub poster: Option<PicturePath>,
}

/// What a search finds: its first page, and whether that is all.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Hits {
    pub hits: Vec<Hit>,
    pub complete: bool,
}

/// What a source says of a movie or a show.
#[derive(Debug, Clone, PartialEq)]
pub struct Details {
    pub entry: EntryId,
    pub imdb_id: Option<String>,
    pub tvdb_id: Option<i64>,
    pub title: String,
    pub original_title: Option<String>,
    pub overview: Option<String>,
    pub tagline: Option<String>,
    pub content_rating: Option<String>,
    pub released_on: Option<String>,
    pub ended_on: Option<String>,
    pub status: Option<ShowStatus>,
    pub rating: Option<f64>,
    pub votes: i64,
    pub studios: Vec<String>,
    /// By TMDB's numbers, whoever says it: the same genre of two sources is one.
    pub genres: Vec<(i64, String)>,
    pub credits: Vec<Credit>,
    pub poster: Option<PicturePath>,
    pub backdrop: Option<PicturePath>,
}

/// Someone who made or played in a title.
#[derive(Debug, Clone, PartialEq)]
pub struct Credit {
    /// Their number at the source of the title's details.
    pub person_id: i64,
    pub name: String,
    pub kind: CreditKind,
    /// The character an actor plays.
    pub role: Option<String>,
    pub portrait: Option<PicturePath>,
}

/// What a source says of a season and each of its episodes.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SeasonDetails {
    pub title: Option<String>,
    pub overview: Option<String>,
    pub poster: Option<PicturePath>,
    pub episodes: Vec<EpisodeDetails>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct EpisodeDetails {
    pub number: i64,
    pub title: Option<String>,
    pub overview: Option<String>,
    pub aired_on: Option<String>,
    pub rating: Option<f64>,
    pub votes: i64,
    pub still: Option<PicturePath>,
}

/// A season as a show lists it.
#[derive(Debug, Clone, PartialEq)]
pub struct ListedSeason {
    pub number: i64,
    pub starts_on: String,
}

/// `raw` as plain text: trimmed, without control characters but line breaks, cut at `MOST_CHARS`;
/// `None` for nothing.
pub(super) fn text(raw: Option<String>) -> Option<String> {
    let text: String = raw?
        .trim()
        .chars()
        .filter(|c| *c == '\n' || !c.is_control())
        .take(MOST_CHARS)
        .collect();
    (!text.is_empty()).then_some(text)
}

/// `raw` when it is a day, `YYYY-MM-DD`: a source may answer an empty text for an unknown one.
pub(super) fn day(raw: Option<String>) -> Option<String> {
    raw.filter(|day| day.parse::<jiff::civil::Date>().is_ok() && day.len() == 10)
}

/// Whether `id` has IMDb's form: the app makes an address of it.
pub(super) fn is_imdb_id(id: &str) -> bool {
    id.strip_prefix("tt").is_some_and(|number| {
        (5..=12).contains(&number.len()) && number.bytes().all(|byte| byte.is_ascii_digit())
    })
}

/// Whether `name` only counts — "Episode 5", "Staffel 2" — as a source names what has no title.
pub(super) fn is_numbered(name: &str, number: i64) -> bool {
    let mut words = name.split_whitespace();
    let (first, second, none) = (words.next(), words.next(), words.next());
    none.is_none()
        && first.is_some_and(|word| word.chars().all(|c| !c.is_ascii_digit()))
        && second.and_then(|word| word.parse().ok()) == Some(number)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_path_names_one_file_on_its_sources_image_host() {
        const TVMAZES: &str = "/uploads/images/original_untouched/0/1389.jpg";
        for (raw, source) in [
            ("/a1_B-c.jpg", Source::Tmdb),
            ("/x.png", Source::Tmdb),
            (TVMAZES, Source::TvMaze),
            ("/uploads/images/medium_portrait/0/1.png", Source::TvMaze),
        ] {
            let path = PicturePath::parse(raw).unwrap();
            assert_eq!(path.source(), source, "{raw}");
            assert_eq!(PicturePath::of(source, raw), Some(path), "{raw}");
        }
        assert_eq!(PicturePath::of(Source::Tmdb, TVMAZES), None);
        assert_eq!(PicturePath::of(Source::TvMaze, "/x.png"), None);
        for refused in [
            "x.jpg",
            "/../x.jpg",
            "/a/b.jpg",
            "//evil.example/x.jpg",
            "/x.svg",
            "/x.jpg?y",
            "/x.jpg\n",
            "",
            "/uploads/images/original_untouched/../1.jpg",
            "/uploads/images/original_untouched/0/1.jpg?y",
            "//uploads/images/original_untouched/0/1.jpg",
        ] {
            assert!(PicturePath::parse(refused).is_none(), "{refused:?}");
        }
    }

    #[test]
    fn a_name_that_only_counts_is_no_title() {
        for counted in ["Episode 5", "Folge 5", "Épisode 5", "第 5"] {
            assert!(is_numbered(counted, 5), "{counted}");
        }
        for title in ["Episode 6", "Apollo 13", "Five", "5", "24 5", "Der Fall 5"] {
            assert!(!is_numbered(title, 5), "{title}");
        }
    }
}
