//! MangaDex (mangadex.org): manga, through its JSON API, which takes no key for reading. A search
//! answers each title with its authors, artists and cover; its score comes from its statistics.

use std::{collections::BTreeMap, time::Duration};

use reqwest::StatusCode;
use serde::{de::DeserializeOwned, Deserialize, Deserializer};
use serde_json::Value;

use super::{
    answer::{items, push_new, trimmed},
    http::Endpoint,
    plain_text::markdown_text,
    Caller, Candidate, ClearedSeries,
};
use crate::book_errors::MetadataError;

pub const URL: &str = "https://api.mangadex.org";

/// Where its covers lie. The app never loads one from there: MangaDex answers an app that does
/// with another picture, so the server fetches each itself.
pub const COVER_ORIGIN: &str = "https://uploads.mangadex.org";

/// MangaDex's documented limit: about five requests a second from one address.
pub const INTERVAL: Duration = Duration::from_millis(200);

/// What each title is answered with: the people who wrote and drew it, and its cover.
const INCLUDES: [(&str, &str); 3] = [
    ("includes[]", "author"),
    ("includes[]", "artist"),
    ("includes[]", "cover_art"),
];

/// Below this many ratings, a handful of readers make the score.
const MIN_RATINGS: i64 = 10;

/// MangaDex's ten titles most relevant to `query`, of the content ratings the series' lookup may
/// answer.
pub async fn search(
    endpoint: &Endpoint,
    series: &ClearedSeries,
    query: &str,
    caller: Caller,
) -> Result<Vec<Candidate>, MetadataError> {
    let ratings = content_ratings(series.includes_adult());
    // Its default order puts the title with the newest chapter first, however loosely it matches.
    let mut parameters = vec![
        ("title", query),
        ("limit", "10"),
        ("order[relevance]", "desc"),
    ];
    parameters.extend(INCLUDES);
    parameters.extend(ratings.iter().map(|rating| ("contentRating[]", *rating)));
    let (status, body) = endpoint.get_json("/manga", &parameters, caller).await?;
    if status != StatusCode::OK {
        return Err(endpoint.unavailable(format_args!("it answered a search with {status}")));
    }
    let found: Found = read(endpoint, &body)?;
    Ok(found
        .data
        .into_iter()
        .filter_map(|manga| manga.into_candidate(ratings))
        .collect())
}

/// The title `external_id`, with its score from its statistics. One of a content rating the
/// series' lookup may not answer is not found.
pub async fn fetch(
    endpoint: &Endpoint,
    series: &ClearedSeries,
    external_id: &str,
    caller: Caller,
) -> Result<Candidate, MetadataError> {
    // Checked before anything is sent: it becomes part of the path.
    let id = manga_id(external_id).ok_or(MetadataError::InvalidExternalId)?;
    let (status, body) = endpoint
        .get_json(&format!("/manga/{id}"), &INCLUDES, caller)
        .await?;
    match status {
        StatusCode::OK => {}
        StatusCode::NOT_FOUND => return Err(MetadataError::CandidateNotFound),
        other => return Err(endpoint.unavailable(format_args!("it answered a title with {other}"))),
    }
    let found: One = read(endpoint, &body)?;
    let mut candidate = found
        .data
        .into_candidate(content_ratings(series.includes_adult()))
        .filter(|candidate| candidate.external_id == id)
        .ok_or(MetadataError::CandidateNotFound)?;

    let (status, body) = endpoint
        .get_json(&format!("/statistics/manga/{id}"), &[], caller)
        .await?;
    if status != StatusCode::OK {
        return Err(endpoint.unavailable(format_args!("it answered statistics with {status}")));
    }
    let statistics: Statistics = read(endpoint, &body)?;
    candidate.score = statistics
        .statistics
        .get(id)
        .and_then(|of_title| of_title.rating.as_ref())
        .and_then(Rating::score);
    Ok(candidate)
}

/// The content ratings a lookup asks for: every one but pornographic, which only a lookup that
/// includes adult entries does — MangaDex's own default, and what AniList marks adult.
fn content_ratings(includes_adult: bool) -> &'static [&'static str] {
    if includes_adult {
        &["safe", "suggestive", "erotica", "pornographic"]
    } else {
        &["safe", "suggestive", "erotica"]
    }
}

/// A title's id as MangaDex writes it: a UUID, hex digits grouped 8-4-4-4-12.
fn manga_id(external_id: &str) -> Option<&str> {
    let groups: Vec<&str> = external_id.split('-').collect();
    let hex = |group: &&str| group.bytes().all(|byte| byte.is_ascii_hexdigit());
    (groups.iter().map(|group| group.len()).eq([8, 4, 4, 4, 12]) && groups.iter().all(hex))
        .then_some(external_id)
}

/// An answer that isn't JSON of the expected shape is MangaDex's failure.
fn read<T: DeserializeOwned>(endpoint: &Endpoint, body: &[u8]) -> Result<T, MetadataError> {
    serde_json::from_slice(body)
        .map_err(|err| endpoint.unavailable(format_args!("its answer can't be read: {err}")))
}

/// A text in several languages, by language code. MangaDex sends one without any as `[]`.
type Languages = BTreeMap<String, String>;

fn languages<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Languages, D::Error> {
    Ok(match Value::deserialize(deserializer)? {
        Value::Object(texts) => texts
            .into_iter()
            .filter_map(|(language, text)| Some((language, trimmed(text.as_str()?.to_string())?)))
            .collect(),
        _ => Languages::new(),
    })
}

/// A list of `Languages` that may be `null` and hold `null`s.
fn languages_list<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<Languages>, D::Error> {
    let list: Option<Vec<Value>> = Option::deserialize(deserializer)?;
    Ok(list
        .into_iter()
        .flatten()
        .filter_map(|texts| languages(texts).ok())
        .collect())
}

#[derive(Deserialize)]
struct Found {
    #[serde(default, deserialize_with = "items")]
    data: Vec<Manga>,
}

#[derive(Deserialize)]
struct One {
    data: Manga,
}

#[derive(Deserialize)]
struct Manga {
    id: Option<String>,
    attributes: Option<Attributes>,
    #[serde(default, deserialize_with = "items")]
    relationships: Vec<Relationship>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Attributes {
    #[serde(default, deserialize_with = "languages")]
    title: Languages,
    #[serde(default, deserialize_with = "languages_list")]
    alt_titles: Vec<Languages>,
    #[serde(default, deserialize_with = "languages")]
    description: Languages,
    year: Option<i64>,
    content_rating: Option<String>,
    #[serde(default, deserialize_with = "items")]
    tags: Vec<Tag>,
}

#[derive(Deserialize)]
struct Tag {
    attributes: Option<TagAttributes>,
}

#[derive(Deserialize)]
struct TagAttributes {
    #[serde(default, deserialize_with = "languages")]
    name: Languages,
    group: Option<String>,
}

#[derive(Deserialize)]
struct Relationship {
    #[serde(rename = "type")]
    kind: Option<String>,
    attributes: Option<RelatedAttributes>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RelatedAttributes {
    name: Option<String>,
    file_name: Option<String>,
}

#[derive(Deserialize)]
struct Statistics {
    #[serde(default)]
    statistics: BTreeMap<String, OfTitle>,
}

#[derive(Deserialize)]
struct OfTitle {
    rating: Option<Rating>,
}

#[derive(Deserialize)]
struct Rating {
    bayesian: Option<f64>,
    /// How many readers gave each mark, 1 to 10.
    #[serde(default)]
    distribution: BTreeMap<String, Option<i64>>,
}

impl Rating {
    /// Its Bayesian average of 1 to 10 as a score of 0 to 100, once `MIN_RATINGS` readers rated.
    fn score(&self) -> Option<i64> {
        let ratings: i64 = self.distribution.values().flatten().sum();
        let score = (self.bayesian? * 10.0).round();
        (ratings >= MIN_RATINGS && (0.0..=100.0).contains(&score)).then_some(score as i64)
    }
}

impl Manga {
    /// The title as a candidate; `None` without an id in MangaDex's form or a title, or of a
    /// content rating outside `ratings`.
    fn into_candidate(self, ratings: &[&str]) -> Option<Candidate> {
        let external_id = manga_id(self.id.as_deref()?)?.to_string();
        let attributes = self.attributes?;
        if !ratings.contains(&attributes.content_rating.as_deref()?) {
            return None;
        }
        let title = english_title(&attributes)?;
        let mut alternative_titles = Vec::new();
        let every_title = attributes.title.values().chain(
            attributes
                .alt_titles
                .iter()
                .flat_map(|titles| titles.values()),
        );
        for other in every_title.filter(|other| **other != title) {
            push_new(&mut alternative_titles, other.clone());
        }

        let mut authors = Vec::new();
        let mut cover_url = None;
        for related in self.relationships {
            let Some(found) = related.attributes else {
                continue;
            };
            match related.kind.as_deref() {
                Some("author" | "artist") => {
                    if let Some(name) = found.name.and_then(trimmed) {
                        push_new(&mut authors, name);
                    }
                }
                Some("cover_art") => {
                    cover_url = found
                        .file_name
                        .filter(|file| is_file_name(file))
                        // 512 pixels wide, as large as AniList's, at a fraction of the original's bytes.
                        .map(|file| format!("{COVER_ORIGIN}/covers/{external_id}/{file}.512.jpg"));
                }
                _ => {}
            }
        }

        let mut tags = Vec::new();
        for tag in attributes.tags.into_iter().filter_map(|tag| tag.attributes) {
            // Formats ("Long Strip") and content warnings ("Gore") don't say what a story is about.
            let describes = matches!(tag.group.as_deref(), Some("genre" | "theme"));
            if let Some(name) = tag.name.get("en").filter(|_| describes) {
                push_new(&mut tags, name.clone());
            }
        }

        Some(Candidate {
            external_id,
            title,
            alternative_titles,
            start_year: attributes.year,
            end_year: None,
            // English only: a description in another language would fill a gap for good.
            description: attributes
                .description
                .get("en")
                .and_then(|text| markdown_text(text)),
            cover_url,
            authors,
            tags,
            score: None,
        })
    }
}

/// The title's English name — its own, else one of its other titles — else its romanised
/// Japanese one, else whichever it has.
fn english_title(attributes: &Attributes) -> Option<String> {
    let other_english = || {
        attributes
            .alt_titles
            .iter()
            .find_map(|titles| titles.get("en"))
    };
    attributes
        .title
        .get("en")
        .or_else(other_english)
        .or_else(|| attributes.title.get("ja-ro"))
        .or_else(|| attributes.title.values().next())
        .cloned()
}

/// A cover's file name as MangaDex names them, so it can't lead the address anywhere else.
fn is_file_name(file: &str) -> bool {
    !file.is_empty()
        && !file.starts_with('.')
        && file
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'.' || byte == b'-')
}

#[cfg(test)]
mod tests {
    use axum::{
        http::StatusCode as Status,
        response::{IntoResponse, Response},
    };
    use rusqlite::params;
    use serde_json::json;

    use super::*;
    use crate::{
        metadata::{clear_with_provider, MetadataProvider, MetadataProviders},
        test_support::ProviderStub,
    };
    use bookserver_core::test_support::memory_connection;

    const BERSERK: &str = "801513ba-a712-498c-8f57-cae55b38cc92";

    /// Trimmed from MangaDex's answer to a search for "Berserk" on 2026-11-30, with an entry of no
    /// id and one rated pornographic added.
    const SEARCH_ANSWER: &str = r#"{"result":"ok","response":"collection","data":[
      {"id":"801513ba-a712-498c-8f57-cae55b38cc92","type":"manga","attributes":{
        "title":{"ja-ro":"Berserk"},
        "altTitles":[{"ja":"ベルセルク"},{"ko":"베르세르크"},{"en":"Berserk"},{"de":"Berserk"}],
        "description":{"en":"Guts, known as the Black Swordsman, seeks sanctuary.\n___\nWon the 6th Osamu Tezuka Cultural Prize.","ru":"Гатс"},
        "year":1989,"status":"ongoing","contentRating":"erotica",
        "tags":[
          {"type":"tag","attributes":{"name":{"en":"Award Winning"},"group":"format"}},
          {"type":"tag","attributes":{"name":{"en":"Monsters"},"group":"theme"}},
          {"type":"tag","attributes":{"name":{"en":"Action"},"group":"genre"}},
          {"type":"tag","attributes":{"name":{"en":"Gore"},"group":"content"}},
          {"type":"tag","attributes":{"name":{"en":"Dark Fantasy"},"group":"genre"}}]},
       "relationships":[
         {"id":"a","type":"author","attributes":{"name":"Miura Kentarou"}},
         {"id":"b","type":"author","attributes":{"name":"Mori Kouji"}},
         {"id":"c","type":"artist","attributes":{"name":"Miura Kentarou"}},
         {"id":"d","type":"artist","attributes":{"name":"Studio Gaga"}},
         {"id":"e","type":"cover_art","attributes":{"fileName":"81e1c82d-6672-400c-8c58-4ff9bfb89031.jpg","volume":"43"}},
         {"id":"f","type":"manga","related":"side_story"}]},
      {"id":"4a5d677d-e3ac-4c23-a6bf-bb92c984fee4","type":"manga","attributes":{
        "title":{"en":"Berserk - The Prototype"},"altTitles":[],"description":[],
        "year":null,"contentRating":"safe","tags":[]},
       "relationships":[{"id":"g","type":"cover_art","attributes":{"fileName":"../../avatars/x.png"}}]},
      {"type":"manga","attributes":{"title":{"en":"No id"},"contentRating":"safe"}},
      {"id":"11111111-2222-3333-4444-555555555555","type":"manga","attributes":{
        "title":{"en":"Rated past the lookup"},"contentRating":"pornographic"}}
    ],"limit":10,"offset":0,"total":21}"#;

    /// Trimmed from `/statistics/manga/801513ba-…` on 2026-11-30.
    const STATISTICS_ANSWER: &str = r#"{"result":"ok","statistics":{"801513ba-a712-498c-8f57-cae55b38cc92":
      {"follows":217439,"rating":{"average":9.6969,"bayesian":9.690987712423219,
       "distribution":{"1":524,"2":18,"3":17,"4":37,"5":65,"6":89,"7":238,"8":734,"9":2318,"10":30211}}}}}"#;

    fn json_answer(body: &str) -> Response {
        (
            Status::OK,
            [("content-type", "application/json")],
            body.to_string(),
        )
            .into_response()
    }

    /// The entry of `SEARCH_ANSWER` whose id is `id`, as `/manga/{id}` answers it.
    fn entry_answer(id: &str) -> Option<String> {
        let found: Value = serde_json::from_str(SEARCH_ANSWER).unwrap();
        let entry = found["data"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["id"] == id)?
            .clone();
        Some(json!({ "result": "ok", "response": "entity", "data": entry }).to_string())
    }

    /// MangaDex's stand-in: a search answers `SEARCH_ANSWER`, a title its entry there — else 404 —
    /// and statistics `STATISTICS_ANSWER`.
    async fn mangadex() -> ProviderStub {
        ProviderStub::routing(|uri| {
            let path = uri.split('?').next().unwrap_or_default();
            if path == "/manga" {
                json_answer(SEARCH_ANSWER)
            } else if path.starts_with("/statistics/manga/") {
                json_answer(STATISTICS_ANSWER)
            } else if let Some(id) = path.strip_prefix("/manga/") {
                match entry_answer(id) {
                    Some(entry) => json_answer(&entry),
                    None => (Status::NOT_FOUND, r#"{"result":"error"}"#).into_response(),
                }
            } else {
                (Status::NOT_FOUND, "").into_response()
            }
        })
        .await
    }

    /// A series in a manga library, cleared for MangaDex.
    fn cleared(includes_adult: bool) -> ClearedSeries {
        let conn = memory_connection();
        conn.execute(
            "INSERT INTO library (library_name, library_type, adult_metadata) \
             VALUES ('Manga', 'manga', ?1)",
            params![includes_adult],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO series (name, match_key) VALUES ('Berserk', 'berserk')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO library_elements (library_id, series_id) VALUES (1, 1)",
            [],
        )
        .unwrap();
        clear_with_provider(&conn, 1, Some(MetadataProvider::MangaDex)).unwrap()
    }

    fn providers_at(stub: &ProviderStub) -> MetadataProviders {
        MetadataProviders::at(&stub.url, Duration::from_secs(5))
    }

    fn berserk() -> Candidate {
        Candidate {
            external_id: BERSERK.to_string(),
            title: "Berserk".to_string(),
            alternative_titles: vec!["ベルセルク".to_string(), "베르세르크".to_string()],
            start_year: Some(1989),
            end_year: None,
            description: Some("Guts, known as the Black Swordsman, seeks sanctuary.".to_string()),
            cover_url: Some(format!(
                "{COVER_ORIGIN}/covers/{BERSERK}/81e1c82d-6672-400c-8c58-4ff9bfb89031.jpg.512.jpg"
            )),
            authors: vec![
                "Miura Kentarou".to_string(),
                "Mori Kouji".to_string(),
                "Studio Gaga".to_string(),
            ],
            tags: vec![
                "Monsters".to_string(),
                "Action".to_string(),
                "Dark Fantasy".to_string(),
            ],
            score: None,
        }
    }

    #[tokio::test]
    async fn a_search_asks_by_relevance_with_people_and_covers_and_the_ratings_the_lookup_includes()
    {
        let stub = mangadex().await;
        let providers = providers_at(&stub);
        let query = "Berserk & Co?";

        for includes_adult in [false, true] {
            providers
                .search_online(&cleared(includes_adult), query, Caller::Admin)
                .await
                .unwrap();
        }

        let uris: Vec<String> = stub.seen().into_iter().map(|request| request.uri).collect();
        let asked = "/manga?title=Berserk+%26+Co%3F&limit=10&order%5Brelevance%5D=desc\
            &includes%5B%5D=author&includes%5B%5D=artist&includes%5B%5D=cover_art\
            &contentRating%5B%5D=safe&contentRating%5B%5D=suggestive&contentRating%5B%5D=erotica";
        assert_eq!(
            uris,
            [
                asked.to_string(),
                format!("{asked}&contentRating%5B%5D=pornographic")
            ]
        );
    }

    #[tokio::test]
    async fn a_search_reads_each_title_it_may_answer_as_a_candidate() {
        let stub = mangadex().await;

        let found = providers_at(&stub)
            .search_online(&cleared(false), "Berserk", Caller::Admin)
            .await
            .unwrap();

        assert_eq!(
            found,
            [
                berserk(),
                Candidate {
                    external_id: "4a5d677d-e3ac-4c23-a6bf-bb92c984fee4".to_string(),
                    title: "Berserk - The Prototype".to_string(),
                    alternative_titles: vec![],
                    start_year: None,
                    end_year: None,
                    description: None,
                    cover_url: None,
                    authors: vec![],
                    tags: vec![],
                    score: None,
                }
            ],
            "no id, a rating past the lookup and a file name that leaves its folder are left out"
        );
    }

    #[tokio::test]
    async fn a_lookup_that_includes_adult_entries_answers_pornographic_ones_too() {
        let stub = mangadex().await;

        let found = providers_at(&stub)
            .search_online(&cleared(true), "Berserk", Caller::Admin)
            .await
            .unwrap();

        assert_eq!(found.len(), 3);
        assert_eq!(found[2].title, "Rated past the lookup");
    }

    #[tokio::test]
    async fn an_entry_is_fetched_with_its_score_from_its_statistics() {
        let stub = mangadex().await;

        let entry = providers_at(&stub)
            .fetch_online(&cleared(false), BERSERK, Caller::Admin)
            .await
            .unwrap();

        assert_eq!(
            entry,
            Candidate {
                score: Some(97),
                ..berserk()
            }
        );
        let uris: Vec<String> = stub.seen().into_iter().map(|request| request.uri).collect();
        assert_eq!(
            uris,
            [
                format!("/manga/{BERSERK}?includes%5B%5D=author&includes%5B%5D=artist&includes%5B%5D=cover_art"),
                format!("/statistics/manga/{BERSERK}"),
            ]
        );
    }

    #[tokio::test]
    async fn an_id_not_in_mangadexs_form_is_refused_before_any_request() {
        let stub = mangadex().await;
        let providers = providers_at(&stub);

        for refused in [
            "30002",
            "",
            "../../statistics",
            "801513ba-a712-498c-8f57-cae55b38cc9",
            "801513ba-a712-498c-8f57-cae55b38cc92/x",
            "801513ba_a712_498c_8f57_cae55b38cc92",
            "zzzzzzzz-a712-498c-8f57-cae55b38cc92",
        ] {
            let result = providers
                .fetch_online(&cleared(false), refused, Caller::Admin)
                .await;
            assert!(
                matches!(result, Err(MetadataError::InvalidExternalId)),
                "{refused:?}"
            );
        }
        assert!(stub.seen().is_empty());
    }

    #[tokio::test]
    async fn an_unknown_title_or_one_rated_past_the_lookup_is_not_found() {
        let stub = mangadex().await;
        let providers = providers_at(&stub);

        for (id, includes_adult) in [
            ("00000000-0000-0000-0000-000000000000", false),
            ("11111111-2222-3333-4444-555555555555", false),
        ] {
            let result = providers
                .fetch_online(&cleared(includes_adult), id, Caller::Admin)
                .await;
            assert!(
                matches!(result, Err(MetadataError::CandidateNotFound)),
                "{id}"
            );
        }
        let adult = providers
            .fetch_online(
                &cleared(true),
                "11111111-2222-3333-4444-555555555555",
                Caller::Admin,
            )
            .await
            .unwrap();
        assert_eq!(adult.title, "Rated past the lookup");
        assert_eq!(adult.score, None, "no statistics for it");
    }

    #[tokio::test]
    async fn an_answer_that_fails_or_cannot_be_read_is_the_providers_failure() {
        for (status, body) in [
            (Status::INTERNAL_SERVER_ERROR, "down"),
            (Status::OK, "not json"),
            (Status::OK, r#"{"data":"not a list"}"#),
        ] {
            let stub = ProviderStub::answering(status, &[], body).await;

            let result = providers_at(&stub)
                .search_online(&cleared(false), "Berserk", Caller::Admin)
                .await;

            assert!(
                matches!(result, Err(MetadataError::ProviderUnavailable)),
                "{status} {body}"
            );
        }
    }

    #[test]
    fn the_english_title_comes_first_then_an_english_other_title_then_the_romanised_one() {
        let attributes = |title: Value, alt_titles: Value| -> Attributes {
            serde_json::from_value(json!({ "title": title, "altTitles": alt_titles })).unwrap()
        };

        for (title, alt_titles, expected) in [
            (
                json!({"en": "Attack on Titan", "ja-ro": "Shingeki"}),
                json!([]),
                "Attack on Titan",
            ),
            (
                json!({"ja-ro": "Shingeki no Kyojin"}),
                json!([{"de": "Angriff"}, {"en": "Attack on Titan"}]),
                "Attack on Titan",
            ),
            (
                json!({"ko": "나 혼자만 레벨업", "ja-ro": "Ore dake"}),
                json!([{"ja": "俺だけ"}]),
                "Ore dake",
            ),
            (
                json!({"ko": "나 혼자만 레벨업"}),
                json!(null),
                "나 혼자만 레벨업",
            ),
        ] {
            assert_eq!(
                english_title(&attributes(title.clone(), alt_titles)).as_deref(),
                Some(expected),
                "{title}"
            );
        }
        assert_eq!(english_title(&attributes(json!([]), json!([]))), None);
    }

    #[test]
    fn a_score_is_the_bayesian_average_times_ten_from_ten_ratings_on() {
        let rating = |bayesian: Option<f64>, ratings: i64| Rating {
            bayesian,
            distribution: BTreeMap::from([("10".to_string(), Some(ratings))]),
        };

        assert_eq!(rating(Some(9.690987712423219), 10).score(), Some(97));
        assert_eq!(rating(Some(8.695782734289782), 127).score(), Some(87));
        assert_eq!(rating(Some(9.7), 9).score(), None, "too few");
        assert_eq!(rating(None, 100).score(), None);
        assert_eq!(rating(Some(12.0), 100).score(), None, "past 100");
    }

    #[test]
    fn a_cover_file_name_is_letters_digits_dots_and_dashes_and_never_starts_with_a_dot() {
        assert!(is_file_name("81e1c82d-6672-400c-8c58-4ff9bfb89031.jpg"));
        for refused in ["", "../x.png", "a/b.jpg", ".hidden", "x.jpg?y", "x y.jpg"] {
            assert!(!is_file_name(refused), "{refused:?}");
        }
    }
}
