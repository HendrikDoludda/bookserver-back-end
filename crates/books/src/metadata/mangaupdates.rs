//! MangaUpdates (mangaupdates.com): manga, manhwa and manhua, through its JSON API, which takes no
//! key for reading. A search answers each series' title, year, description, genres, score and
//! cover; its other titles and its authors are on the series' own page.

use std::time::Duration;

use reqwest::StatusCode;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::Value;

use super::{
    answer::{items, push_new, trimmed},
    http::Endpoint,
    plain_text::markdown_text,
    Caller, Candidate, ClearedSeries,
};
use crate::book_errors::MetadataError;

pub const URL: &str = "https://api.mangaupdates.com/v1";

pub const COVER_ORIGIN: &str = "https://cdn.mangaupdates.com";

/// MangaUpdates names no number, only "reasonable spacing": one request a second, as Open
/// Library's without a contact.
pub const INTERVAL: Duration = Duration::from_secs(1);

/// The genres MangaUpdates marks adult content with. `Mature` — violence, as in Berserk — is not
/// one of them.
const ADULT_GENRES: [&str; 3] = ["Adult", "Hentai", "Smut"];

/// Below this many votes, a handful of readers make the score.
const MIN_RATINGS: i64 = 10;

/// A search's body: the query only as the value of `search`.
#[derive(Serialize)]
struct Search<'a> {
    search: &'a str,
    stype: &'static str,
    perpage: u32,
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    exclude_genre: &'a [&'a str],
}

/// MangaUpdates' ten best series for the title `query`, without adult ones unless the series'
/// lookup includes them.
pub async fn search(
    endpoint: &Endpoint,
    series: &ClearedSeries,
    query: &str,
    caller: Caller,
) -> Result<Vec<Candidate>, MetadataError> {
    let includes_adult = series.includes_adult();
    let request = Search {
        search: query,
        stype: "title",
        perpage: 10,
        // Left out by MangaUpdates itself, so they don't take the ten places.
        exclude_genre: if includes_adult { &[] } else { &ADULT_GENRES },
    };
    let (status, body) = endpoint
        .post_json("/series/search", &request, caller)
        .await?;
    if status != StatusCode::OK {
        return Err(endpoint.unavailable(format_args!("it answered a search with {status}")));
    }
    let found: Found = read(endpoint, &body)?;
    Ok(found
        .results
        .into_iter()
        .filter_map(|hit| hit.record?.into_candidate(includes_adult, hit.hit_title))
        .collect())
}

/// The series `external_id`, with its other titles and its authors. An adult one is not found
/// unless the series' lookup includes adult entries.
pub async fn fetch(
    endpoint: &Endpoint,
    series: &ClearedSeries,
    external_id: &str,
    caller: Caller,
) -> Result<Candidate, MetadataError> {
    // Checked before anything is sent: it becomes part of the path.
    let id = series_id(external_id).ok_or(MetadataError::InvalidExternalId)?;
    let (status, body) = endpoint
        .get_json(&format!("/series/{id}"), &[], caller)
        .await?;
    match status {
        StatusCode::OK => {}
        StatusCode::NOT_FOUND => return Err(MetadataError::CandidateNotFound),
        other => {
            return Err(endpoint.unavailable(format_args!("it answered a series with {other}")))
        }
    }
    let record: Record = read(endpoint, &body)?;
    record
        .into_candidate(series.includes_adult(), None)
        .filter(|candidate| candidate.external_id == id)
        .ok_or(MetadataError::CandidateNotFound)
}

/// A series' id as MangaUpdates writes it: digits.
pub(super) fn series_id(external_id: &str) -> Option<&str> {
    (!external_id.is_empty() && external_id.len() <= 20)
        .then_some(external_id)
        .filter(|id| id.bytes().all(|byte| byte.is_ascii_digit()))
}

/// A series' id as MangaUpdates' addresses write it — and Wikidata keeps it: the same number in
/// lowercase base 36.
pub(super) fn address_id(external_id: &str) -> Option<String> {
    let mut number: u64 = series_id(external_id)?.parse().ok()?;
    let mut digits = Vec::new();
    loop {
        digits.extend(char::from_digit((number % 36) as u32, 36));
        number /= 36;
        if number == 0 {
            break;
        }
    }
    Some(digits.into_iter().rev().collect())
}

/// An answer that isn't JSON of the expected shape is MangaUpdates' failure.
fn read<T: DeserializeOwned>(endpoint: &Endpoint, body: &[u8]) -> Result<T, MetadataError> {
    serde_json::from_slice(body)
        .map_err(|err| endpoint.unavailable(format_args!("its answer can't be read: {err}")))
}

#[derive(Deserialize)]
struct Found {
    #[serde(default, deserialize_with = "items")]
    results: Vec<Hit>,
}

#[derive(Deserialize)]
struct Hit {
    record: Option<Record>,
    /// The title the search found it by, which may be one of its other titles.
    hit_title: Option<String>,
}

#[derive(Deserialize)]
struct Record {
    series_id: Option<i64>,
    title: Option<String>,
    description: Option<String>,
    /// A year, sent as text.
    year: Option<Value>,
    #[serde(default, deserialize_with = "items")]
    genres: Vec<Genre>,
    #[serde(default, deserialize_with = "items")]
    associated: Vec<Associated>,
    #[serde(default, deserialize_with = "items")]
    authors: Vec<Author>,
    bayesian_rating: Option<f64>,
    rating_votes: Option<i64>,
    image: Option<Image>,
}

#[derive(Deserialize)]
struct Genre {
    genre: Option<String>,
}

#[derive(Deserialize)]
struct Associated {
    title: Option<String>,
}

#[derive(Deserialize)]
struct Author {
    name: Option<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
}

#[derive(Deserialize)]
struct Image {
    url: Option<ImageUrls>,
}

#[derive(Deserialize)]
struct ImageUrls {
    original: Option<String>,
}

impl Record {
    /// The series as a candidate, `found_as` among its other titles; `None` without an id or a
    /// title, or for an adult one when the lookup doesn't include adult entries.
    fn into_candidate(self, includes_adult: bool, found_as: Option<String>) -> Option<Candidate> {
        let external_id = self.series_id.filter(|id| *id > 0)?.to_string();
        let mut tags = Vec::new();
        for genre in self
            .genres
            .into_iter()
            .filter_map(|genre| trimmed(genre.genre?))
        {
            push_new(&mut tags, genre);
        }
        if !includes_adult && tags.iter().any(|tag| ADULT_GENRES.contains(&tag.as_str())) {
            return None;
        }
        let title = trimmed(self.title?)?;
        let mut alternative_titles = Vec::new();
        let others = self
            .associated
            .into_iter()
            .filter_map(|other| other.title)
            .chain(found_as);
        for other in others.filter_map(trimmed).filter(|other| *other != title) {
            push_new(&mut alternative_titles, other);
        }
        let mut authors = Vec::new();
        for author in self.authors {
            if matches!(author.kind.as_deref(), Some("Author" | "Artist")) {
                if let Some(name) = author.name.and_then(trimmed) {
                    push_new(&mut authors, family_name_as_written(&name));
                }
            }
        }
        Some(Candidate {
            external_id,
            title,
            alternative_titles,
            start_year: self.year.as_ref().and_then(year),
            end_year: None,
            description: self.description.as_deref().and_then(markdown_text),
            cover_url: self.image.and_then(|image| image.url?.original),
            authors,
            tags,
            score: score(self.bayesian_rating, self.rating_votes),
        })
    }
}

/// The year a series' `year` names: its first digits, as text or a number.
fn year(year: &Value) -> Option<i64> {
    match year {
        Value::Number(number) => number.as_i64(),
        Value::String(text) => text
            .trim()
            .split(|character: char| !character.is_ascii_digit())
            .next()?
            .parse()
            .ok(),
        _ => None,
    }
}

/// A Bayesian average of 1 to 10 as a score of 0 to 100, once `MIN_RATINGS` readers voted.
fn score(bayesian: Option<f64>, votes: Option<i64>) -> Option<i64> {
    let score = (bayesian? * 10.0).round();
    (votes? >= MIN_RATINGS && (0.0..=100.0).contains(&score)).then_some(score as i64)
}

/// A name whose first word MangaUpdates writes in capitals to mark it the family name — "MIURA
/// Kentaro" — as other sources write it: "Miura Kentaro". A name of one word, or all in capitals,
/// stays as it is: "CLAMP", "ONE".
fn family_name_as_written(name: &str) -> String {
    let in_capitals =
        |word: &str| word.chars().any(char::is_alphabetic) && !word.chars().any(char::is_lowercase);
    let mut words = name.split_whitespace();
    let Some(family) = words.next() else {
        return name.to_string();
    };
    let given: Vec<&str> = words.collect();
    if given.is_empty() || !in_capitals(family) || given.iter().all(|word| in_capitals(word)) {
        return name.to_string();
    }
    let mut letters = family.chars();
    let first: String = letters.next().into_iter().collect();
    format!(
        "{first}{} {}",
        letters.as_str().to_lowercase(),
        given.join(" ")
    )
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

    /// Trimmed from MangaUpdates' answer to a search for "Berserk" on 2026-11-30, with an adult
    /// series, one of no id and one of `null` genres added.
    const SEARCH_ANSWER: &str = r#"{"total_hits":61,"page":1,"per_page":10,"results":[
      {"record":{"series_id":51239621230,"title":"Berserk","url":"https://www.mangaupdates.com/series/njeqwry/berserk",
        "description":"From Dark Horse:  \nHis name is Guts, the Black Swordsman.\n\n**Warning:** For mature audiences only.",
        "image":{"url":{"original":"https://cdn.mangaupdates.com/image/i501230.png","thumb":"https://cdn.mangaupdates.com/image/thumb/i501230.png"}},
        "type":"Manga","year":"1989","bayesian_rating":8.98,"rating_votes":3732,
        "genres":[{"genre":"Action"},{"genre":"Fantasy"},{"genre":"Mature"},{"genre":"Seinen"}]},
       "hit_title":"Berserk"},
      {"record":{"series_id":47096579692,"title":"Kuang Bao Ni Xi",
        "description":"[Original Webtoon](https://www.iqiyi.com/manhua/detail_18yzrbm22t.html)",
        "image":{"url":{"original":null}},"type":"Manhua","year":"2021","bayesian_rating":null,"rating_votes":0,
        "genres":[{"genre":"Action"}]},
       "hit_title":"Berserk Counterattack"},
      {"record":{"series_id":12345,"title":"Berserk Nights","year":"2013","genres":[{"genre":"Adult"},{"genre":"Hentai"}]},
       "hit_title":"Berserk Nights"},
      {"record":{"title":"No id","genres":[]},"hit_title":"No id"},
      {"record":{"series_id":67890,"title":"Shishunki","year":"1982","genres":null},"hit_title":"Shishunki"}
    ]}"#;

    /// Trimmed from `/series/51239621230` on 2026-11-30.
    const ENTRY_ANSWER: &str = r#"{"series_id":51239621230,"title":"Berserk",
      "associated":[{"title":"Берсерк"},{"title":"ベルセルク"},{"title":"Berserk"},{"title":"베르세르크"}],
      "description":"From Dark Horse:  \nHis name is Guts, the Black Swordsman.\n\n**Warning:** For mature audiences only.",
      "image":{"url":{"original":"https://cdn.mangaupdates.com/image/i501230.png"}},
      "type":"Manga","year":"1989","bayesian_rating":8.98,"rating_votes":3732,
      "genres":[{"genre":"Action"},{"genre":"Fantasy"},{"genre":"Mature"},{"genre":"Seinen"}],
      "categories":[{"category":"Abuse of Power","votes":33}],
      "authors":[
        {"name":"MIURA Kentaro","author_id":22635311083,"type":"Author"},
        {"name":"MORI Kouji","author_id":38824888050,"type":"Author"},
        {"name":"MIURA Kentaro","author_id":22635311083,"type":"Artist"},
        {"name":"Studio Gaga","author_id":58953789514,"type":"Artist"},
        {"name":"Hakusensha","type":"Publisher"}]}"#;

    fn json_answer(body: &str) -> Response {
        (
            Status::OK,
            [("content-type", "application/json")],
            body.to_string(),
        )
            .into_response()
    }

    /// MangaUpdates' stand-in: a search answers `SEARCH_ANSWER`, Berserk's page `ENTRY_ANSWER`,
    /// the adult series its record, and any other 404.
    async fn mangaupdates() -> ProviderStub {
        ProviderStub::routing(|uri| match uri {
            "/series/search" => json_answer(SEARCH_ANSWER),
            "/series/51239621230" => json_answer(ENTRY_ANSWER),
            "/series/12345" => json_answer(
                r#"{"series_id":12345,"title":"Berserk Nights","genres":[{"genre":"Adult"}]}"#,
            ),
            _ => (Status::NOT_FOUND, "").into_response(),
        })
        .await
    }

    /// A series in a manga library, cleared for MangaUpdates.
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
        clear_with_provider(&conn, 1, Some(MetadataProvider::MangaUpdates)).unwrap()
    }

    fn providers_at(stub: &ProviderStub) -> MetadataProviders {
        MetadataProviders::at(&stub.url, Duration::from_secs(5))
    }

    fn texts(texts: &[&str]) -> Vec<String> {
        texts.iter().map(|text| text.to_string()).collect()
    }

    /// Berserk as the search answers it.
    fn berserk() -> Candidate {
        Candidate {
            external_id: "51239621230".to_string(),
            title: "Berserk".to_string(),
            alternative_titles: vec![],
            start_year: Some(1989),
            end_year: None,
            description: Some(
                "From Dark Horse:\nHis name is Guts, the Black Swordsman.\n\nWarning: For mature audiences only."
                    .to_string(),
            ),
            cover_url: Some("https://cdn.mangaupdates.com/image/i501230.png".to_string()),
            authors: vec![],
            tags: texts(&["Action", "Fantasy", "Mature", "Seinen"]),
            score: Some(90),
        }
    }

    #[tokio::test]
    async fn a_search_sends_the_query_only_as_a_value_and_leaves_adult_genres_out_unless_asked() {
        let stub = mangaupdates().await;
        let providers = providers_at(&stub);
        let query = r#"Berserk", "stype": "description"#;

        for includes_adult in [false, true] {
            providers
                .search_online(&cleared(includes_adult), query, Caller::Admin)
                .await
                .unwrap();
        }

        assert_eq!(
            stub.requests(),
            [
                json!({
                    "search": query,
                    "stype": "title",
                    "perpage": 10,
                    "exclude_genre": ["Adult", "Hentai", "Smut"],
                }),
                json!({ "search": query, "stype": "title", "perpage": 10 }),
            ]
        );
        assert!(stub
            .seen()
            .iter()
            .all(|request| request.uri == "/series/search"));
    }

    #[tokio::test]
    async fn a_search_reads_each_series_it_may_answer_as_a_candidate() {
        let stub = mangaupdates().await;

        let found = providers_at(&stub)
            .search_online(&cleared(false), "Berserk", Caller::Admin)
            .await
            .unwrap();

        assert_eq!(
            found,
            [
                berserk(),
                Candidate {
                    external_id: "47096579692".to_string(),
                    title: "Kuang Bao Ni Xi".to_string(),
                    alternative_titles: texts(&["Berserk Counterattack"]),
                    start_year: Some(2021),
                    end_year: None,
                    description: Some("Original Webtoon".to_string()),
                    cover_url: None,
                    authors: vec![],
                    tags: texts(&["Action"]),
                    score: None,
                },
                Candidate {
                    external_id: "67890".to_string(),
                    title: "Shishunki".to_string(),
                    alternative_titles: vec![],
                    start_year: Some(1982),
                    end_year: None,
                    description: None,
                    cover_url: None,
                    authors: vec![],
                    tags: vec![],
                    score: None,
                },
            ],
            "an adult series slipping past the search and one without an id are left out"
        );
    }

    #[tokio::test]
    async fn a_lookup_that_includes_adult_entries_answers_adult_series_too() {
        let stub = mangaupdates().await;

        let found = providers_at(&stub)
            .search_online(&cleared(true), "Berserk", Caller::Admin)
            .await
            .unwrap();

        assert_eq!(found.len(), 4);
        assert_eq!(found[2].title, "Berserk Nights");
        assert_eq!(found[2].tags, texts(&["Adult", "Hentai"]));
    }

    #[tokio::test]
    async fn a_series_is_fetched_with_its_other_titles_and_its_authors() {
        let stub = mangaupdates().await;

        let entry = providers_at(&stub)
            .fetch_online(&cleared(false), "51239621230", Caller::Admin)
            .await
            .unwrap();

        assert_eq!(
            entry,
            Candidate {
                alternative_titles: texts(&["Берсерк", "ベルセルク", "베르세르크"]),
                authors: texts(&["Miura Kentaro", "Mori Kouji", "Studio Gaga"]),
                ..berserk()
            }
        );
        let uris: Vec<String> = stub.seen().into_iter().map(|request| request.uri).collect();
        assert_eq!(uris, ["/series/51239621230"]);
    }

    #[tokio::test]
    async fn an_id_not_in_mangaupdates_form_is_refused_before_any_request() {
        let stub = mangaupdates().await;
        let providers = providers_at(&stub);

        for refused in ["", "njeqwry", "123/../search", "-1", "1.5", &"9".repeat(21)] {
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
    async fn an_unknown_series_or_an_adult_one_the_lookup_leaves_out_is_not_found() {
        let stub = mangaupdates().await;
        let providers = providers_at(&stub);

        for id in ["1", "12345"] {
            let result = providers
                .fetch_online(&cleared(false), id, Caller::Admin)
                .await;
            assert!(
                matches!(result, Err(MetadataError::CandidateNotFound)),
                "{id}"
            );
        }
        let adult = providers
            .fetch_online(&cleared(true), "12345", Caller::Admin)
            .await
            .unwrap();
        assert_eq!(adult.title, "Berserk Nights");
    }

    #[tokio::test]
    async fn an_answer_that_fails_or_cannot_be_read_is_the_providers_failure() {
        for (status, body) in [
            (Status::INTERNAL_SERVER_ERROR, "down"),
            (Status::OK, "not json"),
            (Status::OK, r#"{"results":"not a list"}"#),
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
    fn a_family_name_in_capitals_is_written_as_other_sources_write_it() {
        for (name, expected) in [
            ("MIURA Kentaro", "Miura Kentaro"),
            ("KIM Jun-Young", "Kim Jun-Young"),
            ("Studio Gaga", "Studio Gaga"),
            ("CLAMP", "CLAMP"),
            ("ONE", "ONE"),
            ("AKAMATSU KEN", "AKAMATSU KEN"),
            ("ÖZDEMIR Ayşe", "Özdemir Ayşe"),
        ] {
            assert_eq!(family_name_as_written(name), expected, "{name}");
        }
    }

    #[test]
    fn a_year_is_its_first_digits_as_text_or_a_number() {
        for (sent, expected) in [
            (json!("1989"), Some(1989)),
            (json!(" 2023-2024"), Some(2023)),
            (json!(2001), Some(2001)),
            (json!(""), None),
            (json!("unknown"), None),
            (json!(null), None),
        ] {
            assert_eq!(year(&sent), expected, "{sent}");
        }
    }

    #[test]
    fn a_score_is_the_bayesian_average_times_ten_from_ten_votes_on() {
        assert_eq!(score(Some(8.98), Some(3732)), Some(90));
        assert_eq!(score(Some(6.24), Some(10)), Some(62));
        assert_eq!(score(Some(9.0), Some(9)), None, "too few");
        assert_eq!(score(Some(0.0), Some(0)), None);
        assert_eq!(score(None, Some(100)), None);
        assert_eq!(score(Some(8.0), None), None);
    }
}
