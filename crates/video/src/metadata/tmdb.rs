//! TMDB: movies and shows searched for, found by another site's id and looked up whole, a show's
//! seasons, and the pictures and portraits they name. What it searches for is kept 30 days as any
//! provider's answer is; what it says of an entry goes into video's own tables alone, whose age
//! the upkeep watches.

use std::{
    sync::{Arc, LazyLock},
    time::{Duration, SystemTime},
};

use regex::Regex;
use reqwest::StatusCode;
use serde::{de::DeserializeOwned, Deserialize, Serialize};

use super::{clear::ClearedWork, WorkId};
use crate::{
    video_errors::VideoMetadataError,
    video_models::{CreditKind, ShowStatus},
};
use bookserver_core::{
    db::Database,
    error_types::AppErrors,
    providers::{
        cache::{cached, Kept},
        cover::{CoverHost, FetchedCover},
        http::{self, Caller, Endpoint, KeyPlacement},
        keys::{ProviderKey, ProviderKeyCipher},
    },
};

/// The name TMDB is logged, its key is stored and its answers are kept under.
pub const PROVIDER: &str = "tmdb";

const API_URL: &str = "https://api.themoviedb.org/3";
const IMAGE_ORIGIN: &str = "https://image.tmdb.org";

/// TMDB serves some 40 requests a second from an address; a quarter of that stays well clear.
const INTERVAL: Duration = Duration::from_millis(100);

/// The most of a cast that is kept: a long-running film's has hundreds.
const MOST_ACTORS: usize = 20;
const MOST_STUDIOS: usize = 5;
/// Far above any description TMDB has.
const MOST_CHARS: usize = 10_000;

/// A language TMDB is asked in: `de`, or `pt-BR`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Language(String);

impl Language {
    pub fn parse(raw: &str) -> Option<Language> {
        static FORM: LazyLock<Regex> =
            LazyLock::new(|| Regex::new("^[a-z]{2}(-[A-Z]{2})?$").expect("a pattern"));
        FORM.is_match(raw).then(|| Language(raw.to_string()))
    }

    pub fn english() -> Language {
        Language("en".to_string())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    fn is_english(&self) -> bool {
        self.letters() == "en"
    }

    fn letters(&self) -> &str {
        &self.0[..2]
    }

    /// The country whose age ratings are shown: the one the language names, else where most of its
    /// speakers that TMDB has ratings for live.
    fn country(&self) -> String {
        match self.0.split_once('-') {
            Some((_, country)) => country.to_string(),
            None => match self.letters() {
                "en" => "US".to_string(),
                "cs" => "CZ".to_string(),
                "da" => "DK".to_string(),
                "el" => "GR".to_string(),
                "ja" => "JP".to_string(),
                "ko" => "KR".to_string(),
                "sv" => "SE".to_string(),
                "uk" => "UA".to_string(),
                "zh" => "CN".to_string(),
                letters => letters.to_uppercase(),
            },
        }
    }
}

/// Where a picture lies on TMDB's image host: `/` and a file name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PicturePath(String);

impl PicturePath {
    pub fn parse(raw: &str) -> Option<PicturePath> {
        static FORM: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"^/[A-Za-z0-9_-]{1,100}\.(jpg|jpeg|png|webp)$").expect("a pattern")
        });
        FORM.is_match(raw).then(|| PicturePath(raw.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The widths pictures are fetched in, as TMDB names them: sharp on a large screen, and a
/// fraction of the original's size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Size {
    Poster,
    Backdrop,
    Still,
    Portrait,
}

impl Size {
    fn as_str(self) -> &'static str {
        match self {
            Size::Poster => "w780",
            Size::Backdrop => "w1280",
            Size::Still => "w500",
            Size::Portrait => "w185",
        }
    }
}

/// An entry a search finds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Hit {
    pub tmdb_id: i64,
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

/// What TMDB says of a movie or a show.
#[derive(Debug, Clone, PartialEq)]
pub struct Details {
    pub tmdb_id: i64,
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
    pub genres: Vec<(i64, String)>,
    pub credits: Vec<Credit>,
    pub poster: Option<PicturePath>,
    pub backdrop: Option<PicturePath>,
}

/// Someone who made or played in a title.
#[derive(Debug, Clone, PartialEq)]
pub struct Credit {
    pub person_id: i64,
    pub name: String,
    pub kind: CreditKind,
    /// The character an actor plays.
    pub role: Option<String>,
    pub portrait: Option<PicturePath>,
}

/// What TMDB says of a season and each of its episodes.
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

/// TMDB, as video asks it.
#[derive(Debug, Clone)]
pub struct Tmdb {
    /// Taking the long API Read Access Token.
    by_token: Endpoint,
    /// Taking the short API key, its requests counted with the other's.
    by_key: Endpoint,
    images: CoverHost,
    keys: ProviderKeyCipher,
}

impl Tmdb {
    /// TMDB, the admin's key opened through `keys` just before each request.
    pub fn new(keys: ProviderKeyCipher) -> reqwest::Result<Self> {
        Self::reached(API_URL, IMAGE_ORIGIN, keys, http::TIMEOUT, INTERVAL)
    }

    /// A stand-in at `url` for both of TMDB's hosts, asked without a pause.
    #[cfg(any(test, feature = "test-support"))]
    pub fn at(url: &str, keys: ProviderKeyCipher) -> Self {
        let timeout = Duration::from_secs(5);
        Self::reached(url, url, keys, timeout, Duration::ZERO).expect("a client")
    }

    fn reached(
        url: &str,
        image_origin: &str,
        keys: ProviderKeyCipher,
        timeout: Duration,
        interval: Duration,
    ) -> reqwest::Result<Self> {
        let client = http::client(timeout)?;
        let endpoint = Endpoint::new(PROVIDER, url, client.clone(), interval);
        Ok(Tmdb {
            by_key: endpoint.clone().taking_key(KeyPlacement::Query("api_key")),
            by_token: endpoint.taking_key(KeyPlacement::Bearer),
            images: CoverHost::new(PROVIDER, image_origin, client),
            keys,
        })
    }

    /// The entries of `work`'s kind a search for `query` in `language` finds, best first — those of
    /// `year` alone when given; what TMDB answered within 30 days before `now` when `kept` allows.
    #[allow(clippy::too_many_arguments)]
    pub async fn search(
        &self,
        db: &Arc<Database>,
        work: &ClearedWork,
        query: &str,
        year: Option<i64>,
        language: &Language,
        caller: Caller,
        kept: Kept,
        now: SystemTime,
    ) -> Result<Hits, AppErrors> {
        let kind = kind(work.id());
        let year = year.map(|year| year.to_string());
        let key = format!(
            "search.{kind}.{}.{}:{query}",
            language.as_str(),
            year.as_deref().unwrap_or_default()
        );
        let mut parameters = vec![
            ("query", query),
            ("language", language.as_str()),
            ("include_adult", "false"),
        ];
        if let Some(year) = &year {
            let name = match work.id() {
                WorkId::Movie(_) => "primary_release_year",
                WorkId::Show(_) => "first_air_date_year",
            };
            parameters.push((name, year));
        }
        let path = format!("/search/{kind}");
        let ask = async {
            let answer: SearchAnswer = self.ask(work, &path, &parameters, caller).await?;
            Ok::<_, VideoMetadataError>(Hits {
                complete: answer.total_pages <= 1,
                hits: answer.results.into_iter().filter_map(hit).collect(),
            })
        };
        cached(db, PROVIDER, key, now, kept, ask).await
    }

    /// The one entry of `work`'s kind that `source` — `imdb_id` or `tvdb_id` — knows as `id`.
    pub async fn find(
        &self,
        db: &Arc<Database>,
        work: &ClearedWork,
        source: &'static str,
        id: &str,
        caller: Caller,
        now: SystemTime,
    ) -> Result<Option<i64>, AppErrors> {
        static FORM: LazyLock<Regex> =
            LazyLock::new(|| Regex::new("^[a-z0-9]{1,20}$").expect("a pattern"));
        // It becomes part of the address.
        if !FORM.is_match(id) {
            return Ok(None);
        }
        let kind = kind(work.id());
        let path = format!("/find/{id}");
        let ask = async {
            let answer: FindAnswer = self
                .ask(work, &path, &[("external_source", source)], caller)
                .await?;
            let results = match work.id() {
                WorkId::Movie(_) => answer.movie_results,
                WorkId::Show(_) => answer.tv_results,
            };
            Ok::<_, VideoMetadataError>(match results.as_slice() {
                [only] => Some(only.id),
                _ => None,
            })
        };
        let key = format!("find.{kind}.{source}:{id}");
        cached(db, PROVIDER, key, now, Kept::Use, ask).await
    }

    /// The entry `tmdb_id` of `work`'s kind in the work's language, English where TMDB has no text
    /// in it; `NotFound` when TMDB has no such entry.
    pub async fn details(
        &self,
        work: &ClearedWork,
        tmdb_id: i64,
        caller: Caller,
    ) -> Result<Details, VideoMetadataError> {
        let language = work.language();
        let more = match work.id() {
            WorkId::Movie(_) => "credits,release_dates,translations",
            WorkId::Show(_) => "credits,content_ratings,external_ids,translations",
        };
        let parameters = [
            ("language", language.as_str()),
            ("append_to_response", more),
        ];
        let path = format!("/{}/{tmdb_id}", kind(work.id()));
        let answer: EntryAnswer = self.ask(work, &path, &parameters, caller).await?;
        answer.details(language).ok_or_else(|| {
            self.by_token
                .unavailable(format_args!("its entry {path} has no title"))
        })
    }

    /// The seasons the show `tmdb_id` lists, the specials left out, by when each began.
    pub async fn seasons(
        &self,
        work: &ClearedWork,
        tmdb_id: i64,
        caller: Caller,
    ) -> Result<Vec<ListedSeason>, VideoMetadataError> {
        let answer: SeasonsAnswer = self
            .ask(work, &format!("/tv/{tmdb_id}"), &[], caller)
            .await?;
        let mut seasons: Vec<ListedSeason> = answer
            .seasons
            .into_iter()
            .filter(|season| season.season_number > 0)
            .filter_map(|season| {
                Some(ListedSeason {
                    number: season.season_number,
                    starts_on: day(season.air_date)?,
                })
            })
            .collect();
        seasons.sort_by(|a, b| a.starts_on.cmp(&b.starts_on));
        Ok(seasons)
    }

    /// The season `number` of the show `tmdb_id`, as [`Tmdb::details`]; `None` when the show has no
    /// such season at TMDB.
    pub async fn season(
        &self,
        work: &ClearedWork,
        tmdb_id: i64,
        number: i64,
        caller: Caller,
    ) -> Result<Option<SeasonDetails>, VideoMetadataError> {
        let path = format!("/tv/{tmdb_id}/season/{number}");
        let language = work.language();
        let parameters = [("language", language.as_str())];
        let answer = self
            .ask::<SeasonAnswer>(work, &path, &parameters, caller)
            .await;
        let mut season = match answer {
            Ok(answer) => answer.details(),
            Err(VideoMetadataError::NotFound) => return Ok(None),
            Err(err) => return Err(err),
        };
        let lacks_text = season
            .episodes
            .iter()
            .any(|episode| episode.title.is_none() || episode.overview.is_none());
        if lacks_text && !language.is_english() {
            let parameters = [("language", "en")];
            let english: SeasonAnswer = self.ask(work, &path, &parameters, caller).await?;
            season.fill_from(english.details());
        }
        Ok(Some(season))
    }

    /// The address the app may load a small picture of a search's hit from.
    pub fn thumbnail(&self, poster: &PicturePath) -> String {
        format!("{IMAGE_ORIGIN}/t/p/w342{}", poster.as_str())
    }

    /// The picture at `path`, fetched and checked; `None`, logged, when it can't be had.
    pub async fn picture(&self, path: &PicturePath, size: Size) -> Option<FetchedCover> {
        let origin = self.images.origin();
        let url = format!("{origin}/t/p/{}{}", size.as_str(), path.as_str());
        self.images.fetch(&url).await
    }

    async fn ask<T: DeserializeOwned>(
        &self,
        work: &ClearedWork,
        path: &str,
        parameters: &[(&str, &str)],
        caller: Caller,
    ) -> Result<T, VideoMetadataError> {
        let key = self
            .keys
            .open(PROVIDER, work.sealed_key().as_str())
            .ok_or(VideoMetadataError::KeyMissing)?;
        let endpoint = match is_short(&key) {
            true => &self.by_key,
            false => &self.by_token,
        };
        let (status, body) = endpoint
            .get_json_with_key(path, parameters, key.as_str(), caller)
            .await?;
        match status {
            StatusCode::OK => {}
            StatusCode::NOT_FOUND => return Err(VideoMetadataError::NotFound),
            other => return Err(endpoint.unavailable(format_args!("{path} answered {other}"))),
        }
        serde_json::from_slice(&body)
            .map_err(|err| endpoint.unavailable(format_args!("{path} can't be read: {err}")))
    }
}

/// Whether `key` is TMDB's short API key, 32 hex digits, rather than its long access token.
fn is_short(key: &ProviderKey) -> bool {
    let key = key.as_str();
    key.len() == 32 && key.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// What TMDB calls a movie and a show in its addresses.
fn kind(work: WorkId) -> &'static str {
    match work {
        WorkId::Movie(_) => "movie",
        WorkId::Show(_) => "tv",
    }
}

// === What it answers =========================================================

/// Both kinds' answers read through one struct: what a movie calls `title`, a show calls `name`.
#[derive(Deserialize)]
struct SearchAnswer {
    results: Vec<HitAnswer>,
    #[serde(default)]
    total_pages: i64,
}

#[derive(Deserialize)]
struct HitAnswer {
    id: i64,
    #[serde(alias = "name")]
    title: Option<String>,
    #[serde(alias = "original_name")]
    original_title: Option<String>,
    #[serde(alias = "first_air_date")]
    release_date: Option<String>,
    overview: Option<String>,
    poster_path: Option<String>,
}

#[derive(Deserialize)]
struct FindAnswer {
    #[serde(default)]
    movie_results: Vec<IdAnswer>,
    #[serde(default)]
    tv_results: Vec<IdAnswer>,
}

#[derive(Deserialize)]
struct IdAnswer {
    id: i64,
}

#[derive(Deserialize)]
pub(crate) struct EntryAnswer {
    id: i64,
    #[serde(alias = "name")]
    title: Option<String>,
    #[serde(alias = "original_name")]
    original_title: Option<String>,
    original_language: Option<String>,
    overview: Option<String>,
    tagline: Option<String>,
    #[serde(alias = "first_air_date")]
    release_date: Option<String>,
    last_air_date: Option<String>,
    status: Option<String>,
    vote_average: Option<f64>,
    vote_count: Option<i64>,
    imdb_id: Option<String>,
    poster_path: Option<String>,
    backdrop_path: Option<String>,
    #[serde(default)]
    genres: Vec<NamedAnswer>,
    #[serde(default)]
    production_companies: Vec<NamedAnswer>,
    /// A show's; a movie has none.
    networks: Option<Vec<NamedAnswer>>,
    #[serde(default)]
    created_by: Vec<PersonAnswer>,
    #[serde(default)]
    credits: CreditsAnswer,
    release_dates: Option<ResultsAnswer<ReleasesAnswer>>,
    content_ratings: Option<ResultsAnswer<RatingAnswer>>,
    external_ids: Option<ExternalIdsAnswer>,
    translations: Option<TranslationsAnswer>,
}

#[derive(Deserialize)]
struct NamedAnswer {
    id: i64,
    name: Option<String>,
}

#[derive(Deserialize, Default)]
struct CreditsAnswer {
    #[serde(default)]
    cast: Vec<PersonAnswer>,
    #[serde(default)]
    crew: Vec<PersonAnswer>,
}

#[derive(Deserialize)]
struct PersonAnswer {
    id: i64,
    name: Option<String>,
    character: Option<String>,
    job: Option<String>,
    order: Option<i64>,
    profile_path: Option<String>,
}

#[derive(Deserialize)]
struct ResultsAnswer<T> {
    results: Vec<T>,
}

#[derive(Deserialize)]
struct ReleasesAnswer {
    iso_3166_1: String,
    #[serde(default)]
    release_dates: Vec<CertificationAnswer>,
}

#[derive(Deserialize)]
struct CertificationAnswer {
    certification: Option<String>,
}

#[derive(Deserialize)]
struct RatingAnswer {
    iso_3166_1: String,
    rating: Option<String>,
}

#[derive(Deserialize)]
struct ExternalIdsAnswer {
    imdb_id: Option<String>,
    tvdb_id: Option<i64>,
}

#[derive(Deserialize)]
struct TranslationsAnswer {
    #[serde(default)]
    translations: Vec<TranslationAnswer>,
}

#[derive(Deserialize)]
struct TranslationAnswer {
    iso_639_1: String,
    data: TranslatedAnswer,
}

#[derive(Deserialize)]
struct TranslatedAnswer {
    #[serde(alias = "name")]
    title: Option<String>,
    overview: Option<String>,
    tagline: Option<String>,
}

#[derive(Deserialize)]
struct SeasonsAnswer {
    #[serde(default)]
    seasons: Vec<ListedSeasonAnswer>,
}

#[derive(Deserialize)]
struct ListedSeasonAnswer {
    season_number: i64,
    air_date: Option<String>,
}

#[derive(Deserialize)]
struct SeasonAnswer {
    season_number: i64,
    name: Option<String>,
    overview: Option<String>,
    poster_path: Option<String>,
    #[serde(default)]
    episodes: Vec<EpisodeAnswer>,
}

#[derive(Deserialize)]
struct EpisodeAnswer {
    episode_number: i64,
    name: Option<String>,
    overview: Option<String>,
    air_date: Option<String>,
    still_path: Option<String>,
    vote_average: Option<f64>,
    vote_count: Option<i64>,
}

fn hit(answer: HitAnswer) -> Option<Hit> {
    Some(Hit {
        tmdb_id: Some(answer.id).filter(|id| *id > 0)?,
        title: text(answer.title)?,
        original_title: text(answer.original_title),
        year: day(answer.release_date).and_then(|day| day[..4].parse().ok()),
        overview: text(answer.overview),
        poster: picture(answer.poster_path),
    })
}

impl EntryAnswer {
    /// `None` for an entry without an id or a title.
    pub(crate) fn details(self, language: &Language) -> Option<Details> {
        let is_show = self.networks.is_some();
        let original_title = text(self.original_title);
        let english = self.translations.and_then(|answer| {
            answer
                .translations
                .into_iter()
                .find(|translation| translation.iso_639_1 == "en")
                .map(|translation| translation.data)
        });
        let (english_title, english_overview, english_tagline) = match english {
            Some(english) => (
                text(english.title),
                text(english.overview),
                text(english.tagline),
            ),
            None => (None, None, None),
        };
        // Without a title in the language asked for, TMDB answers the original one, in whatever
        // script it is.
        let untranslated = text(self.title.clone()) == original_title
            && self.original_language.as_deref() != Some(language.letters());
        let title = match untranslated {
            true => english_title.or(text(self.title)),
            false => text(self.title),
        }?;
        let content_rating = certification(
            &language.country(),
            self.release_dates.map(|answer| answer.results),
            self.content_ratings.map(|answer| answer.results),
        );
        let status = match self.status.as_deref() {
            Some("Ended" | "Canceled") => Some(ShowStatus::Ended),
            Some("Returning Series" | "In Production") => Some(ShowStatus::Running),
            _ => None,
        }
        .filter(|_| is_show);
        let external = self.external_ids;
        let (rating, votes) = rated(self.vote_average, self.vote_count);
        Some(Details {
            tmdb_id: Some(self.id).filter(|id| *id > 0)?,
            imdb_id: self
                .imdb_id
                .or_else(|| external.as_ref().and_then(|ids| ids.imdb_id.clone()))
                .filter(|id| is_imdb_id(id)),
            tvdb_id: external.and_then(|ids| ids.tvdb_id).filter(|id| *id > 0),
            title,
            original_title,
            overview: text(self.overview).or(english_overview),
            tagline: text(self.tagline).or(english_tagline),
            content_rating,
            released_on: day(self.release_date),
            ended_on: day(self.last_air_date).filter(|_| status == Some(ShowStatus::Ended)),
            status,
            rating,
            votes,
            studios: self
                .networks
                .unwrap_or(self.production_companies)
                .into_iter()
                .filter_map(|studio| text(studio.name))
                .take(MOST_STUDIOS)
                .collect(),
            genres: genres(self.genres),
            credits: credits(self.created_by, self.credits),
            poster: picture(self.poster_path),
            backdrop: picture(self.backdrop_path),
        })
    }
}

fn genres(answers: Vec<NamedAnswer>) -> Vec<(i64, String)> {
    let mut genres: Vec<(i64, String)> = Vec::new();
    for genre in answers {
        let Some(name) = text(genre.name) else {
            continue;
        };
        if genre.id > 0 && genres.iter().all(|(id, _)| *id != genre.id) {
            genres.push((genre.id, name));
        }
    }
    genres
}

/// The creators of a show, the directors, the writers, then the cast in its order.
fn credits(creators: Vec<PersonAnswer>, mut answer: CreditsAnswer) -> Vec<Credit> {
    let mut kept: Vec<Credit> = Vec::new();
    let mut keep = |kind: CreditKind, people: Vec<PersonAnswer>, most: usize| {
        let mut left = most;
        for person in people {
            let known = |credit: &Credit| credit.person_id == person.id && credit.kind == kind;
            if left == 0 || person.id <= 0 || kept.iter().any(known) {
                continue;
            }
            let Some(name) = text(person.name) else {
                continue;
            };
            kept.push(Credit {
                person_id: person.id,
                name,
                kind,
                role: text(person.character).filter(|_| kind == CreditKind::Actor),
                portrait: picture(person.profile_path),
            });
            left -= 1;
        }
    };
    let (directors, others): (Vec<_>, Vec<_>) = answer
        .crew
        .into_iter()
        .partition(|person| person.job.as_deref() == Some("Director"));
    let writers = others
        .into_iter()
        .filter(|person| matches!(person.job.as_deref(), Some("Screenplay" | "Writer")))
        .collect();
    answer
        .cast
        .sort_by_key(|person| person.order.unwrap_or(i64::MAX));
    keep(CreditKind::Creator, creators, MOST_ACTORS);
    keep(CreditKind::Director, directors, MOST_ACTORS);
    keep(CreditKind::Writer, writers, MOST_ACTORS);
    keep(CreditKind::Actor, answer.cast, MOST_ACTORS);
    kept
}

/// The age rating of `country`, else of the United States, which has one for most titles. A bare
/// number is Germany's, and gets the name it goes by.
fn certification(
    country: &str,
    releases: Option<Vec<ReleasesAnswer>>,
    ratings: Option<Vec<RatingAnswer>>,
) -> Option<String> {
    let rated: Vec<(String, String)> = releases
        .into_iter()
        .flatten()
        .filter_map(|country| {
            let rating = country
                .release_dates
                .into_iter()
                .find_map(|release| text(release.certification))?;
            Some((country.iso_3166_1, rating))
        })
        .chain(
            ratings
                .into_iter()
                .flatten()
                .filter_map(|country| Some((country.iso_3166_1, text(country.rating)?))),
        )
        .collect();
    let of = |country: &str| {
        rated
            .iter()
            .find(|(rated_in, _)| rated_in == country)
            .map(|(_, rating)| match country {
                "DE" => format!("FSK {rating}"),
                _ => rating.clone(),
            })
    };
    of(country).or_else(|| of("US"))
}

impl SeasonAnswer {
    fn details(self) -> SeasonDetails {
        SeasonDetails {
            title: text(self.name).filter(|name| !is_numbered(name, self.season_number)),
            overview: text(self.overview),
            poster: picture(self.poster_path),
            episodes: self
                .episodes
                .into_iter()
                .filter(|episode| episode.episode_number >= 0)
                .map(|episode| {
                    let (rating, votes) = rated(episode.vote_average, episode.vote_count);
                    EpisodeDetails {
                        number: episode.episode_number,
                        title: text(episode.name)
                            .filter(|name| !is_numbered(name, episode.episode_number)),
                        overview: text(episode.overview),
                        aired_on: day(episode.air_date),
                        rating,
                        votes,
                        still: picture(episode.still_path),
                    }
                })
                .collect(),
        }
    }
}

impl SeasonDetails {
    /// Takes each text it lacks from `english`.
    fn fill_from(&mut self, english: SeasonDetails) {
        self.title = self.title.take().or(english.title);
        self.overview = self.overview.take().or(english.overview);
        for episode in &mut self.episodes {
            let same = english
                .episodes
                .iter()
                .find(|other| other.number == episode.number);
            if let Some(same) = same {
                episode.title = episode.title.take().or_else(|| same.title.clone());
                episode.overview = episode.overview.take().or_else(|| same.overview.clone());
            }
        }
    }
}

/// Whether `name` only counts — "Episode 5", "Staffel 2" — as TMDB names what has no title, in the
/// language asked for.
fn is_numbered(name: &str, number: i64) -> bool {
    let mut words = name.split_whitespace();
    let (first, second, none) = (words.next(), words.next(), words.next());
    none.is_none()
        && first.is_some_and(|word| word.chars().all(|c| !c.is_ascii_digit()))
        && second.and_then(|word| word.parse().ok()) == Some(number)
}

/// The rating and how many gave it: TMDB answers 0 for what nobody rated.
fn rated(average: Option<f64>, count: Option<i64>) -> (Option<f64>, i64) {
    let votes = count.unwrap_or(0).max(0);
    let rating = average.filter(|rating| votes > 0 && (0.0..=10.0).contains(rating));
    (rating, votes)
}

/// `raw` as plain text: trimmed, without control characters but line breaks, cut at `MOST_CHARS`;
/// `None` for nothing.
fn text(raw: Option<String>) -> Option<String> {
    let text: String = raw?
        .trim()
        .chars()
        .filter(|c| *c == '\n' || !c.is_control())
        .take(MOST_CHARS)
        .collect();
    (!text.is_empty()).then_some(text)
}

/// `raw` when it is a day, `YYYY-MM-DD`: TMDB answers an empty text for an unknown one.
fn day(raw: Option<String>) -> Option<String> {
    raw.filter(|day| day.parse::<jiff::civil::Date>().is_ok() && day.len() == 10)
}

fn picture(raw: Option<String>) -> Option<PicturePath> {
    PicturePath::parse(&raw?)
}

/// Whether `id` has IMDb's form: the app makes an address of it.
fn is_imdb_id(id: &str) -> bool {
    id.strip_prefix("tt").is_some_and(|number| {
        (5..=12).contains(&number.len()) && number.bytes().all(|byte| byte.is_ascii_digit())
    })
}

#[cfg(test)]
mod tests {
    use serde_json::{json, Value};

    use super::*;
    use crate::{
        database_related_scripts::db_video_metadata,
        metadata::{clear::clear, VideoMetadata},
        test_support::{
            found, library_with_directory, movie, movie_answer, movie_hit, season_answer,
            set_tmdb_key, show, show_answer, video_modules, TmdbStub,
        },
    };
    use bookserver_core::{
        providers::ProviderError,
        test_support::{capture_logs_of, ProviderStub, TempDatabase},
    };

    const TOKEN: &str = "eyJhbGciOiJIUzI1NiJ9.a-long-access-token";
    const SHORT: &str = "0123456789abcdef0123456789abcdef";

    /// A movie and a show cleared for lookups in `language`, TMDB's key being `key`.
    fn cleared(key: &str, language: &str) -> (TempDatabase, ClearedWork, ClearedWork) {
        let temp = TempDatabase::open_with(&video_modules());
        set_tmdb_key(&temp, key);
        let language = Language::parse(language).unwrap();
        let (film, series) = temp
            .db
            .setup_new_transaction(|conn| {
                let (_, films) = library_with_directory(conn, "Films", "movies", "/films");
                let (_, shows) = library_with_directory(conn, "Shows", "shows", "/shows");
                let film = movie(conn, films, "Heat", Some(1995));
                let series = show(conn, shows, "Breaking Bad", None);
                db_video_metadata::set_language(conn, &language)?;
                Ok((
                    clear(conn, WorkId::Movie(film))?,
                    clear(conn, WorkId::Show(series))?,
                ))
            })
            .unwrap();
        (temp, film, series)
    }

    fn text(value: &str) -> Option<String> {
        Some(value.to_string())
    }

    fn path(value: &str) -> Option<PicturePath> {
        PicturePath::parse(value)
    }

    #[test]
    fn a_language_is_two_letters_and_maybe_a_country() {
        for taken in ["de", "en", "pt-BR"] {
            assert!(Language::parse(taken).is_some(), "{taken}");
        }
        for refused in ["", "deu", "DE", "de-de", "de&x=1", "de-DE-x", "de\n"] {
            assert!(Language::parse(refused).is_none(), "{refused:?}");
        }
        let country = |raw: &str| Language::parse(raw).unwrap().country();
        assert_eq!(country("de"), "DE");
        assert_eq!(country("de-AT"), "AT");
        assert_eq!(country("en"), "US");
        assert_eq!(country("ja"), "JP");
    }

    #[test]
    fn a_picture_path_names_one_file_on_the_image_host() {
        for taken in ["/a1_B-c.jpg", "/x.png"] {
            assert!(path(taken).is_some(), "{taken}");
        }
        for refused in [
            "x.jpg",
            "/../x.jpg",
            "/a/b.jpg",
            "//evil.example/x.jpg",
            "/x.svg",
            "/x.jpg?y",
            "/x.jpg\n",
            "",
        ] {
            assert!(path(refused).is_none(), "{refused:?}");
        }
    }

    #[tokio::test]
    async fn the_long_token_goes_into_the_header_and_the_short_key_into_the_query_and_neither_into_a_log(
    ) {
        for (key, in_header) in [(TOKEN, true), (SHORT, false)] {
            let (temp, film, _) = cleared(key, "en");
            let stub = TmdbStub::start().await;
            stub.says("/search/movie", found(&[]));
            let tmdb = stub.metadata().tmdb;

            let (_, logs) = capture_logs_of(async {
                let english = Language::english();
                let ask = |query| {
                    tmdb.search(
                        &temp.db,
                        &film,
                        query,
                        Some(1995),
                        &english,
                        Caller::BulkPass,
                        Kept::Use,
                        SystemTime::now(),
                    )
                };
                ask("Heat").await.unwrap();
                stub.refuse(Some(StatusCode::INTERNAL_SERVER_ERROR));
                ask("Ronin").await.unwrap_err();
            })
            .await;

            let request = stub.stub.seen().remove(0);
            let bearer = format!("Bearer {key}");
            assert_eq!(request.authorization.as_deref() == Some(&bearer), in_header);
            assert_eq!(request.uri.contains(key), !in_header, "{}", request.uri);
            assert!(request.uri.contains("primary_release_year=1995"));
            assert!(request.uri.contains("include_adult=false"));
            assert!(!logs.contains(key), "{logs}");
            assert!(logs.contains("500"), "the failure is logged: {logs}");
        }
    }

    #[tokio::test]
    async fn a_refused_key_and_an_unknown_entry_are_told_apart() {
        let (_temp, film, _) = cleared(TOKEN, "en");
        let stub = TmdbStub::start().await;
        let tmdb = stub.metadata().tmdb;

        let unknown = tmdb.details(&film, 949, Caller::Admin).await.unwrap_err();
        assert!(matches!(unknown, VideoMetadataError::NotFound));
        stub.refuse(Some(StatusCode::UNAUTHORIZED));
        let refused = tmdb.details(&film, 949, Caller::Admin).await.unwrap_err();
        assert!(matches!(
            refused,
            VideoMetadataError::Provider(ProviderError::KeyRefused)
        ));
    }

    #[tokio::test]
    async fn a_search_keeps_what_it_found_for_the_next_one() {
        let (temp, film, series) = cleared(TOKEN, "de");
        let stub = TmdbStub::start().await;
        stub.says(
            "/search/movie",
            found(&[
                movie_hit(949, "Heat", "Heat", "1995-12-15"),
                json!({ "id": 5, "title": "  " }),
                json!({ "id": 6, "title": "Undated", "release_date": "" }),
            ]),
        );
        stub.says(
            "/search/tv",
            json!({ "total_pages": 3, "results": [
                { "id": 1396, "name": "Breaking Bad", "original_name": "Breaking Bad",
                  "first_air_date": "2008-01-20" }
            ] }),
        );
        let tmdb = stub.metadata().tmdb;
        let german = film.language().clone();
        let search = |work, query| {
            tmdb.search(
                &temp.db,
                work,
                query,
                None,
                &german,
                Caller::Admin,
                Kept::Use,
                SystemTime::now(),
            )
        };

        let films = search(&film, "Heat").await.unwrap();
        assert_eq!(
            films.hits[0],
            Hit {
                tmdb_id: 949,
                title: "Heat".to_string(),
                original_title: text("Heat"),
                year: Some(1995),
                overview: text("A film."),
                poster: path("/hit.jpg"),
            }
        );
        assert_eq!(films.hits.len(), 2, "one without a title is no hit");
        assert_eq!(films.hits[1].year, None);
        assert!(films.complete);

        let shows = search(&series, "Breaking Bad").await.unwrap();
        assert_eq!(shows.hits[0].title, "Breaking Bad", "a show's is its name");
        assert_eq!(shows.hits[0].year, Some(2008));
        assert!(!shows.complete, "more pages");

        assert_eq!(search(&film, "Heat").await.unwrap(), films);
        assert_eq!(stub.asked(), ["/search/movie", "/search/tv"]);
    }

    #[tokio::test]
    async fn another_sites_id_is_found_only_where_it_leads_to_one_entry_of_the_kind() {
        let (temp, film, series) = cleared(TOKEN, "en");
        let stub = TmdbStub::start().await;
        stub.says(
            "/find/tt0113277",
            json!({ "movie_results": [{ "id": 949 }], "tv_results": [] }),
        );
        let tmdb = stub.metadata().tmdb;
        let find = |work, id| {
            tmdb.find(
                &temp.db,
                work,
                "imdb_id",
                id,
                Caller::Admin,
                SystemTime::now(),
            )
        };

        assert_eq!(find(&film, "tt0113277").await.unwrap(), Some(949));
        assert_eq!(find(&series, "tt0113277").await.unwrap(), None);
        stub.asked();
        assert_eq!(find(&film, "../movie/5").await.unwrap(), None);
        assert!(stub.asked().is_empty(), "no address is made of it");
    }

    #[tokio::test]
    async fn a_movie_is_read_with_its_people_genres_studios_and_age_rating() {
        let (_temp, film, _) = cleared(TOKEN, "de");
        let stub = TmdbStub::start().await;
        stub.says("/movie/949", movie_answer(949, "Heat"));

        let details = stub
            .metadata()
            .tmdb
            .details(&film, 949, Caller::Admin)
            .await
            .unwrap();

        let credits: Vec<(i64, CreditKind, Option<&str>)> = details
            .credits
            .iter()
            .map(|credit| (credit.person_id, credit.kind, credit.role.as_deref()))
            .collect();
        assert_eq!(
            credits,
            [
                (638, CreditKind::Director, None),
                (638, CreditKind::Writer, None),
                (1158, CreditKind::Actor, Some("Vincent")),
                (380, CreditKind::Actor, Some("Neil")),
            ],
            "the cast in TMDB's order, other jobs left out"
        );
        assert_eq!(
            Details {
                credits: Vec::new(),
                ..details
            },
            Details {
                tmdb_id: 949,
                imdb_id: text("tt0113277"),
                tvdb_id: None,
                title: "Heat".to_string(),
                original_title: text("Heat"),
                overview: text("About Heat."),
                tagline: text("A tagline."),
                content_rating: text("FSK 16"),
                released_on: text("1995-12-15"),
                ended_on: None,
                status: None,
                rating: Some(7.9),
                votes: 7000,
                studios: vec!["Regency Enterprises".to_string()],
                genres: vec![(28, "Action".to_string()), (80, "Crime".to_string())],
                credits: Vec::new(),
                poster: path("/poster949.jpg"),
                backdrop: path("/backdrop949.jpg"),
            }
        );
    }

    #[tokio::test]
    async fn a_show_is_read_with_its_network_creators_dates_and_ids() {
        let (_temp, _, series) = cleared(TOKEN, "de");
        let stub = TmdbStub::start().await;
        let tmdb = stub.metadata().tmdb;
        let mut answer = show_answer(1396, "Breaking Bad", &[]);
        stub.says("/tv/1396", answer.clone());

        let ended = tmdb.details(&series, 1396, Caller::Admin).await.unwrap();
        assert_eq!(ended.status, Some(ShowStatus::Ended));
        assert_eq!(ended.released_on, text("2008-01-20"));
        assert_eq!(ended.ended_on, text("2013-09-29"));
        assert_eq!(ended.studios, ["AMC"]);
        assert_eq!(ended.credits[0].kind, CreditKind::Creator);
        assert_eq!(ended.content_rating, text("TV-MA"), "none of Germany's");
        assert_eq!(
            (ended.imdb_id, ended.tvdb_id),
            (text("tt0903747"), Some(81189))
        );
        assert_eq!(ended.tagline, None, "an empty text is none");

        answer["status"] = json!("Returning Series");
        stub.says("/tv/1396", answer);
        let running = tmdb.details(&series, 1396, Caller::Admin).await.unwrap();
        assert_eq!(running.status, Some(ShowStatus::Running));
        assert_eq!(running.ended_on, None, "its latest episode isn't its last");
    }

    #[tokio::test]
    async fn english_stands_in_for_texts_tmdb_has_not_in_the_language() {
        let (_temp, film, _) = cleared(TOKEN, "de");
        let stub = TmdbStub::start().await;
        let tmdb = stub.metadata().tmdb;
        let mut answer = movie_answer(129, "千と千尋の神隠し");
        answer["original_language"] = json!("ja");
        answer["overview"] = json!("");
        answer["translations"] = json!({ "translations": [
            { "iso_639_1": "fr", "data": { "title": "Le Voyage de Chihiro", "overview": "FR" } },
            { "iso_639_1": "en", "data": { "title": "Spirited Away", "overview": "A girl." } }
        ] });
        stub.says("/movie/129", answer.clone());

        let found = tmdb.details(&film, 129, Caller::Admin).await.unwrap();
        assert_eq!(found.title, "Spirited Away");
        assert_eq!(found.original_title, text("千と千尋の神隠し"));
        assert_eq!(found.overview, text("A girl."));

        answer["title"] = json!("Chihiros Reise ins Zauberland");
        stub.says("/movie/129", answer);
        let found = tmdb.details(&film, 129, Caller::Admin).await.unwrap();
        assert_eq!(found.title, "Chihiros Reise ins Zauberland");
    }

    #[tokio::test]
    async fn a_season_takes_missing_texts_from_english_and_counted_names_for_none() {
        let (_temp, _, series) = cleared(TOKEN, "de");
        let stub = TmdbStub::start().await;
        let tmdb = stub.metadata().tmdb;
        let mut german = season_answer(
            2,
            &[
                (1, "Siebenunddreißig", "Auf Deutsch.", "2009-03-08"),
                (2, "Episode 2", "", "2009-03-15"),
                (3, "Folge 3", "", "2009-03-22"),
            ],
        );
        german["name"] = json!("Staffel 2");
        stub.says("/tv/1396/season/2?de", german);
        stub.says(
            "/tv/1396/season/2?en",
            season_answer(
                2,
                &[
                    (1, "Seven Thirty-Seven", "In English.", "2009-03-08"),
                    (2, "Grilled", "In English too.", "2009-03-15"),
                    (3, "Episode 3", "", "2009-03-22"),
                ],
            ),
        );

        let season = tmdb
            .season(&series, 1396, 2, Caller::Admin)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(season.title, None, "\"Staffel 2\" says nothing");
        assert_eq!(season.poster, path("/season2.jpg"));
        let texts: Vec<_> = season
            .episodes
            .iter()
            .map(|one| (one.title.as_deref(), one.overview.as_deref()))
            .collect();
        assert_eq!(
            texts,
            [
                (Some("Siebenunddreißig"), Some("Auf Deutsch.")),
                (Some("Grilled"), Some("In English too.")),
                (None, None),
            ]
        );
        assert_eq!(season.episodes[0].rating, Some(8.2));

        assert_eq!(
            tmdb.season(&series, 1396, 9, Caller::Admin).await.unwrap(),
            None
        );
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

    #[test]
    fn an_answer_out_of_bounds_is_cleaned_before_it_is_kept() {
        let mut answer = movie_answer(7, "A\u{0}B");
        answer["overview"] = json!("x".repeat(20_000));
        answer["imdb_id"] = json!("tt1/../evil");
        answer["vote_average"] = json!(42.0);
        answer["release_date"] = json!("1995-13-45");
        answer["poster_path"] = json!("//evil.example/x.jpg");
        answer["credits"]["cast"] = (1..=50)
            .map(|id| json!({ "id": id, "name": format!("Actor {id}"), "order": id }))
            .collect::<Vec<Value>>()
            .into();
        answer["genres"] = json!([{ "id": 1, "name": "A" }, { "id": 1, "name": "A" }]);
        let details = serde_json::from_value::<EntryAnswer>(answer)
            .unwrap()
            .details(&Language::english())
            .unwrap();

        assert_eq!(details.title, "AB");
        assert_eq!(details.overview.unwrap().len(), MOST_CHARS);
        assert_eq!(details.imdb_id, None);
        assert_eq!(details.rating, None);
        assert_eq!(details.released_on, None);
        assert_eq!(details.poster, None);
        assert_eq!(details.genres.len(), 1);
        let actors = details
            .credits
            .iter()
            .filter(|credit| credit.kind == CreditKind::Actor);
        assert_eq!(actors.count(), MOST_ACTORS);
    }

    #[tokio::test]
    async fn a_picture_is_fetched_in_its_size_from_the_image_host() {
        let stub = TmdbStub::start().await;
        let tmdb = stub.metadata().tmdb;
        let poster = path("/poster.jpg").unwrap();

        assert!(tmdb.picture(&poster, Size::Poster).await.is_some());
        assert!(tmdb.picture(&poster, Size::Portrait).await.is_some());
        assert_eq!(
            stub.asked(),
            ["/t/p/w780/poster.jpg", "/t/p/w185/poster.jpg"]
        );
        assert_eq!(
            tmdb.thumbnail(&poster),
            "https://image.tmdb.org/t/p/w342/poster.jpg"
        );
    }

    #[tokio::test]
    async fn an_answer_that_is_no_json_counts_as_unavailable() {
        let (_temp, film, _) = cleared(TOKEN, "en");
        let stub = ProviderStub::answering(StatusCode::OK, &[], "<html>").await;
        let tmdb = VideoMetadata::at(
            &stub.url,
            bookserver_core::test_support::test_provider_keys(),
        )
        .tmdb;
        let failed = tmdb.details(&film, 949, Caller::Admin).await.unwrap_err();
        assert!(matches!(
            failed,
            VideoMetadataError::Provider(ProviderError::Unavailable)
        ));
    }
}
