//! Comic Vine (comicvine.gamespot.com): comics, as volumes, through its API, which answers only
//! with the admin's own key and is for non-commercial use. A search answers each volume's name,
//! other names, first year, short summary and cover; its description is on the volume's own page.
//! Its credits name no roles, so a volume has no authors.

use std::time::Duration;

use reqwest::StatusCode;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::Value;

use super::{
    answer::{push_new, trimmed, whole_number},
    http::Endpoint,
    plain_text::plain_text,
    Caller, Candidate,
};
use crate::book_errors::MetadataError;
use bookserver_core::providers::keys::ProviderKey;

pub const URL: &str = "https://comicvine.gamespot.com/api";

pub const COVER_ORIGIN: &str = "https://comicvine.gamespot.com";

/// Comic Vine allows 200 requests an hour for each of its resources: one every 20 s stays under
/// that with room for the network's delays.
pub const INTERVAL: Duration = Duration::from_secs(20);

/// Only what a candidate shows: a search answers each volume's every field unless told.
const SEARCH_FIELDS: &str = "id,name,aliases,start_year,deck,image,publisher";
const VOLUME_FIELDS: &str = "id,name,aliases,start_year,deck,description,image,publisher";
const ISSUE_FIELDS: &str = "issue_number,name,description,deck";

/// The most issues it answers a page.
const ISSUES_A_PAGE: u64 = 100;

/// The pages of a volume's issues read at most: a thousand issues, far more than a library holds
/// of one volume, while a list gone wrong can't cost more of the hour's requests than this.
const MOST_ISSUE_PAGES: u64 = 10;

/// Its envelope's `status_code` for a request that went well, a key it refused, and an object it
/// doesn't have.
const OK: i64 = 1;
const INVALID_API_KEY: i64 = 100;
const OBJECT_NOT_FOUND: i64 = 101;

const MOST_CANDIDATES: usize = 10;

/// Comic Vine's ten best volumes for the title `query`, those whose title matches it first.
pub async fn search(
    endpoint: &Endpoint,
    key: &ProviderKey,
    query: &str,
    caller: Caller,
) -> Result<Vec<Candidate>, MetadataError> {
    let request = [
        ("format", "json"),
        ("resources", "volume"),
        ("query", query),
        ("field_list", SEARCH_FIELDS),
        ("limit", "10"),
    ];
    let (status, body) = endpoint
        .get_json_with_key("/search/", &request, key.as_str(), caller)
        .await?;
    if status != StatusCode::OK {
        return Err(endpoint.unavailable(format_args!("it answered a search with {status}")));
    }
    let volumes: Vec<Volume> = results(endpoint, &body, "a search")?;
    let mut candidates: Vec<Candidate> = volumes
        .into_iter()
        .filter_map(|volume| volume.into_candidate(Description::Deck))
        .collect();
    candidates.sort_by_key(|candidate| std::cmp::Reverse(candidate.title_match(query)));
    candidates.truncate(MOST_CANDIDATES);
    Ok(candidates)
}

/// The volume `external_id`, with its description.
pub async fn fetch(
    endpoint: &Endpoint,
    key: &ProviderKey,
    external_id: &str,
    caller: Caller,
) -> Result<Candidate, MetadataError> {
    // Checked before anything is sent: it becomes part of the path.
    let id = volume_id(external_id).ok_or(MetadataError::InvalidExternalId)?;
    let request = [("format", "json"), ("field_list", VOLUME_FIELDS)];
    let (status, body) = endpoint
        .get_json_with_key(
            &format!("/volume/4050-{id}/"),
            &request,
            key.as_str(),
            caller,
        )
        .await?;
    match status {
        StatusCode::OK => {}
        StatusCode::NOT_FOUND => return Err(MetadataError::CandidateNotFound),
        other => {
            return Err(endpoint.unavailable(format_args!("it answered a volume with {other}")))
        }
    }
    let volume: Volume = results(endpoint, &body, "a volume")?;
    volume
        .into_candidate(Description::Whole)
        .filter(|candidate| candidate.external_id == id)
        .ok_or(MetadataError::CandidateNotFound)
}

/// An issue of a volume, its number a whole one, with its name and description where it has them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VolumeIssue {
    pub number: i64,
    pub name: Option<String>,
    pub description: Option<String>,
}

/// The issues of the volume `external_id` whose number is a whole one and that have a name or a
/// description, by number, each number once: of two, the first with a description. Read
/// `ISSUES_A_PAGE` at a time until all are read, at most `MOST_ISSUE_PAGES`.
pub async fn issues(
    endpoint: &Endpoint,
    key: &ProviderKey,
    external_id: &str,
    caller: Caller,
) -> Result<Vec<VolumeIssue>, MetadataError> {
    let id = volume_id(external_id).ok_or(MetadataError::InvalidExternalId)?;
    let filter = format!("volume:{id}");
    let limit = ISSUES_A_PAGE.to_string();
    let mut issues: Vec<VolumeIssue> = Vec::new();
    let mut offset: u64 = 0;
    for _ in 0..MOST_ISSUE_PAGES {
        let at = offset.to_string();
        let request = [
            ("format", "json"),
            ("filter", filter.as_str()),
            ("field_list", ISSUE_FIELDS),
            ("limit", limit.as_str()),
            ("offset", at.as_str()),
        ];
        let (status, body) = endpoint
            .get_json_with_key("/issues/", &request, key.as_str(), caller)
            .await?;
        if status != StatusCode::OK {
            return Err(
                endpoint.unavailable(format_args!("it answered an issue list with {status}"))
            );
        }
        let (page, total): (Vec<ListedIssue>, Option<u64>) =
            answered(endpoint, &body, "an issue list")?;
        let read = page.len() as u64;
        for issue in page.into_iter().filter_map(ListedIssue::into_issue) {
            match issues.iter_mut().find(|kept| kept.number == issue.number) {
                // Only a description describes a book; a name alone mustn't cost it that.
                Some(kept) if kept.description.is_none() && issue.description.is_some() => {
                    *kept = issue
                }
                Some(_) => {}
                None => issues.push(issue),
            }
        }
        offset += read;
        if read == 0 || total.is_some_and(|total| offset >= total) {
            break;
        }
    }
    issues.sort_by_key(|issue| issue.number);
    Ok(issues)
}

/// A volume's id as Comic Vine writes it after its `4050-`: digits.
pub(super) fn volume_id(external_id: &str) -> Option<&str> {
    (!external_id.is_empty() && external_id.len() <= 20)
        .then_some(external_id)
        .filter(|id| id.bytes().all(|byte| byte.is_ascii_digit()))
}

/// The `results` of Comic Vine's answer `body` to `what`. Its envelope tells how the request went,
/// also when the status was 200: a refused key answers `ProviderKeyRefused`, an object it doesn't
/// have `CandidateNotFound`, anything else but success — or an answer of another shape — the
/// provider's failure.
fn results<T: DeserializeOwned>(
    endpoint: &Endpoint,
    body: &[u8],
    what: &str,
) -> Result<T, MetadataError> {
    Ok(answered(endpoint, body, what)?.0)
}

/// As [`results`], with how many results the request has over all its pages, when it says.
fn answered<T: DeserializeOwned>(
    endpoint: &Endpoint,
    body: &[u8],
    what: &str,
) -> Result<(T, Option<u64>), MetadataError> {
    let unreadable = |err| {
        endpoint
            .unavailable::<MetadataError>(format_args!("its answer to {what} can't be read: {err}"))
    };
    let envelope: Envelope = serde_json::from_slice(body).map_err(unreadable)?;
    match envelope.status_code {
        Some(OK) => Ok((
            serde_json::from_value(envelope.results).map_err(unreadable)?,
            envelope.number_of_total_results,
        )),
        Some(INVALID_API_KEY) => {
            tracing::warn!("comicvine refused its key");
            Err(MetadataError::ProviderKeyRefused)
        }
        Some(OBJECT_NOT_FOUND) => Err(MetadataError::CandidateNotFound),
        code => Err(endpoint.unavailable(format_args!(
            "it answered {what} with the status {code:?}: {}",
            envelope.error.as_deref().unwrap_or("no text")
        ))),
    }
}

#[derive(Deserialize)]
struct Envelope {
    status_code: Option<i64>,
    error: Option<String>,
    #[serde(default)]
    results: Value,
    number_of_total_results: Option<u64>,
}

/// An issue as a volume's issue list answers it.
#[derive(Deserialize)]
struct ListedIssue {
    /// Text: "12", "1.5".
    issue_number: Option<String>,
    name: Option<String>,
    /// HTML.
    description: Option<String>,
    /// A short summary, as plain text.
    deck: Option<String>,
}

impl ListedIssue {
    /// The issue, its description up to its first heading, else its short summary; `None` when
    /// its number isn't whole, or it has neither a name nor a description.
    fn into_issue(self) -> Option<VolumeIssue> {
        let number = whole_number(self.issue_number.as_deref()?)?;
        let description = self
            .description
            .as_deref()
            .and_then(description_text)
            .or_else(|| self.deck.as_deref().and_then(plain_text));
        let name = self.name.and_then(trimmed);
        (name.is_some() || description.is_some()).then_some(VolumeIssue {
            number,
            name,
            description,
        })
    }
}

#[derive(Deserialize)]
struct Volume {
    id: Option<i64>,
    name: Option<String>,
    /// Its other names, one a line.
    aliases: Option<String>,
    /// A year, sent as text.
    start_year: Option<Value>,
    /// A short summary, as plain text.
    deck: Option<String>,
    /// HTML.
    description: Option<String>,
    image: Option<Image>,
    publisher: Option<Named>,
}

#[derive(Deserialize)]
struct Image {
    super_url: Option<String>,
}

#[derive(Deserialize)]
struct Named {
    name: Option<String>,
}

/// What a candidate is described by.
enum Description {
    /// The volume's short summary, else its publisher's name, so volumes of one name can be told
    /// apart: a search answers no more.
    Deck,
    /// Its description, else its short summary.
    Whole,
}

impl Volume {
    /// The volume as a candidate; `None` without an id or a name.
    fn into_candidate(self, description: Description) -> Option<Candidate> {
        let external_id = self.id.filter(|id| *id > 0)?.to_string();
        let title = trimmed(self.name?)?;
        let mut alternative_titles = Vec::new();
        for alias in self
            .aliases
            .iter()
            .flat_map(|aliases| aliases.lines())
            .filter_map(|alias| trimmed(alias.to_string()))
        {
            if alias != title {
                push_new(&mut alternative_titles, alias);
            }
        }
        let deck = self.deck.as_deref().and_then(plain_text);
        let description = match description {
            Description::Deck => deck.or_else(|| trimmed(self.publisher?.name?)),
            Description::Whole => self
                .description
                .as_deref()
                .and_then(description_text)
                .or(deck),
        };
        Some(Candidate {
            external_id,
            title,
            alternative_titles,
            start_year: self.start_year.as_ref().and_then(year),
            end_year: None,
            description,
            cover_url: self.image.and_then(|image| trimmed(image.super_url?)),
            authors: Vec::new(),
            tags: Vec::new(),
            score: None,
        })
    }
}

/// A volume's HTML description as plain text, up to its first heading: the sections after it
/// list collected editions, reading orders and links.
fn description_text(html: &str) -> Option<String> {
    let lower = html.to_ascii_lowercase();
    let heading = (1..=6)
        .filter_map(|level| lower.find(&format!("<h{level}")))
        .min()
        .unwrap_or(html.len());
    plain_text(&html[..heading])
}

/// The year a volume's `start_year` names: its first digits, as text or a number.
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

#[cfg(test)]
mod tests {
    use axum::{
        http::StatusCode as Status,
        response::{IntoResponse, Response},
    };
    use reqwest::Url;
    use rusqlite::Connection;

    use super::*;
    use crate::{
        metadata::{clear_with_provider, ClearedSeries, MetadataProvider, MetadataProviders},
        test_support::{test_provider_keys, ProviderStub},
    };
    use bookserver_core::{
        database_related_scripts::db_providers,
        test_support::{capture_logs_of, memory_connection},
    };

    /// Shaped after Comic Vine's API documentation, 2026-11-30 — not yet checked against a live
    /// answer: a volume called the search late on the page, one without a year, one without an id.
    const SEARCH_ANSWER: &str = r#"{"error":"OK","limit":10,"offset":0,"number_of_page_results":4,
      "number_of_total_results":4,"status_code":1,"results":[
      {"id":18166,"name":"Star Wars Saga","aliases":null,"start_year":"1998","deck":null,
       "image":{"super_url":"https://comicvine.gamespot.com/a/uploads/scale_large/1/2-swsaga.jpg"},
       "publisher":{"id":364,"name":"Dark Horse"},"resource_type":"volume"},
      {"id":7,"name":"Saga","start_year":null,"deck":"A <b>short</b> one.","image":null,"publisher":null,
       "resource_type":"volume"},
      {"name":"No id","resource_type":"volume"},
      {"id":49901,"name":"Saga ","aliases":"Saga (2012)\r\nSaga\n\nSaga Deluxe","start_year":"2012",
       "deck":null,"image":{"super_url":"https://comicvine.gamespot.com/a/uploads/scale_large/6/6-saga.jpg"},
       "publisher":{"id":513,"name":"Image"},"resource_type":"volume"}
    ],"version":"1.0"}"#;

    /// Shaped after Comic Vine's API documentation, 2026-11-30 — not yet checked against a live
    /// answer.
    const VOLUME_ANSWER: &str = r#"{"error":"OK","limit":1,"offset":0,"number_of_page_results":1,
      "number_of_total_results":1,"status_code":1,"results":{
      "id":49901,"name":"Saga","aliases":"Saga (2012)","start_year":"2012",
      "deck":"Space opera.",
      "description":"<p>An <em>epic</em> space opera &amp; fantasy.</p><p>By Brian K. Vaughan.</p><h2>Collected Editions</h2><ul><li>Volume 1</li></ul>",
      "image":{"super_url":"https://comicvine.gamespot.com/a/uploads/scale_large/6/6-saga.jpg"},
      "publisher":{"id":513,"name":"Image"}},"version":"1.0"}"#;

    fn json_answer(body: &str) -> Response {
        (
            Status::OK,
            [("content-type", "application/json")],
            body.to_string(),
        )
            .into_response()
    }

    /// Comic Vine's stand-in: a search answers `SEARCH_ANSWER`, Saga's volume `VOLUME_ANSWER`,
    /// and any other volume its envelope's not found.
    async fn comicvine() -> ProviderStub {
        ProviderStub::routing(|uri| match uri.split('?').next().unwrap_or(uri) {
            "/search/" => json_answer(SEARCH_ANSWER),
            "/volume/4050-49901/" => json_answer(VOLUME_ANSWER),
            _ => json_answer(r#"{"error":"Object Not Found","status_code":101,"results":[]}"#),
        })
        .await
    }

    fn parameter(uri: &str, name: &str) -> Option<String> {
        Url::parse(&format!("http://stub{uri}"))
            .unwrap()
            .query_pairs()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.into_owned())
    }

    /// A series in a comics library, cleared for Comic Vine, whose key is `cv-key`.
    fn cleared() -> ClearedSeries {
        let conn = memory_connection();
        store_key(&conn);
        conn.execute(
            "INSERT INTO library (library_name, library_type) VALUES ('Comics', 'comics')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO series (name, match_key) VALUES ('Saga', 'saga')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO library_elements (library_id, series_id) VALUES (1, 1)",
            [],
        )
        .unwrap();
        clear_with_provider(&conn, 1, Some(MetadataProvider::ComicVine)).unwrap()
    }

    fn store_key(conn: &Connection) {
        let sealed = test_provider_keys()
            .seal(
                MetadataProvider::ComicVine.as_str(),
                &ProviderKey::new("cv-key").unwrap(),
            )
            .unwrap();
        db_providers::keep_key(conn, MetadataProvider::ComicVine.as_str(), &sealed, 1).unwrap();
    }

    fn providers_at(stub: &ProviderStub) -> MetadataProviders {
        MetadataProviders::at(&stub.url, Duration::from_secs(5))
    }

    fn texts(texts: &[&str]) -> Vec<String> {
        texts.iter().map(|text| text.to_string()).collect()
    }

    #[tokio::test]
    async fn a_search_asks_for_volumes_and_only_the_fields_a_candidate_shows_with_the_key() {
        let stub = comicvine().await;

        providers_at(&stub)
            .search_online(&cleared(), "Saga & Co", Caller::Admin)
            .await
            .unwrap();

        let seen = stub.seen();
        assert_eq!(seen.len(), 1);
        assert!(seen[0].uri.starts_with("/search/?"), "{}", seen[0].uri);
        for (name, value) in [
            ("format", "json"),
            ("resources", "volume"),
            ("query", "Saga & Co"),
            ("field_list", SEARCH_FIELDS),
            ("limit", "10"),
            ("api_key", "cv-key"),
        ] {
            assert_eq!(
                parameter(&seen[0].uri, name).as_deref(),
                Some(value),
                "{name}"
            );
        }
        assert_eq!(seen[0].authorization, None);
    }

    #[tokio::test]
    async fn a_search_reads_each_volume_the_one_called_the_query_first() {
        let stub = comicvine().await;

        let found = providers_at(&stub)
            .search_online(&cleared(), "Saga", Caller::Admin)
            .await
            .unwrap();

        assert_eq!(
            found,
            [
                Candidate {
                    external_id: "7".to_string(),
                    title: "Saga".to_string(),
                    alternative_titles: vec![],
                    start_year: None,
                    end_year: None,
                    description: Some("A short one.".to_string()),
                    cover_url: None,
                    authors: vec![],
                    tags: vec![],
                    score: None,
                },
                Candidate {
                    external_id: "49901".to_string(),
                    title: "Saga".to_string(),
                    alternative_titles: texts(&["Saga (2012)", "Saga Deluxe"]),
                    start_year: Some(2012),
                    end_year: None,
                    description: Some("Image".to_string()),
                    cover_url: Some(
                        "https://comicvine.gamespot.com/a/uploads/scale_large/6/6-saga.jpg"
                            .to_string()
                    ),
                    authors: vec![],
                    tags: vec![],
                    score: None,
                },
                Candidate {
                    external_id: "18166".to_string(),
                    title: "Star Wars Saga".to_string(),
                    alternative_titles: vec![],
                    start_year: Some(1998),
                    end_year: None,
                    description: Some("Dark Horse".to_string()),
                    cover_url: Some(
                        "https://comicvine.gamespot.com/a/uploads/scale_large/1/2-swsaga.jpg"
                            .to_string()
                    ),
                    authors: vec![],
                    tags: vec![],
                    score: None,
                },
            ],
            "those called the query first, in Comic Vine's order; a volume without an id is left out"
        );
    }

    #[tokio::test]
    async fn a_volume_is_fetched_with_its_description_up_to_its_first_heading() {
        let stub = comicvine().await;

        let entry = providers_at(&stub)
            .fetch_online(&cleared(), "49901", Caller::Admin)
            .await
            .unwrap();

        assert_eq!(entry.title, "Saga");
        assert_eq!(entry.alternative_titles, texts(&["Saga (2012)"]));
        assert_eq!(entry.start_year, Some(2012));
        assert_eq!(
            entry.description.as_deref(),
            Some("An epic space opera & fantasy.\n\nBy Brian K. Vaughan.")
        );
        let uri = &stub.seen()[0].uri;
        assert!(uri.starts_with("/volume/4050-49901/?"), "{uri}");
        assert_eq!(parameter(uri, "field_list").as_deref(), Some(VOLUME_FIELDS));
        assert_eq!(parameter(uri, "api_key").as_deref(), Some("cv-key"));
    }

    #[tokio::test]
    async fn a_volume_without_a_description_has_its_short_summary() {
        let bare = VOLUME_ANSWER.replace(
            r#""description":"<p>An <em>epic</em> space opera &amp; fantasy.</p><p>By Brian K. Vaughan.</p><h2>Collected Editions</h2><ul><li>Volume 1</li></ul>","#,
            r#""description":"<h2>Collected Editions</h2>","#,
        );
        let stub = ProviderStub::answering(Status::OK, &[], bare).await;

        let entry = providers_at(&stub)
            .fetch_online(&cleared(), "49901", Caller::Admin)
            .await
            .unwrap();

        assert_eq!(entry.description.as_deref(), Some("Space opera."));
    }

    #[tokio::test]
    async fn an_id_not_in_comic_vines_form_is_refused_before_any_request_and_an_unknown_one_is_not_found(
    ) {
        let stub = comicvine().await;
        let providers = providers_at(&stub);
        let series = cleared();

        for refused in ["", "4050-49901", "49901/../1", "-1", "1.5", &"9".repeat(21)] {
            let result = providers
                .fetch_online(&series, refused, Caller::Admin)
                .await;
            assert!(
                matches!(result, Err(MetadataError::InvalidExternalId)),
                "{refused:?}"
            );
        }
        assert!(stub.seen().is_empty());

        for unknown in ["1", "2"] {
            let result = providers
                .fetch_online(&series, unknown, Caller::Admin)
                .await;
            assert!(matches!(result, Err(MetadataError::CandidateNotFound)));
        }
        let not_found = ProviderStub::answering(Status::NOT_FOUND, &[], "").await;
        let result = providers_at(&not_found)
            .fetch_online(&series, "1", Caller::Admin)
            .await;
        assert!(matches!(result, Err(MetadataError::CandidateNotFound)));
    }

    #[tokio::test]
    async fn a_refused_key_says_so_however_it_comes_and_the_log_never_names_it() {
        for (status, body) in [
            (
                Status::UNAUTHORIZED,
                r#"{"error":"Invalid API Key","status_code":100,"results":[]}"#,
            ),
            (
                Status::OK,
                r#"{"error":"Invalid API Key","status_code":100,"results":[]}"#,
            ),
        ] {
            let stub = ProviderStub::answering(status, &[], body).await;

            let (result, logs) = capture_logs_of(providers_at(&stub).search_online(
                &cleared(),
                "Saga",
                Caller::Admin,
            ))
            .await;

            assert!(
                matches!(result, Err(MetadataError::ProviderKeyRefused)),
                "{status}"
            );
            assert!(logs.contains("comicvine refused its key"), "{logs}");
            assert!(!logs.contains("cv-key"), "{logs}");
        }
    }

    #[tokio::test]
    async fn another_failure_is_the_providers_and_its_log_names_no_key() {
        for (status, body) in [
            (Status::INTERNAL_SERVER_ERROR, "down"),
            (Status::OK, "not json"),
            (
                Status::OK,
                r#"{"error":"Filter Error","status_code":104,"results":[]}"#,
            ),
            (Status::OK, r#"{"status_code":1,"results":"not a list"}"#),
        ] {
            let stub = ProviderStub::answering(status, &[], body).await;

            let (result, logs) = capture_logs_of(providers_at(&stub).search_online(
                &cleared(),
                "Saga",
                Caller::Admin,
            ))
            .await;

            assert!(
                matches!(result, Err(MetadataError::ProviderUnavailable)),
                "{status} {body}"
            );
            assert!(!logs.contains("cv-key"), "{logs}");
        }
    }

    /// Shaped after Comic Vine's API documentation for `/issues/`, 2026-12-12 — not yet checked
    /// against a live answer: three issues on the first of two pages.
    const ISSUES_PAGE_1: &str = r#"{"error":"OK","limit":100,"offset":0,"number_of_page_results":4,
      "number_of_total_results":6,"status_code":1,"results":[
      {"issue_number":"1","name":"Chapter One",
       "description":"<p>Marko and Alana <em>meet</em>.</p><h4>Collected in</h4><ul><li>Volume 1</li></ul>",
       "deck":"The first one."},
      {"issue_number":"2","name":null,"description":null,"deck":null},
      {"issue_number":"1.5","name":"Half","description":"<p>A half issue.</p>","deck":null},
      {"issue_number":"002","name":"Chapter Two","description":null,"deck":"A <b>short</b> summary."}
    ],"version":"1.0"}"#;

    const ISSUES_PAGE_2: &str = r#"{"error":"OK","limit":100,"offset":4,"number_of_page_results":2,
      "number_of_total_results":6,"status_code":1,"results":[
      {"issue_number":"2","name":"Chapter Two again","description":"<p>Prince Robot hunts.</p>","deck":null},
      {"issue_number":"12","name":"Chapter Twelve","description":"","deck":""}
    ],"version":"1.0"}"#;

    /// Comic Vine's stand-in for Saga's issues, its pages chosen by their `offset`.
    async fn saga_issues() -> ProviderStub {
        ProviderStub::routing(|uri| match parameter(uri, "offset").as_deref() {
            Some("0") => json_answer(ISSUES_PAGE_1),
            Some("4") => json_answer(ISSUES_PAGE_2),
            _ => json_answer(r#"{"error":"OK","status_code":1,"results":[]}"#),
        })
        .await
    }

    fn cv_key() -> ProviderKey {
        ProviderKey::new("cv-key").unwrap()
    }

    fn issue(number: i64, name: Option<&str>, description: Option<&str>) -> VolumeIssue {
        VolumeIssue {
            number,
            name: name.map(str::to_string),
            description: description.map(str::to_string),
        }
    }

    #[tokio::test]
    async fn a_volumes_issues_are_read_page_by_page_until_all_are_read_each_whole_number_once() {
        let stub = saga_issues().await;
        let providers = providers_at(&stub);

        let issues = issues(
            &providers.comicvine_issues,
            &cv_key(),
            "49901",
            Caller::BulkPass,
        )
        .await
        .unwrap();

        assert_eq!(
            issues,
            [
                issue(1, Some("Chapter One"), Some("Marko and Alana meet.")),
                issue(2, Some("Chapter Two"), Some("A short summary.")),
                issue(12, Some("Chapter Twelve"), None),
            ],
            "the first 2 with a description stays; 1.5 isn't whole; one with nothing is left out"
        );
        let seen = stub.seen();
        assert_eq!(seen.len(), 2, "the total read, no third page asked");
        for (request, offset) in seen.iter().zip(["0", "4"]) {
            assert!(request.uri.starts_with("/issues/?"), "{}", request.uri);
            for (name, value) in [
                ("format", "json"),
                ("filter", "volume:49901"),
                ("field_list", "issue_number,name,description,deck"),
                ("limit", "100"),
                ("offset", offset),
                ("api_key", "cv-key"),
            ] {
                assert_eq!(
                    parameter(&request.uri, name).as_deref(),
                    Some(value),
                    "{name}"
                );
            }
        }
    }

    #[tokio::test]
    async fn an_issue_takes_the_first_description_of_its_number_and_keeps_its_place_by_number() {
        let page = r#"{"status_code":1,"number_of_total_results":3,"results":[
          {"issue_number":"3","name":"Three","description":null,"deck":null},
          {"issue_number":"3","name":"Three again","description":"<p>Told.</p>","deck":null},
          {"issue_number":"3","name":"Three thrice","description":"<p>Told twice.</p>","deck":null}
        ]}"#;
        let stub = ProviderStub::answering(Status::OK, &[], page).await;
        let providers = providers_at(&stub);

        let issues = issues(
            &providers.comicvine_issues,
            &cv_key(),
            "1",
            Caller::BulkPass,
        )
        .await
        .unwrap();

        assert_eq!(issues, [issue(3, Some("Three again"), Some("Told."))]);
    }

    #[tokio::test]
    async fn an_issue_list_ends_at_an_empty_page_or_after_ten_pages() {
        let empty = r#"{"status_code":1,"results":[]}"#;
        let stub = ProviderStub::answering(Status::OK, &[], empty).await;
        let providers = providers_at(&stub);
        let found = issues(
            &providers.comicvine_issues,
            &cv_key(),
            "1",
            Caller::BulkPass,
        )
        .await
        .unwrap();
        assert!(found.is_empty());
        assert_eq!(stub.seen().len(), 1);

        let endless = r#"{"status_code":1,"results":[{"issue_number":"1","name":"One"}]}"#;
        let stub = ProviderStub::answering(Status::OK, &[], endless).await;
        let providers = providers_at(&stub);
        let found = issues(
            &providers.comicvine_issues,
            &cv_key(),
            "1",
            Caller::BulkPass,
        )
        .await
        .unwrap();
        assert_eq!(found, [issue(1, Some("One"), None)]);
        assert_eq!(stub.seen().len(), 10, "no total named: ten pages at most");
    }

    #[tokio::test]
    async fn an_issue_list_for_an_id_not_in_comic_vines_form_asks_nothing_and_a_refused_key_says_so(
    ) {
        let refused = r#"{"error":"Invalid API Key","status_code":100,"results":[]}"#;
        let stub = ProviderStub::answering(Status::OK, &[], refused).await;
        let providers = providers_at(&stub);

        for invalid in ["", "4050-49901", "1 OR 1", "-1"] {
            let result = issues(
                &providers.comicvine_issues,
                &cv_key(),
                invalid,
                Caller::BulkPass,
            )
            .await;
            assert!(
                matches!(result, Err(MetadataError::InvalidExternalId)),
                "{invalid:?}"
            );
        }
        assert!(stub.seen().is_empty());

        let result = issues(
            &providers.comicvine_issues,
            &cv_key(),
            "49901",
            Caller::BulkPass,
        )
        .await;
        assert!(matches!(result, Err(MetadataError::ProviderKeyRefused)));
    }

    #[test]
    fn a_description_ends_at_its_first_heading_of_any_level() {
        for (html, expected) in [
            ("<p>Story.</p><H3>Trades</H3><p>Vol 1</p>", Some("Story.")),
            ("<p>Story.</p><h2>A</h2><h1>B</h1>", Some("Story.")),
            ("<p>Story.</p>", Some("Story.")),
            ("<h2>Collected Editions</h2><p>Vol 1</p>", None),
        ] {
            assert_eq!(description_text(html).as_deref(), expected, "{html}");
        }
        let ruled = "<p>Story.</p><hr><p>More.</p>";
        assert_eq!(
            description_text(ruled),
            plain_text(ruled),
            "a rule is no heading"
        );
    }
}
