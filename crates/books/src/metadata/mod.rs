//! Metadata from online providers: which provider describes a series, the gate every lookup
//! passes, and the lookups themselves.

mod anilist;
mod answer;
mod authors;
pub mod bulk_pass;
mod comicvine;
pub mod contact;
mod cover;
mod http;
mod mangadex;
mod mangaupdates;
pub mod merge;
pub mod metadata_jobs;
mod metron;
mod openlibrary;
pub(crate) mod plain_text;
pub mod provider_keys;
mod rate_limit;
pub mod volumes;
mod wikidata;

use std::{
    collections::{BTreeSet, HashMap},
    future::Future,
    sync::Arc,
    time::{Duration, SystemTime},
};

use rusqlite::Connection;
use serde::{de::DeserializeOwned, Deserialize, Serialize};

use crate::{
    book_errors::MetadataError,
    book_models::BookSeriesMetadata,
    database_related_scripts::{db_books, db_metadata},
};
use bookserver_core::scanner::scan::match_key;
use bookserver_core::{
    db::{convert_system_time_to_unix_time, Database},
    error_types::AppErrors,
    models::LibraryType,
};
use contact::Contact;
use cover::{CoverHost, FetchedCover};
use http::Endpoint;
use provider_keys::{ProviderKey, ProviderKeyCipher, SealedKey};
use volumes::{VolumeDetails, VolumesWanted};

/// An admin's request answers within this, waited or not; an app gives up not much later.
const ADMIN_WAIT: Duration = Duration::from_secs(10);

/// An online source of series metadata, stored and sent under its name (`as_str`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MetadataProvider {
    AniList,
    MangaDex,
    MangaUpdates,
    Metron,
    ComicVine,
    OpenLibrary,
    Wikidata,
}

/// Where a provider that answers only with a key takes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyPlacement {
    /// `Authorization: Bearer <key>`.
    Bearer,
    /// A query parameter of this name.
    Query(&'static str),
}

impl MetadataProvider {
    /// Every provider, the most specialised first: the order a series in libraries of several
    /// providers picks one by.
    pub const ALL: [MetadataProvider; 7] = [
        MetadataProvider::AniList,
        MetadataProvider::MangaDex,
        MetadataProvider::MangaUpdates,
        MetadataProvider::Metron,
        MetadataProvider::ComicVine,
        MetadataProvider::OpenLibrary,
        MetadataProvider::Wikidata,
    ];

    /// The name it is stored and sent under.
    pub fn as_str(&self) -> &'static str {
        match self {
            MetadataProvider::AniList => "anilist",
            MetadataProvider::MangaDex => "mangadex",
            MetadataProvider::MangaUpdates => "mangaupdates",
            MetadataProvider::Metron => "metron",
            MetadataProvider::ComicVine => "comicvine",
            MetadataProvider::OpenLibrary => "openlibrary",
            MetadataProvider::Wikidata => "wikidata",
        }
    }

    /// The provider stored under `name`; `None` for a name no provider has.
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|provider| provider.as_str() == name)
    }

    /// Whether its search answers every field its entry has, so a match found by a search needs
    /// no fetch of its own before it is merged.
    pub fn search_is_whole(self) -> bool {
        match self {
            MetadataProvider::AniList => true,
            MetadataProvider::MangaDex
            | MetadataProvider::MangaUpdates
            | MetadataProvider::Metron
            | MetadataProvider::ComicVine
            | MetadataProvider::OpenLibrary
            | MetadataProvider::Wikidata => false,
        }
    }

    /// Whether the app may load its candidates' covers itself: MangaDex answers an app that does
    /// with another picture, so only the server fetches its covers; Comic Vine says nothing on it,
    /// so neither does the app.
    pub fn covers_reach_the_app(self) -> bool {
        match self {
            MetadataProvider::AniList
            | MetadataProvider::MangaUpdates
            | MetadataProvider::OpenLibrary
            | MetadataProvider::Wikidata => true,
            MetadataProvider::MangaDex | MetadataProvider::Metron | MetadataProvider::ComicVine => {
                false
            }
        }
    }

    /// Where it takes the admin's key; `None` for a provider that answers without one.
    pub fn key_placement(self) -> Option<KeyPlacement> {
        match self {
            MetadataProvider::Metron => Some(KeyPlacement::Bearer),
            MetadataProvider::ComicVine => Some(KeyPlacement::Query("api_key")),
            MetadataProvider::AniList
            | MetadataProvider::MangaDex
            | MetadataProvider::MangaUpdates
            | MetadataProvider::OpenLibrary
            | MetadataProvider::Wikidata => None,
        }
    }

    /// Whether it answers only with the admin's own key.
    pub fn needs_key(self) -> bool {
        self.key_placement().is_some()
    }

    /// Whether what it answers depends on the library types a series is looked up for: Wikidata
    /// describes books, comics and manga alike, and finds only works of the types asked for.
    fn answers_by_type(self) -> bool {
        self == MetadataProvider::Wikidata
    }

    /// The Wikidata statement — property and value — that names its entry `external_id`; `None`
    /// for a provider Wikidata has no property for, or an id that isn't one of its own.
    fn wikidata_statement(self, external_id: &str) -> Option<(&'static str, String)> {
        match self {
            MetadataProvider::AniList => {
                let number = anilist::entry_number(external_id).ok()?;
                Some((wikidata::ANILIST_ID, number.to_string()))
            }
            MetadataProvider::MangaUpdates => Some((
                wikidata::MANGAUPDATES_ID,
                mangaupdates::address_id(external_id)?,
            )),
            MetadataProvider::ComicVine => Some((
                wikidata::COMIC_VINE_ID,
                format!("4050-{}", comicvine::volume_id(external_id)?),
            )),
            MetadataProvider::OpenLibrary => Some((
                wikidata::OPEN_LIBRARY_ID,
                openlibrary::work_id(external_id)?.to_string(),
            )),
            MetadataProvider::MangaDex | MetadataProvider::Metron | MetadataProvider::Wikidata => {
                None
            }
        }
    }
}

/// The providers that may describe the series of a library type, its default first; none for a
/// type none covers yet.
pub fn providers_for(library_type: LibraryType) -> &'static [MetadataProvider] {
    match library_type {
        LibraryType::Manga => &[
            MetadataProvider::AniList,
            MetadataProvider::MangaDex,
            MetadataProvider::MangaUpdates,
            MetadataProvider::Wikidata,
            MetadataProvider::ComicVine,
        ],
        LibraryType::Books | LibraryType::Audiobooks => {
            &[MetadataProvider::OpenLibrary, MetadataProvider::Wikidata]
        }
        LibraryType::Comics => &[
            MetadataProvider::Wikidata,
            MetadataProvider::Metron,
            MetadataProvider::ComicVine,
        ],
        LibraryType::Magazines
        | LibraryType::Documents
        | LibraryType::Others
        | LibraryType::Music => &[],
    }
}

/// The providers that may describe the volumes of a library type's series besides its match,
/// whatever the series was matched through.
pub fn volume_sources_for(library_type: LibraryType) -> &'static [MetadataProvider] {
    match library_type {
        LibraryType::Manga | LibraryType::Books | LibraryType::Audiobooks | LibraryType::Comics => {
            &[MetadataProvider::Wikidata, MetadataProvider::OpenLibrary]
        }
        LibraryType::Magazines
        | LibraryType::Documents
        | LibraryType::Others
        | LibraryType::Music => &[],
    }
}

/// The provider a library of `library_type` looks its series up through: `chosen` while its type
/// has it, else the type's default; `None` for a type none covers.
pub fn provider_of_library(
    library_type: LibraryType,
    chosen: Option<MetadataProvider>,
) -> Option<MetadataProvider> {
    let providers = providers_for(library_type);
    chosen
        .filter(|chosen| providers.contains(chosen))
        .or_else(|| providers.first().copied())
}

/// Every provider, each with the library types it may describe.
pub fn provider_list() -> Vec<(MetadataProvider, Vec<LibraryType>)> {
    MetadataProvider::ALL
        .into_iter()
        .map(|provider| {
            let types = LibraryType::ALL
                .into_iter()
                .filter(|library_type| providers_for(*library_type).contains(&provider))
                .collect();
            (provider, types)
        })
        .collect()
}

/// The provider a series in libraries of several providers is looked up through: the most
/// specialised one, as `MetadataProvider::ALL` orders them.
fn preferred(providers: impl Iterator<Item = MetadataProvider>) -> Option<MetadataProvider> {
    providers.min_by_key(|provider| {
        MetadataProvider::ALL
            .iter()
            .position(|listed| listed == provider)
    })
}

/// A series that may be looked up online, and the provider that describes it. Only
/// [`clear_with_provider`] and [`clear_for_volumes`] make one, so a lookup that takes it can't
/// skip their checks.
#[derive(Debug, Clone)]
pub struct ClearedSeries {
    series_id: i64,
    name: String,
    provider: MetadataProvider,
    providers: Vec<MetadataProvider>,
    library_types: Vec<LibraryType>,
    includes_adult: bool,
    /// The provider's key, as stored, when it answers only with one.
    sealed_key: Option<SealedKey>,
}

impl ClearedSeries {
    pub fn series_id(&self) -> i64 {
        self.series_id
    }

    /// The series' name as an admin sees it, which a search looks for unless told otherwise.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The provider this lookup asks.
    pub fn provider(&self) -> MetadataProvider {
        self.provider
    }

    /// Every provider the series may be looked up through: its own first — the one it is looked up
    /// through when none is asked for — then the others its libraries' types have, most
    /// specialised first.
    pub fn providers(&self) -> &[MetadataProvider] {
        &self.providers
    }

    /// The types of its libraries that the provider this lookup asks describes, in
    /// `LibraryType::ALL`'s order: what a provider that `answers_by_type` looks for.
    pub fn library_types(&self) -> &[LibraryType] {
        &self.library_types
    }

    /// Whether a lookup may answer entries its provider marks adult: one of the series' libraries
    /// has `adult_metadata` on.
    pub fn includes_adult(&self) -> bool {
        self.includes_adult
    }

    fn sealed_key(&self) -> Option<&SealedKey> {
        self.sealed_key.as_ref()
    }
}

/// The series `series_id`, cleared for an online lookup through its own provider, as
/// [`clear_with_provider`] clears it when none is asked for.
pub fn clear(conn: &Connection, series_id: i64) -> Result<ClearedSeries, AppErrors> {
    clear_with_provider(conn, series_id, None)
}

/// The series `series_id`, cleared for an online lookup through `asked`, which one of its
/// libraries' types must have; else through its own provider — its libraries' own, the
/// `preferred` one when they name several. Refused when it is sensitive — by its own flag or that
/// of a library it is in, and nothing overrides that, checked first — when none of its libraries
/// is of a type a provider covers, when `asked` is a provider none of their types has, and when the
/// provider answers only with a key and none is set.
pub fn clear_with_provider(
    conn: &Connection,
    series_id: i64,
    asked: Option<MetadataProvider>,
) -> Result<ClearedSeries, AppErrors> {
    clear_through(conn, series_id, asked, providers_for)
}

/// The series `series_id`, cleared for describing its volumes through `provider`, which one of its
/// libraries' types must have among its [`volume_sources_for`] — whatever describes the series
/// itself. Refused as [`clear_with_provider`] refuses.
pub fn clear_for_volumes(
    conn: &Connection,
    series_id: i64,
    provider: MetadataProvider,
) -> Result<ClearedSeries, AppErrors> {
    clear_through(conn, series_id, Some(provider), volume_sources_for)
}

/// [`clear_with_provider`]'s clearing, `asked` and the library types it describes taken from what
/// `offered` lists for the types of the series' libraries.
fn clear_through(
    conn: &Connection,
    series_id: i64,
    asked: Option<MetadataProvider>,
    offered: fn(LibraryType) -> &'static [MetadataProvider],
) -> Result<ClearedSeries, AppErrors> {
    let series = Database::get_entry_with_connection::<BookSeriesMetadata>(conn, series_id)?;
    if db_books::series_is_sensitive(conn, series_id)? {
        return Err(MetadataError::SensitiveItem.into());
    }
    let libraries = db_books::libraries_of_series(conn, series_id)?;
    let own = preferred(libraries.iter().filter_map(|(library, books)| {
        provider_of_library(library.library_type, books.metadata_provider)
    }));
    let mut providers: Vec<MetadataProvider> = own.into_iter().collect();
    for provider in MetadataProvider::ALL {
        let described = libraries
            .iter()
            .any(|(library, _)| providers_for(library.library_type).contains(&provider));
        if described && !providers.contains(&provider) {
            providers.push(provider);
        }
    }
    let is_offered = |provider: MetadataProvider| {
        libraries
            .iter()
            .any(|(library, _)| offered(library.library_type).contains(&provider))
    };
    let provider = match asked {
        Some(asked) if is_offered(asked) => asked,
        Some(_) => return Err(MetadataError::InvalidProvider.into()),
        None => own.ok_or(MetadataError::NoProvider)?,
    };
    let library_types = LibraryType::ALL
        .into_iter()
        .filter(|library_type| {
            offered(*library_type).contains(&provider)
                && libraries
                    .iter()
                    .any(|(library, _)| library.library_type == *library_type)
        })
        .collect();
    let sealed_key = if provider.needs_key() {
        let sealed = db_metadata::sealed_key(conn, provider)?;
        Some(SealedKey::new(
            sealed.ok_or(MetadataError::ProviderKeyMissing)?,
        ))
    } else {
        None
    };
    Ok(ClearedSeries {
        series_id,
        name: series.name,
        provider,
        providers,
        library_types,
        includes_adult: db_books::series_adult_metadata(conn, series_id)?,
        sealed_key,
    })
}

/// One entry a provider answered, in the shape every provider's entries take.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Candidate {
    /// The provider's id of the entry, as text: each provider has its own kind of id.
    pub external_id: String,
    pub title: String,
    /// Its other titles — other languages and scripts, and synonyms.
    pub alternative_titles: Vec<String>,
    pub start_year: Option<i64>,
    pub end_year: Option<i64>,
    /// Plain text: no markup, and no spoilers where the provider marks them.
    pub description: Option<String>,
    pub cover_url: Option<String>,
    pub authors: Vec<String>,
    pub tags: Vec<String>,
    /// What its provider's users make of it, 0 to 100; none when they rated it too little.
    pub score: Option<i64>,
}

/// How closely a candidate's title matches a name, least first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum TitleMatch {
    None,
    /// Equal once only their letters and digits are kept: "Wood working" and "Wood-Working".
    Loose,
    /// Equal as a series' match key normalises both.
    Exact,
}

impl Candidate {
    /// How closely its title, or the closest of its other titles, matches `name`.
    pub fn title_match(&self, name: &str) -> TitleMatch {
        let key = match_key(name.trim());
        let loose = loose_key(&key);
        std::iter::once(&self.title)
            .chain(&self.alternative_titles)
            .map(|title| {
                let title = match_key(title.trim());
                if title == key {
                    TitleMatch::Exact
                // A name of punctuation alone would otherwise match every other such title.
                } else if !loose.is_empty() && loose_key(&title) == loose {
                    TitleMatch::Loose
                } else {
                    TitleMatch::None
                }
            })
            .max()
            .unwrap_or(TitleMatch::None)
    }
}

/// A match key with only its letters and digits, of any script.
fn loose_key(key: &str) -> String {
    key.chars()
        .filter(|character| character.is_alphanumeric())
        .collect()
}

/// Who waits for a provider's turn, which says how long.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Caller {
    /// An admin's request: it waits at most `ADMIN_WAIT`, else answers `RateLimited`.
    Admin,
    /// The bulk pass: it waits as long as the provider asks.
    BulkPass,
}

impl Caller {
    fn max_wait(self) -> Option<Duration> {
        match self {
            Caller::Admin => Some(ADMIN_WAIT),
            Caller::BulkPass => None,
        }
    }
}

/// Every provider and its image host, reached through one HTTP client, each provider at its own
/// pace. Clones share the client and the providers' turns.
#[derive(Debug, Clone)]
pub struct MetadataProviders {
    anilist: Endpoint,
    anilist_covers: CoverHost,
    mangadex: Endpoint,
    mangadex_covers: CoverHost,
    mangaupdates: Endpoint,
    mangaupdates_covers: CoverHost,
    metron: Endpoint,
    /// Comic Vine counts its requests per resource, so its searches, its volumes and its issues
    /// keep a pace each: a candidate confirmed right after a search doesn't wait for the search's
    /// turn.
    comicvine_search: Endpoint,
    comicvine_volumes: Endpoint,
    comicvine_issues: Endpoint,
    comicvine_covers: CoverHost,
    openlibrary: Endpoint,
    openlibrary_covers: CoverHost,
    wikidata: Endpoint,
    /// English Wikipedia, where Wikidata's entries take their description from: Wikimedia counts
    /// both sites' requests together, so it shares Wikidata's turns.
    wikipedia: Endpoint,
    /// Opens a provider's stored key just before a request to it.
    keys: ProviderKeyCipher,
    /// The contact Open Library's and Wikimedia's requests name, which an admin can change while
    /// the server runs.
    contact: Contact,
}

impl MetadataProviders {
    /// The providers at their own addresses, the requests of those that ask for a contact naming
    /// `contact` whenever it is set, at the faster pace that allows; the keys of those that answer
    /// only with one opened through `keys`.
    pub fn new(contact: Contact, keys: ProviderKeyCipher) -> reqwest::Result<Self> {
        let client = http::client(http::TIMEOUT)?;
        let wikidata = Endpoint::new(
            MetadataProvider::Wikidata,
            wikidata::URL,
            client.clone(),
            wikidata::INTERVAL,
        )
        .with_contact(&contact, wikidata::INTERVAL_WITH_CONTACT);
        Ok(MetadataProviders {
            anilist: Endpoint::new(
                MetadataProvider::AniList,
                anilist::URL,
                client.clone(),
                anilist::INTERVAL,
            ),
            anilist_covers: CoverHost::new(
                MetadataProvider::AniList,
                anilist::COVER_ORIGIN,
                client.clone(),
            ),
            mangadex: Endpoint::new(
                MetadataProvider::MangaDex,
                mangadex::URL,
                client.clone(),
                mangadex::INTERVAL,
            ),
            mangadex_covers: CoverHost::new(
                MetadataProvider::MangaDex,
                mangadex::COVER_ORIGIN,
                client.clone(),
            ),
            mangaupdates: Endpoint::new(
                MetadataProvider::MangaUpdates,
                mangaupdates::URL,
                client.clone(),
                mangaupdates::INTERVAL,
            ),
            mangaupdates_covers: CoverHost::new(
                MetadataProvider::MangaUpdates,
                mangaupdates::COVER_ORIGIN,
                client.clone(),
            ),
            metron: Endpoint::new(
                MetadataProvider::Metron,
                metron::URL,
                client.clone(),
                metron::INTERVAL,
            ),
            comicvine_search: Endpoint::new(
                MetadataProvider::ComicVine,
                comicvine::URL,
                client.clone(),
                comicvine::INTERVAL,
            ),
            comicvine_volumes: Endpoint::new(
                MetadataProvider::ComicVine,
                comicvine::URL,
                client.clone(),
                comicvine::INTERVAL,
            ),
            comicvine_issues: Endpoint::new(
                MetadataProvider::ComicVine,
                comicvine::URL,
                client.clone(),
                comicvine::INTERVAL,
            ),
            comicvine_covers: CoverHost::new(
                MetadataProvider::ComicVine,
                comicvine::COVER_ORIGIN,
                client.clone(),
            ),
            openlibrary: Endpoint::new(
                MetadataProvider::OpenLibrary,
                openlibrary::URL,
                client.clone(),
                openlibrary::INTERVAL,
            )
            .with_contact(&contact, openlibrary::INTERVAL_WITH_CONTACT),
            openlibrary_covers: CoverHost::new(
                MetadataProvider::OpenLibrary,
                openlibrary::COVER_ORIGIN,
                client,
            ),
            wikipedia: wikidata.sharing_turns(wikidata::WIKIPEDIA_URL),
            wikidata,
            keys,
            contact,
        })
    }

    /// The contact the requests of the providers that ask for one name.
    pub fn contact(&self) -> &Contact {
        &self.contact
    }

    /// Every provider and its image host at `url` — a test's stand-in — with no pause between
    /// requests, each given up on after `timeout`.
    #[cfg(any(test, feature = "test-support"))]
    pub fn at(url: &str, timeout: Duration) -> Self {
        Self::at_with_covers(url, url, timeout)
    }

    /// Every provider at `url` and its image host at `cover_origin` — a test's two stand-ins.
    /// Wikipedia answers under `url`'s `/wikipedia`.
    #[cfg(any(test, feature = "test-support"))]
    pub fn at_with_covers(url: &str, cover_origin: &str, timeout: Duration) -> Self {
        Self::at_with(url, cover_origin, None, timeout)
    }

    /// As `at_with_covers`, the requests of the providers that ask for a contact naming `contact`.
    #[cfg(any(test, feature = "test-support"))]
    pub fn at_with(
        url: &str,
        cover_origin: &str,
        contact: Option<&str>,
        timeout: Duration,
    ) -> Self {
        let client = http::client(timeout).expect("build the HTTP client");
        let endpoint = |provider| Endpoint::new(provider, url, client.clone(), Duration::ZERO);
        let covers = |provider| CoverHost::new(provider, cover_origin, client.clone());
        let contact = Contact::new(contact.map(str::to_string), None);
        let wikidata = endpoint(MetadataProvider::Wikidata).with_contact(&contact, Duration::ZERO);
        MetadataProviders {
            anilist: endpoint(MetadataProvider::AniList),
            anilist_covers: covers(MetadataProvider::AniList),
            mangadex: endpoint(MetadataProvider::MangaDex),
            mangadex_covers: covers(MetadataProvider::MangaDex),
            mangaupdates: endpoint(MetadataProvider::MangaUpdates),
            mangaupdates_covers: covers(MetadataProvider::MangaUpdates),
            metron: endpoint(MetadataProvider::Metron),
            comicvine_search: endpoint(MetadataProvider::ComicVine),
            comicvine_volumes: endpoint(MetadataProvider::ComicVine),
            comicvine_issues: endpoint(MetadataProvider::ComicVine),
            comicvine_covers: covers(MetadataProvider::ComicVine),
            openlibrary: endpoint(MetadataProvider::OpenLibrary)
                .with_contact(&contact, Duration::ZERO),
            openlibrary_covers: covers(MetadataProvider::OpenLibrary),
            wikidata: wikidata.clone(),
            wikipedia: wikidata.sharing_turns(&format!("{url}/wikipedia")),
            keys: crate::test_support::test_provider_keys(),
            contact,
        }
    }

    /// The candidates the series' provider finds for `query`, best first: the answer it gave the
    /// same search within 30 days before `now` when `kept` allows, else its answer now, which is
    /// kept.
    pub async fn search(
        &self,
        db: &Arc<Database>,
        series: &ClearedSeries,
        query: &str,
        caller: Caller,
        kept: Kept,
        now: SystemTime,
    ) -> Result<Vec<Candidate>, AppErrors> {
        let kind = match series.provider() {
            MetadataProvider::Wikidata => format!("search.{WIKIDATA_SEARCH_VERSION}"),
            _ => "search".to_string(),
        };
        // Normalised as a title's match key, so "Berserk" and " berserk" share one answer.
        let key = request_key(series, &kind, &match_key(query.trim()));
        let ask = self.search_online(series, query, caller);
        cached(db, series.provider(), key, now, kept, ask).await
    }

    /// The series' provider's entry `external_id`: as it answered within 30 days before `now` when
    /// `kept` allows, else as it answers now, which is kept.
    pub async fn fetch(
        &self,
        db: &Arc<Database>,
        series: &ClearedSeries,
        external_id: &str,
        caller: Caller,
        kept: Kept,
        now: SystemTime,
    ) -> Result<Candidate, AppErrors> {
        let key = request_key(series, "entry", external_id);
        let ask = self.fetch_online(series, external_id, caller);
        cached(db, series.provider(), key, now, kept, ask).await
    }

    /// What its provider gives the series' volumes `wanted` asks for — each one's name, or its
    /// description, or both — through the series' entry `external_id`, its parts and their
    /// descriptions kept for 30 days like any answer; a volume it gives nothing is left out. None
    /// from a provider that describes no volumes.
    pub async fn volume_details(
        &self,
        db: &Arc<Database>,
        series: &ClearedSeries,
        external_id: &str,
        wanted: &VolumesWanted,
        caller: Caller,
        now: SystemTime,
    ) -> Result<Vec<VolumeDetails>, AppErrors> {
        match series.provider() {
            MetadataProvider::Wikidata => {
                self.wikidata_volumes(db, series, external_id, wanted, caller, now)
                    .await
            }
            MetadataProvider::Metron => {
                self.metron_volumes(db, series, external_id, wanted, caller, now)
                    .await
            }
            MetadataProvider::ComicVine => {
                self.comicvine_volumes(db, series, external_id, wanted, caller, now)
                    .await
            }
            // None of them describes a series' volumes one by one.
            MetadataProvider::AniList
            | MetadataProvider::MangaDex
            | MetadataProvider::MangaUpdates
            | MetadataProvider::OpenLibrary => Ok(Vec::new()),
        }
    }

    /// What Wikidata gives the series' volumes `wanted` asks for through the item that holds its
    /// match — `matched`'s entry `external_id` — as [`Self::volume_details`] gives them for a
    /// Wikidata match. None when Wikidata has no property for `matched`, or no one item holds the
    /// id. `series` is cleared for Wikidata; which item holds the id is kept 30 days.
    #[allow(
        clippy::too_many_arguments,
        reason = "a volume lookup's six, and the match whose id finds the item"
    )]
    pub async fn wikidata_volume_details(
        &self,
        db: &Arc<Database>,
        series: &ClearedSeries,
        matched: MetadataProvider,
        external_id: &str,
        wanted: &VolumesWanted,
        caller: Caller,
        now: SystemTime,
    ) -> Result<Vec<VolumeDetails>, AppErrors> {
        if series.provider() != MetadataProvider::Wikidata {
            return Err(MetadataError::InvalidProvider.into());
        }
        let Some((property, value)) = matched.wikidata_statement(external_id) else {
            return Ok(Vec::new());
        };
        let key = request_key(series, "item", &format!("{property}={value}"));
        let ask = async {
            let item = wikidata::item_holding(&self.wikidata, property, &value, caller).await?;
            match item {
                // An Open Library work is one book: its volumes are those of the series it is in.
                Some(work) if matched == MetadataProvider::OpenLibrary => {
                    wikidata::series_of(&self.wikidata, &work, caller).await
                }
                item => Ok(item),
            }
        };
        let item: Option<String> = cached(db, series.provider(), key, now, Kept::Use, ask).await?;
        match item {
            Some(item) => {
                self.wikidata_volumes(db, series, &item, wanted, caller, now)
                    .await
            }
            None => Ok(Vec::new()),
        }
    }

    /// What Open Library gives the series' volumes `wanted` asks a description for: each one's the
    /// description of the first English work titled as that volume of the series' name by an
    /// author who holds one of the names `written_by`, when it has one. Each answer is kept 30 days
    /// like any; nothing is asked without a name. `series` is cleared for Open Library.
    pub async fn openlibrary_volume_details(
        &self,
        db: &Arc<Database>,
        series: &ClearedSeries,
        written_by: &[BTreeSet<String>],
        wanted: &VolumesWanted,
        caller: Caller,
        now: SystemTime,
    ) -> Result<Vec<VolumeDetails>, AppErrors> {
        if series.provider() != MetadataProvider::OpenLibrary {
            return Err(MetadataError::InvalidProvider.into());
        }
        if written_by.is_empty() || wanted.descriptions.is_empty() {
            return Ok(Vec::new());
        }
        let name = series.name();
        let key = request_key(series, "volumes", &match_key(name.trim()));
        let ask = openlibrary::volumes(&self.openlibrary, name, caller);
        let works = cached(db, series.provider(), key, now, Kept::Use, ask).await?;
        let mut details = Vec::new();
        for &number in &wanted.descriptions {
            let picked = works.iter().find(|work| {
                openlibrary::volume_number(&work.title, name) == Some(number)
                    && work.authors.iter().any(|author| {
                        written_by
                            .iter()
                            .any(|written| authors::holds(author, written))
                    })
            });
            let Some(work) = picked else {
                continue;
            };
            let key = request_key(series, "description", &work.id);
            let ask = openlibrary::description(&self.openlibrary, &work.id, caller);
            let description = cached(db, series.provider(), key, now, Kept::Use, ask).await?;
            if description.is_some() {
                details.push(VolumeDetails {
                    number,
                    name: None,
                    description,
                });
            }
        }
        Ok(details)
    }

    /// What the parts of the Wikidata item `series_item` give the volumes `wanted` asks for, the
    /// parts and their leads kept 30 days like any answer.
    async fn wikidata_volumes(
        &self,
        db: &Arc<Database>,
        series: &ClearedSeries,
        series_item: &str,
        wanted: &VolumesWanted,
        caller: Caller,
        now: SystemTime,
    ) -> Result<Vec<VolumeDetails>, AppErrors> {
        let kind = format!("parts.{PARTS_VERSION}");
        let key = request_key(series, &kind, series_item);
        let ask = wikidata::parts(&self.wikidata, series_item, caller);
        let parts = cached(db, series.provider(), key, now, Kept::Use, ask).await?;
        let wants_name = |part: &wikidata::Part| wanted.names.contains(&part.number);
        let wants_description = |part: &wikidata::Part| wanted.descriptions.contains(&part.number);
        let mut articles: Vec<String> = parts
            .iter()
            .filter(|part| wants_description(part))
            .filter_map(|part| part.article.clone())
            .collect();
        articles.sort();
        articles.dedup();
        let leads: HashMap<String, String> = if articles.is_empty() {
            HashMap::new()
        } else {
            let key = request_key(series, "leads", &articles.join("|"));
            let ask = wikidata::leads(&self.wikipedia, &articles, caller);
            cached(db, series.provider(), key, now, Kept::Use, ask).await?
        };
        Ok(parts
            .iter()
            .map(|part| VolumeDetails {
                number: part.number,
                name: part.name.clone().filter(|_| wants_name(part)),
                description: part
                    .article
                    .as_ref()
                    .filter(|_| wants_description(part))
                    .and_then(|article| leads.get(article).cloned()),
            })
            .filter(|volume| volume.name.is_some() || volume.description.is_some())
            .collect())
    }

    /// What Metron's issues give the volumes `wanted` asks for: the issue list of its series
    /// `external_id`, then the page of each issue a wanted volume's number has, smallest first —
    /// the list and each page kept 30 days like any answer. A run sends at most
    /// `MOST_ISSUES_ASKED` requests for pages, and the next run asks for the rest; a kept page costs
    /// none. An issue gone since the list was kept is passed over.
    async fn metron_volumes(
        &self,
        db: &Arc<Database>,
        series: &ClearedSeries,
        external_id: &str,
        wanted: &VolumesWanted,
        caller: Caller,
        now: SystemTime,
    ) -> Result<Vec<VolumeDetails>, AppErrors> {
        let key = self.key(series)?;
        let list = request_key(series, "issues", external_id);
        let ask = metron::issues(&self.metron, &key, external_id, caller);
        let issues: Vec<metron::Issue> =
            cached(db, series.provider(), list, now, Kept::Use, ask).await?;
        let wants_name = |number: i64| wanted.names.contains(&number);
        let wants_description = |number: i64| wanted.descriptions.contains(&number);
        let wanted_issues = issues
            .iter()
            .filter(|issue| wants_name(issue.number) || wants_description(issue.number));
        let mut asked = 0;
        let mut details = Vec::new();
        for issue in wanted_issues {
            if asked == MOST_ISSUES_ASKED {
                break;
            }
            let page = request_key(series, "issue", &issue.id.to_string());
            let ask = metron::issue(&self.metron, &key, issue.id, caller);
            let page: metron::IssueDetails =
                match kept_or_asked(db, series.provider(), page, now, Kept::Use, ask).await {
                    Ok((page, was_asked)) => {
                        asked += usize::from(was_asked);
                        page
                    }
                    Err(err)
                        if matches!(
                            err.module::<MetadataError>(),
                            Some(MetadataError::CandidateNotFound)
                        ) =>
                    {
                        asked += 1;
                        continue;
                    }
                    Err(err) => return Err(err),
                };
            let volume = VolumeDetails {
                number: issue.number,
                name: page.name.filter(|_| wants_name(issue.number)),
                description: page.description.filter(|_| wants_description(issue.number)),
            };
            if volume.name.is_some() || volume.description.is_some() {
                details.push(volume);
            }
        }
        Ok(details)
    }

    /// What Comic Vine's issues give the volumes `wanted` asks for: the issues of its volume
    /// `external_id`, which carry their names and descriptions, the list kept 30 days like any
    /// answer.
    async fn comicvine_volumes(
        &self,
        db: &Arc<Database>,
        series: &ClearedSeries,
        external_id: &str,
        wanted: &VolumesWanted,
        caller: Caller,
        now: SystemTime,
    ) -> Result<Vec<VolumeDetails>, AppErrors> {
        let key = self.key(series)?;
        let list = request_key(series, "issues", external_id);
        let ask = comicvine::issues(&self.comicvine_issues, &key, external_id, caller);
        let issues: Vec<comicvine::VolumeIssue> =
            cached(db, series.provider(), list, now, Kept::Use, ask).await?;
        Ok(issues
            .into_iter()
            .map(|issue| VolumeDetails {
                number: issue.number,
                name: issue.name.filter(|_| wanted.names.contains(&issue.number)),
                description: issue
                    .description
                    .filter(|_| wanted.descriptions.contains(&issue.number)),
            })
            .filter(|volume| volume.name.is_some() || volume.description.is_some())
            .collect())
    }

    /// The cover at `cover_url`, an address an entry of the series' provider gave, fetched from
    /// the provider's image host and checked to be a picture. `None` when it isn't, which is
    /// logged.
    pub async fn fetch_cover(
        &self,
        series: &ClearedSeries,
        cover_url: &str,
    ) -> Option<FetchedCover> {
        match series.provider() {
            MetadataProvider::AniList => self.anilist_covers.fetch(cover_url).await,
            MetadataProvider::MangaDex => self.mangadex_covers.fetch(cover_url).await,
            MetadataProvider::MangaUpdates => self.mangaupdates_covers.fetch(cover_url).await,
            // Each of its covers redirects to archive.org, and the server follows no redirect.
            MetadataProvider::OpenLibrary => None,
            // It names none.
            MetadataProvider::Wikidata => None,
            // Metron's series have no cover of their own.
            MetadataProvider::Metron => None,
            MetadataProvider::ComicVine => self.comicvine_covers.fetch(cover_url).await,
        }
    }

    /// Whether `cover_url` lies on the image host of the series' provider, scheme and port alike.
    pub fn is_on_image_host(&self, series: &ClearedSeries, cover_url: &str) -> bool {
        match series.provider() {
            MetadataProvider::AniList => self.anilist_covers.hosts(cover_url),
            MetadataProvider::MangaDex => self.mangadex_covers.hosts(cover_url),
            MetadataProvider::MangaUpdates => self.mangaupdates_covers.hosts(cover_url),
            MetadataProvider::OpenLibrary => self.openlibrary_covers.hosts(cover_url),
            MetadataProvider::ComicVine => self.comicvine_covers.hosts(cover_url),
            MetadataProvider::Wikidata | MetadataProvider::Metron => false,
        }
    }

    async fn search_online(
        &self,
        series: &ClearedSeries,
        query: &str,
        caller: Caller,
    ) -> Result<Vec<Candidate>, MetadataError> {
        match series.provider() {
            MetadataProvider::AniList => {
                anilist::search(&self.anilist, series, query, caller).await
            }
            MetadataProvider::MangaDex => {
                mangadex::search(&self.mangadex, series, query, caller).await
            }
            MetadataProvider::MangaUpdates => {
                mangaupdates::search(&self.mangaupdates, series, query, caller).await
            }
            MetadataProvider::OpenLibrary => {
                openlibrary::search(&self.openlibrary, query, caller).await
            }
            MetadataProvider::Wikidata => {
                wikidata::search(&self.wikidata, series, query, caller).await
            }
            MetadataProvider::Metron => {
                metron::search(&self.metron, &self.key(series)?, query, caller).await
            }
            MetadataProvider::ComicVine => {
                comicvine::search(&self.comicvine_search, &self.key(series)?, query, caller).await
            }
        }
    }

    async fn fetch_online(
        &self,
        series: &ClearedSeries,
        external_id: &str,
        caller: Caller,
    ) -> Result<Candidate, MetadataError> {
        match series.provider() {
            MetadataProvider::AniList => {
                anilist::fetch(&self.anilist, series, external_id, caller).await
            }
            MetadataProvider::MangaDex => {
                mangadex::fetch(&self.mangadex, series, external_id, caller).await
            }
            MetadataProvider::MangaUpdates => {
                mangaupdates::fetch(&self.mangaupdates, series, external_id, caller).await
            }
            MetadataProvider::OpenLibrary => {
                openlibrary::fetch(&self.openlibrary, external_id, caller).await
            }
            MetadataProvider::Wikidata => {
                wikidata::fetch(&self.wikidata, &self.wikipedia, series, external_id, caller).await
            }
            MetadataProvider::Metron => {
                metron::fetch(&self.metron, &self.key(series)?, external_id, caller).await
            }
            MetadataProvider::ComicVine => {
                let key = self.key(series)?;
                comicvine::fetch(&self.comicvine_volumes, &key, external_id, caller).await
            }
        }
    }

    /// The key of the series' provider, opened for a request; `ProviderKeyMissing` when none was
    /// set, or the one stored no longer opens.
    fn key(&self, series: &ClearedSeries) -> Result<ProviderKey, MetadataError> {
        series
            .sealed_key()
            .and_then(|sealed| self.keys.open(series.provider(), sealed.as_str()))
            .ok_or(MetadataError::ProviderKeyMissing)
    }
}

/// Raised whenever `Candidate` gains a field, so an answer kept without it is asked again.
const ANSWER_VERSION: u32 = 2;

/// The Metron issue pages one run sends requests for at most: Metron allows 5,000 requests a day,
/// and 50 at its pace take three minutes, so a fill pass over many series stays well inside that.
const MOST_ISSUES_ASKED: usize = 50;

/// Raised whenever `wikidata::Part` gains a field or parts are read otherwise — 3 since a link that
/// only redirects is no article — so parts kept before are asked again, while every other kept
/// answer stays.
const PARTS_VERSION: u32 = 3;

/// Raised whenever Wikidata's search reads its hits otherwise — 2 since it keeps an item titled
/// for every language alone — so its searches kept before are asked again, while every other
/// kept answer stays.
const WIKIDATA_SEARCH_VERSION: u32 = 2;

/// The key a lookup's answer is kept under: what was asked — `kind` — and `detail`. A lookup that
/// includes adult entries has keys of its own, as its answers differ, and so has one for other
/// library types through a provider that `answers_by_type`.
fn request_key(series: &ClearedSeries, kind: &str, detail: &str) -> String {
    let adult = if series.includes_adult() {
        "+adult"
    } else {
        ""
    };
    let types: String = if series.provider().answers_by_type() {
        series
            .library_types()
            .iter()
            .map(|library_type| format!("+{}", library_type.as_str()))
            .collect()
    } else {
        String::new()
    };
    format!("{kind}@{ANSWER_VERSION}{adult}{types}:{detail}")
}

/// Whether a lookup may be answered from what its provider answered within the last 30 days.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kept {
    /// A kept answer is used; the provider is asked only when there is none.
    Use,
    /// The provider is asked, and its answer replaces the kept one.
    Refresh,
}

/// The answer `provider` gave to `key` within 30 days before `now`, when `kept` allows; else
/// `ask`'s, which is kept. A failure isn't kept, so the next lookup asks again.
async fn cached<T>(
    db: &Arc<Database>,
    provider: MetadataProvider,
    key: String,
    now: SystemTime,
    kept: Kept,
    ask: impl Future<Output = Result<T, MetadataError>>,
) -> Result<T, AppErrors>
where
    T: Serialize + DeserializeOwned,
{
    Ok(kept_or_asked(db, provider, key, now, kept, ask).await?.0)
}

/// As [`cached`], with whether the provider was asked: `false` for a kept answer.
async fn kept_or_asked<T>(
    db: &Arc<Database>,
    provider: MetadataProvider,
    key: String,
    now: SystemTime,
    kept: Kept,
    ask: impl Future<Output = Result<T, MetadataError>>,
) -> Result<(T, bool), AppErrors>
where
    T: Serialize + DeserializeOwned,
{
    let now = convert_system_time_to_unix_time(now);
    let read_key = key.clone();
    let kept = match kept {
        Kept::Use => {
            Arc::clone(db)
                .read(move |conn| Ok(db_metadata::fresh(conn, provider, &read_key, now)?))
                .await?
        }
        Kept::Refresh => None,
    };
    if let Some(json) = kept {
        match serde_json::from_str(&json) {
            Ok(answer) => return Ok((answer, false)),
            // Kept by an older version, whose answers had another shape.
            Err(err) => tracing::warn!(
                "The kept answer to {key} can't be read, so it is asked again: {err}"
            ),
        }
    }

    let answer = ask.await?;
    match serde_json::to_string(&answer) {
        Ok(json) => {
            Arc::clone(db)
                .transact(move |conn| Ok(db_metadata::keep(conn, provider, &key, &json, now)?))
                .await?
        }
        Err(err) => tracing::error!("The answer to {key} can't be kept: {err}"),
    }
    Ok((answer, true))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        database_related_scripts::db_metadata::LIFETIME_SECONDS,
        test_support::{test_provider_keys, ProviderStub},
    };
    use axum::http::StatusCode;
    use bookserver_core::{
        error_types::DatabaseError,
        test_support::{memory_connection, module_error, TempDatabase},
    };
    use rusqlite::params;
    use std::time::UNIX_EPOCH;

    fn library(conn: &Connection, library_type: &str, sensitive: bool) -> i64 {
        conn.execute(
            "INSERT INTO library (library_name, library_type, is_sensitive) VALUES (?1, ?1, ?2)",
            params![library_type, sensitive],
        )
        .unwrap();
        conn.last_insert_rowid()
    }

    fn series(conn: &Connection, name: &str, sensitive: bool, libraries: &[i64]) -> i64 {
        conn.execute(
            "INSERT INTO series (name, match_key, is_sensitive) VALUES (?1, lower(?1), ?2)",
            params![name, sensitive],
        )
        .unwrap();
        let id = conn.last_insert_rowid();
        for library_id in libraries {
            conn.execute(
                "INSERT INTO library_elements (library_id, series_id) VALUES (?1, ?2)",
                [library_id, &id],
            )
            .unwrap();
        }
        id
    }

    fn refusal(result: Result<ClearedSeries, AppErrors>) -> AppErrors {
        result.expect_err("the series must be refused")
    }

    #[test]
    fn books_comics_and_manga_have_their_providers_default_first_and_no_other_type_yet() {
        for (library_type, expected) in [
            (
                LibraryType::Books,
                &[MetadataProvider::OpenLibrary, MetadataProvider::Wikidata][..],
            ),
            (
                LibraryType::Audiobooks,
                &[MetadataProvider::OpenLibrary, MetadataProvider::Wikidata],
            ),
            (
                LibraryType::Comics,
                &[
                    MetadataProvider::Wikidata,
                    MetadataProvider::Metron,
                    MetadataProvider::ComicVine,
                ],
            ),
            (
                LibraryType::Manga,
                &[
                    MetadataProvider::AniList,
                    MetadataProvider::MangaDex,
                    MetadataProvider::MangaUpdates,
                    MetadataProvider::Wikidata,
                    MetadataProvider::ComicVine,
                ],
            ),
            (LibraryType::Magazines, &[]),
            (LibraryType::Documents, &[]),
            (LibraryType::Others, &[]),
        ] {
            assert_eq!(providers_for(library_type), expected, "{library_type:?}");
        }
        assert!(MetadataProvider::AniList.search_is_whole());
        assert!(
            !MetadataProvider::MangaDex.search_is_whole(),
            "its score is apart"
        );
        assert!(
            !MetadataProvider::MangaUpdates.search_is_whole(),
            "its authors are apart"
        );
        assert!(!MetadataProvider::OpenLibrary.search_is_whole());
        assert!(
            !MetadataProvider::Wikidata.search_is_whole(),
            "its description is Wikipedia's"
        );
    }

    #[test]
    fn a_match_is_named_on_wikidata_by_its_providers_property_in_the_form_wikidata_keeps() {
        use MetadataProvider::*;
        let cases = [
            (AniList, "33807", Some(("P8731", "33807"))),
            (AniList, "0", None),
            (AniList, "33807 ", None),
            (MangaUpdates, "51239621230", Some(("P11149", "njeqwry"))),
            (MangaUpdates, "0", Some(("P11149", "0"))),
            (MangaUpdates, "35", Some(("P11149", "z"))),
            (MangaUpdates, "36", Some(("P11149", "10"))),
            (
                MangaUpdates,
                "18446744073709551615",
                Some(("P11149", "3w5e11264sgsf")),
            ),
            (MangaUpdates, "18446744073709551616", None),
            (MangaUpdates, "njeqwry", None),
            (ComicVine, "49901", Some(("P5905", "4050-49901"))),
            (ComicVine, "4050-49901", None),
            (OpenLibrary, "OL82563W", Some(("P648", "OL82563W"))),
            (OpenLibrary, "OL7353617M", None),
            (MangaDex, "a1c7c817-4e59-43b7-9365-09675a149a6f", None),
            (Metron, "1", None),
            (Wikidata, "Q8337", None),
        ];
        for (provider, external_id, expected) in cases {
            let statement = provider.wikidata_statement(external_id);
            assert_eq!(
                statement
                    .as_ref()
                    .map(|(property, value)| (*property, value.as_str())),
                expected,
                "{provider:?} {external_id:?}"
            );
        }
    }

    #[test]
    fn metron_takes_its_key_as_a_bearer_token_comic_vine_as_api_key_and_no_other_one_needs_any() {
        for provider in MetadataProvider::ALL {
            let expected = match provider {
                MetadataProvider::Metron => Some(KeyPlacement::Bearer),
                MetadataProvider::ComicVine => Some(KeyPlacement::Query("api_key")),
                _ => None,
            };
            assert_eq!(provider.key_placement(), expected, "{provider:?}");
            assert_eq!(provider.needs_key(), expected.is_some(), "{provider:?}");
        }
    }

    #[test]
    fn a_provider_is_stored_sent_and_read_back_under_one_name() {
        assert_eq!(MetadataProvider::AniList.as_str(), "anilist");
        assert_eq!(MetadataProvider::MangaDex.as_str(), "mangadex");
        assert_eq!(MetadataProvider::MangaUpdates.as_str(), "mangaupdates");
        assert_eq!(MetadataProvider::OpenLibrary.as_str(), "openlibrary");
        assert_eq!(MetadataProvider::Wikidata.as_str(), "wikidata");
        assert_eq!(MetadataProvider::Metron.as_str(), "metron");
        assert_eq!(MetadataProvider::ComicVine.as_str(), "comicvine");
        for provider in MetadataProvider::ALL {
            let sent = serde_json::to_value(provider).unwrap();
            assert_eq!(sent, provider.as_str(), "{provider:?}");
            assert_eq!(
                serde_json::from_value::<MetadataProvider>(sent).unwrap(),
                provider
            );
            assert_eq!(
                MetadataProvider::from_name(provider.as_str()),
                Some(provider)
            );
        }
        for unknown in ["goodreads", "AniList", "", " anilist"] {
            assert_eq!(MetadataProvider::from_name(unknown), None, "{unknown:?}");
        }
    }

    #[test]
    fn a_librarys_provider_is_its_choice_while_its_type_has_it_else_the_types_default() {
        use MetadataProvider::{AniList, OpenLibrary, Wikidata};
        for (library_type, chosen, expected) in [
            (LibraryType::Manga, None, Some(AniList)),
            (LibraryType::Manga, Some(AniList), Some(AniList)),
            (LibraryType::Manga, Some(Wikidata), Some(Wikidata)),
            (LibraryType::Books, None, Some(OpenLibrary)),
            (LibraryType::Books, Some(AniList), Some(OpenLibrary)),
            (LibraryType::Audiobooks, None, Some(OpenLibrary)),
            (LibraryType::Audiobooks, Some(Wikidata), Some(Wikidata)),
            (LibraryType::Comics, None, Some(Wikidata)),
            (LibraryType::Comics, Some(AniList), Some(Wikidata)),
            (LibraryType::Magazines, Some(Wikidata), None),
            (LibraryType::Documents, None, None),
        ] {
            assert_eq!(
                provider_of_library(library_type, chosen),
                expected,
                "{library_type:?} {chosen:?}"
            );
        }
    }

    #[test]
    fn the_provider_list_names_each_provider_once_with_the_types_it_describes() {
        assert_eq!(
            provider_list(),
            [
                (MetadataProvider::AniList, vec![LibraryType::Manga]),
                (MetadataProvider::MangaDex, vec![LibraryType::Manga]),
                (MetadataProvider::MangaUpdates, vec![LibraryType::Manga]),
                (MetadataProvider::Metron, vec![LibraryType::Comics]),
                (
                    MetadataProvider::ComicVine,
                    vec![LibraryType::Comics, LibraryType::Manga]
                ),
                (
                    MetadataProvider::OpenLibrary,
                    vec![LibraryType::Books, LibraryType::Audiobooks]
                ),
                (
                    MetadataProvider::Wikidata,
                    vec![
                        LibraryType::Books,
                        LibraryType::Audiobooks,
                        LibraryType::Comics,
                        LibraryType::Manga
                    ]
                ),
            ]
        );
    }

    #[test]
    fn books_audiobooks_comics_and_manga_take_volumes_from_wikidata_and_open_library_alone() {
        for library_type in LibraryType::ALL {
            let expected: &[MetadataProvider] = match library_type {
                LibraryType::Books
                | LibraryType::Audiobooks
                | LibraryType::Comics
                | LibraryType::Manga => {
                    &[MetadataProvider::Wikidata, MetadataProvider::OpenLibrary]
                }
                LibraryType::Magazines
                | LibraryType::Documents
                | LibraryType::Others
                | LibraryType::Music => &[],
            };
            assert_eq!(
                volume_sources_for(library_type),
                expected,
                "{library_type:?}"
            );
        }
    }

    #[test]
    fn a_series_may_be_asked_for_by_any_provider_its_libraries_types_have_its_own_listed_first() {
        let conn = memory_connection();
        let favourites = library(&conn, "books", false);
        let manga = library(&conn, "manga", false);
        let vinland = series(&conn, "Vinland Saga", false, &[favourites, manga]);
        let both = [
            MetadataProvider::AniList,
            MetadataProvider::MangaDex,
            MetadataProvider::MangaUpdates,
            MetadataProvider::ComicVine,
            MetadataProvider::OpenLibrary,
            MetadataProvider::Wikidata,
        ];

        let own = clear(&conn, vinland).unwrap();
        assert_eq!(own.provider(), MetadataProvider::AniList);
        assert_eq!(own.providers(), both);
        assert_eq!(own.library_types(), [LibraryType::Manga], "AniList's alone");

        let asked =
            clear_with_provider(&conn, vinland, Some(MetadataProvider::OpenLibrary)).unwrap();
        assert_eq!(asked.provider(), MetadataProvider::OpenLibrary);
        assert_eq!(asked.providers(), both, "its own still first");
        assert_eq!(asked.name(), "Vinland Saga");
        assert_eq!(asked.library_types(), [LibraryType::Books]);

        let wikidata =
            clear_with_provider(&conn, vinland, Some(MetadataProvider::Wikidata)).unwrap();
        assert_eq!(
            wikidata.library_types(),
            [LibraryType::Books, LibraryType::Manga],
            "every type of its libraries that Wikidata describes"
        );
    }

    #[test]
    fn a_provider_none_of_the_series_libraries_types_has_is_refused_but_only_after_sensitivity() {
        let conn = memory_connection();
        let books = library(&conn, "books", false);
        let documents = library(&conn, "documents", false);
        let gatsby = series(&conn, "The Great Gatsby", false, &[books]);
        let letters = series(&conn, "Letters", false, &[documents]);
        let tax = series(&conn, "Tax forms", true, &[books]);

        for id in [gatsby, letters] {
            assert!(matches!(
                refusal(clear_with_provider(
                    &conn,
                    id,
                    Some(MetadataProvider::AniList)
                ))
                .module::<MetadataError>(),
                Some(MetadataError::InvalidProvider)
            ));
        }
        assert_eq!(
            clear(&conn, gatsby).unwrap().providers(),
            [MetadataProvider::OpenLibrary, MetadataProvider::Wikidata]
        );
        assert!(
            matches!(
                refusal(clear_with_provider(
                    &conn,
                    tax,
                    Some(MetadataProvider::AniList)
                ))
                .module::<MetadataError>(),
                Some(MetadataError::SensitiveItem)
            ),
            "never tells which providers a sensitive series has"
        );
    }

    #[test]
    fn a_series_volumes_may_be_described_by_its_types_volume_sources_whatever_it_is_looked_up_by() {
        let conn = memory_connection();
        let manga = library(&conn, "manga", false);
        let documents = library(&conn, "documents", false);
        let vinland = series(&conn, "Vinland Saga", false, &[manga]);
        let letters = series(&conn, "Letters", false, &[documents]);
        let secret = series(&conn, "Secret", true, &[manga]);
        let invalid = |cleared| {
            matches!(
                refusal(cleared).module::<MetadataError>(),
                Some(MetadataError::InvalidProvider)
            )
        };

        let open_library =
            clear_for_volumes(&conn, vinland, MetadataProvider::OpenLibrary).unwrap();
        assert_eq!(open_library.provider(), MetadataProvider::OpenLibrary);
        assert_eq!(open_library.library_types(), [LibraryType::Manga]);
        assert_eq!(open_library.name(), "Vinland Saga");
        let wikidata = clear_for_volumes(&conn, vinland, MetadataProvider::Wikidata).unwrap();
        assert_eq!(wikidata.library_types(), [LibraryType::Manga]);

        assert!(
            invalid(clear_with_provider(
                &conn,
                vinland,
                Some(MetadataProvider::OpenLibrary)
            )),
            "it still doesn't look a manga series up"
        );
        assert!(
            invalid(clear_for_volumes(&conn, vinland, MetadataProvider::AniList)),
            "a series' own provider describes its volumes through its match"
        );
        for provider in [MetadataProvider::Wikidata, MetadataProvider::OpenLibrary] {
            assert!(invalid(clear_for_volumes(&conn, letters, provider)));
        }
        assert!(matches!(
            refusal(clear_for_volumes(&conn, secret, MetadataProvider::AniList))
                .module::<MetadataError>(),
            Some(MetadataError::SensitiveItem)
        ));
    }

    #[test]
    fn a_provider_that_answers_only_with_a_key_is_refused_until_one_is_set_but_after_sensitivity() {
        let conn = memory_connection();
        let comics = library(&conn, "comics", false);
        let saga = series(&conn, "Saga", false, &[comics]);
        let secret = series(&conn, "Secret", true, &[comics]);
        let metron = Some(MetadataProvider::Metron);

        assert!(matches!(
            refusal(clear_with_provider(&conn, saga, metron)).module::<MetadataError>(),
            Some(MetadataError::ProviderKeyMissing)
        ));
        assert!(matches!(
            refusal(clear_with_provider(&conn, secret, metron)).module::<MetadataError>(),
            Some(MetadataError::SensitiveItem)
        ));
        let own = clear(&conn, saga).unwrap();
        assert_eq!(
            own.provider(),
            MetadataProvider::Wikidata,
            "it takes no key"
        );
        assert!(own.sealed_key().is_none());

        db_metadata::keep_key(&conn, MetadataProvider::Metron, "c2VhbGVkIGtleQ==", 1).unwrap();
        let cleared = clear_with_provider(&conn, saga, metron).unwrap();

        assert_eq!(
            cleared.sealed_key().map(SealedKey::as_str),
            Some("c2VhbGVkIGtleQ==")
        );
        assert!(!format!("{cleared:?}").contains("c2VhbGVkIGtleQ=="));
    }

    #[test]
    fn a_manga_series_may_be_looked_up_through_comic_vine_once_its_key_is_set() {
        let conn = memory_connection();
        let manga = library(&conn, "manga", false);
        let vinland = series(&conn, "Vinland Saga", false, &[manga]);
        let comicvine = Some(MetadataProvider::ComicVine);

        assert!(matches!(
            refusal(clear_with_provider(&conn, vinland, comicvine)).module::<MetadataError>(),
            Some(MetadataError::ProviderKeyMissing)
        ));
        assert!(matches!(
            refusal(clear_with_provider(
                &conn,
                vinland,
                Some(MetadataProvider::Metron)
            ))
            .module::<MetadataError>(),
            Some(MetadataError::InvalidProvider)
        ));

        db_metadata::keep_key(&conn, MetadataProvider::ComicVine, "c2VhbGVkIGtleQ==", 1).unwrap();
        let cleared = clear_with_provider(&conn, vinland, comicvine).unwrap();

        assert_eq!(cleared.provider(), MetadataProvider::ComicVine);
        assert_eq!(cleared.library_types(), [LibraryType::Manga]);
        assert_eq!(
            cleared.providers()[0],
            MetadataProvider::AniList,
            "AniList stays the library's own"
        );
    }

    #[test]
    fn a_manga_library_that_chose_mangadex_looks_its_series_up_there() {
        let conn = memory_connection();
        let manga = library(&conn, "manga", false);
        let berserk = series(&conn, "Berserk", false, &[manga]);
        conn.execute(
            "UPDATE library SET metadata_provider = 'mangadex' WHERE id = ?1",
            [manga],
        )
        .unwrap();

        let cleared = clear(&conn, berserk).unwrap();

        assert_eq!(cleared.provider(), MetadataProvider::MangaDex);
        assert_eq!(
            cleared.providers(),
            [
                MetadataProvider::MangaDex,
                MetadataProvider::AniList,
                MetadataProvider::MangaUpdates,
                MetadataProvider::ComicVine,
                MetadataProvider::Wikidata,
            ],
            "its own first"
        );
    }

    #[tokio::test]
    async fn a_mangadex_cover_is_fetched_by_the_server_and_never_left_to_the_app() {
        let temp = TempDatabase::open();
        let png = bookserver_core::test_support::encoded_image(image::ImageFormat::Png, 2, 3);
        let images = ProviderStub::answering(StatusCode::OK, &[], &png).await;
        let providers =
            MetadataProviders::at_with_covers(&images.url, &images.url, Duration::from_secs(5));
        let berserk = temp
            .db
            .setup_new_transaction(|conn| {
                let manga = library(conn, "manga", false);
                let id = series(conn, "Berserk", false, &[manga]);
                clear_with_provider(conn, id, Some(MetadataProvider::MangaDex))
            })
            .unwrap();
        let address = format!("{}/covers/x/cover.jpg.512.jpg", images.url);

        assert!(providers.is_on_image_host(&berserk, &address));
        assert!(providers.fetch_cover(&berserk, &address).await.is_some());
        assert!(!MetadataProvider::MangaDex.covers_reach_the_app());
        for provider in [
            MetadataProvider::AniList,
            MetadataProvider::MangaUpdates,
            MetadataProvider::OpenLibrary,
        ] {
            assert!(provider.covers_reach_the_app(), "{provider:?}");
        }
    }

    #[test]
    fn a_stored_choice_the_librarys_type_lacks_or_no_provider_has_leaves_the_types_default() {
        let conn = memory_connection();
        let books = library(&conn, "books", false);
        let gatsby = series(&conn, "The Great Gatsby", false, &[books]);

        for stored in ["anilist", "goodreads"] {
            conn.execute(
                "UPDATE library SET metadata_provider = ?1 WHERE id = ?2",
                params![stored, books],
            )
            .unwrap();

            assert_eq!(
                clear(&conn, gatsby).unwrap().provider(),
                MetadataProvider::OpenLibrary,
                "{stored}"
            );
        }
    }

    #[test]
    fn a_series_in_libraries_of_two_providers_types_is_looked_up_through_the_more_specialised() {
        let conn = memory_connection();
        let favourites = library(&conn, "books", false);
        let manga = library(&conn, "manga", false);
        let documents = library(&conn, "documents", false);
        let vinland = series(&conn, "Vinland Saga", false, &[favourites, manga]);
        let gatsby = series(&conn, "The Great Gatsby", false, &[documents, favourites]);

        assert_eq!(
            clear(&conn, vinland).unwrap().provider(),
            MetadataProvider::AniList,
            "manga before books, whichever library came first"
        );
        assert_eq!(
            clear(&conn, gatsby).unwrap().provider(),
            MetadataProvider::OpenLibrary
        );
    }

    #[test]
    fn a_manga_series_is_cleared_for_anilist_under_its_name() {
        let conn = memory_connection();
        let manga = library(&conn, "manga", false);
        let berserk = series(&conn, "Berserk", false, &[manga]);

        let cleared = clear(&conn, berserk).unwrap();

        assert_eq!(cleared.series_id(), berserk);
        assert_eq!(cleared.name(), "Berserk");
        assert_eq!(cleared.provider(), MetadataProvider::AniList);
        assert!(
            !cleared.includes_adult(),
            "off unless a library turns it on"
        );
    }

    #[test]
    fn a_series_includes_adult_entries_when_one_of_its_libraries_has_them_on() {
        let conn = memory_connection();
        let manga = library(&conn, "manga", false);
        let favourites = library(&conn, "others", false);
        let berserk = series(&conn, "Berserk", false, &[manga, favourites]);
        conn.execute(
            "UPDATE library SET adult_metadata = 1 WHERE id = ?1",
            [favourites],
        )
        .unwrap();

        let cleared = clear(&conn, berserk).unwrap();

        assert!(cleared.includes_adult());
        assert_eq!(cleared.provider(), MetadataProvider::AniList);
    }

    #[test]
    fn a_library_of_a_type_without_a_provider_beside_a_manga_one_changes_nothing() {
        let conn = memory_connection();
        let favourites = library(&conn, "others", false);
        let manga = library(&conn, "manga", false);
        let berserk = series(&conn, "Berserk", false, &[favourites, manga]);

        assert_eq!(
            clear(&conn, berserk).unwrap().provider(),
            MetadataProvider::AniList
        );
    }

    #[test]
    fn a_series_marked_sensitive_or_in_a_sensitive_library_is_refused() {
        let conn = memory_connection();
        let manga = library(&conn, "manga", false);
        let private = library(&conn, "manga", true);
        let marked = series(&conn, "Marked", true, &[manga]);
        let shared = series(&conn, "Shared", false, &[manga, private]);
        // Refused as sensitive before its missing provider is even looked for.
        let loose = series(&conn, "Loose", true, &[]);

        for (id, why) in [
            (marked, "its own flag"),
            (shared, "one of its two libraries"),
            (loose, "in no library"),
        ] {
            assert!(
                matches!(
                    refusal(clear(&conn, id)).module::<MetadataError>(),
                    Some(MetadataError::SensitiveItem)
                ),
                "{why}"
            );
        }
    }

    #[test]
    fn a_series_in_no_library_or_only_in_libraries_without_a_provider_has_none() {
        let conn = memory_connection();
        let documents = library(&conn, "documents", false);
        let magazines = library(&conn, "magazines", false);
        let loose = series(&conn, "Loose", false, &[]);
        let novel = series(&conn, "Novel", false, &[documents, magazines]);

        for id in [loose, novel] {
            assert!(matches!(
                refusal(clear(&conn, id)).module::<MetadataError>(),
                Some(MetadataError::NoProvider)
            ));
        }
    }

    #[test]
    fn an_unknown_series_is_not_found() {
        let conn = memory_connection();

        assert!(matches!(
            refusal(clear(&conn, 42)),
            AppErrors::Database(DatabaseError::EntryNotFound)
        ));
    }

    fn titled(title: &str, alternative_titles: &[&str]) -> Candidate {
        Candidate {
            external_id: "1".to_string(),
            title: title.to_string(),
            alternative_titles: alternative_titles.iter().map(|t| t.to_string()).collect(),
            start_year: None,
            end_year: None,
            description: None,
            cover_url: None,
            authors: vec![],
            tags: vec![],
            score: None,
        }
    }

    #[test]
    fn a_candidate_matches_a_name_exactly_by_any_of_its_titles_ignoring_case_and_composition() {
        let candidate = titled("Attack on Titan", &["Shingeki no Kyojin", "Ärger"]);

        for name in [
            "Attack on Titan",
            " ATTACK ON TITAN ",
            "shingeki no kyojin",
            // "Ä" written as "A" and a combining diaeresis, as older macOS disks store it.
            "A\u{308}rger",
        ] {
            assert_eq!(candidate.title_match(name), TitleMatch::Exact, "{name:?}");
        }
        for name in ["Attack on Titan 2", "Shingeki", "Attack on", ""] {
            assert_eq!(candidate.title_match(name), TitleMatch::None, "{name:?}");
        }
    }

    #[test]
    fn a_candidate_matches_a_name_loosely_when_only_spaces_punctuation_or_symbols_differ() {
        let kaguya = titled(
            "Kaguya-sama: Love Is War",
            &["かぐや様は告らせたい～天才たちの恋愛頭脳戦～"],
        );

        for name in [
            "Kaguya sama Love Is War",
            "kaguyasamaloveiswar",
            "KAGUYA-SAMA - LOVE IS WAR!",
            "Kaguya  sama:  Love Is War",
            // Japanese keeps its letters; only the wave dashes, symbols, are left out.
            "かぐや様は告らせたい 天才たちの恋愛頭脳戦",
        ] {
            assert_eq!(kaguya.title_match(name), TitleMatch::Loose, "{name:?}");
        }
        for name in [
            "Kaguya sama",
            "Kaguya sama Love Is War 2",
            // Accents are letters of their own, not punctuation.
            "Kaguya säma Love Is War",
            "かぐや様",
        ] {
            assert_eq!(kaguya.title_match(name), TitleMatch::None, "{name:?}");
        }
    }

    #[test]
    fn an_exact_title_outranks_a_loose_one_of_the_same_candidate() {
        let candidate = titled("One-Punch Man", &["One Punch Man"]);

        assert_eq!(candidate.title_match("one punch man"), TitleMatch::Exact);
        assert_eq!(candidate.title_match("onepunchman"), TitleMatch::Loose);
        assert!(TitleMatch::Exact > TitleMatch::Loose && TitleMatch::Loose > TitleMatch::None);
    }

    #[test]
    fn a_name_without_letters_or_digits_matches_only_exactly() {
        let shouting = titled("!!!", &[]);

        assert_eq!(shouting.title_match(" !!! "), TitleMatch::Exact);
        for name in ["?!", "! ! !", "", "   "] {
            assert_eq!(shouting.title_match(name), TitleMatch::None, "{name:?}");
        }
    }

    const SEARCH_ANSWER: &str =
        r#"{"data":{"Page":{"media":[{"id":30002,"title":{"romaji":"Berserk"}}]}}}"#;
    const ENTRY_ANSWER: &str = r#"{"data":{"Media":{"id":30002,"title":{"romaji":"Berserk"}}}}"#;
    const T: u64 = 1_800_000_000;

    fn at(seconds: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(seconds)
    }

    /// A series in a manga library of `temp`, cleared as every lookup's series is.
    fn cleared_in(temp: &TempDatabase, includes_adult: bool) -> ClearedSeries {
        temp.db
            .setup_new_transaction(|conn| {
                let manga = library(conn, "manga", false);
                conn.execute(
                    "UPDATE library SET adult_metadata = ?1 WHERE id = ?2",
                    params![includes_adult, manga],
                )
                .unwrap();
                let berserk = series(conn, "Berserk", false, &[manga]);
                clear(conn, berserk)
            })
            .unwrap()
    }

    /// Every kept answer: its key, its response and when it was fetched.
    fn kept(temp: &TempDatabase) -> Vec<(String, String, i64)> {
        temp.db
            .read_now(|conn| {
                Ok(conn
                    .prepare(
                        "SELECT request_key, response, fetched_at FROM metadata_cache \
                         ORDER BY request_key",
                    )
                    .unwrap()
                    .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
                    .unwrap()
                    .collect::<Result<_, _>>()
                    .unwrap())
            })
            .unwrap()
    }

    #[tokio::test]
    async fn a_search_asked_again_within_30_days_is_answered_from_the_cache() {
        let temp = TempDatabase::open();
        let stub = ProviderStub::answering(StatusCode::OK, &[], SEARCH_ANSWER).await;
        let providers = MetadataProviders::at(&stub.url, Duration::from_secs(5));
        let berserk = cleared_in(&temp, false);
        let search = |query: &'static str, now| {
            providers.search(&temp.db, &berserk, query, Caller::Admin, Kept::Use, now)
        };

        let first = search("Berserk", at(T)).await.unwrap();
        let again = search(" BERSERK ", at(T + LIFETIME_SECONDS as u64 - 1))
            .await
            .unwrap();

        assert_eq!(stub.requests().len(), 1, "the second came from the cache");
        assert_eq!(again, first);
        assert_eq!(first[0].external_id, "30002");
        assert_eq!(kept(&temp)[0].0, "search@2:berserk");

        search("Berserk", at(T + LIFETIME_SECONDS as u64))
            .await
            .unwrap();

        assert_eq!(stub.requests().len(), 2, "30 days on, it is asked again");
        let kept = kept(&temp);
        assert_eq!(kept.len(), 1, "and replaces the old answer");
        assert_eq!(kept[0].2, (T + LIFETIME_SECONDS as u64) as i64);
    }

    #[tokio::test]
    async fn a_refreshing_lookup_asks_although_an_answer_is_kept_and_replaces_it() {
        let temp = TempDatabase::open();
        let stub = ProviderStub::answering(StatusCode::OK, &[], SEARCH_ANSWER).await;
        let providers = MetadataProviders::at(&stub.url, Duration::from_secs(5));
        let berserk = cleared_in(&temp, false);
        let older = serde_json::to_string(&vec![titled("Kept earlier", &[])]).unwrap();
        temp.db
            .setup_new_transaction(move |conn| {
                Ok(db_metadata::keep(
                    conn,
                    MetadataProvider::AniList,
                    "search@2:berserk",
                    &older,
                    T as i64,
                )?)
            })
            .unwrap();
        let search = |answer_from, now| {
            providers.search(
                &temp.db,
                &berserk,
                "Berserk",
                Caller::Admin,
                answer_from,
                now,
            )
        };

        let from_cache = search(Kept::Use, at(T + 1)).await.unwrap();
        assert_eq!(from_cache[0].title, "Kept earlier");
        assert!(stub.requests().is_empty());

        let refreshed = search(Kept::Refresh, at(T + 2)).await.unwrap();
        assert_eq!(refreshed[0].external_id, "30002");
        assert_eq!(stub.requests().len(), 1);
        let rows = kept(&temp);
        assert_eq!(rows.len(), 1, "replaced, not added");
        assert!(rows[0].1.contains("\"30002\""), "{}", rows[0].1);
        assert_eq!(rows[0].2, (T + 2) as i64);
    }

    #[tokio::test]
    async fn a_refreshing_fetch_asks_for_an_entry_although_it_is_kept() {
        let temp = TempDatabase::open();
        let stub = ProviderStub::answering(StatusCode::OK, &[], ENTRY_ANSWER).await;
        let providers = MetadataProviders::at(&stub.url, Duration::from_secs(5));
        let berserk = cleared_in(&temp, false);
        let fetch = |answer_from| {
            providers.fetch(
                &temp.db,
                &berserk,
                "30002",
                Caller::Admin,
                answer_from,
                at(T),
            )
        };

        fetch(Kept::Use).await.unwrap();
        fetch(Kept::Use).await.unwrap();
        assert_eq!(stub.requests().len(), 1, "the second came from the cache");

        fetch(Kept::Refresh).await.unwrap();
        assert_eq!(stub.requests().len(), 2);
    }

    #[tokio::test]
    async fn an_entry_is_kept_by_its_id_and_a_failure_is_not_kept() {
        let temp = TempDatabase::open();
        let found = ProviderStub::answering(StatusCode::OK, &[], ENTRY_ANSWER).await;
        let berserk = cleared_in(&temp, false);
        let providers = MetadataProviders::at(&found.url, Duration::from_secs(5));
        for _ in 0..2 {
            let entry = providers
                .fetch(&temp.db, &berserk, "30002", Caller::Admin, Kept::Use, at(T))
                .await
                .unwrap();
            assert_eq!(entry.title, "Berserk");
        }
        assert_eq!(found.requests().len(), 1);

        let missing =
            ProviderStub::answering(StatusCode::NOT_FOUND, &[], r#"{"data":{"Media":null}}"#).await;
        let providers = MetadataProviders::at(&missing.url, Duration::from_secs(5));
        for _ in 0..2 {
            let result = providers
                .fetch(&temp.db, &berserk, "1", Caller::Admin, Kept::Use, at(T))
                .await;
            assert!(matches!(
                module_error::<MetadataError>(&result),
                Some(MetadataError::CandidateNotFound)
            ));
        }
        assert_eq!(missing.requests().len(), 2, "asked again each time");
        let keys: Vec<String> = kept(&temp).into_iter().map(|row| row.0).collect();
        assert_eq!(keys, ["entry@2:30002"]);
    }

    #[tokio::test]
    async fn a_lookup_that_includes_adult_entries_keeps_answers_of_its_own() {
        let temp = TempDatabase::open();
        let stub = ProviderStub::answering(StatusCode::OK, &[], SEARCH_ANSWER).await;
        let providers = MetadataProviders::at(&stub.url, Duration::from_secs(5));

        for includes_adult in [false, true] {
            let series = cleared_in(&temp, includes_adult);
            providers
                .search(
                    &temp.db,
                    &series,
                    "Berserk",
                    Caller::Admin,
                    Kept::Use,
                    at(T),
                )
                .await
                .unwrap();
        }

        assert_eq!(stub.requests().len(), 2);
        let keys: Vec<String> = kept(&temp).into_iter().map(|row| row.0).collect();
        assert_eq!(keys, ["search@2+adult:berserk", "search@2:berserk"]);
    }

    #[tokio::test]
    async fn a_wikidata_search_keeps_answers_of_its_own_for_each_set_of_library_types() {
        let temp = TempDatabase::open();
        let stub = ProviderStub::answering(StatusCode::OK, &[], r#"{"batchcomplete":true}"#).await;
        let providers = MetadataProviders::at(&stub.url, Duration::from_secs(5));
        let [novel, manga, omnibus] = temp
            .db
            .setup_new_transaction(|conn| {
                let books = library(conn, "books", false);
                let manga = library(conn, "manga", false);
                let wikidata = |id| clear_with_provider(conn, id, Some(MetadataProvider::Wikidata));
                Ok([
                    wikidata(series(conn, "Berserk (novel)", false, &[books]))?,
                    wikidata(series(conn, "Berserk", false, &[manga]))?,
                    wikidata(series(conn, "Berserk omnibus", false, &[books, manga]))?,
                ])
            })
            .unwrap();

        for series in [&novel, &manga, &omnibus, &manga] {
            providers
                .search(&temp.db, series, "Berserk", Caller::Admin, Kept::Use, at(T))
                .await
                .unwrap();
        }

        assert_eq!(
            stub.requests().len(),
            3,
            "the manga's second came from the cache"
        );
        let keys: Vec<String> = kept(&temp).into_iter().map(|row| row.0).collect();
        assert_eq!(
            keys,
            [
                "search.2@2+books+manga:berserk",
                "search.2@2+books:berserk",
                "search.2@2+manga:berserk"
            ]
        );
    }

    #[tokio::test]
    async fn a_kept_answer_that_cannot_be_read_is_asked_again_and_replaced() {
        let temp = TempDatabase::open();
        let stub = ProviderStub::answering(StatusCode::OK, &[], SEARCH_ANSWER).await;
        let providers = MetadataProviders::at(&stub.url, Duration::from_secs(5));
        let berserk = cleared_in(&temp, false);
        temp.db
            .setup_new_transaction(|conn| {
                Ok(db_metadata::keep(
                    conn,
                    MetadataProvider::AniList,
                    "search@2:berserk",
                    r#"[{"id":"an older shape"}]"#,
                    T as i64,
                )?)
            })
            .unwrap();

        let found = providers
            .search(
                &temp.db,
                &berserk,
                "Berserk",
                Caller::Admin,
                Kept::Use,
                at(T),
            )
            .await
            .unwrap();

        assert_eq!(found[0].title, "Berserk");
        assert_eq!(stub.requests().len(), 1);
        let kept = kept(&temp);
        assert_eq!(kept.len(), 1);
        assert!(
            kept[0].1.contains("\"external_id\":\"30002\""),
            "{}",
            kept[0].1
        );
    }

    #[tokio::test]
    async fn an_answer_kept_before_candidates_had_a_score_is_asked_again() {
        let temp = TempDatabase::open();
        let stub = ProviderStub::answering(StatusCode::OK, &[], SEARCH_ANSWER).await;
        let providers = MetadataProviders::at(&stub.url, Duration::from_secs(5));
        let berserk = cleared_in(&temp, false);
        temp.db
            .setup_new_transaction(|conn| {
                let older = r#"[{"external_id":"30002","title":"Berserk","alternative_titles":[],
                    "start_year":null,"end_year":null,"description":null,"cover_url":null,
                    "authors":[],"tags":[]}]"#;
                Ok(db_metadata::keep(
                    conn,
                    MetadataProvider::AniList,
                    "search:berserk",
                    older,
                    T as i64,
                )?)
            })
            .unwrap();

        providers
            .search(
                &temp.db,
                &berserk,
                "Berserk",
                Caller::Admin,
                Kept::Use,
                at(T),
            )
            .await
            .unwrap();

        assert_eq!(stub.requests().len(), 1, "the older answer isn't used");
        let keys: Vec<String> = kept(&temp).into_iter().map(|row| row.0).collect();
        assert_eq!(keys, ["search:berserk", "search@2:berserk"]);
    }

    /// A series in a new library of `library_type` of `temp`, cleared.
    fn cleared_of_type(temp: &TempDatabase, library_type: &'static str) -> ClearedSeries {
        temp.db
            .setup_new_transaction(move |conn| {
                let library = library(conn, library_type, false);
                let id = series(conn, library_type, false, &[library]);
                clear(conn, id)
            })
            .unwrap()
    }

    #[tokio::test]
    async fn every_request_names_the_server_and_only_open_librarys_names_the_contact() {
        let temp = TempDatabase::open();
        let stub = ProviderStub::answering(
            StatusCode::OK,
            &[],
            r#"{"data":{"Page":{"media":[]}},"docs":[]}"#,
        )
        .await;
        let manga = cleared_of_type(&temp, "manga");
        let books = cleared_of_type(&temp, "books");
        let name = http::USER_AGENT_NAME;
        assert!(name.starts_with("bookserver/"), "{name}");

        for (contact, from_open_library) in [
            (None, name.to_string()),
            (
                Some("admin@example.org"),
                format!("{name} (admin@example.org)"),
            ),
        ] {
            let providers =
                MetadataProviders::at_with(&stub.url, &stub.url, contact, Duration::from_secs(5));
            for (series, query) in [(&manga, "Berserk"), (&books, "Gatsby")] {
                // A query of its own, so neither answer comes from the cache.
                let query = format!("{query} {contact:?}");
                providers
                    .search(&temp.db, series, &query, Caller::Admin, Kept::Use, at(T))
                    .await
                    .unwrap();
            }
            let seen = stub.seen();
            let [.., anilist, open_library] = seen.as_slice() else {
                panic!("two requests");
            };
            assert_eq!(anilist.user_agent.as_deref(), Some(name), "{contact:?}");
            assert_eq!(
                open_library.user_agent.as_deref(),
                Some(from_open_library.as_str()),
                "{contact:?}"
            );
        }
    }

    #[tokio::test]
    async fn an_open_library_cover_is_never_fetched_though_it_lies_on_the_image_host() {
        let temp = TempDatabase::open();
        let png = bookserver_core::test_support::encoded_image(image::ImageFormat::Png, 2, 3);
        let images = ProviderStub::answering(StatusCode::OK, &[], &png).await;
        let providers =
            MetadataProviders::at_with_covers(&images.url, &images.url, Duration::from_secs(5));
        let books = cleared_of_type(&temp, "books");
        let manga = cleared_of_type(&temp, "manga");
        let address = format!("{}/b/id/1-L.jpg", images.url);

        assert!(providers.is_on_image_host(&books, &address));
        assert!(providers.fetch_cover(&books, &address).await.is_none());
        assert!(images.seen().is_empty());
        assert!(
            providers.fetch_cover(&manga, &address).await.is_some(),
            "the same address from AniList is fetched"
        );
        assert_eq!(images.seen().len(), 1);
    }

    #[test]
    fn with_a_contact_open_library_and_wikimedia_name_it_and_go_faster_and_anilist_neither() {
        let anonymous =
            MetadataProviders::new(Contact::new(None, None), test_provider_keys()).unwrap();
        let named = MetadataProviders::new(
            Contact::new(Some("admin@example.org".to_string()), None),
            test_provider_keys(),
        )
        .unwrap();
        let contact = format!("{} (admin@example.org)", http::USER_AGENT_NAME);
        let named_at_its_pace = |providers: &MetadataProviders, named: bool| {
            let (agent, open_library, wikimedia) = if named {
                (
                    Some(contact.clone()),
                    Duration::from_millis(334),
                    Duration::from_secs(1),
                )
            } else {
                (None, Duration::from_secs(1), Duration::from_secs(7))
            };
            assert_eq!(providers.openlibrary.interval(), open_library);
            assert_eq!(providers.openlibrary.own_user_agent(), agent);
            for endpoint in [&providers.wikidata, &providers.wikipedia] {
                assert_eq!(endpoint.interval(), wikimedia);
                assert_eq!(endpoint.own_user_agent(), agent);
            }
        };

        named_at_its_pace(&anonymous, false);
        named_at_its_pace(&named, true);
        anonymous
            .clone()
            .contact()
            .set_in_app(Some("admin@example.org".to_string()));
        named_at_its_pace(&anonymous, true);
        anonymous.contact().set_in_app(None);
        named_at_its_pace(&anonymous, false);
        for providers in [&anonymous, &named] {
            assert!(providers.wikidata.shares_turns_with(&providers.wikipedia));
            let comicvine = [
                &providers.comicvine_search,
                &providers.comicvine_volumes,
                &providers.comicvine_issues,
            ];
            for (index, endpoint) in comicvine.iter().enumerate() {
                assert_eq!(endpoint.interval(), Duration::from_secs(20));
                for other in &comicvine[index + 1..] {
                    assert!(
                        !endpoint.shares_turns_with(other),
                        "Comic Vine counts each resource apart"
                    );
                }
            }
            assert_eq!(providers.metron.interval(), Duration::from_millis(3_500));
            assert_eq!(providers.anilist.interval(), Duration::from_secs(2));
            assert_eq!(providers.anilist.own_user_agent(), None);
        }
    }
}
