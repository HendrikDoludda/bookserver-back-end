//! Metron (metron.cloud): comics, as series, through its REST API, which answers only with the
//! admin's own token. A search answers each series' display name, years, publisher and type; its
//! description, other names and genres are on the series' own page. Credits are its issues', so
//! a series has no authors, and no cover of its own.

use std::time::Duration;

use reqwest::StatusCode;
use serde::{de::DeserializeOwned, Deserialize, Serialize};

use super::{
    answer::{items, push_new, trimmed, whole_number},
    http::Endpoint,
    plain_text::plain_text,
    Caller, Candidate,
};
use crate::book_errors::MetadataError;
use bookserver_core::providers::keys::ProviderKey;

pub const URL: &str = "https://metron.cloud/api";

/// Metron allows a user 20 requests a minute: one every 3.5 s stays under that with room for the
/// network's delays.
pub const INTERVAL: Duration = Duration::from_millis(3_500);

const MOST_CANDIDATES: usize = 10;

/// The pages of a series' issue list read at most: hundreds of issues, far more than a library
/// holds of one series, while a list gone wrong can't cost more requests than this.
const MOST_ISSUE_PAGES: u32 = 10;

/// An issue of a series as its issue list names it, its number a whole one.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Issue {
    pub id: i64,
    pub number: i64,
}

/// What an issue's own page gives a book of its number: a name and a description.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct IssueDetails {
    pub name: Option<String>,
    pub description: Option<String>,
}

/// Metron's best series for the title `query`, of the first page its name search answers: those
/// whose title matches the query first, then in Metron's order.
pub async fn search(
    endpoint: &Endpoint,
    key: &ProviderKey,
    query: &str,
    caller: Caller,
) -> Result<Vec<Candidate>, MetadataError> {
    let (status, body) = endpoint
        .get_json_with_key("/series/", &[("name", query)], key.as_str(), caller)
        .await?;
    if status != StatusCode::OK {
        return Err(endpoint.unavailable(format_args!("it answered a search with {status}")));
    }
    let found: Found = read(endpoint, &body)?;
    let mut candidates: Vec<Candidate> = found
        .results
        .into_iter()
        .filter_map(Hit::into_candidate)
        .collect();
    // Its order is not by relevance, and the series called the query can come late on the page.
    candidates.sort_by_key(|candidate| std::cmp::Reverse(candidate.title_match(query)));
    candidates.truncate(MOST_CANDIDATES);
    Ok(candidates)
}

/// The series `external_id`, with its description, other names and genres.
pub async fn fetch(
    endpoint: &Endpoint,
    key: &ProviderKey,
    external_id: &str,
    caller: Caller,
) -> Result<Candidate, MetadataError> {
    // Checked before anything is sent: it becomes part of the path.
    let id = series_id(external_id).ok_or(MetadataError::InvalidExternalId)?;
    let (status, body) = endpoint
        .get_json_with_key(&format!("/series/{id}/"), &[], key.as_str(), caller)
        .await?;
    match status {
        StatusCode::OK => {}
        StatusCode::NOT_FOUND => return Err(MetadataError::CandidateNotFound),
        other => {
            return Err(endpoint.unavailable(format_args!("it answered a series with {other}")))
        }
    }
    let series: Series = read(endpoint, &body)?;
    series
        .into_candidate()
        .filter(|candidate| candidate.external_id == id)
        .ok_or(MetadataError::CandidateNotFound)
}

/// The issues of the series `external_id` whose number is a whole one, by number, each number
/// once: the first listed. Its list is read a page at a time while it says another follows, at most
/// `MOST_ISSUE_PAGES`.
pub async fn issues(
    endpoint: &Endpoint,
    key: &ProviderKey,
    external_id: &str,
    caller: Caller,
) -> Result<Vec<Issue>, MetadataError> {
    // Checked before anything is sent: it becomes part of the path.
    let id = series_id(external_id).ok_or(MetadataError::InvalidExternalId)?;
    let path = format!("/series/{id}/issue_list/");
    let mut issues: Vec<Issue> = Vec::new();
    for page in 1..=MOST_ISSUE_PAGES {
        let page = page.to_string();
        // Asked by number: the answer's `next` is an address, and the key goes only to one built here.
        let (status, body) = endpoint
            .get_json_with_key(&path, &[("page", &page)], key.as_str(), caller)
            .await?;
        match status {
            StatusCode::OK => {}
            StatusCode::NOT_FOUND => return Err(MetadataError::CandidateNotFound),
            other => {
                return Err(
                    endpoint.unavailable(format_args!("it answered an issue list with {other}"))
                )
            }
        }
        let listed: IssueList = read(endpoint, &body)?;
        for listed in listed.results {
            let id = listed.id.filter(|id| *id > 0);
            let number = listed.number.as_deref().and_then(whole_number);
            let (Some(id), Some(number)) = (id, number) else {
                continue;
            };
            if !issues.iter().any(|kept| kept.number == number) {
                issues.push(Issue { id, number });
            }
        }
        if listed.next.is_none() {
            break;
        }
    }
    issues.sort_by_key(|issue| issue.number);
    Ok(issues)
}

/// The issue `issue_id`'s name — its collection's title, else its stories' titles — and its
/// description as plain text.
pub async fn issue(
    endpoint: &Endpoint,
    key: &ProviderKey,
    issue_id: i64,
    caller: Caller,
) -> Result<IssueDetails, MetadataError> {
    if issue_id <= 0 {
        return Err(MetadataError::InvalidExternalId);
    }
    let (status, body) = endpoint
        .get_json_with_key(&format!("/issue/{issue_id}/"), &[], key.as_str(), caller)
        .await?;
    match status {
        StatusCode::OK => {}
        StatusCode::NOT_FOUND => return Err(MetadataError::CandidateNotFound),
        other => {
            return Err(endpoint.unavailable(format_args!("it answered an issue with {other}")))
        }
    }
    let page: IssuePage = read(endpoint, &body)?;
    Ok(page.into_details())
}

/// A series' id as Metron writes it: digits.
fn series_id(external_id: &str) -> Option<&str> {
    (!external_id.is_empty() && external_id.len() <= 20)
        .then_some(external_id)
        .filter(|id| id.bytes().all(|byte| byte.is_ascii_digit()))
}

/// An answer that isn't JSON of the expected shape is Metron's failure.
fn read<T: DeserializeOwned>(endpoint: &Endpoint, body: &[u8]) -> Result<T, MetadataError> {
    serde_json::from_slice(body)
        .map_err(|err| endpoint.unavailable(format_args!("its answer can't be read: {err}")))
}

#[derive(Deserialize)]
struct Found {
    #[serde(default, deserialize_with = "items")]
    results: Vec<Hit>,
}

/// A series as a search lists it.
#[derive(Deserialize)]
struct Hit {
    id: Option<i64>,
    /// Its name and the year it began: "Saga (2012)".
    series: Option<String>,
    year_began: Option<i64>,
    year_end: Option<i64>,
    publisher: Option<Named>,
    series_type: Option<Named>,
}

/// A series' own page.
#[derive(Deserialize)]
struct Series {
    id: Option<i64>,
    name: Option<String>,
    #[serde(default, deserialize_with = "items")]
    alt_names: Vec<String>,
    year_began: Option<i64>,
    year_end: Option<i64>,
    desc: Option<String>,
    #[serde(default, deserialize_with = "items")]
    genres: Vec<Named>,
}

#[derive(Deserialize)]
struct Named {
    name: Option<String>,
}

/// A page of a series' issue list.
#[derive(Deserialize)]
struct IssueList {
    #[serde(default, deserialize_with = "items")]
    results: Vec<ListedIssue>,
    /// The following page's address; `null` on the last.
    next: Option<String>,
}

/// An issue as the list names it: no description, only on its own page.
#[derive(Deserialize)]
struct ListedIssue {
    id: Option<i64>,
    /// Text: "12", "1.5", "½".
    number: Option<String>,
}

/// An issue's own page.
#[derive(Deserialize)]
struct IssuePage {
    /// A collected edition's title; empty for a single issue.
    title: Option<String>,
    /// Its stories' titles.
    #[serde(default, deserialize_with = "items")]
    name: Vec<String>,
    desc: Option<String>,
}

impl IssuePage {
    fn into_details(self) -> IssueDetails {
        let stories: Vec<String> = self.name.into_iter().filter_map(trimmed).collect();
        let name = self
            .title
            .and_then(trimmed)
            .or_else(|| (!stories.is_empty()).then(|| stories.join(" / ")));
        IssueDetails {
            name,
            description: self.desc.as_deref().and_then(plain_text),
        }
    }
}

impl Hit {
    /// The series as a candidate, its publisher and type as its description so series of one
    /// name can be told apart; `None` without an id or a name.
    fn into_candidate(self) -> Option<Candidate> {
        let external_id = self.id.filter(|id| *id > 0)?.to_string();
        let title = without_year(&self.series?, self.year_began)?;
        let about: Vec<String> = [self.publisher, self.series_type]
            .into_iter()
            .filter_map(|named| trimmed(named?.name?))
            .collect();
        Some(Candidate {
            external_id,
            title,
            alternative_titles: Vec::new(),
            start_year: self.year_began,
            end_year: self.year_end,
            description: (!about.is_empty()).then(|| about.join(" · ")),
            cover_url: None,
            authors: Vec::new(),
            tags: Vec::new(),
            score: None,
        })
    }
}

impl Series {
    /// The series as a candidate; `None` without an id or a name.
    fn into_candidate(self) -> Option<Candidate> {
        let external_id = self.id.filter(|id| *id > 0)?.to_string();
        let title = trimmed(self.name?)?;
        let mut alternative_titles = Vec::new();
        for other in self.alt_names.into_iter().filter_map(trimmed) {
            if other != title {
                push_new(&mut alternative_titles, other);
            }
        }
        let mut tags = Vec::new();
        for genre in self
            .genres
            .into_iter()
            .filter_map(|genre| trimmed(genre.name?))
        {
            push_new(&mut tags, genre);
        }
        Some(Candidate {
            external_id,
            title,
            alternative_titles,
            start_year: self.year_began,
            end_year: self.year_end,
            description: self.desc.as_deref().and_then(plain_text),
            cover_url: None,
            authors: Vec::new(),
            tags,
            score: None,
        })
    }
}

/// A search's display name without the year it ends in when that is the year the series began:
/// "Saga (2012)" is "Saga".
fn without_year(display: &str, year_began: Option<i64>) -> Option<String> {
    let name = year_began
        .and_then(|year| display.trim().strip_suffix(&format!("({year})")))
        .unwrap_or(display);
    trimmed(name.to_string())
}

#[cfg(test)]
mod tests {
    use axum::{
        http::StatusCode as Status,
        response::{IntoResponse, Response},
    };
    use rusqlite::{params, Connection};

    use super::*;
    use crate::{
        metadata::{clear_with_provider, ClearedSeries, MetadataProvider, MetadataProviders},
        test_support::{test_provider_keys, ProviderStub},
    };
    use bookserver_core::{
        database_related_scripts::db_providers, test_support::memory_connection,
    };

    /// Shaped after the series list in Mokkari's schemas (Metron's own client), 2026-11-30 — not
    /// yet checked against a live answer: a series named after the search late on the page, one
    /// whose display name ends in another year, and one without an id.
    const SEARCH_ANSWER: &str = r#"{"count":5,"next":null,"previous":null,"results":[
      {"id":2211,"series":"Avengers Saga (2021)","volume":1,"year_began":2021,"year_end":2021,"issue_count":1,
       "publisher":{"id":1,"name":"Marvel"},"series_type":{"id":11,"name":"One-Shot"},"modified":"2026-01-01T00:00:00Z"},
      {"id":3,"series":"Saga of the Swamp Thing (1982)","volume":2,"year_began":1982,"year_end":1996,"issue_count":171,
       "publisher":{"id":2,"name":"DC Comics"},"series_type":{"id":10,"name":"Ongoing Series"},"modified":"2026-01-01T00:00:00Z"},
      {"series":"No id (2000)","year_began":2000},
      {"id":4,"series":"Saga (1999)","volume":1,"year_began":2004,"publisher":null,"series_type":null},
      {"id":2020,"series":"Saga (2012)","volume":1,"year_began":2012,"year_end":null,"issue_count":72,
       "publisher":{"id":7,"name":"Image"},"series_type":{"id":10,"name":"Ongoing Series"},"modified":"2026-01-01T00:00:00Z"}
    ]}"#;

    /// Shaped after the series page in Mokkari's schemas, 2026-11-30 — not yet checked against a
    /// live answer.
    const ENTRY_ANSWER: &str = r#"{"id":2020,"name":"Saga","sort_name":"Saga","volume":1,
      "alt_names":["Saga: Compendium","Saga"],"language":"en",
      "series_type":{"id":10,"name":"Ongoing Series"},"status":"Ongoing","publisher":{"id":7,"name":"Image"},
      "imprint":null,"year_began":2012,"year_end":null,
      "desc":"An epic space opera about a family.<br>From the creators of Y: The Last Man &amp; Ex Machina.",
      "issue_count":72,"genres":[{"id":1,"name":"Science Fiction"},{"id":2,"name":"Fantasy"},{"id":3,"name":"Fantasy"}],
      "associated":[{"id":9,"series":"Saga (2025)"}],"cv_id":49901,"gcd_id":64425,
      "resource_url":"https://metron.cloud/series/saga-2012/","modified":"2026-01-01T00:00:00Z","attribution":[]}"#;

    fn json_answer(body: &str) -> Response {
        (
            Status::OK,
            [("content-type", "application/json")],
            body.to_string(),
        )
            .into_response()
    }

    /// Metron's stand-in: a search answers `SEARCH_ANSWER`, Saga's page `ENTRY_ANSWER`, and any
    /// other 404.
    async fn metron() -> ProviderStub {
        ProviderStub::routing(|uri| match uri.split('?').next().unwrap_or(uri) {
            "/series/" => json_answer(SEARCH_ANSWER),
            "/series/2020/" => json_answer(ENTRY_ANSWER),
            _ => (Status::NOT_FOUND, "").into_response(),
        })
        .await
    }

    /// A series in a comics library, cleared for Metron, whose key is `key`.
    fn cleared_with_key(key: &str) -> ClearedSeries {
        let conn = memory_connection();
        store_key(&conn, key);
        cleared_in(&conn)
    }

    fn store_key(conn: &Connection, key: &str) {
        let sealed = test_provider_keys()
            .seal(
                MetadataProvider::Metron.as_str(),
                &ProviderKey::new(key).unwrap(),
            )
            .unwrap();
        db_providers::keep_key(conn, MetadataProvider::Metron.as_str(), &sealed, 1).unwrap();
    }

    fn cleared_in(conn: &Connection) -> ClearedSeries {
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
            params![],
        )
        .unwrap();
        clear_with_provider(conn, 1, Some(MetadataProvider::Metron)).unwrap()
    }

    fn providers_at(stub: &ProviderStub) -> MetadataProviders {
        MetadataProviders::at(&stub.url, Duration::from_secs(5))
    }

    fn texts(texts: &[&str]) -> Vec<String> {
        texts.iter().map(|text| text.to_string()).collect()
    }

    fn found(id: &str, title: &str, years: (i64, Option<i64>), about: Option<&str>) -> Candidate {
        Candidate {
            external_id: id.to_string(),
            title: title.to_string(),
            alternative_titles: vec![],
            start_year: Some(years.0),
            end_year: years.1,
            description: about.map(str::to_string),
            cover_url: None,
            authors: vec![],
            tags: vec![],
            score: None,
        }
    }

    #[tokio::test]
    async fn a_search_sends_the_query_as_the_name_and_the_admins_key_as_a_bearer_token() {
        let stub = metron().await;

        providers_at(&stub)
            .search_online(&cleared_with_key("m-token"), "Saga & Co", Caller::Admin)
            .await
            .unwrap();

        let seen = stub.seen();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].uri, "/series/?name=Saga+%26+Co");
        assert_eq!(seen[0].authorization.as_deref(), Some("Bearer m-token"));
    }

    #[tokio::test]
    async fn a_search_puts_the_series_named_after_it_first_and_keeps_metrons_order_after() {
        let stub = metron().await;

        let candidates = providers_at(&stub)
            .search_online(&cleared_with_key("m-token"), "Saga", Caller::Admin)
            .await
            .unwrap();

        assert_eq!(
            candidates,
            [
                found("2020", "Saga", (2012, None), Some("Image · Ongoing Series")),
                found(
                    "2211",
                    "Avengers Saga",
                    (2021, Some(2021)),
                    Some("Marvel · One-Shot")
                ),
                found(
                    "3",
                    "Saga of the Swamp Thing",
                    (1982, Some(1996)),
                    Some("DC Comics · Ongoing Series")
                ),
                found("4", "Saga (1999)", (2004, None), None),
            ],
            "a year other than its start stays in the name; a series without an id is left out"
        );
    }

    #[tokio::test]
    async fn a_search_keeps_the_ten_best_of_a_long_page() {
        let hits: Vec<String> = (1..=14)
            .map(|id| {
                format!(r#"{{"id":{id},"series":"Saga Part {id} (2000)","year_began":2000}}"#)
            })
            .chain([r#"{"id":99,"series":"Saga (2012)","year_began":2012}"#.to_string()])
            .collect();
        let page = format!(r#"{{"count":15,"results":[{}]}}"#, hits.join(","));
        let stub = ProviderStub::answering(Status::OK, &[], page).await;

        let candidates = providers_at(&stub)
            .search_online(&cleared_with_key("m-token"), "Saga", Caller::Admin)
            .await
            .unwrap();

        assert_eq!(candidates.len(), 10);
        assert_eq!(candidates[0].external_id, "99");
        assert_eq!(candidates[1].external_id, "1");
    }

    #[tokio::test]
    async fn a_series_is_fetched_with_its_description_other_names_and_genres() {
        let stub = metron().await;

        let entry = providers_at(&stub)
            .fetch_online(&cleared_with_key("m-token"), "2020", Caller::Admin)
            .await
            .unwrap();

        assert_eq!(
            entry,
            Candidate {
                external_id: "2020".to_string(),
                title: "Saga".to_string(),
                alternative_titles: texts(&["Saga: Compendium"]),
                start_year: Some(2012),
                end_year: None,
                description: Some(
                    "An epic space opera about a family.\nFrom the creators of Y: The Last Man & Ex Machina."
                        .to_string()
                ),
                cover_url: None,
                authors: vec![],
                tags: texts(&["Science Fiction", "Fantasy"]),
                score: None,
            }
        );
        let seen = stub.seen();
        assert_eq!(seen[0].uri, "/series/2020/");
        assert_eq!(seen[0].authorization.as_deref(), Some("Bearer m-token"));
    }

    #[tokio::test]
    async fn an_id_not_in_metrons_form_is_refused_before_any_request_and_an_unknown_one_is_not_found(
    ) {
        let stub = metron().await;
        let providers = providers_at(&stub);
        let series = cleared_with_key("m-token");

        for refused in ["", "saga-2012", "20/../1", "-1", "1.5", &"9".repeat(21)] {
            let result = providers
                .fetch_online(&series, refused, Caller::Admin)
                .await;
            assert!(
                matches!(result, Err(MetadataError::InvalidExternalId)),
                "{refused:?}"
            );
        }
        assert!(stub.seen().is_empty());

        let unknown = providers.fetch_online(&series, "1", Caller::Admin).await;
        assert!(matches!(unknown, Err(MetadataError::CandidateNotFound)));
    }

    #[tokio::test]
    async fn a_refused_key_says_so_and_another_failure_is_the_providers() {
        for (status, body, refused) in [
            (Status::UNAUTHORIZED, "", true),
            (Status::FORBIDDEN, "", true),
            (Status::INTERNAL_SERVER_ERROR, "down", false),
            (Status::OK, "not json", false),
            (Status::OK, r#"{"results":"not a list"}"#, false),
        ] {
            let stub = ProviderStub::answering(status, &[], body).await;

            let result = providers_at(&stub)
                .search_online(&cleared_with_key("m-token"), "Saga", Caller::Admin)
                .await;

            match result {
                Err(MetadataError::ProviderKeyRefused) => assert!(refused, "{status}"),
                Err(MetadataError::ProviderUnavailable) => assert!(!refused, "{status} {body}"),
                other => panic!("{status} {body}: {:?}", other.map(|found| found.len())),
            }
        }
    }

    #[tokio::test]
    async fn a_key_that_no_longer_opens_asks_nothing_and_counts_as_missing() {
        let stub = metron().await;
        let conn = memory_connection();
        let sealed =
            bookserver_core::providers::keys::ProviderKeyCipher::from_signing_key(&[8; 32])
                .seal(
                    MetadataProvider::Metron.as_str(),
                    &ProviderKey::new("m-token").unwrap(),
                )
                .unwrap();
        db_providers::keep_key(&conn, MetadataProvider::Metron.as_str(), &sealed, 1).unwrap();
        let series = cleared_in(&conn);

        let result = providers_at(&stub)
            .search_online(&series, "Saga", Caller::Admin)
            .await;

        assert!(matches!(result, Err(MetadataError::ProviderKeyMissing)));
        assert!(stub.seen().is_empty());
    }

    /// Shaped after the issue list in Mokkari's schemas (`BaseIssue`), 2026-12-12 — not yet checked
    /// against a live answer. Its `next` names another host, which must never be asked.
    const ISSUE_LIST_PAGE_1: &str = r#"{"count":7,
      "next":"https://elsewhere.example/api/series/2020/issue_list/?page=2","previous":null,"results":[
      {"id":101,"series":{"name":"Saga","volume":1,"year_began":2012},"number":"1","issue":"Saga (2012) #1",
       "cover_date":"2012-03-01","store_date":"2012-03-14","image":null,"cover_hash":"","modified":"2026-01-01T00:00:00Z"},
      {"id":102,"number":"2","issue":"Saga (2012) #2"},
      {"id":150,"number":"1.5","issue":"Saga (2012) #1.5"},
      {"id":103,"number":"002","issue":"Saga (2012) #2 (second printing)"},
      null
    ]}"#;

    const ISSUE_LIST_PAGE_2: &str = r#"{"count":7,"next":null,
      "previous":"https://metron.cloud/api/series/2020/issue_list/?page=1","results":[
      {"id":112,"number":"12","issue":"Saga (2012) #12"},
      {"id":0,"number":"13"},
      {"number":"14"}
    ]}"#;

    /// Shaped after an issue's page in Mokkari's schemas (`Issue`), 2026-12-12 — not yet checked
    /// against a live answer.
    const ISSUE_PAGE: &str = r#"{"id":101,"publisher":{"id":7,"name":"Image"},
      "series":{"id":2020,"name":"Saga","volume":1,"year_began":2012},"number":"1","alt_number":"",
      "title":"","name":["Chapter One"],"cover_date":"2012-03-01","store_date":null,"price":"2.99",
      "page":44,"desc":"Marko and Alana <i>meet</i> on a world at war.","variants":[],"cv_id":1,
      "resource_url":"https://metron.cloud/issue/saga-2012-1/","modified":"2026-01-01T00:00:00Z"}"#;

    /// Metron's stand-in for Saga's issues: the two list pages, issue 101's page, and any other 404.
    async fn saga_issues() -> ProviderStub {
        ProviderStub::routing(|uri| match uri {
            "/series/2020/issue_list/?page=1" => json_answer(ISSUE_LIST_PAGE_1),
            "/series/2020/issue_list/?page=2" => json_answer(ISSUE_LIST_PAGE_2),
            "/issue/101/" => json_answer(ISSUE_PAGE),
            _ => (Status::NOT_FOUND, "").into_response(),
        })
        .await
    }

    fn token() -> ProviderKey {
        ProviderKey::new("m-token").unwrap()
    }

    fn uris(stub: &ProviderStub) -> Vec<String> {
        stub.seen().into_iter().map(|request| request.uri).collect()
    }

    #[tokio::test]
    async fn a_series_issues_are_read_page_by_page_by_number_each_whole_number_once() {
        let stub = saga_issues().await;
        let providers = providers_at(&stub);

        let issues = issues(&providers.metron, &token(), "2020", Caller::BulkPass)
            .await
            .unwrap();

        assert_eq!(
            issues,
            [
                Issue { id: 101, number: 1 },
                Issue { id: 102, number: 2 },
                Issue { id: 112, number: 12 },
            ],
            "1.5 isn't whole, the second 2 comes after the first, and one without an id is left out"
        );
        assert_eq!(
            uris(&stub),
            [
                "/series/2020/issue_list/?page=1",
                "/series/2020/issue_list/?page=2"
            ],
            "the next page asked by number, never at the address the answer names"
        );
        assert!(stub
            .seen()
            .iter()
            .all(|request| request.authorization.as_deref() == Some("Bearer m-token")));
    }

    #[tokio::test]
    async fn an_issue_list_that_never_ends_is_read_ten_pages_at_most() {
        let page = r#"{"next":"https://metron.cloud/api/more","results":[{"id":1,"number":"1"}]}"#;
        let stub = ProviderStub::answering(Status::OK, &[], page).await;
        let providers = providers_at(&stub);

        let issues = issues(&providers.metron, &token(), "2020", Caller::BulkPass)
            .await
            .unwrap();

        assert_eq!(issues, [Issue { id: 1, number: 1 }]);
        assert_eq!(stub.seen().len(), 10);
    }

    #[tokio::test]
    async fn an_issue_list_for_an_id_not_in_metrons_form_asks_nothing_and_a_refusal_says_so() {
        let stub = ProviderStub::answering(Status::UNAUTHORIZED, &[], "").await;
        let providers = providers_at(&stub);

        for refused in ["", "saga", "20/../1", "-1"] {
            let result = issues(&providers.metron, &token(), refused, Caller::BulkPass).await;
            assert!(
                matches!(result, Err(MetadataError::InvalidExternalId)),
                "{refused:?}"
            );
        }
        assert!(stub.seen().is_empty());

        let result = issues(&providers.metron, &token(), "2020", Caller::BulkPass).await;
        assert!(matches!(result, Err(MetadataError::ProviderKeyRefused)));
        let unknown = issues(
            &providers_at(&saga_issues().await).metron,
            &token(),
            "1",
            Caller::BulkPass,
        )
        .await;
        assert!(matches!(unknown, Err(MetadataError::CandidateNotFound)));
    }

    #[tokio::test]
    async fn an_issue_gives_its_story_title_and_its_description_as_plain_text() {
        let stub = saga_issues().await;
        let providers = providers_at(&stub);

        let details = issue(&providers.metron, &token(), 101, Caller::BulkPass)
            .await
            .unwrap();

        assert_eq!(
            details,
            IssueDetails {
                name: Some("Chapter One".to_string()),
                description: Some("Marko and Alana meet on a world at war.".to_string()),
            }
        );
        assert_eq!(uris(&stub), ["/issue/101/"]);
        let gone = issue(&providers.metron, &token(), 999, Caller::BulkPass).await;
        assert!(matches!(gone, Err(MetadataError::CandidateNotFound)));
        let refused = issue(&providers.metron, &token(), 0, Caller::BulkPass).await;
        assert!(matches!(refused, Err(MetadataError::InvalidExternalId)));
        assert_eq!(stub.seen().len(), 2, "id 0 is never asked");
    }

    #[test]
    fn an_issue_is_named_by_its_collections_title_else_by_its_stories() {
        for (page, name, description) in [
            (
                r#"{"title":"Volume One","name":["Chapter One","Chapter Two"],"desc":"Six issues."}"#,
                Some("Volume One"),
                Some("Six issues."),
            ),
            (
                r#"{"title":" ","name":["The Hollow Earth"," ","Part Two"],"desc":""}"#,
                Some("The Hollow Earth / Part Two"),
                None,
            ),
            (r#"{"title":null,"name":null,"desc":null}"#, None, None),
            (r#"{}"#, None, None),
        ] {
            let page: IssuePage = serde_json::from_str(page).unwrap();
            assert_eq!(
                page.into_details(),
                IssueDetails {
                    name: name.map(str::to_string),
                    description: description.map(str::to_string),
                }
            );
        }
    }

    #[test]
    fn a_display_name_loses_only_the_year_its_series_began() {
        for (display, year, expected) in [
            ("Saga (2012)", Some(2012), Some("Saga")),
            ("Saga (2012) ", Some(2012), Some("Saga")),
            ("Saga (1999)", Some(2012), Some("Saga (1999)")),
            ("Saga", Some(2012), Some("Saga")),
            ("Saga (2012)", None, Some("Saga (2012)")),
            (" (2012)", Some(2012), None),
            ("", Some(2012), None),
        ] {
            assert_eq!(
                without_year(display, year).as_deref(),
                expected,
                "{display:?} {year:?}"
            );
        }
    }
}
