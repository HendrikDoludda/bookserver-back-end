//! What a video's path says: the movie it is, or the show and the episodes, as people, Plex,
//! Jellyfin and release groups name them. Only the path is read, never the disk, and what it
//! doesn't say is never guessed.

use std::{ffi::OsStr, path::Path, sync::LazyLock};

use jiff::civil::Date;
use regex::{Match, Regex};

use crate::languages;
use bookserver_core::scanner::scan::match_key;

const VIDEOS: [&str; 8] = ["mkv", "mp4", "m4v", "mov", "avi", "webm", "ts", "m2ts"];

/// Folders inside a movie's or show's that hold something else than it.
const EXTRAS: [&str; 14] = [
    "backdrops",
    "behind the scenes",
    "bonus",
    "deleted scenes",
    "extra",
    "extras",
    "featurettes",
    "interviews",
    "other",
    "sample",
    "samples",
    "scenes",
    "shorts",
    "trailers",
];

/// A disc's own folders: its films lie in them cut into numbered pieces.
const DISCS: [&str; 2] = ["bdmv", "video_ts"];

/// The most episodes one file is believed to hold: a larger range is something else.
const MOST_IN_A_FILE: i64 = 50;

/// A movie or show as a name gives it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct WorkName {
    pub title: String,
    pub year: Option<i64>,
    pub tmdb_id: Option<i64>,
    pub tvdb_id: Option<i64>,
    pub imdb_id: Option<String>,
}

impl WorkName {
    /// What finds it again in its directory: two of one title are told apart by their years.
    pub fn match_key(&self) -> String {
        let title = match_key(&self.title);
        match self.year {
            Some(year) => format!("{title} ({year})"),
            None => title,
        }
    }

    fn has_id(&self) -> bool {
        self.tmdb_id.is_some() || self.tvdb_id.is_some() || self.imdb_id.is_some()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct MovieName {
    pub movie: WorkName,
    /// What tells this file from the movie's others, such as "4K".
    pub version: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct EpisodeName {
    pub show: WorkName,
    /// 0 for the specials, the year for episodes known by their date.
    pub season: i64,
    pub episodes: Episodes,
    pub title: Option<String>,
    pub version: Option<String>,
}

/// Which episodes of its season a file holds.
#[derive(Debug, Clone, PartialEq)]
pub enum Episodes {
    /// At least one, in the file's order.
    Numbers(Vec<i64>),
    /// The one of this day, `YYYY-MM-DD`.
    Aired(String),
}

// === Which files =============================================================

/// Whether `path` has one of `extensions`, each in lowercase.
pub fn has_extension(path: &Path, extensions: &[&str]) -> bool {
    path.extension()
        .and_then(OsStr::to_str)
        .is_some_and(|own| extensions.iter().any(|one| own.eq_ignore_ascii_case(one)))
}

pub fn is_video(path: &Path) -> bool {
    has_extension(path, &VIDEOS)
}

/// Whether the file at `relative`, a path below the directory, is a trailer, a sample or another
/// extra, or a piece of a disc. A folder directly in the directory is never an extra's: one called
/// `Shorts` holds films.
pub fn is_left_out(relative: &Path) -> bool {
    static MARKED: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"-(?:behindthescenes|clip|deleted|deletedscene|featurette|interview|other|sample|scene|short|trailer)$",
        )
    });
    static ALONE: LazyLock<Regex> = LazyLock::new(|| regex(r"^(?:sample|trailer)\b|[ .]sample$"));

    let folders = folders_of(relative);
    let stem = text(relative.file_stem());
    let named = |folder: &str, names: &[&str]| names.contains(&folder.to_lowercase().as_str());
    folders.iter().any(|folder| named(folder, &DISCS))
        || folders.iter().skip(1).any(|folder| named(folder, &EXTRAS))
        || MARKED.is_match(&stem)
        || (!folders.is_empty() && ALONE.is_match(&stem))
}

/// The latest year a name can give: films are announced for the next one.
pub fn latest_year() -> i64 {
    i64::from(jiff::Zoned::now().year()) + 1
}

// === Movies ==================================================================

/// The movie the file at `relative` is, a path below the directory: as its folder names it, when
/// that gives a year or an id, else as the file does. A year above `latest_year` is part of a
/// title.
pub fn movie(relative: &Path, latest_year: i64) -> MovieName {
    let file = Parsed::of(&text(relative.file_stem()), latest_year);
    let folder = folders_of(relative)
        .iter()
        .rev()
        .map(|folder| Parsed::of(folder, latest_year).work)
        .find(|folder| folder.year.is_some() || folder.has_id())
        // A file with a year of its own in a folder of another is one movie of several in it.
        .filter(|folder| file.work.year.is_none() || file.work.year == folder.year);
    let Some(folder) = folder else {
        let version = file.version(None);
        return MovieName {
            version,
            movie: file.named_alone(),
        };
    };
    MovieName {
        version: file.version(Some(&folder)),
        movie: WorkName {
            tmdb_id: folder.tmdb_id.or(file.work.tmdb_id),
            tvdb_id: folder.tvdb_id.or(file.work.tvdb_id),
            imdb_id: folder.imdb_id.or(file.work.imdb_id),
            ..folder
        },
    }
}

/// A name taken apart.
struct Parsed {
    work: WorkName,
    edition: Option<String>,
    /// What follows the title and the year.
    rest: String,
    /// The title and year of a name like `Heat.1995`, which nothing says more surely. With a space
    /// before it the year stays in the title, as in "Wonder Woman 1984".
    ends_in_year: Option<(String, i64)>,
}

impl Parsed {
    fn of(name: &str, latest_year: i64) -> Parsed {
        Parsed::of_spaced(&spaced(name), name.contains(' '), latest_year)
    }

    /// `name`, given [`spaced`], `had_spaces` telling whether it had any of its own.
    fn of_spaced(name: &str, had_spaces: bool, latest_year: i64) -> Parsed {
        static IDS: LazyLock<Regex> = LazyLock::new(|| {
            regex(r"[{\[](?:(tmdb|tvdb|imdb)(?:id)?[-=]([a-z0-9]+)|edition-([^{}\[\]]+))[}\]]")
        });

        static LAST: LazyLock<Regex> = LazyLock::new(|| regex(r"^(.+) (\d{4}) *$"));

        let mut work = WorkName::default();
        let mut edition = None;
        for found in IDS.captures_iter(name) {
            let id = found.get(2).map(|id| id.as_str());
            let number = id.and_then(|id| id.parse().ok()).filter(|id: &i64| *id > 0);
            match found.get(1).map(|of| of.as_str().to_lowercase()).as_deref() {
                Some("tmdb") => work.tmdb_id = number,
                Some("tvdb") => work.tvdb_id = number,
                Some(_) => work.imdb_id = id.map(str::to_lowercase).filter(|id| is_imdb_id(id)),
                None => {
                    edition = found
                        .get(3)
                        .map(|edition| edition.as_str().trim().to_string())
                }
            }
        }
        let name = IDS.replace_all(name, " ");
        let name = without_group(&name);

        let year = year_in(name, latest_year);
        work.year = year.as_ref().map(|(year, _)| *year);
        let (title, rest) = match (&year, release_tag(name)) {
            (Some((_, found)), _) => (&name[..found.start], &name[found.end..]),
            (None, Some(tag)) => name.split_at(tag),
            (None, None) => (name, ""),
        };
        work.title = title_of(title);
        if work.title.is_empty() {
            work.title = title_of(name);
        }
        let last = LAST
            .captures(name)
            .filter(|_| !had_spaces && year.is_none() && rest.is_empty());
        let ends_in_year = last.and_then(|found| {
            let year = number(found.get(2)?).filter(|year| is_year(*year, latest_year))?;
            let title = title_of(found.get(1)?.as_str());
            (!title.is_empty()).then_some((title, year))
        });
        Parsed {
            work,
            edition,
            rest: rest.to_string(),
            ends_in_year,
        }
    }

    /// The movie or show, when no other name says more surely which it is.
    fn named_alone(self) -> WorkName {
        match self.ends_in_year {
            Some((title, year)) => WorkName {
                title,
                year: Some(year),
                ..self.work
            },
            None => self.work,
        }
    }

    /// What tells the file apart from others of its movie: its edition and what follows the title
    /// and the year, which are the folder's, `of_folder`, when that named the movie.
    fn version(&self, of_folder: Option<&WorkName>) -> Option<String> {
        let after_title = of_folder.and_then(|folder| {
            let rest = after_title(&self.work.title, &folder.title)?;
            let year = folder.year.map(|year| year.to_string());
            year.and_then(|year| after_title(rest.trim_start(), &year))
                .or(Some(rest))
        });
        let parts = [
            self.edition.as_deref(),
            after_title,
            Some(self.rest.as_str()),
        ];
        label(&parts.into_iter().flatten().collect::<Vec<_>>().join(" "))
    }
}

// === Shows ===================================================================

/// The show and the episodes the file at `relative` holds, a path below the directory: the first
/// folder is the show's, or for a file in none, what stands before the episode. `None` when its
/// name doesn't say which episode it is.
pub fn episode(relative: &Path, latest_year: i64) -> Option<EpisodeName> {
    let folders = folders_of(relative);
    let raw = text(relative.file_stem());
    let stem = spaced(&raw);
    let stem = without_group(&stem);
    let of_folder = folders
        .first()
        .map(|folder| show(&spaced(folder), folder.contains(' '), latest_year))
        .filter(|show| !show.title.is_empty());
    let title = of_folder.as_ref().map(|show| show.title.as_str());
    let season = folders.iter().rev().find_map(|folder| season_in(folder));
    let found = Found::in_name(stem, title, season, latest_year)?;
    let show = match of_folder {
        Some(show) => show,
        None => {
            let named = show(&stem[..found.start], raw.contains(' '), latest_year);
            Some(named).filter(|show| !show.title.is_empty())?
        }
    };

    let after = &stem[found.end..];
    let tag = release_tag(after).unwrap_or(after.len());
    Some(EpisodeName {
        show,
        season: found.season,
        episodes: found.episodes,
        title: episode_title(&after[..tag]),
        version: label(&after[tag..]),
    })
}

/// The show `name` names, given [`spaced`]; without a title when it names a season alone.
fn show(name: &str, had_spaces: bool, latest_year: i64) -> WorkName {
    let before = match SEASON.find(name) {
        Some(season) => &name[..season.start()],
        None => name,
    };
    if title_of(before).is_empty() {
        return WorkName::default();
    }
    Parsed::of_spaced(before, had_spaces, latest_year).named_alone()
}

static SEASON: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"\b(?:(?:season|staffel|saison)[ .-]*(\d{1,4})|s(\d{1,2})|(\d{1,3})\.? ?(?:season|staffel|saison))\b",
    )
});

/// The season a folder called `folder` holds, if it names one alone.
fn season_in(folder: &str) -> Option<i64> {
    static SPECIALS: LazyLock<Regex> = LazyLock::new(|| regex(r"^specials?$"));
    static RANGE: LazyLock<Regex> = LazyLock::new(|| regex(r"^ ?- ?s?\d"));

    let folder = spaced(folder);
    if SPECIALS.is_match(folder.trim()) {
        return Some(0);
    }
    let mut seasons = SEASON.captures_iter(&folder);
    let first = seasons.next()?;
    let end = first.get(0)?.end();
    if seasons.next().is_some() || RANGE.is_match(&folder[end..]) {
        return None;
    }
    number(first.iter().skip(1).flatten().next()?)
}

/// Where a file's name says which episodes it holds, and which.
struct Found {
    start: usize,
    end: usize,
    season: i64,
    episodes: Episodes,
}

impl Found {
    /// The first way `stem` names episodes in. `show` is the title its folder gives, and `season`
    /// the season.
    fn in_name(
        stem: &str,
        show: Option<&str>,
        season: Option<i64>,
        latest_year: i64,
    ) -> Option<Found> {
        static NUMBERED: LazyLock<Regex> = LazyLock::new(|| regex(r"\bs(\d{1,4})[ .-]*e(\d{1,4})"));
        static CROSSED: LazyLock<Regex> = LazyLock::new(|| regex(r"\b(\d{1,2})x(\d{1,3})\b"));
        static EPISODE: LazyLock<Regex> =
            LazyLock::new(|| regex(r"\b(?:episode|épisode|folge|ep|e)[ .-]*(\d{1,4})\b"));
        static BETWEEN: LazyLock<Regex> =
            LazyLock::new(|| regex(r"(?:^ *| - )(\d{1,4})(?:v\d)?(?: *$| - | *[\[(])"));
        static LEADING: LazyLock<Regex> = LazyLock::new(|| regex(r"^ *(\d{1,3})\b"));

        for pattern in [&NUMBERED, &CROSSED] {
            if let Some(found) = pattern.captures(stem) {
                let season = number(found.get(1)?)?;
                return Found::numbered(stem, found.get(0)?.start(), season, found.get(2)?);
            }
        }
        if let Some(found) = Found::aired(stem, latest_year) {
            return Some(found);
        }
        if let Some(found) = EPISODE.captures(stem) {
            let start = found.get(0)?.start();
            return Found::numbered(stem, start, season.unwrap_or(1), found.get(1)?);
        }

        // Without its title first: that may be a number, as of the show "24".
        let after_title = show.and_then(|show| after_title(stem, show));
        let rest = after_title.unwrap_or(stem);
        let skipped = stem.len() - rest.len();
        let bounded = BETWEEN
            .captures(rest)
            .filter(|_| show.is_some())
            .and_then(|found| Some((found.get(0)?.start(), found.get(1)?)))
            .filter(|(start, digits)| {
                let is_year = number(*digits).is_some_and(|it| (1900..=latest_year).contains(&it));
                // At the start of a name without the title, it may be the title.
                !is_year && (*start > 0 || after_title.is_some() || season.is_some())
            });
        let leading = || {
            let found = LEADING.captures(rest).filter(|_| season.is_some())?;
            Some((0, found.get(1)?))
        };
        let (start, digits) = bounded.or_else(leading)?;
        Some(Found {
            start: skipped + start,
            end: skipped + digits.end(),
            season: season.unwrap_or(1),
            episodes: Episodes::Numbers(vec![number(digits)?]),
        })
    }

    /// The episodes from `first` on, which the name at `start` begins to list: `E01E02`, `E01-E03`
    /// and `E01-03`.
    fn numbered(stem: &str, start: usize, season: i64, first: Match) -> Option<Found> {
        static NEXT: LazyLock<Regex> = LazyLock::new(|| {
            regex(r"^(?:[ .]*(-?)[ .]*(?:s\d{1,4})?e(\d{1,4})|(-)(?:\d{1,2}x)?(\d{1,3})\b)")
        });

        let mut episodes = vec![number(first)?];
        let mut end = first.end();
        while let Some(found) = NEXT.captures(&stem[end..]) {
            let next = number(found.get(2).or(found.get(4))?)?;
            let last = *episodes.last()?;
            let is_range =
                found.get(3).is_some() || found.get(1).is_some_and(|dash| !dash.is_empty());
            if next <= last || next - episodes[0] >= MOST_IN_A_FILE {
                break;
            }
            if is_range {
                episodes.extend(last + 1..=next);
            } else {
                episodes.push(next);
            }
            end += found.get(0)?.end();
        }
        Some(Found {
            start,
            end,
            season,
            episodes: Episodes::Numbers(episodes),
        })
    }

    /// The episode of a day, such as `2019-05-01`; its season is the year.
    fn aired(stem: &str, latest_year: i64) -> Option<Found> {
        static DATE: LazyLock<Regex> =
            LazyLock::new(|| regex(r"\b((?:19|20)\d\d)[ .-](\d\d)[ .-](\d\d)\b"));

        let found = DATE.captures(stem)?;
        let year = number(found.get(1)?).filter(|year| *year <= latest_year)?;
        let date = Date::new(
            year.try_into().ok()?,
            number(found.get(2)?)?.try_into().ok()?,
            number(found.get(3)?)?.try_into().ok()?,
        )
        .ok()?;
        let whole = found.get(0)?;
        Some(Found {
            start: whole.start(),
            end: whole.end(),
            season: year,
            episodes: Episodes::Aired(date.to_string()),
        })
    }
}

/// The episode's title in `text`, what stands between its number and the release's tags.
fn episode_title(text: &str) -> Option<String> {
    static BRACKETED: LazyLock<Regex> =
        LazyLock::new(|| regex(r"\[[^\]]*\]|\{[^}]*\}|\([^)]*\)$|[\[({][^\])}]*$|^v\d\b"));

    let title = title_of(&BRACKETED.replace_all(text.trim(), " "));
    let title = title.trim_start_matches([' ', '-', '.']);
    // `Show.S01E01.German.1080p` has no title.
    (!title.is_empty() && languages::known(title).is_none()).then(|| title.to_string())
}

// === Parts of names ==========================================================

fn regex(pattern: &str) -> Regex {
    Regex::new(&format!("(?i){pattern}")).expect("a pattern written here is sound")
}

fn text(name: Option<&OsStr>) -> String {
    name.unwrap_or_default().to_string_lossy().into_owned()
}

/// The names of the folders the file at `relative` lies in, outermost first.
fn folders_of(relative: &Path) -> Vec<String> {
    relative
        .parent()
        .into_iter()
        .flat_map(Path::iter)
        .map(|folder| folder.to_string_lossy().into_owned())
        .collect()
}

fn number(digits: Match) -> Option<i64> {
    digits.as_str().parse().ok()
}

fn is_imdb_id(id: &str) -> bool {
    id.strip_prefix("tt")
        .is_some_and(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
}

/// `name` with spaces for what stands for them: every underscore, and in a name without a space
/// every dot.
fn spaced(name: &str) -> String {
    let dots = !name.contains(' ');
    name.chars()
        .map(|letter| match letter {
            '_' => ' ',
            '.' if dots => ' ',
            letter => letter,
        })
        .collect()
}

/// `name` without the release group some write before it, as in `[Group] Show - 05`.
fn without_group(name: &str) -> &str {
    let name = name.trim();
    let Some((_, rest)) = name
        .strip_prefix('[')
        .and_then(|inside| inside.split_once(']'))
    else {
        return name;
    };
    match rest.trim() {
        "" => name,
        rest => rest,
    }
}

/// The year in `name` after its title, and where it stands: one in brackets, else the last bare
/// one a release tag follows. Any other may belong to the title, as in "Blade Runner 2049".
fn year_in(name: &str, latest_year: i64) -> Option<(i64, std::ops::Range<usize>)> {
    static BRACKETED: LazyLock<Regex> = LazyLock::new(|| regex(r"[(\[](\d{4})[)\]]"));
    static BARE: LazyLock<Regex> = LazyLock::new(|| regex(r"\b\d{4}\b"));

    let accepted = |digits: Match, whole: Match| {
        let year = number(digits).filter(|year| is_year(*year, latest_year))?;
        let titled = !title_of(&name[..whole.start()]).is_empty();
        titled.then_some((year, whole.range()))
    };
    let bracketed = BRACKETED
        .captures_iter(name)
        .find_map(|found| accepted(found.get(1)?, found.get(0)?));
    bracketed.or_else(|| {
        let tag = release_tag(name)?;
        BARE.find_iter(&name[..tag])
            .filter_map(|found| accepted(found, found))
            .last()
    })
}

/// Whether a film can be of `year`.
fn is_year(year: i64, latest_year: i64) -> bool {
    (1880..=latest_year).contains(&year)
}

/// Where what a release group says of a file begins in `name`: its picture's size, its source, its
/// codecs, with the bracket they stand in.
fn release_tag(name: &str) -> Option<usize> {
    static TAG: LazyLock<Regex> = LazyLock::new(|| {
        regex(concat!(
            r"\b(?:\d{3,4}[pi]|4k|uhd|hdr(?:10)?|dolby vision|10 ?bit|3d",
            r"|blu-?ray|bd-?(?:rip|remux)|br-?rip|remux|dvd(?:-?rip|-?r|[59])?|web-?(?:dl|rip)",
            r"|hdtv|hd-?rip|[hx][ .]?26[45]|hevc|avc|av1|xvid|divx|dts|truehd|e?ac3|aac",
            r"|german dl|dual audio)\b",
        ))
    });

    let tag = TAG.find(name)?.start();
    let bracket = name[..tag]
        .rfind(['(', '['])
        .filter(|open| !name[*open..tag].contains([')', ']']));
    Some(bracket.unwrap_or(tag))
}

/// `text` as a title: without what separates it from its neighbours, and a bracket left open.
fn title_of(text: &str) -> String {
    let text = text
        .trim_start_matches([' ', '-', '.'])
        .trim_end_matches([' ', '-', '(', '[', '{']);
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// What follows `title` in `name`, which starts with it, in any case; `None` when it doesn't.
fn after_title<'a>(name: &'a str, title: &str) -> Option<&'a str> {
    let key = match_key(title);
    let mut ends = name
        .char_indices()
        .map(|(at, letter)| at + letter.len_utf8());
    // The last one: a letter's accent can be a character of its own behind it.
    let end = ends.rfind(|end| match_key(&name[..*end]) == key)?;
    let rest = &name[end..];
    rest.chars()
        .next()
        .is_none_or(|next| !next.is_alphanumeric())
        .then_some(rest)
}

/// `text` as a version's name, brackets left out; `None` when nothing is left of it.
fn label(text: &str) -> Option<String> {
    let text = text.replace(['(', ')', '[', ']', '{', '}'], " ");
    let words: Vec<&str> = text
        .split_whitespace()
        .skip_while(|word| matches!(*word, "-" | "." | ","))
        .collect();
    let label = words.join(" ");
    let label = label.trim_matches(['-', '.', ',', ' ']);
    (!label.is_empty()).then(|| label.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    const LATEST: i64 = 2028;

    /// Title, year and version of the movie at `path`.
    fn movie_at(path: &str) -> (String, Option<i64>, Option<String>) {
        let named = movie(Path::new(path), LATEST);
        (named.movie.title, named.movie.year, named.version)
    }

    fn assert_movies(movies: &[(&str, &str, Option<i64>, Option<&str>)]) {
        for (path, title, year, version) in movies {
            let expected = (title.to_string(), *year, version.map(str::to_string));
            assert_eq!(movie_at(path), expected, "{path}");
        }
    }

    /// The show, season, episodes and title of the file at `path`, as one text.
    fn episode_at(path: &str) -> Option<String> {
        let named = episode(Path::new(path), LATEST)?;
        let episodes = match named.episodes {
            Episodes::Numbers(numbers) => numbers
                .iter()
                .map(|number| format!("E{number}"))
                .collect::<String>(),
            Episodes::Aired(day) => format!(" {day}"),
        };
        let title = named.title.map(|title| format!(" {title}"));
        Some(format!(
            "{} S{}{episodes}{}",
            named.show.match_key(),
            named.season,
            title.unwrap_or_default()
        ))
    }

    fn assert_episodes(episodes: &[(&str, &str)]) {
        for (path, expected) in episodes {
            assert_eq!(episode_at(path).as_deref(), Some(*expected), "{path}");
        }
    }

    #[test]
    fn a_movie_is_named_by_its_folder_or_its_file() {
        assert_movies(&[
            ("Heat (1995)/Heat (1995).mkv", "Heat", Some(1995), None),
            ("Heat (1995)/heat.mkv", "Heat", Some(1995), None),
            ("Heat (1995)/a8f3.mkv", "Heat", Some(1995), None),
            ("Heat (1995).mkv", "Heat", Some(1995), None),
            ("Heat [1995].mkv", "Heat", Some(1995), None),
            ("Heat.mkv", "Heat", None, None),
            ("Crime/Heat.mkv", "Heat", None, None),
            ("Crime/Heat (1995)/Heat.mkv", "Heat", Some(1995), None),
            ("Heat (1995)/Disc/Heat.mkv", "Heat", Some(1995), None),
            (
                "(500) Days of Summer (2009).mkv",
                "(500) Days of Summer",
                Some(2009),
                None,
            ),
            ("S.W.A.T. (2003).mkv", "S.W.A.T.", Some(2003), None),
            (
                "Der_Untergang_(2004).mkv",
                "Der Untergang",
                Some(2004),
                None,
            ),
            ("WALL·E (2008).mp4", "WALL·E", Some(2008), None),
            (
                "千と千尋の神隠し (2001).mkv",
                "千と千尋の神隠し",
                Some(2001),
                None,
            ),
        ]);
    }

    #[test]
    fn a_collection_folder_keeps_its_movies_apart() {
        assert_movies(&[
            (
                "Alien (1979-1997)/Aliens (1986).mkv",
                "Aliens",
                Some(1986),
                None,
            ),
            ("Alien (1979)/Aliens (1986).mkv", "Aliens", Some(1986), None),
            ("Filme 2019/Joker.mkv", "Joker", None, None),
            ("2019/Joker.mkv", "Joker", None, None),
        ]);
    }

    #[test]
    fn a_release_groups_name_is_read_up_to_its_year_or_tags() {
        assert_movies(&[
            (
                "Heat.1995.1080p.BluRay.x264-GRP.mkv",
                "Heat",
                Some(1995),
                Some("1080p BluRay x264-GRP"),
            ),
            (
                "Joker.2019.German.DL.2160p.UHD.mkv",
                "Joker",
                Some(2019),
                Some("German DL 2160p UHD"),
            ),
            ("Heat 1080p.mkv", "Heat", None, Some("1080p")),
            (
                "[GRP] Heat (1995) [1080p].mkv",
                "Heat",
                Some(1995),
                Some("1080p"),
            ),
            ("Heat (1080p).mkv", "Heat", None, Some("1080p")),
            (
                "Heat (Extended 1080p).mkv",
                "Heat",
                None,
                Some("Extended 1080p"),
            ),
        ]);
    }

    #[test]
    fn a_number_in_a_title_is_no_year() {
        assert_movies(&[
            ("Blade Runner 2049.mkv", "Blade Runner 2049", None, None),
            (
                "Blade Runner 2049 (2017).mkv",
                "Blade Runner 2049",
                Some(2017),
                None,
            ),
            (
                "Blade.Runner.2049.2017.1080p.mkv",
                "Blade Runner 2049",
                Some(2017),
                Some("1080p"),
            ),
            (
                "Wonder.Woman.1984.2020.2160p.mkv",
                "Wonder Woman 1984",
                Some(2020),
                Some("2160p"),
            ),
            ("Wonder Woman 1984.mkv", "Wonder Woman 1984", None, None),
            (
                "2001 A Space Odyssey 1080p.mkv",
                "2001 A Space Odyssey",
                None,
                Some("1080p"),
            ),
            ("2012 (2009)/2012.mkv", "2012", Some(2009), None),
            ("1917.mkv", "1917", None, None),
            ("(2019).mkv", "(2019)", None, None),
            ("Heat (9999).mkv", "Heat (9999)", None, None),
            ("300.mkv", "300", None, None),
        ]);
    }

    #[test]
    fn a_name_without_spaces_may_end_in_its_year() {
        assert_movies(&[
            ("Heat.1995.mp4", "Heat", Some(1995), None),
            ("Heat_1995.mp4", "Heat", Some(1995), None),
            ("The.Big.Sleep.1946.mkv", "The Big Sleep", Some(1946), None),
            ("Crime/Heat.1995.mp4", "Heat", Some(1995), None),
            (
                "Heat.1995.{edition-Final}.mkv",
                "Heat",
                Some(1995),
                Some("Final"),
            ),
            ("Blade.Runner.2049.mkv", "Blade Runner 2049", None, None),
            ("Wonder Woman 1984.mkv", "Wonder Woman 1984", None, None),
            ("Heat 1995.mkv", "Heat 1995", None, None),
            ("1917.mkv", "1917", None, None),
            ("Heat.19950.mkv", "Heat 19950", None, None),
        ]);
    }

    #[test]
    fn the_year_of_its_folder_is_no_version() {
        assert_movies(&[
            ("Heat (1995)/Heat.1995.mp4", "Heat", Some(1995), None),
            ("Heat (1995)/Heat 1995.mp4", "Heat", Some(1995), None),
            (
                "Heat (1995)/Heat.1995.Extended.mp4",
                "Heat",
                Some(1995),
                Some("Extended"),
            ),
            (
                "Wonder Woman 1984 (2020)/Wonder.Woman.1984.mkv",
                "Wonder Woman 1984",
                Some(2020),
                None,
            ),
            ("2012 (2009)/2012.2009.mkv", "2012", Some(2009), None),
            (
                "Heat (1995)/Heat 1080.mkv",
                "Heat",
                Some(1995),
                Some("1080"),
            ),
        ]);
    }

    #[test]
    fn versions_of_a_movie_are_told_apart() {
        assert_movies(&[
            (
                "Heat (1995)/Heat (1995) - 4K.mkv",
                "Heat",
                Some(1995),
                Some("4K"),
            ),
            (
                "Heat (1995)/Heat - Director's Cut.mkv",
                "Heat",
                Some(1995),
                Some("Director's Cut"),
            ),
            (
                "Heat (1995)/Heat (1995) [1080p] [BluRay].mkv",
                "Heat",
                Some(1995),
                Some("1080p BluRay"),
            ),
            (
                "Heat (1995)/Heat (1995) {edition-Final Cut} 4K.mkv",
                "Heat",
                Some(1995),
                Some("Final Cut 4K"),
            ),
            ("Heat (1995)/Heat cd1.avi", "Heat", Some(1995), Some("cd1")),
            ("Heat (1995)/Heated.mkv", "Heat", Some(1995), None),
        ]);
    }

    #[test]
    fn ids_are_read_as_plex_and_jellyfin_write_them() {
        let ids = |path: &str| {
            let work = movie(Path::new(path), LATEST).movie;
            assert_eq!(
                (work.title.as_str(), work.year),
                ("Heat", Some(1995)),
                "{path}"
            );
            (work.tmdb_id, work.tvdb_id, work.imdb_id)
        };
        let imdb = Some("tt0113277".to_string());

        assert_eq!(
            ids("Heat (1995) {tmdb-949}/Heat.mkv"),
            (Some(949), None, None)
        );
        assert_eq!(ids("Heat (1995) [tmdbid-949].mkv"), (Some(949), None, None));
        assert_eq!(ids("Heat (1995) [tvdbid=313].mkv"), (None, Some(313), None));
        assert_eq!(
            ids("Heat (1995)/Heat {tmdb-949} {imdb-TT0113277}.mkv"),
            (Some(949), None, imdb)
        );
        for broken in [
            "{tmdb-x}",
            "{tmdb-0}",
            "{imdb-949}",
            "{tmdb-99999999999999999999}",
        ] {
            let path = format!("Heat (1995) {broken}.mkv");
            assert_eq!(ids(&path), (None, None, None), "{broken}");
        }
        let by_id = movie(Path::new("Heat {tmdb-949}/a8f3.mkv"), LATEST).movie;
        assert_eq!((by_id.title.as_str(), by_id.year), ("Heat", None));
    }

    #[test]
    fn a_key_finds_a_title_again_in_any_case_and_tells_years_apart() {
        let key = |path: &str| movie(Path::new(path), LATEST).movie.match_key();

        assert_eq!(key("HEAT (1995).mkv"), key("heat (1995)/x.mkv"));
        assert_eq!(key("A\u{308}rger (2001).mkv"), key("ÄRGER (2001).mkv"));
        assert_ne!(key("Heat (1995).mkv"), key("Heat (1986).mkv"));
        assert_ne!(key("Heat (1995).mkv"), key("Heat.mkv"));
    }

    #[test]
    fn episodes_are_read_from_every_usual_form() {
        assert_episodes(&[
            ("Lost/Season 1/Lost S01E02.mkv", "lost S1E2"),
            ("Lost/Season 1/Lost - s01e02 - Pilot.mkv", "lost S1E2 Pilot"),
            ("Lost/Lost.S01.E02.mkv", "lost S1E2"),
            ("Lost/Lost 1x02 Pilot.avi", "lost S1E2 Pilot"),
            ("Lost/Staffel 2/Folge 3.mkv", "lost S2E3"),
            ("Lost/2. Staffel/Episode 3 - Pilot.mkv", "lost S2E3 Pilot"),
            ("Lost/Season 01/E05.mkv", "lost S1E5"),
            ("Lost/Episode 7.mkv", "lost S1E7"),
            ("Lost/Season 3/04 - Pilot.mkv", "lost S3E4 Pilot"),
            ("Lost/Season 3/04.mkv", "lost S3E4"),
            ("Lost/Season 3/04. Pilot.mkv", "lost S3E4 Pilot"),
            ("Lost/Specials/S00E01.mkv", "lost S0E1"),
            ("Lost/Specials/02 - Recap.mkv", "lost S0E2 Recap"),
            ("Lost/Season 1/Lost S02E03.mkv", "lost S2E3"),
            ("Lost (2004)/S01E01.mkv", "lost (2004) S1E1"),
            ("Lost S01E02 Pilot.mkv", "lost S1E2 Pilot"),
            ("Lost (2004) - S01E02.mkv", "lost (2004) S1E2"),
        ]);
    }

    #[test]
    fn a_file_of_several_episodes_lists_them() {
        assert_episodes(&[
            ("Lost/Lost S01E01E02.mkv", "lost S1E1E2"),
            ("Lost/Lost S01E01-E03.mkv", "lost S1E1E2E3"),
            ("Lost/Lost S01E01-03 - Pilot.mkv", "lost S1E1E2E3 Pilot"),
            ("Lost/Lost S01E01 - E02.mkv", "lost S1E1E2"),
            ("Lost/Lost S01E01-S01E02.mkv", "lost S1E1E2"),
            ("Lost/Lost 1x01-02.mkv", "lost S1E1E2"),
            ("Lost/Lost S01E01-1080p.mkv", "lost S1E1"),
            ("Lost/Lost S01E01-720.mkv", "lost S1E1 720"),
            ("Lost/Lost S01E05E01.mkv", "lost S1E5 E01"),
        ]);
    }

    #[test]
    fn episodes_by_their_day_are_in_the_season_of_its_year() {
        assert_episodes(&[
            (
                "News/News - 2019-05-01 - Interview.mkv",
                "news S2019 2019-05-01 Interview",
            ),
            (
                "News/2019/News.2019.05.01.720p.mkv",
                "news S2019 2019-05-01",
            ),
            ("News 2019-05-01.mkv", "news S2019 2019-05-01"),
        ]);
        assert_eq!(episode_at("News/News 2019-13-01.mkv"), None);
        assert_eq!(episode_at("News/News 2019-02-30.mkv"), None);
    }

    #[test]
    fn a_show_named_by_a_number_or_numbered_through_is_read() {
        assert_episodes(&[
            ("24/Season 1/24 - 05.mkv", "24 S1E5"),
            ("24/Season 1/24 S01E05.mkv", "24 S1E5"),
            ("1883/Season 1/03.mkv", "1883 S1E3"),
            ("9-1-1/9-1-1 - S02E03.mkv", "9-1-1 S2E3"),
            ("Naruto/[Grp] Naruto - 105 [1080p].mkv", "naruto S1E105"),
            ("Naruto/Naruto 105.mkv", "naruto S1E105"),
            (
                "One Piece/One Piece - 1071v2 (1080p).mkv",
                "one piece S1E1071",
            ),
            (
                "[Grp] Naruto [BD 1080p]/Naruto - 03 (BD 1080p) [ABCD1234].mkv",
                "naruto S1E3",
            ),
        ]);
    }

    #[test]
    fn a_release_groups_season_folder_is_the_show() {
        assert_episodes(&[
            (
                "Lost.S02.1080p.BluRay.x264-GRP/Lost.S02E03.Orientation.1080p.mkv",
                "lost S2E3 Orientation",
            ),
            ("Lost.S02.1080p/E03.mkv", "lost S2E3"),
            (
                "Lost Season 2/03 - Orientation.mkv",
                "lost S2E3 Orientation",
            ),
            ("Lost (2004) S01-S06/Lost S04E01.mkv", "lost (2004) S4E1"),
            ("Lost/Lost.S01E01.German.DL.1080p.mkv", "lost S1E1"),
            ("Lost/Lost.S01E01.German.1080p.mkv", "lost S1E1"),
            // The show's folder itself was added.
            ("Season 1/Lost S01E01.mkv", "lost S1E1"),
        ]);
        let named = episode(Path::new("Lost/Lost.S01E01.1080p.WEB-DL.mkv"), LATEST).unwrap();
        assert_eq!(named.version.as_deref(), Some("1080p WEB-DL"));
    }

    #[test]
    fn an_episode_its_name_does_not_tell_is_none() {
        for path in [
            "Lost/Pilot.mkv",
            "Lost/Season 1/Pilot.mkv",
            "Lost/Lost 1999.mkv",
            "Lost/Lost - 1999.mkv",
            "Lost/Lost 1920x1080.mkv",
            "Lost/Lost 2 The Return.mkv",
            "Lost/04.mkv",
            "Season 1/04.mkv",
            "S01E01.mkv",
            "04.mkv",
            "Lost - 04.mkv",
        ] {
            assert_eq!(episode_at(path), None, "{path}");
        }
    }

    #[test]
    fn a_show_named_without_spaces_may_end_in_its_year() {
        for (path, title, year) in [
            (
                "Battlestar.Galactica.2003.S01E01.mkv",
                "Battlestar Galactica",
                Some(2003),
            ),
            (
                "Battlestar_Galactica_2003_S01E01_1080p.mkv",
                "Battlestar Galactica",
                Some(2003),
            ),
            (
                "Battlestar.Galactica.2003.S01.1080p/Battlestar.Galactica.2003.S01E01.mkv",
                "Battlestar Galactica",
                Some(2003),
            ),
            (
                "Battlestar.Galactica.2003/Season 1/S01E01.mkv",
                "Battlestar Galactica",
                Some(2003),
            ),
            // A folder's name goes before the file's.
            (
                "Galactica (2004)/Battlestar.Galactica.2003.S01E01.mkv",
                "Galactica",
                Some(2004),
            ),
            (
                "Battlestar Galactica 2003 S01E01.mkv",
                "Battlestar Galactica 2003",
                None,
            ),
            ("Show.2077.S01E01.mkv", "Show 2077", None),
            ("1899.S01E01.mkv", "1899", None),
            ("1923.S01E01.mkv", "1923", None),
        ] {
            let named = episode(Path::new(path), LATEST).unwrap();
            assert_eq!(
                (named.show.title.as_str(), named.show.year),
                (title, year),
                "{path}"
            );
            assert_eq!(named.season, 1, "{path}");
            assert_eq!(named.episodes, Episodes::Numbers(vec![1]), "{path}");
        }
    }

    #[test]
    fn a_shows_ids_and_year_are_its_folders() {
        let named = episode(
            Path::new("Lost (2004) {tvdb-73739}/Season 1/Lost S01E01.mkv"),
            LATEST,
        )
        .unwrap();

        assert_eq!(
            named.show,
            WorkName {
                title: "Lost".to_string(),
                year: Some(2004),
                tvdb_id: Some(73739),
                ..WorkName::default()
            }
        );
    }

    #[test]
    fn extras_are_left_out_inside_a_works_folder_only() {
        for path in [
            "Heat (1995)/Trailers/a.mkv",
            "Heat (1995)/Behind The Scenes/a.mkv",
            "Lost/Season 1/Extras/a.mkv",
            "Heat (1995)/Heat-trailer.mkv",
            "Heat (1995)-trailer.mkv",
            "Heat (1995)/sample.mkv",
            "Heat (1995)/sample-heat.mkv",
            "Heat (1995)/heat.sample.mkv",
            "Heat (1995)/BDMV/STREAM/00001.m2ts",
            "BDMV/STREAM/00001.m2ts",
        ] {
            assert!(is_left_out(Path::new(path)), "{path}");
        }
        for path in [
            "Shorts/Bao (2018).mkv",
            "Extras (2005)/Season 1/Extras S01E01.mkv",
            "Lost/Specials/S00E01.mkv",
            "Sample (2019).mkv",
            "Free Samples (2012)/Free Samples.mkv",
            "The Trailer (2019)/The Trailer.mkv",
            "The Big Short (2015)/The Big Short.mkv",
        ] {
            assert!(!is_left_out(Path::new(path)), "{path}");
        }
    }

    #[test]
    fn videos_are_told_by_their_ending_in_any_case() {
        for name in ["a.mkv", "a.MP4", "a.m2ts", "a.b.webm"] {
            assert!(is_video(Path::new(name)), "{name}");
        }
        for name in ["a.srt", "a", "mkv", "a.mkv.part", "a.iso"] {
            assert!(!is_video(Path::new(name)), "{name}");
        }
    }

    #[test]
    fn no_name_makes_the_reading_panic() {
        let pieces = [
            "", " ", "-", ".", "[", "]", "(", ")", "{", "}", "ß", "İ", "é", "S01", "E01", "2019",
            "1080p", "{tmdb-", "١٢", "\u{308}",
        ];
        for a in pieces {
            for b in pieces {
                for c in pieces {
                    let path = format!("{a}{b}/{c}{a} {b}{c}.mkv");
                    let relative = Path::new(path.trim_start_matches('/'));
                    movie(relative, LATEST);
                    episode(relative, LATEST);
                    is_left_out(relative);
                }
            }
        }
    }
}
