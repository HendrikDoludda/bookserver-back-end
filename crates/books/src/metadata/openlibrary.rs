//! Open Library (openlibrary.org): books, as works, through its JSON API, which takes no key. A
//! search answers a work's title, authors, first year, cover and subjects; its description is on
//! the work's own page.

use std::time::Duration;

use reqwest::StatusCode;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::Value;

use super::{
    answer::{items, push_new, trimmed},
    http::Endpoint,
    plain_text::markdown_text,
    Caller, Candidate,
};
use crate::book_errors::MetadataError;
use bookserver_core::scanner::scan::match_key;

pub const URL: &str = "https://openlibrary.org";

/// Where a candidate's cover address points. The server fetches none: each redirects to
/// archive.org, and the server follows no redirect.
pub const COVER_ORIGIN: &str = "https://covers.openlibrary.org";

/// Open Library's pace for a client that doesn't name a contact: one request a second.
pub const INTERVAL: Duration = Duration::from_secs(1);

/// Its pace once the User-Agent names a contact: three a second.
pub const INTERVAL_WITH_CONTACT: Duration = Duration::from_millis(334);

/// What a search answers of each work: only what a candidate shows.
const FIELDS: &str =
    "key,title,author_name,first_publish_year,cover_i,subject,ratings_average,ratings_count";

/// A work has dozens of subjects; past ten they crowd a book's tags.
const MOST_TAGS: usize = 10;

/// Below this, a few readers' stars make the score: a study guide rated once at 4 would read 80.
const MIN_RATINGS: i64 = 10;

/// Open Library's ten best works for the title `query`.
pub async fn search(
    endpoint: &Endpoint,
    query: &str,
    caller: Caller,
) -> Result<Vec<Candidate>, MetadataError> {
    let search = [("title", query), ("fields", FIELDS), ("limit", "10")];
    let (status, body) = endpoint.get_json("/search.json", &search, caller).await?;
    if status != StatusCode::OK {
        return Err(endpoint.unavailable(format_args!("it answered a search with {status}")));
    }
    let found: Found = read(endpoint, &body)?;
    Ok(found
        .docs
        .into_iter()
        .filter_map(Doc::into_candidate)
        .collect())
}

/// The work `external_id`: what a search answers of it, with its description and its own
/// subjects from its page.
pub async fn fetch(
    endpoint: &Endpoint,
    external_id: &str,
    caller: Caller,
) -> Result<Candidate, MetadataError> {
    // Checked before anything is sent: it becomes part of the page's path.
    let id = work_id(external_id).ok_or(MetadataError::InvalidExternalId)?;
    let key = format!("key:/works/{id}");
    let search = [("q", key.as_str()), ("fields", FIELDS), ("limit", "1")];
    let (status, body) = endpoint.get_json("/search.json", &search, caller).await?;
    if status != StatusCode::OK {
        return Err(endpoint.unavailable(format_args!("it answered a search with {status}")));
    }
    let found: Found = read(endpoint, &body)?;
    let mut candidate = found
        .docs
        .into_iter()
        .filter_map(Doc::into_candidate)
        .find(|candidate| candidate.external_id == id)
        .ok_or(MetadataError::CandidateNotFound)?;

    let (status, body) = endpoint
        .get_json(&format!("/works/{id}.json"), &[], caller)
        .await?;
    match status {
        StatusCode::OK => {}
        StatusCode::NOT_FOUND => return Err(MetadataError::CandidateNotFound),
        other => return Err(endpoint.unavailable(format_args!("it answered a work with {other}"))),
    }
    let work: Work = read(endpoint, &body)?;
    candidate.description = work.description.as_ref().and_then(description_text);
    if !work.subjects.is_empty() {
        candidate.tags = tags(work.subjects);
    }
    Ok(candidate)
}

/// What a search for a series' volumes answers of each work.
const VOLUME_FIELDS: &str = "key,title,author_name,language";

/// A series' volumes are found among this many works titled like it; past the first hundred,
/// Open Library's order has long left the series.
const MOST_VOLUMES: &str = "100";

/// A work a search for a series' volumes found: its id, its title and its authors.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TitledWork {
    pub id: String,
    pub title: String,
    pub authors: Vec<String>,
}

/// The English works Open Library finds for the title `name`, in its order: where a series'
/// volumes are looked for.
pub async fn volumes(
    endpoint: &Endpoint,
    name: &str,
    caller: Caller,
) -> Result<Vec<TitledWork>, MetadataError> {
    let search = [
        ("title", name),
        ("language", "eng"),
        ("fields", VOLUME_FIELDS),
        ("limit", MOST_VOLUMES),
    ];
    let (status, body) = endpoint.get_json("/search.json", &search, caller).await?;
    if status != StatusCode::OK {
        return Err(endpoint.unavailable(format_args!("it answered a search with {status}")));
    }
    let found: Found = read(endpoint, &body)?;
    Ok(found
        .docs
        .into_iter()
        .filter(|doc| doc.language.iter().any(|language| language == "eng"))
        .filter_map(|doc| {
            Some(TitledWork {
                id: work_id(doc.key?.strip_prefix("/works/")?)?.to_string(),
                title: trimmed(doc.title?)?,
                authors: doc.author_name.into_iter().filter_map(trimmed).collect(),
            })
        })
        .collect())
}

/// The description on the page of the work `external_id`; `None` when it has none, or there is no
/// such work.
pub async fn description(
    endpoint: &Endpoint,
    external_id: &str,
    caller: Caller,
) -> Result<Option<String>, MetadataError> {
    // Checked before anything is sent: it becomes part of the page's path.
    let id = work_id(external_id).ok_or(MetadataError::InvalidExternalId)?;
    let (status, body) = endpoint
        .get_json(&format!("/works/{id}.json"), &[], caller)
        .await?;
    match status {
        StatusCode::OK => {}
        StatusCode::NOT_FOUND => return Ok(None),
        other => return Err(endpoint.unavailable(format_args!("it answered a work with {other}"))),
    }
    let work: Work = read(endpoint, &body)?;
    Ok(work.description.as_ref().and_then(description_text))
}

/// The volume of the series `name` a work titled `title` is: the name, then a whole number —
/// after a comma, `Vol.`, `Vol`, `Volume` or `#`, if any — then nothing or a `:` subtitle. `None`
/// for any other title, compared as match keys.
pub fn volume_number(title: &str, name: &str) -> Option<i64> {
    let name = match_key(name.trim());
    if name.is_empty() {
        return None;
    }
    let title = match_key(title.trim());
    let rest = title.strip_prefix(&name)?;
    if !rest.starts_with([',', ' ']) {
        return None;
    }
    let rest = rest.strip_prefix(',').unwrap_or(rest).trim_start();
    // English omnibuses number their books past the original volumes ("Deluxe, Book 7" holds
    // volumes 13 and 14), and `Tome` is French, so neither counts as a volume.
    let rest = ["volume", "vol.", "vol", "#"]
        .into_iter()
        .find_map(|marker| rest.strip_prefix(marker))
        .unwrap_or(rest)
        .trim_start();
    let digits = rest
        .find(|character: char| !character.is_ascii_digit())
        .unwrap_or(rest.len());
    let number = rest[..digits].parse().ok()?;
    let after = rest[digits..].trim_start();
    (after.is_empty() || after.starts_with(':')).then_some(number)
}

/// A work's id as Open Library writes it: `OL`, digits, `W`.
pub(super) fn work_id(external_id: &str) -> Option<&str> {
    let digits = external_id.strip_prefix("OL")?.strip_suffix('W')?;
    (!digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit())).then_some(external_id)
}

/// An answer that isn't JSON of the expected shape is Open Library's failure.
fn read<T: DeserializeOwned>(endpoint: &Endpoint, body: &[u8]) -> Result<T, MetadataError> {
    serde_json::from_slice(body)
        .map_err(|err| endpoint.unavailable(format_args!("its answer can't be read: {err}")))
}

/// A work's description as plain text: Open Library sends a text, or an object with the text as
/// its `value`, either written in Markdown.
fn description_text(description: &Value) -> Option<String> {
    match description {
        Value::String(text) => markdown_text(text),
        Value::Object(typed) => typed
            .get("value")
            .and_then(Value::as_str)
            .and_then(markdown_text),
        _ => None,
    }
}

/// Up to `MOST_TAGS` of `subjects`, in their order: those without a comma or brackets, each once
/// whatever its case.
fn tags(subjects: Vec<String>) -> Vec<String> {
    let mut tags: Vec<String> = Vec::new();
    for subject in subjects.into_iter().filter_map(trimmed) {
        let known = tags
            .iter()
            .any(|tag| tag.to_lowercase() == subject.to_lowercase());
        if !known && !subject.contains([',', '(', ')', '[', ']']) {
            tags.push(subject);
        }
        if tags.len() == MOST_TAGS {
            break;
        }
    }
    tags
}

#[derive(Deserialize)]
struct Found {
    #[serde(default, deserialize_with = "items")]
    docs: Vec<Doc>,
}

#[derive(Deserialize)]
struct Doc {
    key: Option<String>,
    title: Option<String>,
    #[serde(default, deserialize_with = "items")]
    author_name: Vec<String>,
    first_publish_year: Option<i64>,
    cover_i: Option<i64>,
    #[serde(default, deserialize_with = "items")]
    subject: Vec<String>,
    ratings_average: Option<f64>,
    ratings_count: Option<i64>,
    #[serde(default, deserialize_with = "items")]
    language: Vec<String>,
}

#[derive(Deserialize)]
struct Work {
    description: Option<Value>,
    #[serde(default, deserialize_with = "items")]
    subjects: Vec<String>,
}

impl Doc {
    /// The work as a candidate; `None` without a work's key or a title.
    fn into_candidate(self) -> Option<Candidate> {
        let external_id = work_id(self.key?.strip_prefix("/works/")?)?.to_string();
        let title = trimmed(self.title?)?;
        let mut authors = Vec::new();
        for name in self.author_name.into_iter().filter_map(trimmed) {
            push_new(&mut authors, name);
        }
        Some(Candidate {
            external_id,
            title,
            alternative_titles: Vec::new(),
            start_year: self.first_publish_year,
            end_year: None,
            description: None,
            // A cover id of -1 marks one Open Library deleted.
            cover_url: self
                .cover_i
                .filter(|&id| id > 0)
                .map(|id| format!("{COVER_ORIGIN}/b/id/{id}-L.jpg")),
            authors,
            tags: tags(self.subject),
            score: score(self.ratings_average, self.ratings_count),
        })
    }
}

/// A star average of 1 to 5 as a score of 0 to 100, once at least `MIN_RATINGS` readers gave one.
fn score(average: Option<f64>, count: Option<i64>) -> Option<i64> {
    let average = average.filter(|_| count.is_some_and(|count| count >= MIN_RATINGS))?;
    let score = (average * 20.0).round();
    (0.0..=100.0).contains(&score).then_some(score as i64)
}

#[cfg(test)]
mod tests {
    use axum::{
        http::StatusCode as Status,
        response::{IntoResponse, Response},
    };

    use super::*;
    use crate::{
        metadata::{http::client, MetadataProvider},
        test_support::ProviderStub,
    };

    /// Trimmed from Open Library's answer to a search for "The Great Gatsby" on 2026-11-29.
    const SEARCH_ANSWER: &str = r#"{"numFound":304,"start":0,"docs":[
      {"key":"/works/OL468431W","title":"The Great Gatsby","author_name":["F. Scott Fitzgerald"],
       "first_publish_year":1920,"cover_i":10590366,
       "subject":["Married people, fiction","Fiction","Rich people","fiction","Long island (n.y.), fiction",
                  "Mistresses","Married women","Traffic accidents","First loves","Revenge",
                  "American Manuscripts","Wealth","Love","Upper class"]},
      {"key":"/works/OL4336529W","title":"The Great Gatsby","author_name":["Stephen Matterson",null],
       "first_publish_year":1990,"cover_i":-1,"subject":null},
      {"key":"/authors/OL27349A","title":"Not a work"},
      {"key":"/works/OL1W"},
      {"key":"/works/OL2627398W","title":"  The great Gatsby ","author_name":null}
    ]}"#;

    /// Trimmed from `/works/OL468431W.json` on 2026-11-29.
    const WORK_ANSWER: &str = r#"{"key":"/works/OL468431W","title":"The Great Gatsby",
      "authors":[{"author":{"key":"/authors/OL27349A"},"type":{"key":"/type/author_role"}}],
      "description":{"type":"/type/text","value":"Here is a novel, glamorous, ironical.\r\n\r\n\\--first edition jacket\r\n\r\n----------\r\nAlso contained in:\r\n\r\n- [The Fitzgerald Reader](https://openlibrary.org/works/OL468551W)"},
      "subjects":["Fiction","Long Island (N.Y.)","Jazz Age"],"covers":[10590366,-1]}"#;

    fn endpoint(stub: &ProviderStub) -> Endpoint {
        Endpoint::new(
            MetadataProvider::OpenLibrary.as_str(),
            &stub.url,
            client(Duration::from_secs(5)).unwrap(),
            Duration::ZERO,
        )
    }

    fn json(body: &str) -> Response {
        (
            Status::OK,
            [("content-type", "application/json")],
            body.to_string(),
        )
            .into_response()
    }

    /// Open Library's stand-in: a search by key answers the first of `SEARCH_ANSWER`'s works,
    /// any other search all of them, and a work's page `WORK_ANSWER`.
    async fn open_library() -> ProviderStub {
        ProviderStub::routing(|uri| {
            if uri.starts_with("/works/") {
                json(WORK_ANSWER)
            } else if uri.contains("q=key") {
                let answer: Value = serde_json::from_str(SEARCH_ANSWER).unwrap();
                json(&serde_json::json!({ "docs": [answer["docs"][0]] }).to_string())
            } else {
                json(SEARCH_ANSWER)
            }
        })
        .await
    }

    #[tokio::test]
    async fn a_search_reads_each_work_as_a_candidate() {
        let stub = open_library().await;

        let found = search(&endpoint(&stub), "The Great Gatsby", Caller::Admin)
            .await
            .unwrap();

        assert_eq!(
            found,
            [
                Candidate {
                    external_id: "OL468431W".to_string(),
                    title: "The Great Gatsby".to_string(),
                    alternative_titles: vec![],
                    start_year: Some(1920),
                    end_year: None,
                    description: None,
                    cover_url: Some(
                        "https://covers.openlibrary.org/b/id/10590366-L.jpg".to_string()
                    ),
                    authors: vec!["F. Scott Fitzgerald".to_string()],
                    tags: [
                        "Fiction",
                        "Rich people",
                        "Mistresses",
                        "Married women",
                        "Traffic accidents",
                        "First loves",
                        "Revenge",
                        "American Manuscripts",
                        "Wealth",
                        "Love"
                    ]
                    .map(str::to_string)
                    .to_vec(),
                    score: None,
                },
                Candidate {
                    external_id: "OL4336529W".to_string(),
                    title: "The Great Gatsby".to_string(),
                    alternative_titles: vec![],
                    start_year: Some(1990),
                    end_year: None,
                    description: None,
                    cover_url: None,
                    authors: vec!["Stephen Matterson".to_string()],
                    tags: vec![],
                    score: None,
                },
                Candidate {
                    external_id: "OL2627398W".to_string(),
                    title: "The great Gatsby".to_string(),
                    alternative_titles: vec![],
                    start_year: None,
                    end_year: None,
                    description: None,
                    cover_url: None,
                    authors: vec![],
                    tags: vec![],
                    score: None,
                },
            ],
            "an author's key and a work without a title are left out"
        );
    }

    #[tokio::test]
    async fn a_search_sends_the_title_only_as_one_value() {
        let stub = open_library().await;
        let query = "Gatsby & co?=#1 + 1 ギャツビー";

        search(&endpoint(&stub), query, Caller::Admin)
            .await
            .unwrap();

        let uri = &stub.seen()[0].uri;
        let url = reqwest::Url::parse(&format!("http://stub{uri}")).unwrap();
        assert_eq!(url.path(), "/search.json");
        let parameters: Vec<(String, String)> = url.query_pairs().into_owned().collect();
        assert_eq!(
            parameters,
            [
                ("title".to_string(), query.to_string()),
                ("fields".to_string(), FIELDS.to_string()),
                ("limit".to_string(), "10".to_string()),
            ]
        );
    }

    #[tokio::test]
    async fn an_entry_is_its_search_by_key_with_the_description_and_subjects_of_its_page() {
        let stub = open_library().await;

        let entry = fetch(&endpoint(&stub), "OL468431W", Caller::Admin)
            .await
            .unwrap();

        assert_eq!(entry.title, "The Great Gatsby");
        assert_eq!(entry.authors, ["F. Scott Fitzgerald"]);
        assert_eq!(entry.start_year, Some(1920));
        assert_eq!(
            entry.description.as_deref(),
            Some("Here is a novel, glamorous, ironical.\n\n--first edition jacket")
        );
        assert_eq!(
            entry.tags,
            ["Fiction", "Jazz Age"],
            "the page's own subjects"
        );
        let uris: Vec<String> = stub.seen().into_iter().map(|request| request.uri).collect();
        assert_eq!(
            uris,
            [
                "/search.json?q=key%3A%2Fworks%2FOL468431W&fields=key%2Ctitle%2Cauthor_name%2Cfirst_publish_year%2Ccover_i%2Csubject%2Cratings_average%2Cratings_count&limit=1",
                "/works/OL468431W.json",
            ]
        );
    }

    #[test]
    fn a_description_is_a_text_or_an_object_holding_one() {
        assert_eq!(
            description_text(&Value::String("A *plain* [one](https://x).".to_string())).as_deref(),
            Some("A plain one.")
        );
        assert_eq!(
            description_text(&serde_json::json!({"type": "/type/text", "value": "Typed."}))
                .as_deref(),
            Some("Typed.")
        );
        for none in [
            serde_json::json!(null),
            serde_json::json!(42),
            serde_json::json!({"type": "/type/text"}),
            serde_json::json!(""),
        ] {
            assert_eq!(description_text(&none), None, "{none}");
        }
    }

    #[tokio::test]
    async fn an_id_not_written_as_open_library_writes_a_work_s_is_refused_before_anything_is_sent()
    {
        let stub = open_library().await;

        for refused in [
            "OL1A",
            "123",
            "OL1W/../x",
            "OLW",
            "ol1w",
            "OL1W ",
            "",
            "OL١W",
        ] {
            assert!(
                matches!(
                    fetch(&endpoint(&stub), refused, Caller::Admin).await,
                    Err(MetadataError::InvalidExternalId)
                ),
                "{refused:?}"
            );
        }

        assert!(stub.seen().is_empty());
    }

    #[tokio::test]
    async fn a_work_open_library_has_not_is_not_found() {
        let nowhere = ProviderStub::routing(|uri| {
            if uri.starts_with("/works/") {
                (Status::NOT_FOUND, "{}").into_response()
            } else {
                json(r#"{"docs":[]}"#)
            }
        })
        .await;
        let gone_page = ProviderStub::routing(|uri| {
            if uri.starts_with("/works/") {
                (Status::NOT_FOUND, r#"{"error":"notfound"}"#).into_response()
            } else {
                json(SEARCH_ANSWER)
            }
        })
        .await;

        for stub in [&nowhere, &gone_page] {
            assert!(matches!(
                fetch(&endpoint(stub), "OL468431W", Caller::Admin).await,
                Err(MetadataError::CandidateNotFound)
            ));
        }
        assert_eq!(
            nowhere.seen().len(),
            1,
            "no page is asked for once the search finds none"
        );
    }

    #[tokio::test]
    async fn an_answer_that_fails_or_cannot_be_read_makes_open_library_unavailable() {
        for (status, body) in [
            (Status::INTERNAL_SERVER_ERROR, "{}"),
            (Status::OK, "<html>maintenance</html>"),
            (Status::OK, r#"{"docs": "none"}"#),
        ] {
            let stub = ProviderStub::answering(status, &[], body).await;
            assert!(
                matches!(
                    search(&endpoint(&stub), "Gatsby", Caller::Admin).await,
                    Err(MetadataError::ProviderUnavailable)
                ),
                "{status} {body}"
            );
        }
    }

    /// Shaped after Open Library's answer to an English search for the title "Vinland Saga" on
    /// 2026-12-11: a Spanish edition, a Norse saga, and works without a key, a title or English.
    const VOLUMES_ANSWER: &str = r#"{"numFound":35,"start":0,"docs":[
      {"key":"/works/OL1W","title":"Vinland Saga Vol. 4","author_name":["Makoto Yukimura"],"language":["spa"]},
      {"key":"/works/OL2W","title":" Vinland Saga, Vol. 4 ","author_name":["幸村誠 (Makoto Yukimura)",null,"  "],"language":["eng","jpn"]},
      {"key":"/works/OL3W","title":"The Vinland Sagas","author_name":["Keneva Kunz"],"language":["eng"]},
      {"key":"/works/OL4W","title":"Vinland Saga 1","language":["eng"]},
      {"key":"/works/OL5W","title":"Vinland Saga 2"},
      {"key":"/authors/OL6A","title":"Vinland Saga 3","language":["eng"]},
      {"key":"/works/OL7W","language":["eng"]}
    ]}"#;

    #[tokio::test]
    async fn a_series_volumes_are_looked_for_among_the_english_works_titled_like_it() {
        let stub = ProviderStub::answering(Status::OK, &[], VOLUMES_ANSWER).await;

        let found = volumes(&endpoint(&stub), "Vinland Saga", Caller::Admin)
            .await
            .unwrap();

        let work = |id: &str, title: &str, authors: &[&str]| TitledWork {
            id: id.to_string(),
            title: title.to_string(),
            authors: authors.iter().map(|author| author.to_string()).collect(),
        };
        assert_eq!(
            found,
            [
                work(
                    "OL2W",
                    "Vinland Saga, Vol. 4",
                    &["幸村誠 (Makoto Yukimura)"]
                ),
                work("OL3W", "The Vinland Sagas", &["Keneva Kunz"]),
                work("OL4W", "Vinland Saga 1", &[]),
            ],
            "in Open Library's order; none without English, a work's key or a title"
        );
        let uri = &stub.seen()[0].uri;
        let url = reqwest::Url::parse(&format!("http://stub{uri}")).unwrap();
        assert_eq!(url.path(), "/search.json");
        let parameters: Vec<(String, String)> = url.query_pairs().into_owned().collect();
        let expected = [
            ("title", "Vinland Saga"),
            ("language", "eng"),
            ("fields", "key,title,author_name,language"),
            ("limit", "100"),
        ]
        .map(|(name, value)| (name.to_string(), value.to_string()));
        assert_eq!(parameters, expected);
    }

    #[tokio::test]
    async fn a_volume_search_that_fails_or_cannot_be_read_makes_open_library_unavailable() {
        for (status, body) in [
            (Status::SERVICE_UNAVAILABLE, "{}"),
            (Status::OK, "<html>maintenance</html>"),
        ] {
            let stub = ProviderStub::answering(status, &[], body).await;
            assert!(
                matches!(
                    volumes(&endpoint(&stub), "Vinland Saga", Caller::Admin).await,
                    Err(MetadataError::ProviderUnavailable)
                ),
                "{status} {body}"
            );
        }
    }

    #[test]
    fn a_title_names_a_volume_only_as_the_series_name_and_a_whole_number() {
        let name = "Vinland Saga";
        for (title, expected) in [
            ("Vinland Saga 4", Some(4)),
            ("Vinland Saga, 4", Some(4)),
            ("Vinland Saga, Vol. 4", Some(4)),
            ("Vinland Saga, Vol. 4: The Lost Saga", Some(4)),
            ("vinland saga vol 04", Some(4)),
            ("VINLAND SAGA Volume 12", Some(12)),
            ("Vinland Saga #3 : Subtitle", Some(3)),
            ("Vinland Saga Vol.4", Some(4)),
            ("Vinland Saga", None),
            ("Vinland Saga Deluxe, Book 7", None),
            ("Vinland Saga, Book 7", None),
            ("Vinland Saga Tome 8", None),
            ("Vinland Saga Vol. 4.5", None),
            ("Vinland Saga Vol. 4 - The Lost Saga", None),
            ("Vinland Saga (Vol. 4)", None),
            ("Vinland Sagas 2", None),
            ("Vinland Saga2", None),
            ("The Vinland Saga 2", None),
            ("Vinland Saga Vol.", None),
            ("Vinland Saga 99999999999999999999", None),
        ] {
            assert_eq!(volume_number(title, name), expected, "{title:?}");
        }
        assert_eq!(volume_number("B.P.R.D. Volume 1", "B.P.R.D."), Some(1));
        assert_eq!(volume_number("Ärger 2", "ÄRGER"), Some(2));
        assert_eq!(volume_number("4", ""), None, "an empty name names nothing");
    }

    #[tokio::test]
    async fn a_volumes_description_is_its_works_page_and_none_when_it_has_none_or_is_gone() {
        let stub = ProviderStub::routing(|uri| match uri {
            "/works/OL468431W.json" => json(WORK_ANSWER),
            "/works/OL2W.json" => json(r#"{"key":"/works/OL2W","title":"Untold"}"#),
            "/works/OL3W.json" => (Status::NOT_FOUND, r#"{"error":"notfound"}"#).into_response(),
            _ => (Status::INTERNAL_SERVER_ERROR, "{}").into_response(),
        })
        .await;
        let endpoint = endpoint(&stub);

        let described = description(&endpoint, "OL468431W", Caller::Admin).await;
        assert!(described
            .unwrap()
            .is_some_and(|text| text.starts_with("Here is a novel, glamorous, ironical.")));
        let untold = description(&endpoint, "OL2W", Caller::Admin).await;
        assert_eq!(untold.unwrap(), None);
        let gone = description(&endpoint, "OL3W", Caller::Admin).await;
        assert_eq!(gone.unwrap(), None);
        let failed = description(&endpoint, "OL4W", Caller::Admin).await;
        assert!(matches!(failed, Err(MetadataError::ProviderUnavailable)));

        let asked = stub.seen().len();
        let refused = description(&endpoint, "OL4W/../OL5", Caller::Admin).await;
        assert!(matches!(refused, Err(MetadataError::InvalidExternalId)));
        assert_eq!(stub.seen().len(), asked, "nothing is sent for it");
    }

    #[test]
    fn tags_are_short_subjects_each_once_and_at_most_ten() {
        let subjects = |list: &[&str]| list.iter().map(|subject| subject.to_string()).collect();

        assert_eq!(
            tags(subjects(&[
                "Fiction",
                "fiction",
                " Revenge ",
                "Married people, fiction",
                "New York (N.Y.)",
                "Sea [voyages]",
                "",
                "Love"
            ])),
            ["Fiction", "Revenge", "Love"]
        );
        let many: Vec<String> = (1..=15).map(|number| format!("Subject {number}")).collect();
        assert_eq!(tags(many.clone()), many[..10]);
    }

    #[test]
    fn stars_are_a_score_of_0_to_100_from_ten_ratings_on() {
        for (average, count, expected) in [
            (Some(3.9924529), Some(265), Some(80)),
            (Some(4.0), Some(10), Some(80)),
            (Some(4.0), Some(9), None),
            (Some(4.0), Some(1), None),
            (Some(4.0), None, None),
            (None, Some(265), None),
            (Some(5.0), Some(10), Some(100)),
            (Some(1.0), Some(10), Some(20)),
            (Some(6.0), Some(10), None),
            (Some(-1.0), Some(10), None),
        ] {
            assert_eq!(
                score(average, count),
                expected,
                "{average:?} from {count:?}"
            );
        }
    }

    #[tokio::test]
    async fn a_search_answers_each_work_s_score() {
        let stub = ProviderStub::routing(|_| {
            json(
                r#"{"docs":[
                  {"key":"/works/OL468431W","title":"The Great Gatsby","ratings_average":3.9924529,"ratings_count":265},
                  {"key":"/works/OL4336529W","title":"The Great Gatsby","ratings_average":4.0,"ratings_count":1}
                ]}"#,
            )
        })
        .await;

        let found = search(&endpoint(&stub), "The Great Gatsby", Caller::Admin)
            .await
            .unwrap();

        let scores: Vec<Option<i64>> = found.iter().map(|candidate| candidate.score).collect();
        assert_eq!(scores, [Some(80), None]);
        assert!(stub.seen()[0]
            .uri
            .contains("ratings_average%2Cratings_count"));
    }
}
