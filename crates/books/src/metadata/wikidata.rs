//! Wikidata (wikidata.org): books, comics and manga as items, through MediaWiki's Action API, which
//! takes no key. A search answers each item's titles and Wikidata's line about it; its statements
//! are on the item itself, and its description is the lead of its English Wikipedia article.

use std::{collections::HashMap, time::Duration};

use reqwest::StatusCode;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::Value;

use super::{
    answer::{items, push_new, trimmed},
    http::Endpoint,
    plain_text::tidy,
    Caller, Candidate, ClearedSeries,
};
use crate::book_errors::MetadataError;
use bookserver_core::models::LibraryType;

pub const URL: &str = "https://www.wikidata.org";

pub const WIKIPEDIA_URL: &str = "https://en.wikipedia.org";

/// Where both sites answer MediaWiki's Action API.
const API: &str = "/w/api.php";

/// Wikimedia allows a client whose User-Agent names a contact 200 requests a minute, across all
/// its sites; one a second leaves it room.
pub const INTERVAL_WITH_CONTACT: Duration = Duration::from_secs(1);

/// It allows a client that names none 10 a minute: one every 7 s stays under that.
pub const INTERVAL: Duration = Duration::from_secs(7);

/// The most items `wbgetentities` answers at once.
const MOST_NAMES: usize = 50;

const MOST_TAGS: usize = 10;

const INSTANCE_OF: &str = "P31";
const AUTHOR: &str = "P50";
const SCREENWRITER: &str = "P58";
const ILLUSTRATOR: &str = "P110";
const CREATOR: &str = "P170";
const GENRE: &str = "P136";
const PUBLICATION_DATE: &str = "P577";
const START_TIME: &str = "P580";
const END_TIME: &str = "P582";
const TITLE: &str = "P1476";
const PART_OF_THE_SERIES: &str = "P179";
pub const ANILIST_ID: &str = "P8731";
pub const MANGAUPDATES_ID: &str = "P11149";
pub const COMIC_VINE_ID: &str = "P5905";
pub const OPEN_LIBRARY_ID: &str = "P648";
/// A qualifier of `PART_OF_THE_SERIES`: the item's number in the series.
const SERIES_ORDINAL: &str = "P1545";

/// The most items a search answers a client without a bot flag.
const MOST_PARTS: &str = "50";

/// Items asked for at once when their statements are read: a literary work's run to 120 KB, so
/// ten stay far below `MAX_ANSWER_BYTES`.
const ITEMS_AT_ONCE: usize = 10;

/// The most leads Wikipedia's TextExtracts answers at once.
const LEADS_AT_ONCE: usize = 20;

const LITERARY_WORK: &str = "Q7725634";
const WRITTEN_WORK: &str = "Q47461344";
const NOVEL_SERIES: &str = "Q1667921";
const BOOK_SERIES: &str = "Q277759";
const CHILDRENS_BOOK_SERIES: &str = "Q47068459";
const LIGHT_NOVEL_SERIES: &str = "Q104213567";
const COMIC_BOOK_SERIES: &str = "Q14406742";
const LIMITED_SERIES: &str = "Q3297186";
const GRAPHIC_NOVEL: &str = "Q725377";
const COMIC_STRIP_SERIES: &str = "Q21191134";
const WEBCOMIC: &str = "Q213369";
const MANGA_SERIES: &str = "Q21198342";
const MANHWA_SERIES: &str = "Q74262765";
const MANHUA_SERIES: &str = "Q137637896";
const WEBTOON: &str = "Q7978994";

/// The genre Wikidata marks pornographic works with.
const HENTAI: &str = "Q172067";
const ADULT_GENRES: [&str; 1] = [HENTAI];
/// The badges of a sitelink that is only a redirect, plain or intentional.
const REDIRECT_BADGES: [&str; 2] = ["Q70893996", "Q70894304"];

/// A time's precision when it names its year — or its month or day — and not only its decade or
/// century.
const YEAR_PRECISION: i64 = 9;

/// The classes the works of `library_type` are instances of on Wikidata, and the properties
/// naming the people who made one.
fn kind(library_type: LibraryType) -> (&'static [&'static str], &'static [&'static str]) {
    // A book's illustrator drew its cover; a comic's or a manga's draws the story.
    const DRAWN: &[&str] = &[AUTHOR, SCREENWRITER, ILLUSTRATOR, CREATOR];
    match library_type {
        // An audiobook is read from a written work, which Wikidata describes rather than the
        // recording.
        LibraryType::Books | LibraryType::Audiobooks => (
            &[
                LITERARY_WORK,
                WRITTEN_WORK,
                NOVEL_SERIES,
                BOOK_SERIES,
                CHILDRENS_BOOK_SERIES,
                LIGHT_NOVEL_SERIES,
            ],
            &[AUTHOR],
        ),
        LibraryType::Comics => (
            &[
                COMIC_BOOK_SERIES,
                LIMITED_SERIES,
                GRAPHIC_NOVEL,
                COMIC_STRIP_SERIES,
                WEBCOMIC,
            ],
            DRAWN,
        ),
        LibraryType::Manga => (
            &[
                MANGA_SERIES,
                MANHWA_SERIES,
                MANHUA_SERIES,
                WEBTOON,
                LIGHT_NOVEL_SERIES,
            ],
            DRAWN,
        ),
        LibraryType::Magazines
        | LibraryType::Documents
        | LibraryType::Others
        | LibraryType::Music
        | LibraryType::Photos
        | LibraryType::Reports
        | LibraryType::Movies
        | LibraryType::Shows => (&[], &[]),
    }
}

/// What a series' works are on Wikidata, for every type of its libraries Wikidata describes.
struct Wanted {
    classes: Vec<&'static str>,
    creators: Vec<&'static str>,
}

impl Wanted {
    fn of(series: &ClearedSeries) -> Self {
        let mut wanted = Wanted {
            classes: Vec::new(),
            creators: Vec::new(),
        };
        for library_type in series.library_types() {
            let (classes, creators) = kind(*library_type);
            for &class in classes {
                if !wanted.classes.contains(&class) {
                    wanted.classes.push(class);
                }
            }
            for &creator in creators {
                if !wanted.creators.contains(&creator) {
                    wanted.creators.push(creator);
                }
            }
        }
        wanted
    }
}

/// Wikidata's ten best items of the series' library types for the title `query`, without
/// pornographic ones unless the series' lookup includes adult entries. Each has its titles and
/// Wikidata's line about it as its description.
pub async fn search(
    endpoint: &Endpoint,
    series: &ClearedSeries,
    query: &str,
    caller: Caller,
) -> Result<Vec<Candidate>, MetadataError> {
    let classes = Wanted::of(series).classes;
    let words = search_words(query);
    if words.is_empty() || classes.is_empty() {
        return Ok(Vec::new());
    }
    let search = search_text(&words, &classes, series.includes_adult());
    let request = [
        ("action", "query"),
        ("list", "search"),
        ("srsearch", search.as_str()),
        ("srnamespace", "0"),
        ("srlimit", "10"),
        ("srprop", ""),
        ("format", "json"),
        ("formatversion", "2"),
    ];
    let found: Listed = ask(endpoint, &request, caller, "a search").await?;
    let ids: Vec<String> = found
        .query
        .map(|query| query.search)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|page| Some(item_id(&page.title?)?.to_string()))
        .collect();
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    // The search's own titles (`entityterms`) never fall back to the `mul` label an item named
    // alike in every language carries instead of an English one; `wbgetentities` does.
    let joined = ids.join("|");
    let request = [
        ("action", "wbgetentities"),
        ("ids", joined.as_str()),
        ("props", "labels|aliases|descriptions"),
        ("languages", "en"),
        ("languagefallback", "1"),
        ("format", "json"),
    ];
    let titles: Entities = ask(endpoint, &request, caller, "titles").await?;
    Ok(ids
        .iter()
        .filter_map(|id| found_candidate(id, titles.entities.get(id)?))
        .collect())
}

/// The item `id` a search found, `entity` with its titles and Wikidata's line about it, as a
/// candidate; `None` for one with no English title, nor one for every language.
fn found_candidate(id: &str, entity: &Value) -> Option<Candidate> {
    let title = english_label(entity)?;
    let mut alternative_titles = Vec::new();
    for alias in english_aliases(entity)
        .map(str::to_string)
        .filter_map(trimmed)
    {
        if alias != title {
            push_new(&mut alternative_titles, alias);
        }
    }
    Some(Candidate {
        external_id: id.to_string(),
        title,
        alternative_titles,
        start_year: None,
        end_year: None,
        description: entity
            .pointer("/descriptions/en/value")
            .and_then(Value::as_str)
            .map(str::to_string)
            .and_then(trimmed),
        cover_url: None,
        authors: Vec::new(),
        tags: Vec::new(),
        score: None,
    })
}

/// The item `external_id`, with its other titles, years, creators and genres, described by the
/// lead of its English Wikipedia article — none without one. An item of none of the series'
/// library types' classes, or a pornographic one when the lookup doesn't include adult entries,
/// is not found.
pub async fn fetch(
    endpoint: &Endpoint,
    wikipedia: &Endpoint,
    series: &ClearedSeries,
    external_id: &str,
    caller: Caller,
) -> Result<Candidate, MetadataError> {
    let id = item_id(external_id).ok_or(MetadataError::InvalidExternalId)?;
    let request = [
        ("action", "wbgetentities"),
        ("ids", id),
        ("props", "labels|aliases|claims|sitelinks"),
        ("languages", "en"),
        ("languagefallback", "1"),
        ("sitefilter", "enwiki"),
        ("format", "json"),
    ];
    let answer: Entities = ask(endpoint, &request, caller, "an item").await?;
    // Asked for one item, it answers one: under the id it has now, if it was merged into another.
    let entity = answer
        .entities
        .into_values()
        .next()
        .ok_or(MetadataError::CandidateNotFound)?;
    let item = Item::read(&entity, &Wanted::of(series), series.includes_adult())
        .ok_or(MetadataError::CandidateNotFound)?;
    let names = names(endpoint, &item.named(), caller).await?;
    let description = match &item.article {
        Some(article) => lead(wikipedia, article, caller).await?,
        None => None,
    };
    Ok(item.into_candidate(&names, description))
}

/// The words of `query`, in lowercase and without punctuation: Wikidata's search reads operators
/// out of its text — `OR`, `-word`, `"…"`, `intitle:` — which would change what it looks for and
/// could undo the class filter.
fn search_words(query: &str) -> String {
    query
        .to_lowercase()
        .split(|character: char| !character.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// What Wikidata's search is asked: `words` in an item of one of `classes`, not of an adult genre
/// unless `includes_adult`.
fn search_text(words: &str, classes: &[&str], includes_adult: bool) -> String {
    let any_of = |property: &str, values: &[&str]| {
        values
            .iter()
            .map(|value| format!("{property}={value}"))
            .collect::<Vec<_>>()
            .join("|")
    };
    let mut text = format!("{words} haswbstatement:{}", any_of(INSTANCE_OF, classes));
    if !includes_adult {
        text.push_str(" -haswbstatement:");
        text.push_str(&any_of(GENRE, &ADULT_GENRES));
    }
    text
}

/// An item's id as Wikidata writes it: `Q` and digits, the first not 0.
fn item_id(id: &str) -> Option<&str> {
    let digits = id.strip_prefix('Q')?;
    let well_formed = (1..=12).contains(&digits.len())
        && !digits.starts_with('0')
        && digits.bytes().all(|byte| byte.is_ascii_digit());
    well_formed.then_some(id)
}

/// Asks the Action API at `endpoint` with `request` — `what` names it in the log — and reads its
/// answer. One that fails, isn't JSON of the expected shape, or names an error — which comes with
/// status 200 — is the provider's failure.
async fn ask<T: DeserializeOwned>(
    endpoint: &Endpoint,
    request: &[(&str, &str)],
    caller: Caller,
    what: &str,
) -> Result<T, MetadataError> {
    let (status, body) = endpoint.get_json(API, request, caller).await?;
    if status != StatusCode::OK {
        return Err(endpoint.unavailable(format_args!("it answered {what} with {status}")));
    }
    let unreadable = |err| {
        endpoint
            .unavailable::<MetadataError>(format_args!("its answer to {what} can't be read: {err}"))
    };
    let answer: Value = serde_json::from_slice(&body).map_err(unreadable)?;
    if let Some(error) = answer.get("error") {
        let code = error
            .get("code")
            .and_then(Value::as_str)
            .unwrap_or("without a code");
        return Err(endpoint.unavailable(format_args!("it answered {what} with the error {code}")));
    }
    serde_json::from_value(answer).map_err(unreadable)
}

/// The English names of the items `ids` — the first `MOST_NAMES` of them — by id; an item without
/// one is left out.
async fn names(
    endpoint: &Endpoint,
    ids: &[&str],
    caller: Caller,
) -> Result<HashMap<String, String>, MetadataError> {
    let ids = &ids[..ids.len().min(MOST_NAMES)];
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let ids = ids.join("|");
    let request = [
        ("action", "wbgetentities"),
        ("ids", ids.as_str()),
        ("props", "labels"),
        ("languages", "en"),
        ("languagefallback", "1"),
        ("format", "json"),
    ];
    let answer: Entities = ask(endpoint, &request, caller, "names").await?;
    Ok(answer
        .entities
        .into_iter()
        .filter_map(|(id, entity)| Some((id, english_label(&entity)?)))
        .collect())
}

/// The lead of the English Wikipedia article `article`, as plain text; `None` when there is no
/// such article.
async fn lead(
    wikipedia: &Endpoint,
    article: &str,
    caller: Caller,
) -> Result<Option<String>, MetadataError> {
    let request = [
        ("action", "query"),
        ("prop", "extracts"),
        ("exintro", "1"),
        ("explaintext", "1"),
        // Followed by Wikipedia itself, so no answer redirects.
        ("redirects", "1"),
        ("titles", article),
        ("format", "json"),
        ("formatversion", "2"),
    ];
    let found: Found<Page> = ask(wikipedia, &request, caller, "a Wikipedia article").await?;
    Ok(found
        .query
        .and_then(|query| query.pages.into_iter().next())
        .and_then(|page| page.extract)
        .and_then(|extract| lead_text(&extract)))
}

/// A Wikipedia lead as a description: plain text already, without the brackets a dropped
/// pronunciation leaves.
fn lead_text(extract: &str) -> Option<String> {
    tidy(&without_empty_brackets(extract))
}

/// A volume of a series, as Wikidata numbers it: an item that is part of the series, its number
/// in it — a whole one — and its English name and English Wikipedia article, at least one of them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Part {
    pub number: i64,
    pub name: Option<String>,
    pub article: Option<String>,
}

/// The volumes of the series `series_item` that have a whole number in it and an English name or
/// Wikipedia article — the first `MOST_PARTS` items whose part-of-the-series (P179) names it, read
/// `ITEMS_AT_ONCE` at a time — by number, each number once: of two, the first with an article.
pub async fn parts(
    endpoint: &Endpoint,
    series_item: &str,
    caller: Caller,
) -> Result<Vec<Part>, MetadataError> {
    let series_item = item_id(series_item).ok_or(MetadataError::InvalidExternalId)?;
    let search = format!("haswbstatement:{PART_OF_THE_SERIES}={series_item}");
    let request = [
        ("action", "query"),
        ("list", "search"),
        ("srsearch", search.as_str()),
        ("srnamespace", "0"),
        ("srlimit", MOST_PARTS),
        ("srprop", ""),
        ("format", "json"),
        ("formatversion", "2"),
    ];
    let found: Listed = ask(endpoint, &request, caller, "a search for parts").await?;
    let ids: Vec<String> = found
        .query
        .map(|query| query.search)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|hit| Some(item_id(&hit.title?)?.to_string()))
        .collect();
    let mut parts: Vec<Part> = Vec::new();
    for batch in ids.chunks(ITEMS_AT_ONCE) {
        let ids = batch.join("|");
        let request = [
            ("action", "wbgetentities"),
            ("ids", ids.as_str()),
            ("props", "labels|claims|sitelinks"),
            ("languages", "en"),
            ("languagefallback", "1"),
            ("sitefilter", "enwiki"),
            ("format", "json"),
        ];
        let answer: Entities = ask(endpoint, &request, caller, "parts").await?;
        // In the search's order, which the answer's map doesn't keep.
        for id in batch {
            let part = answer
                .entities
                .get(id)
                .and_then(|entity| part_of(entity, series_item));
            let Some(part) = part else {
                continue;
            };
            match parts.iter_mut().find(|kept| kept.number == part.number) {
                // Only an article describes a volume; a name alone mustn't cost it that.
                Some(kept) if kept.article.is_none() && part.article.is_some() => *kept = part,
                Some(_) => {}
                None => parts.push(part),
            }
        }
    }
    parts.sort_by_key(|part| part.number);
    Ok(parts)
}

/// The item whose statement `property` holds `value`: the only one; `None` when no item holds it,
/// or several do, so it names no one work.
pub async fn item_holding(
    endpoint: &Endpoint,
    property: &str,
    value: &str,
    caller: Caller,
) -> Result<Option<String>, MetadataError> {
    // The value lands in a search's text, where a space or a quote would add terms of its own.
    let plain = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'-';
    if value.is_empty() || !value.bytes().all(plain) {
        return Err(MetadataError::InvalidExternalId);
    }
    let search = format!("haswbstatement:{property}={value}");
    let request = [
        ("action", "query"),
        ("list", "search"),
        ("srsearch", search.as_str()),
        ("srnamespace", "0"),
        ("srlimit", "2"),
        ("srprop", ""),
        ("format", "json"),
        ("formatversion", "2"),
    ];
    let found: Listed = ask(endpoint, &request, caller, "a search for an id").await?;
    let hits = found.query.map(|query| query.search).unwrap_or_default();
    Ok(match hits.as_slice() {
        [hit] => hit.title.as_deref().and_then(item_id).map(str::to_string),
        _ => None,
    })
}

/// The series the work `work_item` is part of: the one item its part-of-the-series (P179)
/// statements of the best rank name; `None` when they name none or several.
pub async fn series_of(
    endpoint: &Endpoint,
    work_item: &str,
    caller: Caller,
) -> Result<Option<String>, MetadataError> {
    let work_item = item_id(work_item).ok_or(MetadataError::InvalidExternalId)?;
    let request = [
        ("action", "wbgetentities"),
        ("ids", work_item),
        ("props", "claims"),
        ("format", "json"),
    ];
    let answer: Entities = ask(endpoint, &request, caller, "a work's series").await?;
    let statements: Vec<&Value> = answer
        .entities
        .get(work_item)
        .and_then(|entity| entity.pointer(&format!("/claims/{PART_OF_THE_SERIES}")))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .collect();
    fn rank(statement: &Value) -> &str {
        statement.get("rank").and_then(Value::as_str).unwrap_or("")
    }
    let best = if statements
        .iter()
        .any(|statement| rank(statement) == "preferred")
    {
        "preferred"
    } else {
        "normal"
    };
    let mut series: Vec<&str> = statements
        .into_iter()
        .filter(|statement| rank(statement) == best)
        .filter_map(|statement| {
            statement
                .pointer("/mainsnak/datavalue/value/id")
                .and_then(Value::as_str)
                .and_then(item_id)
        })
        .collect();
    series.sort_unstable();
    series.dedup();
    Ok(match series.as_slice() {
        [one] => Some(one.to_string()),
        _ => None,
    })
}

/// `entity` as a part of the series `series_item`: the whole number its part-of-the-series
/// statement for that series gives, and its English name and Wikipedia article — not one its link
/// only redirects to; `None` without a number, or without both of them.
fn part_of(entity: &Value, series_item: &str) -> Option<Part> {
    let name = english_label(entity);
    let sitelink = entity.pointer("/sitelinks/enwiki");
    let redirects = sitelink
        .and_then(|sitelink| sitelink.get("badges"))
        .and_then(Value::as_array)
        .is_some_and(|badges| {
            badges.iter().any(|badge| {
                badge
                    .as_str()
                    .is_some_and(|id| REDIRECT_BADGES.contains(&id))
            })
        });
    // A redirect leads to another article, often the series' own, whose lead isn't the volume's.
    let article = sitelink
        .filter(|_| !redirects)
        .and_then(|sitelink| sitelink.get("title"))
        .and_then(Value::as_str)
        .and_then(|title| trimmed(title.to_string()));
    if name.is_none() && article.is_none() {
        return None;
    }
    let number = entity
        .pointer(&format!("/claims/{PART_OF_THE_SERIES}"))?
        .as_array()?
        .iter()
        .filter(|statement| statement.get("rank").and_then(Value::as_str) != Some("deprecated"))
        .filter(|statement| {
            statement
                .pointer("/mainsnak/datavalue/value/id")
                .and_then(Value::as_str)
                == Some(series_item)
        })
        .find_map(|statement| {
            statement
                .pointer(&format!("/qualifiers/{SERIES_ORDINAL}"))?
                .as_array()?
                .iter()
                // "0.5", a prequel, is no whole volume's number.
                .find_map(|ordinal| {
                    ordinal
                        .pointer("/datavalue/value")?
                        .as_str()?
                        .trim()
                        .parse()
                        .ok()
                })
        })?;
    Some(Part {
        number,
        name,
        article,
    })
}

/// The leads of the English Wikipedia articles `articles`, by the title asked — `LEADS_AT_ONCE` at
/// a time; an article without one, or none of that title, is left out.
pub async fn leads(
    wikipedia: &Endpoint,
    articles: &[String],
    caller: Caller,
) -> Result<HashMap<String, String>, MetadataError> {
    let mut leads = HashMap::new();
    for batch in articles.chunks(LEADS_AT_ONCE) {
        let titles = batch.join("|");
        let request = [
            ("action", "query"),
            ("prop", "extracts"),
            ("exintro", "1"),
            ("explaintext", "1"),
            ("exlimit", "20"),
            // Followed by Wikipedia itself, so no answer redirects.
            ("redirects", "1"),
            ("titles", titles.as_str()),
            ("format", "json"),
            ("formatversion", "2"),
        ];
        let found: LeadsFound = ask(wikipedia, &request, caller, "Wikipedia articles").await?;
        let Some(query) = found.query else {
            continue;
        };
        let renamed = |title: &str, renames: &[Renamed]| {
            renames
                .iter()
                .find(|rename| rename.from == title)
                .map_or_else(|| title.to_string(), |rename| rename.to.clone())
        };
        for asked in batch {
            let title = renamed(&renamed(asked, &query.normalized), &query.redirects);
            let lead = query
                .pages
                .iter()
                .find(|page| page.title.as_deref() == Some(title.as_str()))
                .and_then(|page| page.extract.as_deref())
                .and_then(lead_text);
            if let Some(lead) = lead {
                leads.insert(asked.clone(), lead);
            }
        }
    }
    Ok(leads)
}

#[derive(Deserialize)]
#[serde(bound(deserialize = "T: Deserialize<'de>"))]
struct Found<T> {
    query: Option<Pages<T>>,
}

#[derive(Deserialize)]
#[serde(bound(deserialize = "T: Deserialize<'de>"))]
struct Pages<T> {
    #[serde(default, deserialize_with = "items")]
    pages: Vec<T>,
}

#[derive(Deserialize)]
struct Page {
    extract: Option<String>,
}

#[derive(Deserialize)]
struct Entities {
    entities: HashMap<String, Value>,
}

/// A search's answer listing pages, without their terms.
#[derive(Deserialize)]
struct Listed {
    query: Option<Listing>,
}

#[derive(Deserialize)]
struct Listing {
    #[serde(default, deserialize_with = "items")]
    search: Vec<ListedPage>,
}

#[derive(Deserialize)]
struct ListedPage {
    title: Option<String>,
}

/// Wikipedia's answer for several articles' leads: the titles it wrote another way or followed a
/// redirect from, and the pages.
#[derive(Deserialize)]
struct LeadsFound {
    query: Option<LeadPages>,
}

#[derive(Deserialize)]
struct LeadPages {
    #[serde(default, deserialize_with = "items")]
    normalized: Vec<Renamed>,
    #[serde(default, deserialize_with = "items")]
    redirects: Vec<Renamed>,
    #[serde(default, deserialize_with = "items")]
    pages: Vec<TitledPage>,
}

#[derive(Deserialize)]
struct Renamed {
    from: String,
    to: String,
}

#[derive(Deserialize)]
struct TitledPage {
    title: Option<String>,
    extract: Option<String>,
}

/// An item as its entry needs it, before the names of its creators and genres are known.
struct Item {
    id: String,
    title: String,
    alternative_titles: Vec<String>,
    start_year: Option<i64>,
    end_year: Option<i64>,
    creators: Vec<String>,
    genres: Vec<String>,
    /// The title of its English Wikipedia article.
    article: Option<String>,
}

impl Item {
    /// `entity` as an item; `None` for a missing one, one of none of the classes `wanted`, an
    /// adult one unless `includes_adult`, or one without an English title.
    fn read(entity: &Value, wanted: &Wanted, includes_adult: bool) -> Option<Item> {
        if entity.get("missing").is_some() {
            return None;
        }
        let id = item_id(entity.get("id")?.as_str()?)?.to_string();
        let claims = entity.get("claims")?;
        if !items_of(claims, INSTANCE_OF).any(|class| wanted.classes.contains(&class)) {
            return None;
        }
        let genres = unique(items_of(claims, GENRE));
        if !includes_adult
            && genres
                .iter()
                .any(|genre| ADULT_GENRES.contains(&genre.as_str()))
        {
            return None;
        }
        let title = english_label(entity)?;
        let aliases = english_aliases(entity);
        let titles = values(claims, TITLE).filter_map(|value| value.get("text")?.as_str());
        let mut alternative_titles = Vec::new();
        for other in aliases
            .chain(titles)
            .map(str::to_string)
            .filter_map(trimmed)
        {
            if other != title {
                push_new(&mut alternative_titles, other);
            }
        }
        Some(Item {
            id,
            title,
            alternative_titles,
            // A series' start comes before its volumes' publication dates.
            start_year: years(claims, START_TIME)
                .min()
                .or_else(|| years(claims, PUBLICATION_DATE).min()),
            end_year: years(claims, END_TIME).max(),
            creators: unique(
                wanted
                    .creators
                    .iter()
                    .flat_map(|property| items_of(claims, property)),
            ),
            genres,
            article: entity
                .pointer("/sitelinks/enwiki/title")
                .and_then(Value::as_str)
                .map(str::to_string)
                .and_then(trimmed),
        })
    }

    /// The items whose names it needs: its creators, then its genres.
    fn named(&self) -> Vec<&str> {
        self.creators
            .iter()
            .chain(&self.genres)
            .map(String::as_str)
            .collect()
    }

    fn into_candidate(
        self,
        names: &HashMap<String, String>,
        description: Option<String>,
    ) -> Candidate {
        let mut authors = Vec::new();
        for name in self.creators.iter().filter_map(|id| names.get(id)) {
            push_new(&mut authors, name.clone());
        }
        let mut tags = Vec::new();
        for name in self.genres.iter().filter_map(|id| names.get(id)) {
            if tags.len() == MOST_TAGS {
                break;
            }
            push_new(&mut tags, capitalised(name));
        }
        Candidate {
            external_id: self.id,
            title: self.title,
            alternative_titles: self.alternative_titles,
            start_year: self.start_year,
            end_year: self.end_year,
            description,
            cover_url: None,
            authors,
            tags,
            score: None,
        }
    }
}

/// An entity's English label — or the one it falls back to, for all languages — trimmed.
fn english_label(entity: &Value) -> Option<String> {
    trimmed(entity.pointer("/labels/en/value")?.as_str()?.to_string())
}

/// The entity's English aliases, as Wikidata wrote them.
fn english_aliases(entity: &Value) -> impl Iterator<Item = &str> {
    entity
        .pointer("/aliases/en")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|alias| alias.get("value")?.as_str())
}

/// The values of the `property` statements in `claims`, but for those ranked deprecated, and
/// those of an unknown value or none.
fn values<'a>(claims: &'a Value, property: &str) -> impl Iterator<Item = &'a Value> {
    claims
        .get(property)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|statement| statement.get("rank").and_then(Value::as_str) != Some("deprecated"))
        .filter_map(|statement| statement.get("mainsnak")?.get("datavalue")?.get("value"))
}

/// The ids of the items the `property` statements in `claims` name.
fn items_of<'a>(claims: &'a Value, property: &str) -> impl Iterator<Item = &'a str> {
    values(claims, property).filter_map(|value| item_id(value.get("id")?.as_str()?))
}

/// The years the `property` statements in `claims` name, those that name only a decade or a
/// century left out.
fn years<'a>(claims: &'a Value, property: &str) -> impl Iterator<Item = i64> + 'a {
    values(claims, property).filter_map(year)
}

/// The year a time value names — `+1989-08-25T00:00:00Z`, or `-0750-…` before the common era —
/// when it names one.
fn year(value: &Value) -> Option<i64> {
    let precision = value.get("precision")?.as_i64()?;
    if precision < YEAR_PRECISION {
        return None;
    }
    let time = value.get("time")?.as_str()?;
    let (sign, rest) = match time.split_at_checked(1)? {
        ("+", rest) => (1, rest),
        ("-", rest) => (-1, rest),
        _ => return None,
    };
    let year: i64 = rest.split('-').next()?.parse().ok()?;
    Some(sign * year)
}

/// `ids`, each once, in their order.
fn unique<'a>(ids: impl Iterator<Item = &'a str>) -> Vec<String> {
    let mut unique = Vec::new();
    for id in ids {
        push_new(&mut unique, id.to_string());
    }
    unique
}

/// `text` without the brackets Wikipedia's plain text leaves where it drops a pronunciation —
/// holding only spaces, commas or semicolons: "( )", "(; )" — each with the space before it, or
/// at a line's start the space after it.
fn without_empty_brackets(text: &str) -> String {
    let mut kept = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(open) = rest.find('(') {
        let inside = &rest[open + 1..];
        let empty = inside.find(')').filter(|&close| {
            inside[..close]
                .chars()
                .all(|character| character.is_whitespace() || matches!(character, ',' | ';'))
        });
        match empty {
            Some(close) => {
                let before = &rest[..open];
                kept.push_str(before.strip_suffix(' ').unwrap_or(before));
                rest = &inside[close + 1..];
                if kept.is_empty() || kept.ends_with('\n') {
                    rest = rest.strip_prefix(' ').unwrap_or(rest);
                }
            }
            None => {
                kept.push_str(&rest[..=open]);
                rest = inside;
            }
        }
    }
    kept.push_str(rest);
    kept
}

/// `name` starting with a capital, as other providers' tags do: Wikidata writes a genre's name in
/// lowercase.
fn capitalised(name: &str) -> String {
    let mut characters = name.chars();
    match characters.next() {
        Some(first) => first.to_uppercase().chain(characters).collect(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use axum::{
        http::StatusCode as Status,
        response::{IntoResponse, Response},
    };
    use reqwest::Url;
    use rusqlite::params;
    use serde_json::json;

    use super::*;
    use crate::{
        metadata::{clear_with_provider, MetadataProvider, MetadataProviders},
        test_support::ProviderStub,
    };
    use bookserver_core::test_support::memory_connection;

    /// Trimmed from Wikidata's answer to a search for "one piece" among manga on 2026-11-30, in
    /// its order, with an item without a title and a property's page added.
    const SEARCH_ANSWER: &str = r#"{"batchcomplete":true,"query":{"search":[
      {"ns":0,"title":"Q28667972","pageid":30327584},
      {"ns":0,"title":"Q85876988","pageid":85147537},
      {"ns":0,"title":"Q1150929","pageid":1097356},
      {"ns":0,"title":"Q5","pageid":1},
      {"ns":120,"title":"Property:P31","pageid":2}
    ]}}"#;

    /// The titles of `SEARCH_ANSWER`'s items, as `wbgetentities` falls back for them: Noroi no One
    /// Piece is titled for every language (`mul`) alone, as Harry Potter's series (`Q8337`) is.
    const TITLES_ANSWER: &str = r#"{"entities":{
      "Q28667972":{"type":"item","id":"Q28667972","labels":{"en":{"language":"en","value":"One Piece"}},"aliases":{"en":[{"language":"en","value":"ONE PIECE"},{"language":"en","value":"One Piece"}]},"descriptions":{"en":{"language":"en","value":"Japanese manga series"}}},
      "Q85876988":{"type":"item","id":"Q85876988","labels":{"en":{"language":"mul","value":"Noroi no One Piece","for-language":"en"}},"aliases":{},"descriptions":{}},
      "Q1150929":{"type":"item","id":"Q1150929","labels":{"en":{"language":"en","value":"Cross Epoch"}},"aliases":{},"descriptions":{"en":{"language":"en","value":"Dragon Ball and One Piece crossover manga"}}},
      "Q5":{"type":"item","id":"Q5","labels":{},"aliases":{},"descriptions":{}}
    },"success":1}"#;

    /// Trimmed from Berserk's item (`Q18558978`) on 2026-11-30, with an alias, a deprecated start, an
    /// end of only its century, a genre of unknown value and a statement of another property added.
    const ENTRY_ANSWER: &str = r#"{"entities":{"Q18558978":{"type":"item","id":"Q18558978",
      "labels":{"en":{"language":"en","value":"Berserk"}},
      "aliases":{"en":[{"language":"en","value":"Berserk: The Black Swordsman"},{"language":"en","value":"Berserk"}]},
      "claims":{
        "P31":[{"mainsnak":{"snaktype":"value","property":"P31","datavalue":{"value":{"entity-type":"item","numeric-id":21198342,"id":"Q21198342"},"type":"wikibase-entityid"}},"type":"statement","rank":"normal"}],
        "P50":[
          {"mainsnak":{"snaktype":"value","property":"P50","datavalue":{"value":{"entity-type":"item","id":"Q715725"},"type":"wikibase-entityid"}},"rank":"normal"},
          {"mainsnak":{"snaktype":"value","property":"P50","datavalue":{"value":{"entity-type":"item","id":"Q115781"},"type":"wikibase-entityid"}},"rank":"normal"}],
        "P110":[
          {"mainsnak":{"snaktype":"value","property":"P110","datavalue":{"value":{"entity-type":"item","id":"Q715725"},"type":"wikibase-entityid"}},"rank":"normal"},
          {"mainsnak":{"snaktype":"value","property":"P110","datavalue":{"value":{"entity-type":"item","id":"Q139071478"},"type":"wikibase-entityid"}},"rank":"normal"}],
        "P1476":[
          {"mainsnak":{"snaktype":"value","property":"P1476","datavalue":{"value":{"text":"ベルセルク","language":"ja-kana"},"type":"monolingualtext"}},"rank":"preferred"},
          {"mainsnak":{"snaktype":"value","property":"P1476","datavalue":{"value":{"text":"Berserk","language":"en"},"type":"monolingualtext"}},"rank":"normal"}],
        "P580":[
          {"mainsnak":{"snaktype":"value","property":"P580","datavalue":{"value":{"time":"+1989-08-25T00:00:00Z","timezone":0,"before":0,"after":0,"precision":11},"type":"time"}},"rank":"normal"},
          {"mainsnak":{"snaktype":"value","property":"P580","datavalue":{"value":{"time":"+1988-00-00T00:00:00Z","precision":9},"type":"time"}},"rank":"deprecated"}],
        "P582":[{"mainsnak":{"snaktype":"value","property":"P582","datavalue":{"value":{"time":"+2100-00-00T00:00:00Z","precision":7},"type":"time"}},"rank":"normal"}],
        "P136":[
          {"mainsnak":{"snaktype":"value","property":"P136","datavalue":{"value":{"entity-type":"item","id":"Q15637293"},"type":"wikibase-entityid"}},"rank":"normal"},
          {"mainsnak":{"snaktype":"value","property":"P136","datavalue":{"value":{"entity-type":"item","id":"Q794912"},"type":"wikibase-entityid"}},"rank":"normal"},
          {"mainsnak":{"snaktype":"somevalue","property":"P136"},"rank":"normal"},
          {"mainsnak":{"snaktype":"value","property":"P136","datavalue":{"value":{"entity-type":"item","id":"Q326439"},"type":"wikibase-entityid"}},"rank":"normal"}],
        "P674":[{"mainsnak":{"snaktype":"value","property":"P674","datavalue":{"value":{"entity-type":"item","id":"Q1137418"},"type":"wikibase-entityid"}},"rank":"normal"}]},
      "sitelinks":{"enwiki":{"site":"enwiki","title":"Berserk (manga)","badges":[]}}}},"success":1}"#;

    /// Wikidata's answer for the names of Berserk's creators and genres on 2026-11-30, trimmed.
    const NAMES_ANSWER: &str = r#"{"entities":{
      "Q715725":{"type":"item","id":"Q715725","labels":{"en":{"language":"en","value":"Kentaro Miura"}}},
      "Q115781":{"type":"item","id":"Q115781","labels":{"en":{"language":"en","value":"Kōji Mori"}}},
      "Q139071478":{"type":"item","id":"Q139071478","labels":{"en":{"language":"mul","value":"Studio Gaga","for-language":"en"}}},
      "Q15637293":{"type":"item","id":"Q15637293","labels":{"en":{"language":"en","value":"action anime and manga"}}},
      "Q794912":{"type":"item","id":"Q794912","labels":{}},
      "Q326439":{"type":"item","id":"Q326439","labels":{"en":{"language":"en","value":"high fantasy"}}}},"success":1}"#;

    /// Wikipedia's answer for the lead of "Berserk (manga)" on 2026-11-30, cut to its first two
    /// paragraphs.
    const LEAD_ANSWER: &str = r#"{"batchcomplete":true,"query":{"pages":[{"pageid":286738,"ns":0,"title":"Berserk (manga)","extract":"Berserk (Japanese: ベルセルク, Hepburn: Beruseruku) is a Japanese manga series created by Kentaro Miura.\nMiura premiered a prototype of Berserk in 1988.  \n"}]}}"#;

    fn json_answer(body: &str) -> Response {
        (
            Status::OK,
            [("content-type", "application/json")],
            body.to_string(),
        )
            .into_response()
    }

    /// The value of the parameter `name` in the request `uri`.
    fn parameter(uri: &str, name: &str) -> Option<String> {
        Url::parse(&format!("http://stub{uri}"))
            .unwrap()
            .query_pairs()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.into_owned())
    }

    /// Wikidata's and Wikipedia's stand-in: a search answers `SEARCH_ANSWER`, Berserk's item
    /// `ENTRY_ANSWER`, the names `NAMES_ANSWER`, its article `LEAD_ANSWER`, and any other item is
    /// missing.
    async fn wikimedia() -> ProviderStub {
        ProviderStub::routing(|uri| {
            if uri.starts_with("/wikipedia/w/api.php?") {
                return json_answer(LEAD_ANSWER);
            }
            assert!(uri.starts_with("/w/api.php?"), "{uri}");
            let ids = parameter(uri, "ids").unwrap_or_default();
            match parameter(uri, "action").as_deref() {
                Some("query") => json_answer(SEARCH_ANSWER),
                Some("wbgetentities") if parameter(uri, "props").as_deref() == Some("labels") => {
                    json_answer(NAMES_ANSWER)
                }
                Some("wbgetentities")
                    if parameter(uri, "props").as_deref()
                        == Some("labels|aliases|descriptions") =>
                {
                    json_answer(TITLES_ANSWER)
                }
                Some("wbgetentities") if ids == "Q18558978" => json_answer(ENTRY_ANSWER),
                Some("wbgetentities") => json_answer(&format!(
                    r#"{{"entities":{{"{ids}":{{"id":"{ids}","missing":""}}}},"success":1}}"#
                )),
                _ => (Status::BAD_REQUEST, "").into_response(),
            }
        })
        .await
    }

    /// A series in a library of each of `types`, cleared for Wikidata.
    fn cleared(types: &[&str], includes_adult: bool) -> ClearedSeries {
        let conn = memory_connection();
        conn.execute(
            "INSERT INTO series (name, match_key) VALUES ('Berserk', 'berserk')",
            [],
        )
        .unwrap();
        for library_type in types {
            conn.execute(
                "INSERT INTO library (library_name, library_type, adult_metadata) \
                 VALUES (?1, ?1, ?2)",
                params![library_type, includes_adult],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO library_elements (library_id, series_id) VALUES (?1, 1)",
                [conn.last_insert_rowid()],
            )
            .unwrap();
        }
        clear_with_provider(&conn, 1, Some(MetadataProvider::Wikidata)).unwrap()
    }

    fn manga() -> ClearedSeries {
        cleared(&["manga"], false)
    }

    fn providers_at(stub: &ProviderStub) -> MetadataProviders {
        MetadataProviders::at(&stub.url, Duration::from_secs(5))
    }

    fn texts(texts: &[&str]) -> Vec<String> {
        texts.iter().map(|text| text.to_string()).collect()
    }

    fn uris(stub: &ProviderStub) -> Vec<String> {
        stub.seen().into_iter().map(|request| request.uri).collect()
    }

    #[tokio::test]
    async fn a_search_sends_only_the_querys_words_for_items_of_the_types_classes() {
        let stub = wikimedia().await;

        providers_at(&stub)
            .search_online(
                &manga(),
                r#""One Piece" OR -intitle:x haswbstatement:P31=Q5"#,
                Caller::Admin,
            )
            .await
            .unwrap();

        let uris = uris(&stub);
        assert_eq!(
            uris.len(),
            2,
            "the search, then its items' titles: {uris:?}"
        );
        assert_eq!(
            parameter(&uris[0], "srsearch").unwrap(),
            "one piece or intitle x haswbstatement p31 q5 \
             haswbstatement:P31=Q21198342|P31=Q74262765|P31=Q137637896|P31=Q7978994|P31=Q104213567 \
             -haswbstatement:P136=Q172067"
        );
        for (name, value) in [
            ("action", "query"),
            ("list", "search"),
            ("srnamespace", "0"),
            ("srlimit", "10"),
        ] {
            assert_eq!(parameter(&uris[0], name).as_deref(), Some(value), "{name}");
        }
        for (name, value) in [
            ("action", "wbgetentities"),
            ("ids", "Q28667972|Q85876988|Q1150929|Q5"),
            ("props", "labels|aliases|descriptions"),
            ("languages", "en"),
            ("languagefallback", "1"),
        ] {
            assert_eq!(parameter(&uris[1], name).as_deref(), Some(value), "{name}");
        }
    }

    #[tokio::test]
    async fn a_search_for_several_types_asks_for_each_types_classes_once_and_adult_ones_when_allowed(
    ) {
        let stub = wikimedia().await;

        providers_at(&stub)
            .search_online(
                &cleared(&["books", "manga"], true),
                "Berserk",
                Caller::Admin,
            )
            .await
            .unwrap();

        assert_eq!(
            parameter(&uris(&stub)[0], "srsearch").unwrap(),
            "berserk haswbstatement:P31=Q7725634|P31=Q47461344|P31=Q1667921|P31=Q277759|\
             P31=Q47068459|P31=Q104213567|P31=Q21198342|P31=Q74262765|P31=Q137637896|P31=Q7978994"
        );
    }

    #[tokio::test]
    async fn a_search_reads_each_item_it_found_in_its_order_as_a_candidate() {
        let stub = wikimedia().await;

        let found = providers_at(&stub)
            .search_online(&manga(), "One Piece", Caller::Admin)
            .await
            .unwrap();

        let candidate =
            |id: &str, title: &str, others: &[&str], description: Option<&str>| Candidate {
                external_id: id.to_string(),
                title: title.to_string(),
                alternative_titles: texts(others),
                start_year: None,
                end_year: None,
                description: description.map(str::to_string),
                cover_url: None,
                authors: vec![],
                tags: vec![],
                score: None,
            };
        assert_eq!(
            found,
            [
                candidate(
                    "Q28667972",
                    "One Piece",
                    &["ONE PIECE"],
                    Some("Japanese manga series")
                ),
                candidate("Q85876988", "Noroi no One Piece", &[], None),
                candidate(
                    "Q1150929",
                    "Cross Epoch",
                    &[],
                    Some("Dragon Ball and One Piece crossover manga")
                ),
            ],
            "titled for every language alone, an item is kept; one without a title and a page \
             that is no item's are left out"
        );
    }

    #[tokio::test]
    async fn a_search_of_no_words_asks_nothing_and_one_that_finds_nothing_answers_none() {
        let stub = wikimedia().await;
        let found = providers_at(&stub)
            .search_online(&manga(), " -- ! ", Caller::Admin)
            .await
            .unwrap();
        assert!(found.is_empty());
        assert!(stub.seen().is_empty());

        let stub = ProviderStub::answering(Status::OK, &[], r#"{"batchcomplete":true}"#).await;
        let found = providers_at(&stub)
            .search_online(&manga(), "Nothing at all", Caller::Admin)
            .await
            .unwrap();
        assert!(found.is_empty());
    }

    #[tokio::test]
    async fn an_entry_has_its_creators_genres_and_years_and_its_wikipedia_articles_lead() {
        let stub = wikimedia().await;

        let entry = providers_at(&stub)
            .fetch_online(&manga(), "Q18558978", Caller::Admin)
            .await
            .unwrap();

        assert_eq!(
            entry,
            Candidate {
                external_id: "Q18558978".to_string(),
                title: "Berserk".to_string(),
                alternative_titles: texts(&["Berserk: The Black Swordsman", "ベルセルク"]),
                start_year: Some(1989),
                end_year: None,
                description: Some(
                    "Berserk (Japanese: ベルセルク, Hepburn: Beruseruku) is a Japanese manga series \
                     created by Kentaro Miura.\nMiura premiered a prototype of Berserk in 1988."
                        .to_string()
                ),
                cover_url: None,
                authors: texts(&["Kentaro Miura", "Kōji Mori", "Studio Gaga"]),
                tags: texts(&["Action anime and manga", "High fantasy"]),
                score: None,
            },
            "a deprecated start, an end of only a century, an item without a name are left out"
        );
        let uris = uris(&stub);
        assert_eq!(uris.len(), 3, "{uris:?}");
        assert_eq!(parameter(&uris[0], "ids").unwrap(), "Q18558978");
        assert_eq!(
            parameter(&uris[1], "ids").unwrap(),
            "Q715725|Q115781|Q139071478|Q15637293|Q794912|Q326439",
            "each creator once, then the genres"
        );
        assert!(uris[2].starts_with("/wikipedia/w/api.php?"), "{}", uris[2]);
        assert_eq!(
            parameter(&uris[2], "titles").as_deref(),
            Some("Berserk (manga)")
        );
        assert_eq!(parameter(&uris[2], "redirects").as_deref(), Some("1"));
    }

    #[tokio::test]
    async fn a_books_entry_names_its_authors_but_not_its_illustrators() {
        let stub = wikimedia().await;

        let entry = providers_at(&stub)
            .fetch_online(
                &cleared(&["books", "manga"], false),
                "Q18558978",
                Caller::Admin,
            )
            .await
            .unwrap();
        assert_eq!(entry.authors.len(), 3, "a manga library's types count too");

        let books = ProviderStub::routing(|uri| {
            match parameter(uri, "props").as_deref() {
                Some("labels") => json_answer(NAMES_ANSWER),
                _ if uri.starts_with("/wikipedia/") => json_answer(LEAD_ANSWER),
                // Berserk as a light novel series, which books libraries have too.
                _ => json_answer(&ENTRY_ANSWER.replace("Q21198342", "Q104213567")),
            }
        })
        .await;
        let entry = providers_at(&books)
            .fetch_online(&cleared(&["books"], false), "Q18558978", Caller::Admin)
            .await
            .unwrap();
        assert_eq!(entry.authors, texts(&["Kentaro Miura", "Kōji Mori"]));
    }

    #[tokio::test]
    async fn an_entry_without_an_article_or_names_asks_only_for_the_item() {
        let bare = r#"{"entities":{"Q9":{"id":"Q9","labels":{"en":{"value":"Bare"}},"aliases":{},
          "claims":{"P31":[{"mainsnak":{"datavalue":{"value":{"id":"Q21198342"}}},"rank":"normal"}]},
          "sitelinks":{}}}}"#;
        let stub = ProviderStub::answering(Status::OK, &[], bare).await;

        let entry = providers_at(&stub)
            .fetch_online(&manga(), "Q9", Caller::Admin)
            .await
            .unwrap();

        assert_eq!(entry.title, "Bare");
        assert_eq!(entry.description, None);
        assert_eq!(stub.seen().len(), 1);
    }

    #[tokio::test]
    async fn an_item_merged_into_another_is_answered_under_the_id_it_has_now() {
        let merged = ENTRY_ANSWER.replacen(r#"{"Q18558978":"#, r#"{"Q1":"#, 1);
        let stub = ProviderStub::routing(move |uri| match parameter(uri, "props").as_deref() {
            Some("labels") => json_answer(NAMES_ANSWER),
            _ if uri.starts_with("/wikipedia/") => json_answer(LEAD_ANSWER),
            _ => json_answer(&merged),
        })
        .await;

        let entry = providers_at(&stub)
            .fetch_online(&manga(), "Q1", Caller::Admin)
            .await
            .unwrap();

        assert_eq!(entry.external_id, "Q18558978");
    }

    #[tokio::test]
    async fn an_id_not_in_wikidata_form_is_refused_before_any_request() {
        let stub = wikimedia().await;
        let providers = providers_at(&stub);

        for refused in [
            "",
            "Q",
            "Q0",
            "Q012",
            "q42",
            "P31",
            "Q42|Q43",
            "Q42 ",
            "Q-1",
            "Q1234567890123",
        ] {
            let result = providers
                .fetch_online(&manga(), refused, Caller::Admin)
                .await;
            assert!(
                matches!(result, Err(MetadataError::InvalidExternalId)),
                "{refused:?}"
            );
        }
        assert!(stub.seen().is_empty());
    }

    #[tokio::test]
    async fn a_missing_item_or_one_of_another_types_class_is_not_found() {
        let stub = wikimedia().await;
        let providers = providers_at(&stub);

        let missing = providers
            .fetch_online(&manga(), "Q999999999", Caller::Admin)
            .await;
        assert!(matches!(missing, Err(MetadataError::CandidateNotFound)));

        let manga_in_a_comics_library = providers
            .fetch_online(&cleared(&["comics"], false), "Q18558978", Caller::Admin)
            .await;
        assert!(matches!(
            manga_in_a_comics_library,
            Err(MetadataError::CandidateNotFound)
        ));
    }

    #[tokio::test]
    async fn a_pornographic_item_is_found_only_when_the_lookup_includes_adult_entries() {
        let adult = ENTRY_ANSWER.replace("Q794912", "Q172067");
        let stub = ProviderStub::routing(move |uri| match parameter(uri, "props").as_deref() {
            Some("labels") => json_answer(NAMES_ANSWER),
            _ if uri.starts_with("/wikipedia/") => json_answer(LEAD_ANSWER),
            _ => json_answer(&adult),
        })
        .await;
        let providers = providers_at(&stub);

        let left_out = providers
            .fetch_online(&manga(), "Q18558978", Caller::Admin)
            .await;
        assert!(matches!(left_out, Err(MetadataError::CandidateNotFound)));

        let included = providers
            .fetch_online(&cleared(&["manga"], true), "Q18558978", Caller::Admin)
            .await
            .unwrap();
        assert_eq!(included.title, "Berserk");
    }

    #[tokio::test]
    async fn an_answer_that_fails_names_an_error_or_cannot_be_read_is_the_providers_failure() {
        for (status, body) in [
            (Status::INTERNAL_SERVER_ERROR, "down"),
            (Status::OK, "not json"),
            (
                Status::OK,
                r#"{"error":{"code":"maxlag","info":"Waiting for a database server"}}"#,
            ),
            (Status::OK, r#"{"query":{"search":"not a list"}}"#),
        ] {
            let stub = ProviderStub::answering(status, &[], body).await;
            let providers = providers_at(&stub);

            let search = providers
                .search_online(&manga(), "Berserk", Caller::Admin)
                .await;
            let entry = providers
                .fetch_online(&manga(), "Q18558978", Caller::Admin)
                .await;

            assert!(
                matches!(search, Err(MetadataError::ProviderUnavailable)),
                "{status} {body}"
            );
            assert!(
                matches!(entry, Err(MetadataError::ProviderUnavailable)),
                "{status} {body}"
            );
        }
    }

    #[tokio::test]
    async fn a_wikipedia_that_fails_fails_the_entry() {
        let stub = ProviderStub::routing(|uri| match parameter(uri, "props").as_deref() {
            Some("labels") => json_answer(NAMES_ANSWER),
            _ if uri.starts_with("/wikipedia/") => {
                (Status::SERVICE_UNAVAILABLE, "").into_response()
            }
            _ => json_answer(ENTRY_ANSWER),
        })
        .await;

        let entry = providers_at(&stub)
            .fetch_online(&manga(), "Q18558978", Caller::Admin)
            .await;

        assert!(matches!(entry, Err(MetadataError::ProviderUnavailable)));
    }

    #[tokio::test]
    async fn wikidatas_and_wikipedias_requests_name_the_contact() {
        let stub = wikimedia().await;
        let providers = MetadataProviders::at_with(
            &stub.url,
            &stub.url,
            Some("admin@example.org"),
            Duration::from_secs(5),
        );

        providers
            .fetch_online(&manga(), "Q18558978", Caller::Admin)
            .await
            .unwrap();

        let seen = stub.seen();
        assert_eq!(seen.len(), 3);
        for request in seen {
            assert_eq!(
                request.user_agent.as_deref(),
                Some(concat!(
                    "bookserver/",
                    env!("CARGO_PKG_VERSION"),
                    " (admin@example.org)"
                )),
                "{}",
                request.uri
            );
        }
    }

    #[test]
    fn an_audiobook_is_looked_for_as_the_written_work_a_book_is() {
        assert_eq!(kind(LibraryType::Audiobooks), kind(LibraryType::Books));
        assert!(kind(LibraryType::Books).0.contains(&LITERARY_WORK));
    }

    #[test]
    fn a_year_is_read_from_a_time_that_names_one() {
        for (value, expected) in [
            (
                json!({"time": "+1989-08-25T00:00:00Z", "precision": 11}),
                Some(1989),
            ),
            (
                json!({"time": "+1986-00-00T00:00:00Z", "precision": 9}),
                Some(1986),
            ),
            (
                json!({"time": "-0750-00-00T00:00:00Z", "precision": 9}),
                Some(-750),
            ),
            (
                json!({"time": "+1900-00-00T00:00:00Z", "precision": 7}),
                None,
            ),
            (json!({"time": "1989-08-25", "precision": 11}), None),
            (json!({"time": "+1989-08-25T00:00:00Z"}), None),
            (json!({"time": "", "precision": 11}), None),
        ] {
            assert_eq!(year(&value), expected, "{value}");
        }
    }

    #[test]
    fn a_wikipedia_lead_loses_the_brackets_a_dropped_pronunciation_left_and_keeps_the_others() {
        for (extract, expected) in [
            (
                "The Great Gatsby ( ) is a 1925 tragedy novel by American writer F. Scott Fitzgerald.",
                "The Great Gatsby is a 1925 tragedy novel by American writer F. Scott Fitzgerald.",
            ),
            ("Saga (; ) is a comic.", "Saga is a comic."),
            ("Saga (, ;  ) is a comic.", "Saga is a comic."),
            ("Saga() is a comic.", "Saga is a comic."),
            (
                "Berserk (Japanese: ベルセルク, Hepburn: Beruseruku) is a manga.",
                "Berserk (Japanese: ベルセルク, Hepburn: Beruseruku) is a manga.",
            ),
            ("A quote (...) goes on.", "A quote (...) goes on."),
            ("Nested (a ( ) b) stays.", "Nested (a b) stays."),
            ("An open ( bracket", "An open ( bracket"),
            ("( ) First.\nSecond ( ).", "First.\nSecond."),
        ] {
            assert_eq!(without_empty_brackets(extract), expected, "{extract:?}");
        }
    }

    #[tokio::test]
    async fn an_entrys_description_has_no_empty_brackets() {
        let lead = r#"{"query":{"pages":[{"title":"Berserk (manga)","extract":"Berserk ( ) is a manga."}]}}"#;
        let stub = ProviderStub::routing(move |uri| match parameter(uri, "props").as_deref() {
            Some("labels") => json_answer(NAMES_ANSWER),
            _ if uri.starts_with("/wikipedia/") => json_answer(lead),
            _ => json_answer(ENTRY_ANSWER),
        })
        .await;

        let entry = providers_at(&stub)
            .fetch_online(&manga(), "Q18558978", Caller::Admin)
            .await
            .unwrap();

        assert_eq!(entry.description.as_deref(), Some("Berserk is a manga."));
    }

    #[test]
    fn a_genre_starts_with_a_capital() {
        assert_eq!(capitalised("dark fantasy"), "Dark fantasy");
        assert_eq!(capitalised("ōkami"), "Ōkami");
        assert_eq!(capitalised("Seinen"), "Seinen");
        assert_eq!(capitalised(""), "");
    }

    /// An item as `wbgetentities` answers it with claims and sitelinks: part `ordinal` of
    /// `series` at `rank`, its article `article`.
    fn part_item(
        id: &str,
        series: &str,
        ordinal: &str,
        rank: &str,
        article: Option<&str>,
    ) -> Value {
        let mut item = json!({
            "id": id,
            "claims": { "P179": [{
                "mainsnak": { "datavalue": { "value": { "id": series } } },
                "rank": rank,
                "qualifiers": { "P1545": [{ "datavalue": { "value": ordinal } }] },
            }] },
            "sitelinks": {},
        });
        if let Some(article) = article {
            item["sitelinks"] = json!({ "enwiki": { "site": "enwiki", "title": article } });
        }
        item
    }

    /// Wikidata's stand-in for a series' parts: a search finds `items`' ids in their order, and
    /// `wbgetentities` answers each id asked for from them.
    async fn parts_stub(items: Vec<Value>) -> ProviderStub {
        ProviderStub::routing(move |uri| {
            if parameter(uri, "list").as_deref() == Some("search") {
                let hits: Vec<Value> = items
                    .iter()
                    .map(|item| json!({ "ns": 0, "title": item["id"] }))
                    .collect();
                return json_answer(&json!({ "query": { "search": hits } }).to_string());
            }
            let ids = parameter(uri, "ids").unwrap_or_default();
            let entities: serde_json::Map<String, Value> = ids
                .split('|')
                .filter_map(|id| {
                    let item = items.iter().find(|item| item["id"] == id)?;
                    Some((id.to_string(), item.clone()))
                })
                .collect();
            json_answer(&json!({ "entities": entities }).to_string())
        })
        .await
    }

    fn endpoint_at(stub: &ProviderStub) -> Endpoint {
        Endpoint::new(
            MetadataProvider::Wikidata.as_str(),
            &stub.url,
            crate::metadata::http::client(Duration::from_secs(5)).unwrap(),
            Duration::ZERO,
        )
    }

    fn part(number: i64, article: &str) -> Part {
        Part {
            number,
            name: None,
            article: Some(article.to_string()),
        }
    }

    /// `item` with `name` as its English label, as `wbgetentities` answers it with `languages=en`.
    fn named(mut item: Value, name: &str) -> Value {
        item["labels"] = json!({ "en": { "language": "en", "value": name } });
        item
    }

    #[tokio::test]
    async fn a_series_parts_are_the_items_part_of_it_read_ten_at_a_time_by_number() {
        let items: Vec<Value> = (1..=12)
            .rev()
            .map(|number| {
                let id = format!("Q{}", 100 + number);
                let ordinal = number.to_string();
                part_item(
                    &id,
                    "Q8337",
                    &ordinal,
                    "normal",
                    Some(&format!("Volume {number}")),
                )
            })
            .collect();
        let stub = parts_stub(items).await;

        let parts = parts(&endpoint_at(&stub), "Q8337", Caller::Admin)
            .await
            .unwrap();

        let expected: Vec<Part> = (1..=12)
            .map(|number| part(number, &format!("Volume {number}")))
            .collect();
        assert_eq!(parts, expected);
        let uris = uris(&stub);
        assert_eq!(
            parameter(&uris[0], "srsearch").as_deref(),
            Some("haswbstatement:P179=Q8337")
        );
        assert_eq!(parameter(&uris[0], "srlimit").as_deref(), Some("50"));
        let batches: Vec<usize> = uris[1..]
            .iter()
            .map(|uri| parameter(uri, "ids").unwrap().split('|').count())
            .collect();
        assert_eq!(batches, [10, 2]);
    }

    #[tokio::test]
    async fn a_part_is_named_by_its_english_label_and_needs_a_name_or_an_article() {
        let stub = parts_stub(vec![
            named(
                part_item("Q1", "Q8337", "1", "normal", Some("Philosopher's Stone")),
                "Harry Potter and the Philosopher's Stone",
            ),
            named(
                part_item("Q2", "Q8337", "2", "normal", None),
                "  Named Only  ",
            ),
            part_item("Q3", "Q8337", "3", "normal", None),
        ])
        .await;

        let parts = parts(&endpoint_at(&stub), "Q8337", Caller::Admin)
            .await
            .unwrap();

        assert_eq!(
            parts,
            [
                Part {
                    number: 1,
                    name: Some("Harry Potter and the Philosopher's Stone".to_string()),
                    article: Some("Philosopher's Stone".to_string()),
                },
                Part {
                    number: 2,
                    name: Some("Named Only".to_string()),
                    article: None,
                },
            ],
            "one with neither is no part"
        );
        let asked = &uris(&stub)[1];
        assert_eq!(
            parameter(asked, "props").as_deref(),
            Some("labels|claims|sitelinks")
        );
        assert_eq!(parameter(asked, "languages").as_deref(), Some("en"));
    }

    #[tokio::test]
    async fn of_two_parts_with_one_number_the_first_with_an_article_is_kept() {
        let stub = parts_stub(vec![
            named(part_item("Q1", "Q8337", "1", "normal", None), "An edition"),
            named(
                part_item("Q2", "Q8337", "1", "normal", Some("Philosopher's Stone")),
                "The book",
            ),
            named(
                part_item("Q3", "Q8337", "1", "normal", Some("Another article")),
                "Another",
            ),
        ])
        .await;

        let parts = parts(&endpoint_at(&stub), "Q8337", Caller::Admin)
            .await
            .unwrap();

        assert_eq!(
            parts,
            [Part {
                number: 1,
                name: Some("The book".to_string()),
                article: Some("Philosopher's Stone".to_string()),
            }]
        );
    }

    #[tokio::test]
    async fn a_part_needs_a_whole_number_in_this_very_series() {
        let mut two_series = part_item("Q7", "Q1", "9", "normal", Some("Both"));
        two_series["claims"]["P179"]
            .as_array_mut()
            .unwrap()
            .push(json!({
                "mainsnak": { "datavalue": { "value": { "id": "Q8337" } } },
                "rank": "normal",
                "qualifiers": { "P1545": [{ "datavalue": { "value": " 3 " } }] },
            }));
        let stub = parts_stub(vec![
            part_item("Q1", "Q8337", "1", "normal", Some("Philosopher's Stone")),
            part_item("Q2", "Q8337", "0.5", "normal", Some("Prequel")),
            part_item("Q3", "Q8337", "2", "normal", None),
            part_item("Q4", "Q999", "4", "normal", Some("Another series")),
            part_item("Q5", "Q8337", "5", "deprecated", Some("Deprecated")),
            part_item("Q6", "Q8337", "1", "preferred", Some("A second one")),
            two_series,
        ])
        .await;

        let parts = parts(&endpoint_at(&stub), "Q8337", Caller::Admin)
            .await
            .unwrap();

        assert_eq!(
            parts,
            [part(1, "Philosopher's Stone"), part(3, "Both")],
            "no half number, none without a name and an article, no other series, nothing \
             deprecated, a number once"
        );
    }

    /// `item` whose English article link carries `badges`.
    fn badged(mut item: Value, badges: &[&str]) -> Value {
        item["sitelinks"]["enwiki"]["badges"] = json!(badges);
        item
    }

    #[tokio::test]
    async fn a_link_that_only_redirects_is_no_article_of_the_part() {
        let redirect = "The Twelve Kingdoms: The Vast Spread of the Seas";
        let stub = parts_stub(vec![
            named(
                badged(
                    part_item("Q1", "Q696965", "5", "normal", Some(redirect)),
                    &["Q70893996"],
                ),
                "Sea God in the East, Vast Sea in the West",
            ),
            badged(
                part_item("Q2", "Q696965", "6", "normal", Some("Intentional")),
                &["Q17437798", "Q70894304"],
            ),
            badged(
                part_item("Q3", "Q696965", "7", "normal", Some("A good article")),
                &["Q17437798"],
            ),
        ])
        .await;

        let parts = parts(&endpoint_at(&stub), "Q696965", Caller::Admin)
            .await
            .unwrap();

        assert_eq!(
            parts,
            [
                Part {
                    number: 5,
                    name: Some("Sea God in the East, Vast Sea in the West".to_string()),
                    article: None,
                },
                part(7, "A good article"),
            ],
            "a redirect, plain or intentional, leaves the name alone; another badge changes nothing"
        );
    }

    #[tokio::test]
    async fn the_parts_of_a_series_id_not_in_wikidata_form_are_not_asked_for() {
        let stub = parts_stub(vec![]).await;

        let result = parts(&endpoint_at(&stub), "Q83 37", Caller::Admin).await;

        assert!(matches!(result, Err(MetadataError::InvalidExternalId)));
        assert!(stub.seen().is_empty());
    }

    /// Wikidata's stand-in for a search by a statement: it finds `hits`, in their order.
    async fn hits_stub(hits: &'static [&'static str]) -> ProviderStub {
        ProviderStub::routing(move |_| {
            let hits: Vec<Value> = hits
                .iter()
                .map(|title| json!({ "ns": 0, "title": title }))
                .collect();
            json_answer(&json!({ "query": { "search": hits } }).to_string())
        })
        .await
    }

    #[tokio::test]
    async fn the_item_holding_an_id_is_the_only_item_a_search_for_its_statement_finds() {
        let cases: [(&'static [&'static str], Option<&str>); 4] = [
            (&["Q8337"], Some("Q8337")),
            (&[], None),
            (&["Q1", "Q2"], None),
            (&["Property:P31"], None),
        ];
        for (hits, expected) in cases {
            let stub = hits_stub(hits).await;

            let item = item_holding(&endpoint_at(&stub), ANILIST_ID, "33807", Caller::Admin)
                .await
                .unwrap();

            assert_eq!(item.as_deref(), expected, "{hits:?}");
            let uris = uris(&stub);
            assert_eq!(uris.len(), 1);
            assert_eq!(
                parameter(&uris[0], "srsearch").as_deref(),
                Some("haswbstatement:P8731=33807")
            );
            assert_eq!(parameter(&uris[0], "srlimit").as_deref(), Some("2"));
            assert_eq!(parameter(&uris[0], "srnamespace").as_deref(), Some("0"));
        }
    }

    #[tokio::test]
    async fn an_id_that_would_add_terms_to_the_search_is_never_sent() {
        let stub = hits_stub(&["Q8337"]).await;
        for value in ["", "1 haswbstatement:P31=Q5", "\"1\"", "1|2", "ü"] {
            let result = item_holding(&endpoint_at(&stub), ANILIST_ID, value, Caller::Admin).await;

            assert!(
                matches!(result, Err(MetadataError::InvalidExternalId)),
                "{value:?}"
            );
        }
        assert!(stub.seen().is_empty());
        let hyphened = item_holding(
            &endpoint_at(&stub),
            COMIC_VINE_ID,
            "4050-49901",
            Caller::Admin,
        )
        .await
        .unwrap();
        assert_eq!(
            hyphened.as_deref(),
            Some("Q8337"),
            "Comic Vine's form passes"
        );
    }

    /// Part-of-the-series statements: each one's series and rank.
    type Statements = &'static [(&'static str, &'static str)];

    /// The item `id`, part of each series of `statements` at the rank given with it.
    fn work(id: &str, statements: Statements) -> Value {
        let statements: Vec<Value> = statements
            .iter()
            .map(|(series, rank)| {
                json!({
                    "mainsnak": { "datavalue": { "value": { "id": series } } },
                    "rank": rank,
                })
            })
            .collect();
        json!({ "id": id, "claims": { "P179": statements } })
    }

    #[tokio::test]
    async fn a_works_series_is_the_one_item_its_best_ranked_part_of_the_series_statements_name() {
        let cases: [(Statements, Option<&str>); 7] = [
            (&[("Q8337", "normal")], Some("Q8337")),
            (&[("Q8337", "normal"), ("Q8337", "normal")], Some("Q8337")),
            (&[("Q1", "normal"), ("Q8337", "normal")], None),
            (&[("Q1", "normal"), ("Q8337", "preferred")], Some("Q8337")),
            (&[("Q1", "deprecated"), ("Q8337", "normal")], Some("Q8337")),
            (&[("Q1", "deprecated")], None),
            (&[], None),
        ];
        for (statements, expected) in cases {
            let stub = parts_stub(vec![work("Q43361", statements)]).await;

            let series = series_of(&endpoint_at(&stub), "Q43361", Caller::Admin)
                .await
                .unwrap();

            assert_eq!(series.as_deref(), expected, "{statements:?}");
            let uris = uris(&stub);
            assert_eq!(parameter(&uris[0], "ids").as_deref(), Some("Q43361"));
            assert_eq!(parameter(&uris[0], "props").as_deref(), Some("claims"));
        }

        let missing = parts_stub(vec![]).await;
        let series = series_of(&endpoint_at(&missing), "Q43361", Caller::Admin).await;
        assert_eq!(series.unwrap(), None, "an item Wikidata doesn't answer");

        let result = series_of(&endpoint_at(&missing), "Q43 361", Caller::Admin).await;
        assert!(matches!(result, Err(MetadataError::InvalidExternalId)));
        assert_eq!(
            missing.seen().len(),
            1,
            "an id not in Wikidata's form is never sent"
        );
    }

    #[tokio::test]
    async fn leads_are_read_twenty_at_a_time_and_answered_under_the_title_asked() {
        let stub = ProviderStub::routing(|uri| {
            let titles = parameter(uri, "titles").unwrap_or_default();
            let mut pages = Vec::new();
            let mut normalized = Vec::new();
            let mut redirects = Vec::new();
            for title in titles.split('|') {
                match title {
                    "harry potter (book 1)" => {
                        normalized.push(json!({ "from": title, "to": "Harry potter (book 1)" }));
                        redirects.push(json!({
                            "from": "Harry potter (book 1)",
                            "to": "Harry Potter and the Philosopher's Stone",
                        }));
                        pages.push(json!({
                            "title": "Harry Potter and the Philosopher's Stone",
                            "extract": "Harry Potter ( ) is a wizard.",
                        }));
                    }
                    "Missing" => pages.push(json!({ "title": "Missing", "missing": true })),
                    other => pages.push(json!({ "title": other, "extract": format!("About {other}.") })),
                }
            }
            json_answer(
                &json!({ "query": { "normalized": normalized, "redirects": redirects, "pages": pages } })
                    .to_string(),
            )
        })
        .await;
        let mut articles: Vec<String> = (1..=20).map(|number| format!("Volume {number}")).collect();
        articles.push("harry potter (book 1)".to_string());
        articles.push("Missing".to_string());

        let leads = leads(&endpoint_at(&stub), &articles, Caller::Admin)
            .await
            .unwrap();

        assert_eq!(leads.len(), 21);
        assert_eq!(leads["Volume 7"], "About Volume 7.");
        assert_eq!(
            leads["harry potter (book 1)"], "Harry Potter is a wizard.",
            "through the title Wikipedia wrote, and the redirect it followed"
        );
        assert!(!leads.contains_key("Missing"));
        let batches: Vec<usize> = uris(&stub)
            .iter()
            .map(|uri| parameter(uri, "titles").unwrap().split('|').count())
            .collect();
        assert_eq!(batches, [20, 2]);
        assert_eq!(parameter(&uris(&stub)[0], "exlimit").as_deref(), Some("20"));
    }
}
