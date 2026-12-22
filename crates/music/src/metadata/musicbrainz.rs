//! MusicBrainz's releases: searched for an album's title and artist or an admin's words, and
//! looked up by id, through its web service at its pace, each request naming the admin's contact
//! as MusicBrainz's rules demand. Its answers are kept 30 days.

use std::{
    sync::Arc,
    time::{Duration, SystemTime},
};

use reqwest::StatusCode;
use serde::{Deserialize, Serialize};

use super::{cover_art::CoverArt, ReleaseId};
use crate::{music_errors::MusicMetadataError, scanner::described::text};
use bookserver_core::{
    db::Database,
    error_types::AppErrors,
    providers::{
        cache::{cached, Kept},
        contact::Contact,
        cover::FetchedCover,
        http::{self, Caller, Endpoint},
    },
    scanner::scan::match_key,
};

/// The name MusicBrainz is logged and its answers are kept under.
pub const PROVIDER: &str = "musicbrainz";

const API_URL: &str = "https://musicbrainz.org/ws/2";

/// MusicBrainz serves one request a second from an address; a tenth more keeps clear of its limit.
const INTERVAL: Duration = Duration::from_millis(1100);

/// The releases a search answers.
const SEARCH_LIMIT: &str = "10";

/// What a lookup answers beside the release. MusicBrainz reads a space between them as a `+`.
const LOOKUP_INCLUDES: &str = "artist-credits release-groups genres media";

/// The most genres a release keeps.
const MAX_GENRES: usize = 10;

/// The most of an admin's words a search asks for: a query is at most 200 characters anyway.
const MAX_WORDS: usize = 20;

/// The artist credit MusicBrainz gives a compilation of many artists.
pub const VARIOUS_ARTISTS: &str = "Various Artists";

/// MusicBrainz and the Cover Art Archive, as music asks them.
#[derive(Debug, Clone)]
pub struct MusicBrainz {
    endpoint: Endpoint,
    contact: Contact,
    covers: CoverArt,
}

/// What a search asks MusicBrainz for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Search<'a> {
    /// An album's own: its title, and its one main artist when it has one.
    Album {
        title: &'a str,
        artist: Option<&'a str>,
    },
    /// An admin's words, each found in a release's title or in its artist credit.
    Words(&'a str),
}

impl Search<'_> {
    /// The Lucene query it is. MusicBrainz reads Lucene's syntax out of its query, so the query
    /// is a constant template and each text in it a quoted phrase, its `"` and `\` escaped.
    pub fn lucene(&self) -> String {
        match *self {
            Search::Album {
                title,
                artist: Some(artist),
            } => format!("release:{} AND artist:{}", phrase(title), phrase(artist)),
            Search::Album {
                title,
                artist: None,
            } => format!("release:{}", phrase(title)),
            Search::Words(words) => words
                .split_whitespace()
                .take(MAX_WORDS)
                .map(|word| {
                    let word = phrase(word);
                    format!("(release:{word} OR artist:{word})")
                })
                .collect::<Vec<_>>()
                .join(" AND "),
        }
    }
}

/// `text` as a Lucene phrase: in quotes, each `\` and `"` in it escaped.
fn phrase(text: &str) -> String {
    let escaped = text.replace('\\', "\\\\").replace('"', "\\\"");
    format!("\"{escaped}\"")
}

/// A MusicBrainz release, as music keeps and answers it; each text cleaned as a tag's is.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Release {
    pub release_id: ReleaseId,
    pub title: String,
    /// Its artists as credited, with the words between them: "Simon & Garfunkel".
    pub artist: Option<String>,
    /// The year of its own date.
    pub year: Option<i64>,
    /// The year its release group first came out; a lookup alone tells it.
    pub first_year: Option<i64>,
    pub country: Option<String>,
    /// Its media's formats, each with how many there are: "2×CD, DVD".
    pub format: Option<String>,
    pub track_count: Option<i64>,
    /// Its release group's primary type: `Album`, `Single`, `EP`, …
    pub release_type: Option<String>,
    /// Its release group's id, which every pressing of one album shares.
    pub release_group_id: Option<String>,
    /// The most voted first; a lookup alone tells them.
    pub genres: Vec<String>,
    /// How well it matches the search, 0 to 100; a search alone tells it.
    pub score: Option<i64>,
}

impl MusicBrainz {
    /// MusicBrainz's web service and the Cover Art Archive, every request naming `contact`.
    pub fn new(contact: Contact) -> reqwest::Result<Self> {
        let covers = CoverArt::new(http::TIMEOUT)?;
        Self::reached(API_URL, covers, contact, http::TIMEOUT, INTERVAL)
    }

    /// Stand-ins: MusicBrainz at `url`, asked `interval` apart, the archive at `cover_origin`, its
    /// redirects leading to `archive_host` too; each request given up after `timeout`.
    #[cfg(test)]
    pub fn at(
        url: &str,
        cover_origin: &str,
        archive_host: &str,
        contact: Contact,
        interval: Duration,
    ) -> Self {
        let timeout = Duration::from_secs(5);
        let covers = CoverArt::at(cover_origin, archive_host, timeout).expect("a client");
        Self::reached(url, covers, contact, timeout, interval).expect("a client")
    }

    fn reached(
        url: &str,
        covers: CoverArt,
        contact: Contact,
        timeout: Duration,
        interval: Duration,
    ) -> reqwest::Result<Self> {
        let endpoint = Endpoint::new(PROVIDER, url, http::client(timeout)?, interval)
            .with_contact(&contact, interval)
            .throttled_by_503();
        Ok(MusicBrainz {
            endpoint,
            contact,
            covers,
        })
    }

    /// Refuses with 409 `metadata_contact_missing` while no contact is set: MusicBrainz is never
    /// asked without one.
    pub fn check_contact(&self) -> Result<(), MusicMetadataError> {
        if self.contact.is_set() {
            Ok(())
        } else {
            Err(MusicMetadataError::ContactMissing)
        }
    }

    /// The releases `search` finds, best first, at most 10 — what MusicBrainz answered within 30
    /// days before `now` when `kept` allows.
    pub async fn search(
        &self,
        db: &Arc<Database>,
        search: Search<'_>,
        caller: Caller,
        kept: Kept,
        now: SystemTime,
    ) -> Result<Vec<Release>, AppErrors> {
        self.check_contact()?;
        let query = search.lucene();
        let key = format!("search:{query}");
        cached(db, PROVIDER, key, now, kept, self.ask_search(query, caller)).await
    }

    /// The release `id` — what MusicBrainz answered within 30 days before `now` when `kept`
    /// allows; 404 `candidate_not_found` when MusicBrainz has none.
    pub async fn lookup(
        &self,
        db: &Arc<Database>,
        id: &ReleaseId,
        caller: Caller,
        kept: Kept,
        now: SystemTime,
    ) -> Result<Release, AppErrors> {
        self.check_contact()?;
        let key = format!("release:{id}");
        cached(db, PROVIDER, key, now, kept, self.ask_release(id, caller)).await
    }

    /// The address of the release `id`'s small front cover.
    pub fn thumbnail(&self, id: &ReleaseId) -> String {
        self.covers.thumbnail(id)
    }

    /// The release `id`'s front cover, fetched and checked; `None`, logged, without one.
    pub async fn front_cover(&self, id: &ReleaseId) -> Option<FetchedCover> {
        self.covers.front(id).await
    }

    async fn ask_search(
        &self,
        query: String,
        caller: Caller,
    ) -> Result<Vec<Release>, MusicMetadataError> {
        let parameters = [
            ("query", query.as_str()),
            ("limit", SEARCH_LIMIT),
            ("fmt", "json"),
        ];
        let (status, body) = self
            .endpoint
            .get_json("/release", &parameters, caller)
            .await?;
        if status != StatusCode::OK {
            return Err(self
                .endpoint
                .unavailable(format_args!("its search answered {status}")));
        }
        let answer: SearchAnswer = serde_json::from_slice(&body).map_err(|err| {
            self.endpoint
                .unavailable::<MusicMetadataError>(format_args!("its search can't be read: {err}"))
        })?;
        Ok(answer
            .releases
            .into_iter()
            .filter_map(Release::from_answer)
            .collect())
    }

    async fn ask_release(
        &self,
        id: &ReleaseId,
        caller: Caller,
    ) -> Result<Release, MusicMetadataError> {
        let parameters = [("inc", LOOKUP_INCLUDES), ("fmt", "json")];
        let (status, body) = self
            .endpoint
            .get_json(&format!("/release/{id}"), &parameters, caller)
            .await?;
        match status {
            StatusCode::OK => {}
            StatusCode::NOT_FOUND => return Err(MusicMetadataError::ReleaseNotFound),
            other => {
                return Err(self
                    .endpoint
                    .unavailable(format_args!("its release {id} answered {other}")))
            }
        }
        let answer: ReleaseAnswer = serde_json::from_slice(&body).map_err(|err| {
            self.endpoint
                .unavailable::<MusicMetadataError>(format_args!(
                    "its release {id} can't be read: {err}"
                ))
        })?;
        Release::from_answer(answer).ok_or_else(|| {
            self.endpoint
                .unavailable(format_args!("its release {id} has no id or no title"))
        })
    }
}

impl Release {
    /// `answer` as music keeps it; `None` without an id in MusicBrainz's form or a title.
    fn from_answer(answer: ReleaseAnswer) -> Option<Release> {
        let release_id = ReleaseId::parse(&answer.id)?;
        let title = text(&answer.title)?;
        let artist: String = answer
            .artist_credit
            .iter()
            .flat_map(|credit| [credit.name.as_str(), credit.joinphrase.as_str()])
            .collect();
        let group = answer.release_group.unwrap_or_default();
        let counted: i64 = answer
            .media
            .iter()
            .filter_map(|medium| medium.track_count)
            .sum();
        let track_count = answer
            .track_count
            .or((!answer.media.is_empty()).then_some(counted));
        let genres = if answer.genres.is_empty() {
            group.genres
        } else {
            answer.genres
        };
        Some(Release {
            release_id,
            title,
            artist: text(&artist),
            year: year_of(answer.date.as_deref()),
            first_year: year_of(group.first_release_date.as_deref()),
            country: answer.country.as_deref().and_then(text),
            format: formats(&answer.media),
            track_count: track_count.filter(|count| *count >= 0),
            release_type: group.primary_type.as_deref().and_then(text),
            release_group_id: group.id.as_deref().and_then(text),
            genres: genre_names(genres),
            score: answer.score.map(|score| score.clamp(0, 100)),
        })
    }
}

/// The year a MusicBrainz date — `1997`, `1997-09` or `1997-09-22` — starts with; none for 0 or
/// what isn't one.
fn year_of(date: Option<&str>) -> Option<i64> {
    let year = date?.trim().get(..4)?;
    year.parse().ok().filter(|year| *year > 0)
}

/// The formats of `media`, in their order, each once with how many there are.
fn formats(media: &[MediumAnswer]) -> Option<String> {
    let mut counted: Vec<(String, usize)> = Vec::new();
    for format in media
        .iter()
        .filter_map(|medium| medium.format.as_deref().and_then(text))
    {
        match counted.iter_mut().find(|(known, _)| *known == format) {
            Some((_, count)) => *count += 1,
            None => counted.push((format, 1)),
        }
    }
    let named: Vec<String> = counted
        .into_iter()
        .map(|(format, count)| match count {
            1 => format,
            _ => format!("{count}×{format}"),
        })
        .collect();
    text(&named.join(", "))
}

/// The names of `genres`, the most voted first, each once by its [`match_key`], at most
/// [`MAX_GENRES`].
fn genre_names(mut genres: Vec<GenreAnswer>) -> Vec<String> {
    genres.sort_by_key(|genre| std::cmp::Reverse(genre.count));
    let mut keys: Vec<String> = Vec::new();
    let mut names: Vec<String> = Vec::new();
    for name in genres.iter().filter_map(|genre| text(&genre.name)) {
        let key = match_key(&name);
        if !keys.contains(&key) {
            keys.push(key);
            names.push(name);
        }
        if names.len() == MAX_GENRES {
            break;
        }
    }
    names
}

/// What a release search answers.
#[derive(Debug, Deserialize)]
struct SearchAnswer {
    #[serde(default)]
    releases: Vec<ReleaseAnswer>,
}

/// A release as MusicBrainz answers it, in a search or a lookup.
#[derive(Debug, Deserialize)]
struct ReleaseAnswer {
    id: String,
    title: String,
    score: Option<i64>,
    date: Option<String>,
    country: Option<String>,
    #[serde(rename = "track-count")]
    track_count: Option<i64>,
    #[serde(default)]
    media: Vec<MediumAnswer>,
    #[serde(rename = "artist-credit", default)]
    artist_credit: Vec<CreditAnswer>,
    #[serde(rename = "release-group")]
    release_group: Option<GroupAnswer>,
    #[serde(default)]
    genres: Vec<GenreAnswer>,
}

#[derive(Debug, Deserialize)]
struct MediumAnswer {
    format: Option<String>,
    #[serde(rename = "track-count")]
    track_count: Option<i64>,
}

#[derive(Debug, Deserialize)]
struct CreditAnswer {
    name: String,
    #[serde(default)]
    joinphrase: String,
}

#[derive(Debug, Default, Deserialize)]
struct GroupAnswer {
    id: Option<String>,
    #[serde(rename = "primary-type")]
    primary_type: Option<String>,
    #[serde(rename = "first-release-date")]
    first_release_date: Option<String>,
    #[serde(default)]
    genres: Vec<GenreAnswer>,
}

#[derive(Debug, Deserialize)]
struct GenreAnswer {
    name: String,
    #[serde(default)]
    count: i64,
}

#[cfg(test)]
pub(crate) mod tests {
    use std::time::Duration;

    use axum::{
        http::StatusCode,
        response::{IntoResponse, Response},
    };
    use serde_json::{json, Value};

    use super::*;
    use crate::test_support::music_database;
    use bookserver_core::{error_types::ModuleError, test_support::ProviderStub};

    /// The status and key `err`, music's error, answers with.
    pub fn refusal(err: &AppErrors) -> (StatusCode, &'static str) {
        err.module::<MusicMetadataError>()
            .expect("music's error")
            .status_and_key()
    }

    pub const HOMOGENIC: &str = "c2b6e1a4-1b4f-4c1e-9d4b-7b2c1e0f3a5d";
    pub const POST: &str = "0a2b3c4d-5e6f-4a1b-8c2d-3e4f5a6b7c8d";

    pub fn contact() -> Contact {
        Contact::new(Some("admin@example.com".to_string()), None)
    }

    /// MusicBrainz's stand-in at `stub`, unpaced, its covers from nowhere.
    pub fn musicbrainz_at(stub: &ProviderStub, contact: Contact) -> MusicBrainz {
        covered_at(stub, "http://127.0.0.1:9", contact)
    }

    /// MusicBrainz's stand-in at `stub`, unpaced, its covers from `cover_origin`.
    pub fn covered_at(stub: &ProviderStub, cover_origin: &str, contact: Contact) -> MusicBrainz {
        MusicBrainz::at(
            &stub.url,
            cover_origin,
            "localhost",
            contact,
            Duration::from_millis(1),
        )
    }

    #[test]
    fn musicbrainz_is_asked_a_tenth_slower_than_once_a_second_naming_its_contact() {
        let musicbrainz = MusicBrainz::new(contact()).unwrap();

        assert_eq!(musicbrainz.endpoint.interval(), Duration::from_millis(1100));
        assert_eq!(
            musicbrainz.endpoint.own_user_agent(),
            Some(format!("{} (admin@example.com)", http::USER_AGENT_NAME))
        );
        assert_eq!(musicbrainz.endpoint.provider(), "musicbrainz");
    }

    /// A release as MusicBrainz's search answers one.
    pub fn found(id: &str, title: &str, artist: &str, tracks: i64, score: i64) -> Value {
        json!({
            "id": id,
            "score": score,
            "title": title,
            "status": "Official",
            "date": "1997-09-22",
            "country": "GB",
            "track-count": tracks,
            "media": [{ "format": "CD", "disc-count": 1, "track-count": tracks }],
            "artist-credit": [{ "name": artist, "artist": { "id": "x", "name": artist } }],
            "release-group": { "id": "g", "primary-type": "Album" },
        })
    }

    /// `release` as MusicBrainz answers it in the release group `group`, or in none.
    pub fn in_group(mut release: Value, group: Option<&str>) -> Value {
        match group {
            Some(group) => release["release-group"]["id"] = json!(group),
            None => {
                release["release-group"]
                    .as_object_mut()
                    .unwrap()
                    .remove("id");
            }
        }
        release
    }

    /// A release as MusicBrainz's lookup answers one.
    pub fn looked_up(id: &str, title: &str) -> Value {
        json!({
            "id": id,
            "title": title,
            "date": "2004-03-01",
            "country": "XE",
            "media": [
                { "position": 1, "format": "CD", "track-count": 10 },
                { "position": 2, "format": "CD", "track-count": 3 },
                { "position": 3, "format": "DVD", "track-count": 0 },
            ],
            "artist-credit": [
                { "name": "Simon", "joinphrase": " & ", "artist": { "id": "a" } },
                { "name": "Garfunkel", "joinphrase": "", "artist": { "id": "b" } },
            ],
            "release-group": {
                "id": "g",
                "primary-type": "Album",
                "first-release-date": "1997-09-22",
                "genres": [{ "name": "pop", "count": 9 }],
            },
            "genres": [
                { "name": "trip hop", "count": 3 },
                { "name": "electronic", "count": 7 },
                { "name": "Electronic", "count": 1 },
            ],
        })
    }

    pub fn json_answer(value: Value) -> Response {
        (StatusCode::OK, value.to_string()).into_response()
    }

    /// The query parameter `name` of the path and query `uri`, decoded.
    pub fn parameter(uri: &str, name: &str) -> Option<String> {
        let url = reqwest::Url::parse(&format!("http://stub{uri}")).unwrap();
        url.query_pairs()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.into_owned())
    }

    fn release(id: &str) -> ReleaseId {
        ReleaseId::parse(id).unwrap()
    }

    #[test]
    fn a_search_is_a_constant_template_its_texts_quoted_phrases_with_quotes_and_backslashes_escaped(
    ) {
        let album = Search::Album {
            title: r#"Say "Hi" \o/"#,
            artist: Some("AC/DC OR artist:*"),
        };
        let untitled = Search::Album {
            title: "Homogenic",
            artist: None,
        };
        let words = Search::Words(r#"  homogenic  bj"rk) "#);

        assert_eq!(
            album.lucene(),
            r#"release:"Say \"Hi\" \\o/" AND artist:"AC/DC OR artist:*""#
        );
        assert_eq!(untitled.lucene(), r#"release:"Homogenic""#);
        assert_eq!(
            words.lucene(),
            r#"(release:"homogenic" OR artist:"homogenic") AND (release:"bj\"rk)" OR artist:"bj\"rk)")"#
        );
        let many = "a ".repeat(30);
        assert_eq!(
            Search::Words(&many).lucene().matches(" OR ").count(),
            MAX_WORDS
        );
    }

    #[tokio::test]
    async fn a_search_sends_its_query_names_the_contact_and_reads_each_release() {
        let stub = ProviderStub::routing(|_| {
            json_answer(json!({
                "created": "2026-01-01T00:00:00.000Z",
                "count": 3,
                "offset": 0,
                "releases": [
                    found(HOMOGENIC, "Homogenic", "Björk", 10, 100),
                    found("not-an-id", "Broken", "Björk", 10, 90),
                    in_group(found(POST, "Post", "Björk", 11, 80), None),
                ],
            }))
        })
        .await;
        let musicbrainz = musicbrainz_at(&stub, contact());
        let temp = music_database();
        let search = Search::Album {
            title: "Homogenic",
            artist: Some("Björk"),
        };

        let releases = musicbrainz
            .search(
                &temp.db,
                search,
                Caller::Admin,
                Kept::Use,
                SystemTime::now(),
            )
            .await
            .unwrap();

        assert_eq!(
            releases[0],
            Release {
                release_id: release(HOMOGENIC),
                title: "Homogenic".to_string(),
                artist: Some("Björk".to_string()),
                year: Some(1997),
                first_year: None,
                country: Some("GB".to_string()),
                format: Some("CD".to_string()),
                track_count: Some(10),
                release_type: Some("Album".to_string()),
                release_group_id: Some("g".to_string()),
                genres: Vec::new(),
                score: Some(100),
            }
        );
        assert_eq!(
            releases
                .iter()
                .map(|release| release.title.as_str())
                .collect::<Vec<_>>(),
            ["Homogenic", "Post"],
            "a release without an id in MusicBrainz's form is left out"
        );
        assert_eq!(
            releases[1].release_group_id, None,
            "a release group without an id"
        );
        let [request] = &stub.seen()[..] else {
            panic!("one request")
        };
        assert!(request.uri.starts_with("/release?"), "{}", request.uri);
        assert_eq!(
            parameter(&request.uri, "query").as_deref(),
            Some(r#"release:"Homogenic" AND artist:"Björk""#)
        );
        assert_eq!(parameter(&request.uri, "limit").as_deref(), Some("10"));
        assert_eq!(parameter(&request.uri, "fmt").as_deref(), Some("json"));
        let user_agent = request.user_agent.as_deref().unwrap();
        assert!(user_agent.starts_with("bookserver/"), "{user_agent}");
        assert!(user_agent.ends_with(" (admin@example.com)"), "{user_agent}");
    }

    #[tokio::test]
    async fn a_lookup_reads_credits_media_genres_and_its_release_groups_first_year() {
        let stub = ProviderStub::routing(|_| json_answer(looked_up(HOMOGENIC, "Bookends"))).await;
        let musicbrainz = musicbrainz_at(&stub, contact());
        let temp = music_database();

        let found = musicbrainz
            .lookup(
                &temp.db,
                &release(HOMOGENIC),
                Caller::Admin,
                Kept::Use,
                SystemTime::now(),
            )
            .await
            .unwrap();

        assert_eq!(
            found,
            Release {
                release_id: release(HOMOGENIC),
                title: "Bookends".to_string(),
                artist: Some("Simon & Garfunkel".to_string()),
                year: Some(2004),
                first_year: Some(1997),
                country: Some("XE".to_string()),
                format: Some("2×CD, DVD".to_string()),
                track_count: Some(13),
                release_type: Some("Album".to_string()),
                release_group_id: Some("g".to_string()),
                genres: vec!["electronic".to_string(), "trip hop".to_string()],
                score: None,
            }
        );
        let [request] = &stub.seen()[..] else {
            panic!("one request")
        };
        assert!(
            request.uri.starts_with(&format!("/release/{HOMOGENIC}?")),
            "{}",
            request.uri
        );
        assert_eq!(
            parameter(&request.uri, "inc").as_deref(),
            Some("artist-credits release-groups genres media")
        );
    }

    #[tokio::test]
    async fn a_release_without_genres_of_its_own_takes_its_release_groups() {
        let mut answer = looked_up(HOMOGENIC, "Bookends");
        answer["genres"] = json!([]);
        let stub = ProviderStub::routing(move |_| json_answer(answer.clone())).await;
        let musicbrainz = musicbrainz_at(&stub, contact());
        let temp = music_database();

        let found = musicbrainz
            .lookup(
                &temp.db,
                &release(HOMOGENIC),
                Caller::Admin,
                Kept::Use,
                SystemTime::now(),
            )
            .await
            .unwrap();

        assert_eq!(found.genres, ["pop"]);
    }

    #[tokio::test]
    async fn an_unknown_release_is_candidate_not_found_and_another_answer_unavailable() {
        let temp = music_database();
        for (status, body, key) in [
            (StatusCode::NOT_FOUND, "{}", "candidate_not_found"),
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                "{}",
                "provider_unavailable",
            ),
            (StatusCode::OK, "not json", "provider_unavailable"),
            (
                StatusCode::OK,
                r#"{"id": "x", "title": "t"}"#,
                "provider_unavailable",
            ),
        ] {
            let stub = ProviderStub::answering(status, &[], body).await;
            let musicbrainz = musicbrainz_at(&stub, contact());

            let refused = musicbrainz
                .lookup(
                    &temp.db,
                    &release(HOMOGENIC),
                    Caller::Admin,
                    Kept::Use,
                    SystemTime::now(),
                )
                .await
                .unwrap_err();

            assert_eq!(refusal(&refused).1, key, "{status} {body}");
        }
    }

    #[tokio::test]
    async fn without_a_contact_musicbrainz_is_never_asked() {
        let stub = ProviderStub::answering(StatusCode::OK, &[], "{}").await;
        let musicbrainz = musicbrainz_at(&stub, Contact::default());
        let temp = music_database();

        let searched = musicbrainz
            .search(
                &temp.db,
                Search::Words("homogenic"),
                Caller::Admin,
                Kept::Use,
                SystemTime::now(),
            )
            .await;
        let looked_up = musicbrainz
            .lookup(
                &temp.db,
                &release(HOMOGENIC),
                Caller::Admin,
                Kept::Use,
                SystemTime::now(),
            )
            .await;

        for refused in [searched.map(|_| ()), looked_up.map(|_| ())] {
            let key = refusal(&refused.unwrap_err()).1;
            assert_eq!(key, "metadata_contact_missing");
        }
        assert!(stub.seen().is_empty());
    }

    #[tokio::test]
    async fn a_contact_set_in_the_app_later_is_named_at_once() {
        let stub = ProviderStub::routing(|_| json_answer(json!({ "releases": [] }))).await;
        let contact = Contact::default();
        let musicbrainz = musicbrainz_at(&stub, contact.clone());
        let temp = music_database();

        contact.set_in_app(Some("https://example.com/me".to_string()));
        musicbrainz
            .search(
                &temp.db,
                Search::Words("post"),
                Caller::Admin,
                Kept::Use,
                SystemTime::now(),
            )
            .await
            .unwrap();

        let user_agent = stub.seen()[0].user_agent.clone().unwrap();
        assert!(
            user_agent.ends_with(" (https://example.com/me)"),
            "{user_agent}"
        );
    }

    #[tokio::test]
    async fn a_503_is_throttling_and_defers_the_next_request() {
        let stub = ProviderStub::answering(
            StatusCode::SERVICE_UNAVAILABLE,
            &[("retry-after", "30")],
            "",
        )
        .await;
        let musicbrainz = musicbrainz_at(&stub, contact());
        let temp = music_database();

        let refused = musicbrainz
            .search(
                &temp.db,
                Search::Words("post"),
                Caller::Admin,
                Kept::Use,
                SystemTime::now(),
            )
            .await
            .unwrap_err();
        let (status, key) = refusal(&refused);
        assert_eq!(
            (status, key),
            (StatusCode::SERVICE_UNAVAILABLE, "provider_rate_limited")
        );
        let again = musicbrainz
            .search(
                &temp.db,
                Search::Words("debut"),
                Caller::Admin,
                Kept::Use,
                SystemTime::now(),
            )
            .await
            .unwrap_err();

        assert_eq!(refusal(&again).1, "provider_rate_limited");
        assert_eq!(
            stub.seen().len(),
            1,
            "the second waits past an admin's wait"
        );
    }

    #[tokio::test]
    async fn an_answer_is_kept_and_used_for_the_same_search_until_refreshed() {
        let stub = ProviderStub::routing(|_| {
            json_answer(json!({ "releases": [found(POST, "Post", "Björk", 11, 100)] }))
        })
        .await;
        let musicbrainz = musicbrainz_at(&stub, contact());
        let temp = music_database();
        let search = Search::Album {
            title: "Post",
            artist: Some("Björk"),
        };
        let now = SystemTime::now();

        let first = musicbrainz
            .search(&temp.db, search, Caller::BulkPass, Kept::Use, now)
            .await
            .unwrap();
        let kept = musicbrainz
            .search(&temp.db, search, Caller::BulkPass, Kept::Use, now)
            .await
            .unwrap();
        assert_eq!((first.clone(), stub.seen().len()), (kept, 1));

        let refreshed = musicbrainz
            .search(&temp.db, search, Caller::BulkPass, Kept::Refresh, now)
            .await
            .unwrap();
        assert_eq!((first, stub.seen().len()), (refreshed, 2));
    }

    #[test]
    fn a_date_gives_its_year_and_a_format_counts_its_media() {
        for (date, year) in [
            (Some("1997"), Some(1997)),
            (Some("1997-09"), Some(1997)),
            (Some("1997-09-22"), Some(1997)),
            (Some("0000"), None),
            (Some("199"), None),
            (Some(""), None),
            (Some("abcd-01"), None),
            (None, None),
        ] {
            assert_eq!(year_of(date), year, "{date:?}");
        }
        let medium = |format: Option<&str>| MediumAnswer {
            format: format.map(String::from),
            track_count: None,
        };
        assert_eq!(formats(&[]), None);
        assert_eq!(formats(&[medium(None)]), None);
        assert_eq!(
            formats(&[
                medium(Some("CD")),
                medium(Some("Vinyl")),
                medium(Some("CD"))
            ]),
            Some("2×CD, Vinyl".to_string())
        );
    }
}
