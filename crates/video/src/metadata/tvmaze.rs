//! TVmaze: shows searched for, found by another site's id and looked up whole, with their seasons,
//! episodes and pictures. It takes no key, knows no movies, and answers in English alone.

use std::{
    sync::Arc,
    time::{Duration, SystemTime},
};

use reqwest::StatusCode;
use serde::{de::DeserializeOwned, Deserialize};

use super::{
    clear::ClearedWork,
    described::{
        day, is_imdb_id, is_numbered, text, Credit, Details, EntryId, EpisodeDetails, Hit, Hits,
        PicturePath, SeasonDetails, MOST_ACTORS, MOST_STUDIOS,
    },
};
use crate::{
    video_errors::VideoMetadataError,
    video_models::{CreditKind, ShowStatus, Source},
};
use bookserver_core::{
    db::Database,
    error_types::AppErrors,
    providers::{
        cache::{cached, Kept},
        cover::{CoverHost, FetchedCover},
        http::{self, Caller, Endpoint},
        plain_text::plain_text,
    },
};

/// The name TVmaze is logged and its answers are kept under.
pub const PROVIDER: &str = Source::TvMaze.as_str();

const API_URL: &str = "https://api.tvmaze.com";
const IMAGE_ORIGIN: &str = "https://static.tvmaze.com";

/// TVmaze serves at least 20 requests in 10 seconds from an address.
const INTERVAL: Duration = Duration::from_millis(500);

/// A show's episodes come in one answer, some 500 bytes each: a daily one has thousands.
const MAX_ANSWER_BYTES: usize = 16 * 1024 * 1024;

/// A search answers ten shows at most, and doesn't say whether there are more.
const MOST_HITS: usize = 10;

/// Another site that numbers shows, by the name TVmaze looks its numbers up under.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Site {
    Tvdb,
    Imdb,
}

impl Site {
    fn as_str(self) -> &'static str {
        match self {
            Site::Tvdb => "thetvdb",
            Site::Imdb => "imdb",
        }
    }
}

/// A season with its episodes, those without a number left out.
#[derive(Debug, Clone, PartialEq)]
pub struct Season {
    pub number: i64,
    pub starts_on: Option<String>,
    pub details: SeasonDetails,
}

/// TVmaze, as video asks it.
#[derive(Debug, Clone)]
pub struct TvMaze {
    endpoint: Endpoint,
    images: CoverHost,
}

impl TvMaze {
    pub fn new() -> reqwest::Result<Self> {
        Self::reached(API_URL, IMAGE_ORIGIN, http::TIMEOUT, INTERVAL)
    }

    /// A stand-in at `url` for both of TVmaze's hosts, asked without a pause.
    #[cfg(any(test, feature = "test-support"))]
    pub fn at(url: &str) -> Self {
        Self::reached(url, url, Duration::from_secs(5), Duration::ZERO).expect("a client")
    }

    fn reached(
        url: &str,
        image_origin: &str,
        timeout: Duration,
        interval: Duration,
    ) -> reqwest::Result<Self> {
        let client = http::client(timeout)?;
        Ok(TvMaze {
            endpoint: Endpoint::new(PROVIDER, url, client.clone(), interval)
                .answering_up_to(MAX_ANSWER_BYTES),
            images: CoverHost::new(PROVIDER, image_origin, client),
        })
    }

    /// The shows a search for `query` finds, best first; what TVmaze answered within 30 days before
    /// `now` when there is an answer.
    pub async fn search(
        &self,
        db: &Arc<Database>,
        work: &ClearedWork,
        query: &str,
        caller: Caller,
        now: SystemTime,
    ) -> Result<Hits, AppErrors> {
        work.check(Source::TvMaze)?;
        let ask = async {
            let found: Vec<HitAnswer> = self
                .ask(work, "/search/shows", &[("q", query)], caller)
                .await?;
            Ok::<_, VideoMetadataError>(Hits {
                complete: found.len() < MOST_HITS,
                hits: found
                    .into_iter()
                    .filter_map(|found| hit(found.show))
                    .collect(),
            })
        };
        cached(db, PROVIDER, format!("search:{query}"), now, Kept::Use, ask).await
    }

    /// The show that `site` knows as `id`.
    pub async fn find(
        &self,
        db: &Arc<Database>,
        work: &ClearedWork,
        site: Site,
        id: &str,
        caller: Caller,
        now: SystemTime,
    ) -> Result<Option<i64>, AppErrors> {
        work.check(Source::TvMaze)?;
        const PATH: &str = "/lookup/shows";
        let ask = async {
            let (status, address) = self
                .endpoint
                .get_redirect(PATH, &[(site.as_str(), id)], caller)
                .await?;
            match status {
                // Only a number is taken from the address, so nothing else is ever asked.
                StatusCode::MOVED_PERMANENTLY | StatusCode::FOUND => Ok(address
                    .as_deref()
                    .and_then(|address| address.rsplit_once("/shows/"))
                    .and_then(|(_, id)| id.parse().ok())
                    .filter(|id: &i64| *id > 0)),
                StatusCode::NOT_FOUND => Ok(None),
                other => Err(self
                    .endpoint
                    .unavailable::<VideoMetadataError>(format_args!("{PATH} answered {other}"))),
            }
        };
        let key = format!("find.{}:{id}", site.as_str());
        cached(db, PROVIDER, key, now, Kept::Use, ask).await
    }

    /// The titles the show `id` goes by elsewhere.
    pub async fn other_titles(
        &self,
        db: &Arc<Database>,
        work: &ClearedWork,
        id: i64,
        caller: Caller,
        now: SystemTime,
    ) -> Result<Vec<String>, AppErrors> {
        work.check(Source::TvMaze)?;
        let ask = async {
            let path = format!("/shows/{id}/akas");
            match self.ask::<Vec<NameAnswer>>(work, &path, &[], caller).await {
                Ok(titles) => Ok(titles
                    .into_iter()
                    .filter_map(|title| text(title.name))
                    .collect()),
                Err(VideoMetadataError::NotFound) => Ok(Vec::new()),
                Err(err) => Err(err),
            }
        };
        cached(db, PROVIDER, format!("akas:{id}"), now, Kept::Use, ask).await
    }

    /// The show `id`; `NotFound` when TVmaze has none.
    pub async fn details(
        &self,
        work: &ClearedWork,
        id: i64,
        caller: Caller,
    ) -> Result<Details, VideoMetadataError> {
        let path = format!("/shows/{id}");
        let more = ["cast", "crew", "images"].map(|part| ("embed[]", part));
        let answer: ShowAnswer = self.ask(work, &path, &more, caller).await?;
        answer.details().ok_or_else(|| {
            self.endpoint
                .unavailable(format_args!("its entry {path} has no title"))
        })
    }

    /// The seasons of the show `id`, by when each began; those without a day come first.
    pub async fn seasons(
        &self,
        work: &ClearedWork,
        id: i64,
        caller: Caller,
    ) -> Result<Vec<Season>, VideoMetadataError> {
        let path = format!("/shows/{id}");
        let more = ["seasons", "episodes"].map(|part| ("embed[]", part));
        let answer: ShowAnswer = self.ask(work, &path, &more, caller).await?;
        Ok(seasons(answer.embedded))
    }

    /// The address the app may load a small picture of a search's hit from.
    pub fn thumbnail(&self, poster: &PicturePath) -> String {
        format!("{IMAGE_ORIGIN}{}", poster.as_str())
    }

    /// The picture at `path`, fetched and checked; `None`, logged, when it can't be had.
    pub async fn picture(&self, path: &PicturePath) -> Option<FetchedCover> {
        let url = format!("{}{}", self.images.origin(), path.as_str());
        self.images.fetch(&url).await
    }

    async fn ask<T: DeserializeOwned>(
        &self,
        work: &ClearedWork,
        path: &str,
        parameters: &[(&str, &str)],
        caller: Caller,
    ) -> Result<T, VideoMetadataError> {
        work.check(Source::TvMaze)?;
        let (status, body) = self.endpoint.get_json(path, parameters, caller).await?;
        match status {
            StatusCode::OK => {}
            StatusCode::NOT_FOUND => return Err(VideoMetadataError::NotFound),
            other => {
                return Err(self
                    .endpoint
                    .unavailable(format_args!("{path} answered {other}")))
            }
        }
        serde_json::from_slice(&body).map_err(|err| {
            self.endpoint
                .unavailable(format_args!("{path} can't be read: {err}"))
        })
    }
}

// === What it answers =========================================================

#[derive(Deserialize)]
struct HitAnswer {
    show: ShowAnswer,
}

#[derive(Deserialize)]
struct ShowAnswer {
    id: i64,
    name: Option<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
    #[serde(default)]
    genres: Vec<String>,
    status: Option<String>,
    premiered: Option<String>,
    ended: Option<String>,
    rating: Option<RatingAnswer>,
    network: Option<NameAnswer>,
    #[serde(rename = "webChannel")]
    web_channel: Option<NameAnswer>,
    externals: Option<ExternalsAnswer>,
    image: Option<ImageAnswer>,
    summary: Option<String>,
    #[serde(default, rename = "_embedded")]
    embedded: EmbeddedAnswer,
}

#[derive(Deserialize, Default)]
struct EmbeddedAnswer {
    #[serde(default)]
    cast: Vec<CastAnswer>,
    #[serde(default)]
    crew: Vec<CrewAnswer>,
    #[serde(default)]
    images: Vec<ShowImageAnswer>,
    #[serde(default)]
    seasons: Vec<SeasonAnswer>,
    #[serde(default)]
    episodes: Vec<EpisodeAnswer>,
}

#[derive(Deserialize)]
struct NameAnswer {
    name: Option<String>,
}

#[derive(Deserialize)]
struct RatingAnswer {
    average: Option<f64>,
}

#[derive(Deserialize)]
struct ExternalsAnswer {
    thetvdb: Option<i64>,
    imdb: Option<String>,
}

#[derive(Deserialize)]
struct ImageAnswer {
    medium: Option<String>,
    original: Option<String>,
}

#[derive(Deserialize)]
struct ShowImageAnswer {
    #[serde(rename = "type")]
    kind: Option<String>,
    resolutions: ResolutionsAnswer,
}

#[derive(Deserialize)]
struct ResolutionsAnswer {
    original: Option<AddressAnswer>,
}

#[derive(Deserialize)]
struct AddressAnswer {
    url: Option<String>,
}

#[derive(Deserialize)]
struct PersonAnswer {
    id: i64,
    name: Option<String>,
    image: Option<ImageAnswer>,
}

#[derive(Deserialize)]
struct CastAnswer {
    person: PersonAnswer,
    character: Option<NameAnswer>,
}

#[derive(Deserialize)]
struct CrewAnswer {
    #[serde(rename = "type")]
    job: Option<String>,
    person: PersonAnswer,
}

#[derive(Deserialize)]
struct SeasonAnswer {
    number: i64,
    name: Option<String>,
    #[serde(rename = "premiereDate")]
    premiere_date: Option<String>,
    image: Option<ImageAnswer>,
    summary: Option<String>,
}

#[derive(Deserialize)]
struct EpisodeAnswer {
    season: i64,
    number: Option<i64>,
    name: Option<String>,
    airdate: Option<String>,
    rating: Option<RatingAnswer>,
    image: Option<ImageAnswer>,
    summary: Option<String>,
}

fn hit(answer: ShowAnswer) -> Option<Hit> {
    Some(Hit {
        id: Some(answer.id).filter(|id| *id > 0)?,
        title: text(answer.name)?,
        original_title: None,
        year: day(answer.premiered).and_then(|day| day[..4].parse().ok()),
        overview: summary(answer.summary),
        poster: small(answer.image),
    })
}

impl ShowAnswer {
    /// `None` for an entry without an id or a title.
    fn details(self) -> Option<Details> {
        let status = match self.status.as_deref() {
            Some("Ended") => Some(ShowStatus::Ended),
            Some("Running" | "In Development") => Some(ShowStatus::Running),
            _ => None,
        };
        let backdrop = self
            .embedded
            .images
            .into_iter()
            .filter(|image| image.kind.as_deref() == Some("background"))
            .find_map(|image| picture(image.resolutions.original?.url));
        let (imdb_id, tvdb_id) = match self.externals {
            Some(ids) => (ids.imdb, ids.thetvdb),
            None => (None, None),
        };
        Some(Details {
            entry: EntryId::tvmaze(Some(self.id).filter(|id| *id > 0)?),
            imdb_id: imdb_id.filter(|id| is_imdb_id(id)),
            tvdb_id: tvdb_id.filter(|id| *id > 0),
            title: text(self.name)?,
            original_title: None,
            overview: summary(self.summary),
            tagline: None,
            content_rating: None,
            released_on: day(self.premiered),
            ended_on: day(self.ended).filter(|_| status == Some(ShowStatus::Ended)),
            status,
            rating: rated(self.rating),
            votes: 0,
            studios: [self.network, self.web_channel]
                .into_iter()
                .flatten()
                .filter_map(|channel| text(channel.name))
                .take(MOST_STUDIOS)
                .collect(),
            genres: genres(self.kind, self.genres),
            credits: credits(self.embedded.crew, self.embedded.cast),
            poster: original(self.image),
            backdrop,
        })
    }
}

/// The creators, then the cast in its order.
fn credits(crew: Vec<CrewAnswer>, cast: Vec<CastAnswer>) -> Vec<Credit> {
    let creators = crew
        .into_iter()
        .filter(|one| one.job.as_deref() == Some("Creator"))
        .map(|one| (CreditKind::Creator, one.person, None));
    let actors = cast.into_iter().map(|one| {
        let role = one.character.and_then(|character| text(character.name));
        (CreditKind::Actor, one.person, role)
    });
    let mut kept: Vec<Credit> = Vec::new();
    for (kind, person, role) in creators.chain(actors) {
        let of_kind = kept.iter().filter(|credit| credit.kind == kind);
        let is_known = of_kind.clone().any(|credit| credit.person_id == person.id);
        if person.id <= 0 || is_known || of_kind.count() == MOST_ACTORS {
            continue;
        }
        let Some(name) = text(person.name) else {
            continue;
        };
        kept.push(Credit {
            person_id: person.id,
            name,
            kind,
            role,
            portrait: small(person.image),
        });
    }
    kept
}

/// What TVmaze calls `name`, a genre or a show's type, under TMDB's number and name where TMDB has
/// the same one, else under a number of our own far above TMDB's. Each is stored, so it never
/// changes.
fn genre(name: &str) -> Option<(i64, &'static str)> {
    Some(match name {
        "Action" | "Adventure" => (10759, "Action & Adventure"),
        "Animation" | "Anime" => (16, "Animation"),
        "Children" => (10762, "Kids"),
        "Comedy" => (35, "Comedy"),
        "Crime" => (80, "Crime"),
        "Documentary" => (99, "Documentary"),
        "Drama" => (18, "Drama"),
        "Family" => (10751, "Family"),
        "Fantasy" | "Science-Fiction" => (10765, "Sci-Fi & Fantasy"),
        "History" => (36, "History"),
        "Horror" => (27, "Horror"),
        "Music" => (10402, "Music"),
        "Mystery" => (9648, "Mystery"),
        "News" => (10763, "News"),
        "Reality" => (10764, "Reality"),
        "Romance" => (10749, "Romance"),
        "Talk Show" => (10767, "Talk"),
        "Thriller" => (53, "Thriller"),
        "War" => (10768, "War & Politics"),
        "Western" => (37, "Western"),
        "Adult" => (1_000_000_001, "Adult"),
        "DIY" => (1_000_000_002, "DIY"),
        "Espionage" => (1_000_000_003, "Espionage"),
        "Food" => (1_000_000_004, "Food"),
        "Legal" => (1_000_000_005, "Legal"),
        "Medical" => (1_000_000_006, "Medical"),
        "Nature" => (1_000_000_007, "Nature"),
        "Sports" => (1_000_000_008, "Sports"),
        "Supernatural" => (1_000_000_009, "Supernatural"),
        "Travel" => (1_000_000_010, "Travel"),
        _ => return None,
    })
}

fn genres(kind: Option<String>, names: Vec<String>) -> Vec<(i64, String)> {
    let mut genres: Vec<(i64, String)> = Vec::new();
    for (id, name) in names.iter().chain(&kind).filter_map(|name| genre(name)) {
        if genres.iter().all(|(known, _)| *known != id) {
            genres.push((id, name.to_string()));
        }
    }
    genres
}

fn seasons(answer: EmbeddedAnswer) -> Vec<Season> {
    let mut seasons: Vec<Season> = answer
        .seasons
        .into_iter()
        .filter(|season| season.number > 0)
        .map(|season| Season {
            number: season.number,
            starts_on: day(season.premiere_date),
            details: SeasonDetails {
                title: text(season.name).filter(|name| !is_numbered(name, season.number)),
                overview: summary(season.summary),
                poster: original(season.image),
                episodes: Vec::new(),
            },
        })
        .collect();
    for episode in answer.episodes {
        let season = seasons.iter_mut().find(|one| one.number == episode.season);
        if let (Some(season), Some(number)) = (season, episode.number) {
            season.details.episodes.push(EpisodeDetails {
                number,
                // "TBA" until the title is known.
                title: text(episode.name)
                    .filter(|name| !is_numbered(name, number) && name != "TBA"),
                overview: summary(episode.summary),
                aired_on: day(episode.airdate),
                rating: rated(episode.rating),
                votes: 0,
                still: small(episode.image),
            });
        }
    }
    seasons.sort_by(|a, b| a.starts_on.cmp(&b.starts_on));
    seasons
}

fn rated(answer: Option<RatingAnswer>) -> Option<f64> {
    answer?
        .average
        .filter(|rating| (0.0..=10.0).contains(rating))
}

/// A description, which TVmaze writes as HTML.
fn summary(html: Option<String>) -> Option<String> {
    text(plain_text(&html?))
}

/// The whole picture, for one a page shows large.
fn original(image: Option<ImageAnswer>) -> Option<PicturePath> {
    picture(image?.original)
}

/// The picture 210 to 250 pixels wide: an episode's original may have 400 kB, and a server
/// thousands of episodes.
fn small(image: Option<ImageAnswer>) -> Option<PicturePath> {
    picture(image?.medium)
}

fn picture(address: Option<String>) -> Option<PicturePath> {
    PicturePath::of(Source::TvMaze, address?.strip_prefix(IMAGE_ORIGIN)?)
}

#[cfg(test)]
mod tests {
    use serde_json::{json, Value};

    use super::*;
    use crate::{
        database_related_scripts::db_video_metadata,
        metadata::{clear::clear, WorkId},
        test_support::{
            library_with_directory, show, tvmaze_found, tvmaze_hit, tvmaze_show, video_modules,
            SourceStub,
        },
    };
    use bookserver_core::{providers::ProviderError, test_support::TempDatabase};

    /// A show cleared for lookups at TVmaze alone.
    fn cleared() -> (TempDatabase, ClearedWork) {
        let temp = TempDatabase::open_with(&video_modules());
        let work = temp
            .db
            .setup_new_transaction(|conn| {
                db_video_metadata::set_asks_tvmaze(conn, true)?;
                let (_, shows) = library_with_directory(conn, "Shows", "shows", "/shows");
                let id = show(conn, shows, "Breaking Bad", None);
                clear(conn, WorkId::Show(id))
            })
            .unwrap();
        (temp, work)
    }

    fn path(id: i64, size: &str) -> Option<PicturePath> {
        PicturePath::parse(&format!("/uploads/images/{size}/0/{id}.jpg"))
    }

    #[tokio::test]
    async fn a_search_is_asked_once_and_says_whether_there_may_be_more() {
        let (temp, work) = cleared();
        let stub = SourceStub::start().await;
        let tvmaze = TvMaze::at(&stub.stub.url);
        stub.says(
            "/search/shows?q=Breaking+Bad",
            tvmaze_found(&[
                tvmaze_hit(169, "Breaking Bad", "2008-01-20"),
                json!({ "id": 5, "name": " " }),
                json!({ "id": 6, "name": "Undated", "premiered": null }),
            ]),
        );
        let search =
            |query| tvmaze.search(&temp.db, &work, query, Caller::Admin, SystemTime::now());

        let found = search("Breaking Bad").await.unwrap();
        assert_eq!(
            found.hits[0],
            Hit {
                id: 169,
                title: "Breaking Bad".to_string(),
                original_title: None,
                year: Some(2008),
                overview: Some("A show.".to_string()),
                poster: path(169, "medium_portrait"),
            }
        );
        assert_eq!(found.hits.len(), 2, "one without a title is no hit");
        assert!(found.complete);
        assert_eq!(
            tvmaze.thumbnail(found.hits[0].poster.as_ref().unwrap()),
            "https://static.tvmaze.com/uploads/images/medium_portrait/0/169.jpg"
        );
        assert_eq!(search("Breaking Bad").await.unwrap(), found);
        assert_eq!(stub.asked().len(), 1);

        let ten: Vec<Value> = (1..=10)
            .map(|id| tvmaze_hit(id, "The Office", "2005-01-01"))
            .collect();
        stub.says("/search/shows?q=The+Office", tvmaze_found(&ten));
        assert!(!search("The Office").await.unwrap().complete);
    }

    #[tokio::test]
    async fn another_sites_id_leads_to_the_show_its_redirect_names() {
        let (temp, work) = cleared();
        let stub = SourceStub::start().await;
        let tvmaze = TvMaze::at(&stub.stub.url);
        stub.says(
            "/lookup/shows?thetvdb=81189",
            json!("https://api.tvmaze.com/shows/169"),
        )
        .says(
            "/lookup/shows?imdb=tt0000001",
            json!("https://evil.example/elsewhere"),
        );
        let find =
            |site, id| tvmaze.find(&temp.db, &work, site, id, Caller::Admin, SystemTime::now());

        assert_eq!(find(Site::Tvdb, "81189").await.unwrap(), Some(169));
        assert_eq!(find(Site::Tvdb, "1").await.unwrap(), None);
        assert_eq!(find(Site::Imdb, "tt0000001").await.unwrap(), None);
        assert_eq!(stub.asked().len(), 3, "no redirect is followed");
        stub.refuse(Some(StatusCode::BAD_GATEWAY));
        assert!(find(Site::Imdb, "tt0000002").await.is_err());
    }

    #[tokio::test]
    async fn a_show_is_read_with_its_people_genres_channel_and_pictures() {
        let (_temp, work) = cleared();
        let stub = SourceStub::start().await;
        let tvmaze = TvMaze::at(&stub.stub.url);
        stub.says("/shows/169", tvmaze_show(169, "Breaking Bad", &[]));

        let details = tvmaze.details(&work, 169, Caller::Admin).await.unwrap();

        let credit = |person_id, name: &str, kind, role: Option<&str>| Credit {
            person_id,
            name: name.to_string(),
            kind,
            role: role.map(str::to_string),
            portrait: path(101, "medium_portrait").filter(|_| person_id == 1),
        };
        assert_eq!(
            details,
            Details {
                entry: EntryId::tvmaze(169),
                imdb_id: Some("tt0903747".to_string()),
                tvdb_id: Some(81189),
                title: "Breaking Bad".to_string(),
                original_title: None,
                overview: Some("About Breaking Bad & more.".to_string()),
                tagline: None,
                content_rating: None,
                released_on: Some("2008-01-20".to_string()),
                ended_on: Some("2013-09-29".to_string()),
                status: Some(ShowStatus::Ended),
                rating: Some(9.2),
                votes: 0,
                studios: vec!["AMC".to_string()],
                genres: vec![
                    (18, "Drama".to_string()),
                    (80, "Crime".to_string()),
                    (1_000_000_006, "Medical".to_string()),
                ],
                credits: vec![
                    credit(3, "Vince Gilligan", CreditKind::Creator, None),
                    credit(1, "Bryan Cranston", CreditKind::Actor, Some("Walter White")),
                    credit(2, "Anna Gunn", CreditKind::Actor, Some("Skyler White")),
                ],
                poster: path(169, "original_untouched"),
                backdrop: path(102, "original_untouched"),
            }
        );
        let unknown = tvmaze.details(&work, 5, Caller::Admin).await.unwrap_err();
        assert!(matches!(unknown, VideoMetadataError::NotFound));
    }

    #[test]
    fn an_answer_out_of_bounds_is_cleaned_before_it_is_kept() {
        let mut answer = tvmaze_show(7, "A\u{0}B", &[]);
        answer["summary"] = json!("<script>alert(1)</script>Plain");
        answer["rating"]["average"] = json!(42.0);
        answer["premiered"] = json!("2008-13-45");
        answer["status"] = json!("Running");
        answer["externals"] = json!({ "thetvdb": -1, "imdb": "tt1/../evil" });
        answer["type"] = json!("Animation");
        answer["genres"] = json!(["Action", "Adventure", "Anime", "Unheard-of"]);
        answer["image"]["original"] = json!("https://evil.example/uploads/images/a/0/1.jpg");
        answer["_embedded"]["images"][1]["resolutions"]["original"]["url"] =
            json!("http://static.tvmaze.com/uploads/images/a/0/1.jpg");
        answer["_embedded"]["cast"] = (1..=50)
            .map(|id| json!({ "person": { "id": id, "name": "Actor" }, "character": null }))
            .collect::<Vec<Value>>()
            .into();

        let details = serde_json::from_value::<ShowAnswer>(answer)
            .unwrap()
            .details()
            .unwrap();
        assert_eq!(details.title, "AB");
        assert!(!details.overview.unwrap().contains('<'));
        assert_eq!(details.rating, None);
        assert_eq!(details.released_on, None);
        assert_eq!(details.ended_on, None, "it still runs");
        assert_eq!((details.imdb_id, details.tvdb_id), (None, None));
        assert_eq!(
            details.genres,
            [
                (10759, "Action & Adventure".to_string()),
                (16, "Animation".to_string())
            ]
        );
        assert_eq!((details.poster, details.backdrop), (None, None));
        let actors = details
            .credits
            .iter()
            .filter(|credit| credit.kind == CreditKind::Actor);
        assert_eq!(actors.count(), MOST_ACTORS);
    }

    #[tokio::test]
    async fn seasons_come_with_their_numbered_episodes() {
        let (_temp, work) = cleared();
        let stub = SourceStub::start().await;
        let tvmaze = TvMaze::at(&stub.stub.url);
        stub.says(
            "/shows/169",
            tvmaze_show(
                169,
                "Breaking Bad",
                &[
                    (2, Some(1), "Seven Thirty-Seven", "2009-03-08"),
                    (1, Some(1), "Pilot", "2008-01-20"),
                    (1, Some(2), "Episode 2", "2008-01-27"),
                    (1, Some(3), "TBA", ""),
                    (1, None, "A special", "2008-02-01"),
                ],
            ),
        );

        let seasons = tvmaze.seasons(&work, 169, Caller::Admin).await.unwrap();

        let starts: Vec<(i64, Option<&str>)> = seasons
            .iter()
            .map(|season| (season.number, season.starts_on.as_deref()))
            .collect();
        assert_eq!(starts, [(1, Some("2008-01-20")), (2, Some("2009-03-08"))]);
        let first = &seasons[0].details;
        assert_eq!(first.title, None);
        assert_eq!(first.poster, path(201, "original_untouched"));
        let titles: Vec<(i64, Option<&str>)> = first
            .episodes
            .iter()
            .map(|one| (one.number, one.title.as_deref()))
            .collect();
        assert_eq!(titles, [(1, Some("Pilot")), (2, None), (3, None)]);
        assert_eq!(
            first.episodes[0],
            EpisodeDetails {
                number: 1,
                title: Some("Pilot".to_string()),
                overview: Some("In Pilot.".to_string()),
                aired_on: Some("2008-01-20".to_string()),
                rating: Some(8.2),
                votes: 0,
                still: path(300, "medium_portrait"),
            }
        );
        assert_eq!(stub.asked().len(), 1, "all in one answer");
    }

    #[tokio::test]
    async fn nothing_is_asked_while_it_is_off() {
        let (temp, _) = cleared();
        crate::test_support::set_tmdb_key(&temp, "a-long-token-of-tmdbs");
        let work = temp
            .db
            .setup_new_transaction(|conn| {
                db_video_metadata::set_asks_tvmaze(conn, false)?;
                clear(conn, WorkId::Show(1))
            })
            .unwrap();
        let stub = SourceStub::start().await;
        let tvmaze = TvMaze::at(&stub.stub.url);
        let (db, caller, now) = (&temp.db, Caller::Admin, SystemTime::now());

        let refused = |err: AppErrors| {
            assert!(matches!(
                err.module(),
                Some(VideoMetadataError::SwitchedOff)
            ));
        };
        refused(
            tvmaze
                .search(db, &work, "x", caller, now)
                .await
                .unwrap_err(),
        );
        let found = tvmaze.find(db, &work, Site::Tvdb, "1", caller, now).await;
        refused(found.unwrap_err());
        refused(
            tvmaze
                .other_titles(db, &work, 1, caller, now)
                .await
                .unwrap_err(),
        );
        refused(tvmaze.details(&work, 1, caller).await.unwrap_err().into());
        refused(tvmaze.seasons(&work, 1, caller).await.unwrap_err().into());
        assert!(stub.asked().is_empty());
    }

    #[tokio::test]
    async fn a_picture_comes_from_the_image_host_and_a_throttled_request_says_so() {
        let (_temp, work) = cleared();
        let stub = SourceStub::start().await;
        let tvmaze = TvMaze::at(&stub.stub.url);
        let poster = path(7, "original_untouched").unwrap();
        assert!(tvmaze.picture(&poster).await.is_some());
        assert_eq!(stub.asked(), [poster.as_str()]);

        stub.refuse(Some(StatusCode::TOO_MANY_REQUESTS));
        let limited = tvmaze.details(&work, 7, Caller::Admin).await.unwrap_err();
        assert!(matches!(
            limited,
            VideoMetadataError::Provider(ProviderError::RateLimited { .. })
        ));
    }

    #[test]
    fn it_is_asked_twice_a_second_at_most() {
        let tvmaze = TvMaze::new().unwrap();
        assert_eq!(tvmaze.endpoint.interval(), Duration::from_millis(500));
    }
}
