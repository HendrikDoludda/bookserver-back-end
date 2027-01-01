//! One movie or show looked up: found at TMDB, or a show at TVmaze, where that is certain,
//! described, and a show's seasons with it. Used by the bulk pass and by an admin who chooses an entry.

use std::{
    collections::{BTreeMap, HashMap},
    future::Future,
    sync::Arc,
    time::SystemTime,
};

use super::{
    clear::{clear, ClearedWork},
    described::{Details, EntryId, EpisodeDetails, Hit, Hits, ListedSeason, SeasonDetails},
    tmdb::{Language, Tmdb},
    tvmaze::{Site, TvMaze},
    WorkId,
};
use crate::{
    database_related_scripts::db_video_metadata::{
        self, DueEpisode, DueSeason, Match, TMDB_ASKED_AGAIN_AFTER,
    },
    video_errors::VideoMetadataError,
    video_models::{MatchedBy, Source},
};
use bookserver_core::{
    db::{convert_system_time_to_unix_time, Database},
    error_types::{AppErrors, DatabaseError},
    providers::{cache::Kept, http::Caller, ProviderError},
    scanner::{cover_image_retriever::Covers, scan::match_key},
};

/// How many of a search's shows TVmaze is asked the other titles of.
const MOST_ASKED_FOR_TITLES: usize = 3;

/// What a lookup works with, and for whom it waits for a source's next turn.
#[derive(Clone)]
pub struct LookUp {
    pub db: Arc<Database>,
    pub covers: Covers,
    pub tmdb: Tmdb,
    pub tvmaze: TvMaze,
    pub caller: Caller,
}

/// What looking up one title came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Matched,
    Unmatched,
    /// Deleted, changed by an admin, or its library marked sensitive while it was looked up.
    Skipped,
    /// A source failed — when it throttled, a second time — or none may be asked any more.
    ProviderFailed,
    /// Something else failed: the database, mostly.
    Failed,
}

impl From<AppErrors> for Outcome {
    fn from(err: AppErrors) -> Self {
        match err.module::<VideoMetadataError>() {
            Some(
                VideoMetadataError::Provider(_)
                | VideoMetadataError::KeyMissing
                | VideoMetadataError::SwitchedOff,
            ) => Outcome::ProviderFailed,
            Some(VideoMetadataError::SensitiveLibrary) => Outcome::Skipped,
            None if matches!(err, AppErrors::Database(DatabaseError::EntryNotFound)) => {
                Outcome::Skipped
            }
            _ => Outcome::Failed,
        }
    }
}

/// Asks once more when a source throttled the request: that moved its next turn to the time it named,
/// which the second ask waits for.
async fn once_more_if_limited<T, E, Ask>(ask: impl Fn() -> Ask) -> Result<T, AppErrors>
where
    E: Into<AppErrors>,
    Ask: Future<Output = Result<T, E>>,
{
    match ask().await.map_err(Into::into) {
        Err(err)
            if matches!(
                err.module::<VideoMetadataError>(),
                Some(VideoMetadataError::Provider(
                    ProviderError::RateLimited { .. }
                ))
            ) =>
        {
            ask().await.map_err(Into::into)
        }
        answered => answered,
    }
}

impl LookUp {
    /// Brings what is known of `id` up to date at `now`: matches it first when it has no match, or
    /// an automatic one from before its files had another name, and asks only for what is missing,
    /// old or in another language. An automatic match to another source's entry gives way to
    /// TMDB's, once TMDB has one. Its pictures are left to `pictures::fetch_missing`.
    pub async fn refresh(&self, id: WorkId, now: SystemTime) -> Result<Outcome, AppErrors> {
        let at = convert_system_time_to_unix_time(now);
        let (work, before, is_current) = Arc::clone(&self.db)
            .read(move |conn| {
                let work = clear(conn, id)?;
                let before = db_video_metadata::match_of(conn, id)?;
                let current = db_video_metadata::is_current_at(conn, id, work.language(), at)?;
                Ok((work, before, current))
            })
            .await?;

        let stands = before
            .as_ref()
            .filter(|before| before.matched_by == MatchedBy::Admin || before.name == work.name());
        let asks_tmdb_again = stands.is_some_and(|stands| tmdb_is_due(stands, &work, at));
        let (found, matched_by) = match stands.map(|stands| (stands.entry, stands)) {
            Some((None, _)) => return Ok(Outcome::Skipped),
            None => (self.find(&work, now).await?, MatchedBy::Auto),
            Some((Some(entry), stands)) => {
                let better = match asks_tmdb_again {
                    true => self.find_at_tmdb(&work, now).await?,
                    false => None,
                };
                let may_ask = work.asks(entry.source);
                let found = match better {
                    Some(details) => Some((details, None)),
                    None if is_current || !may_ask => {
                        if asks_tmdb_again && !self.tmdb_had_none(id, before.clone(), at).await? {
                            return Ok(Outcome::Skipped);
                        }
                        if !may_ask {
                            return Ok(Outcome::Skipped);
                        }
                        return self.described(&work, entry, at).await;
                    }
                    None => {
                        let tmdb_asked_at = match asks_tmdb_again {
                            true => Some(at),
                            false => stands.tmdb_asked_at,
                        };
                        let details = self.details(&work, entry).await?;
                        details.map(|details| (details, tmdb_asked_at))
                    }
                };
                (found, stands.matched_by)
            }
        };
        let Some((details, tmdb_asked_at)) = found else {
            return self.unmatched(&work, before).await;
        };
        let entry = details.entry;
        let matched = Match {
            entry: Some(entry),
            matched_by,
            name: work.name().to_string(),
            tmdb_asked_at,
        };
        if !self.store(&work, details, matched, before, at).await? {
            return Ok(Outcome::Skipped);
        }
        self.described(&work, entry, at).await
    }

    /// `work` is described by `entry`; a show's seasons are brought up to date too.
    async fn described(
        &self,
        work: &ClearedWork,
        entry: EntryId,
        at: i64,
    ) -> Result<Outcome, AppErrors> {
        if let WorkId::Show(show_id) = work.id() {
            self.seasons(work, show_id, entry, at).await?;
        }
        Ok(Outcome::Matched)
    }

    /// Keeps in mind that TMDB was asked in vain, unless the match isn't `before` any more; whether
    /// it did.
    async fn tmdb_had_none(
        &self,
        id: WorkId,
        before: Option<Match>,
        at: i64,
    ) -> Result<bool, AppErrors> {
        Arc::clone(&self.db)
            .transact(move |conn| {
                if db_video_metadata::match_of(conn, id)? != before {
                    return Ok(false);
                }
                db_video_metadata::tmdb_had_none(conn, id, at)?;
                Ok(true)
            })
            .await
    }

    /// Matches `work` to `entry`, as an admin chose it: what its source says of the title itself is
    /// stored, its seasons and pictures are left to the next pass.
    pub async fn choose(
        &self,
        work: &ClearedWork,
        entry: EntryId,
        now: SystemTime,
    ) -> Result<(), AppErrors> {
        let details = self
            .details(work, entry)
            .await?
            .ok_or(VideoMetadataError::NotFound)?;
        let matched = Match {
            entry: Some(details.entry),
            matched_by: MatchedBy::Admin,
            name: work.name().to_string(),
            tmdb_asked_at: None,
        };
        let (id, language) = (work.id(), work.language().clone());
        let at = convert_system_time_to_unix_time(now);
        Arc::clone(&self.db)
            .transact(move |conn| {
                clear(conn, id)?;
                db_video_metadata::store(conn, id, &details, &matched, &language, at)?;
                Ok(())
            })
            .await
    }

    /// Stores `details` and `matched` unless the match isn't `before` any more; whether it did.
    async fn store(
        &self,
        work: &ClearedWork,
        details: Details,
        matched: Match,
        before: Option<Match>,
        at: i64,
    ) -> Result<bool, AppErrors> {
        let (id, language) = (work.id(), work.language().clone());
        let entry = details.entry;
        let is_new = before.as_ref().and_then(|before| before.entry) != Some(entry);
        let stored = Arc::clone(&self.db)
            .transact(move |conn| {
                // Deleted, or its library marked sensitive meanwhile: nothing of it is kept.
                clear(conn, id)?;
                if db_video_metadata::match_of(conn, id)? != before {
                    return Ok(false);
                }
                db_video_metadata::store(conn, id, &details, &matched, &language, at)?;
                Ok(true)
            })
            .await?;
        if stored && is_new {
            tracing::info!(
                "{id:?} ({:?}) was matched automatically to {entry}",
                work.title()
            );
        }
        Ok(stored)
    }

    /// Forgets the automatic match `before`, which no longer stands.
    async fn unmatched(
        &self,
        work: &ClearedWork,
        before: Option<Match>,
    ) -> Result<Outcome, AppErrors> {
        if before
            .as_ref()
            .is_some_and(|before| before.matched_by == MatchedBy::Auto)
        {
            let id = work.id();
            Arc::clone(&self.db)
                .transact(move |conn| {
                    if db_video_metadata::match_of(conn, id)? == before {
                        db_video_metadata::forget(conn, id)?;
                    }
                    Ok(())
                })
                .await?;
        }
        Ok(Outcome::Unmatched)
    }

    /// What `entry`'s source says of it; `None` when it has no such entry.
    async fn details(
        &self,
        work: &ClearedWork,
        entry: EntryId,
    ) -> Result<Option<Details>, AppErrors> {
        let EntryId { source, id } = entry;
        let asked = match source {
            Source::Tmdb => once_more_if_limited(|| self.tmdb.details(work, id, self.caller)).await,
            Source::TvMaze => {
                once_more_if_limited(|| self.tvmaze.details(work, id, self.caller)).await
            }
        };
        match asked {
            Ok(details) => Ok(Some(details)),
            Err(err)
                if matches!(
                    err.module::<VideoMetadataError>(),
                    Some(VideoMetadataError::NotFound)
                ) =>
            {
                Ok(None)
            }
            Err(err) => Err(err),
        }
    }

    /// The entry that is certainly `work`'s, of the first source that has one, and when TMDB was
    /// asked in vain before it. A source that fails is not passed over: the next may describe the
    /// title less well.
    async fn find(
        &self,
        work: &ClearedWork,
        now: SystemTime,
    ) -> Result<Option<(Details, Option<i64>)>, AppErrors> {
        let mut tmdb_asked_at = None;
        if work.asks(Source::Tmdb) {
            if let Some(details) = self.find_at_tmdb(work, now).await? {
                return Ok(Some((details, None)));
            }
            tmdb_asked_at = Some(convert_system_time_to_unix_time(now));
        }
        if work.asks(Source::TvMaze) {
            let found = self.find_at_tvmaze(work, now).await?;
            return Ok(found.map(|details| (details, tmdb_asked_at)));
        }
        Ok(None)
    }

    /// TMDB's entry that is certainly `work`'s: the one an id in its files' names leads to, else
    /// the only one of its title and year, searched in the server's language, then in English.
    async fn find_at_tmdb(
        &self,
        work: &ClearedWork,
        now: SystemTime,
    ) -> Result<Option<Details>, AppErrors> {
        let named = work.named();
        if let Some(tmdb_id) = named.tmdb {
            if let Some(details) = self.details(work, EntryId::tmdb(tmdb_id)).await? {
                return Ok(Some(details));
            }
        }
        let others = [
            ("imdb_id", named.imdb.clone()),
            ("tvdb_id", named.tvdb.map(|id| id.to_string())),
        ];
        for (source, id) in others {
            let Some(id) = id else {
                continue;
            };
            let found = once_more_if_limited(|| {
                self.tmdb
                    .find(&self.db, work, source, &id, self.caller, now)
            })
            .await?;
            if let Some(tmdb_id) = found {
                if let Some(details) = self.details(work, EntryId::tmdb(tmdb_id)).await? {
                    return Ok(Some(details));
                }
            }
        }
        let mut languages = vec![work.language().clone()];
        if !languages.contains(&Language::english()) {
            languages.push(Language::english());
        }
        for language in &languages {
            let (query, year) = (work.title(), work.year());
            let found = once_more_if_limited(|| {
                self.tmdb.search(
                    &self.db,
                    work,
                    query,
                    year,
                    language,
                    self.caller,
                    Kept::Use,
                    now,
                )
            })
            .await?;
            // Without a year, a second entry of the title may lie on a page that isn't read.
            if year.is_none() && !found.complete {
                continue;
            }
            if let [tmdb_id] = same_title(&found.hits, query, year)[..] {
                return self.details(work, EntryId::tmdb(tmdb_id)).await;
            }
        }
        Ok(None)
    }

    /// TVmaze's show that is certainly `work`: the one an id in its files' names leads to, else the
    /// only one of its title and year, else the only one of its year that goes by its title
    /// elsewhere.
    async fn find_at_tvmaze(
        &self,
        work: &ClearedWork,
        now: SystemTime,
    ) -> Result<Option<Details>, AppErrors> {
        let (db, tvmaze, caller) = (&self.db, &self.tvmaze, self.caller);
        let named = work.named();
        let others = [
            (Site::Tvdb, named.tvdb.map(|id| id.to_string())),
            (Site::Imdb, named.imdb.clone()),
        ];
        for (site, id) in others {
            let Some(id) = id else {
                continue;
            };
            let found =
                once_more_if_limited(|| tvmaze.find(db, work, site, &id, caller, now)).await?;
            if let Some(id) = found {
                if let Some(details) = self.details(work, EntryId::tvmaze(id)).await? {
                    return Ok(Some(details));
                }
            }
        }

        let (title, year) = (work.title(), work.year());
        let Hits { hits, complete } =
            once_more_if_limited(|| tvmaze.search(db, work, title, caller, now)).await?;
        match same_title(&hits, title, year)[..] {
            [id] if year.is_some() || complete => {
                return self.details(work, EntryId::tvmaze(id)).await
            }
            [] if year.is_some() => {}
            _ => return Ok(None),
        }
        let mut known = Vec::new();
        let of_year = hits.iter().filter(|hit| hit.year == year);
        for hit in of_year.take(MOST_ASKED_FOR_TITLES) {
            let titles =
                once_more_if_limited(|| tvmaze.other_titles(db, work, hit.id, caller, now)).await?;
            if titles.iter().any(|other| is_same(other, title)) {
                known.push(hit.id);
            }
        }
        match known[..] {
            [id] => self.details(work, EntryId::tvmaze(id)).await,
            _ => Ok(None),
        }
    }

    /// Asks for each season of the show that is due, and stores what the source of `entry` says of
    /// it and its episodes.
    async fn seasons(
        &self,
        work: &ClearedWork,
        show_id: i64,
        entry: EntryId,
        at: i64,
    ) -> Result<(), AppErrors> {
        let language = work.language().clone();
        let due = Arc::clone(&self.db)
            .read(move |conn| {
                Ok(db_video_metadata::due_seasons(
                    conn, show_id, &language, at,
                )?)
            })
            .await?;
        if due.is_empty() {
            return Ok(());
        }
        let by_date = |season: &DueSeason| season.episodes.iter().any(|one| one.number.is_none());
        let mut listed = Vec::new();
        // Two years of a show may lie in one of TMDB's seasons, which is asked for once.
        let mut answers: HashMap<i64, Option<SeasonDetails>> = HashMap::new();
        match entry.source {
            Source::Tmdb if due.iter().any(by_date) => {
                listed =
                    once_more_if_limited(|| self.tmdb.seasons(work, entry.id, self.caller)).await?;
            }
            Source::Tmdb => {}
            Source::TvMaze => {
                let all = once_more_if_limited(|| self.tvmaze.seasons(work, entry.id, self.caller))
                    .await?;
                for season in all {
                    listed.extend(season.starts_on.map(|starts_on| ListedSeason {
                        number: season.number,
                        starts_on,
                    }));
                    answers.insert(season.number, Some(season.details));
                }
            }
        }
        for season in due {
            let asked = match entry.source {
                Source::Tmdb => asked_of(&season, &listed),
                Source::TvMaze => Vec::new(),
            };
            for number in asked {
                if let std::collections::hash_map::Entry::Vacant(answer) = answers.entry(number) {
                    let asked = once_more_if_limited(|| {
                        self.tmdb.season(work, entry.id, number, self.caller)
                    });
                    answer.insert(asked.await?);
                }
            }
            let details = match answers.get(&season.number) {
                Some(Some(details)) => details.clone(),
                _ => SeasonDetails::default(),
            };
            let episodes = season
                .episodes
                .iter()
                .filter_map(|episode| {
                    let details = details_of(episode, season.number, &listed, &answers)?;
                    Some((episode.id, details.clone()))
                })
                .collect::<Vec<_>>();
            let (id, language) = (work.id(), work.language().clone());
            let stored = Arc::clone(&self.db)
                .transact(move |conn| {
                    clear(conn, id)?;
                    let matched = db_video_metadata::match_of(conn, id)?;
                    if matched.and_then(|matched| matched.entry) != Some(entry) {
                        return Ok(false);
                    }
                    db_video_metadata::store_season(
                        conn, &season, &details, &episodes, &language, at,
                    )?;
                    Ok(true)
                })
                .await?;
            if !stored {
                return Ok(());
            }
        }
        Ok(())
    }
}

/// The seasons of TMDB's that describe `season`: the one of its number for its numbered episodes,
/// and for those that go by date the one each was aired in, as `listed` says when each began.
fn asked_of(season: &DueSeason, listed: &[ListedSeason]) -> Vec<i64> {
    let has_dates = season.episodes.iter().any(|one| one.number.is_none());
    let mut asked = BTreeMap::new();
    if !has_dates || listed.iter().any(|one| one.number == season.number) {
        asked.insert(season.number, ());
    }
    for episode in &season.episodes {
        if let Some(number) = aired_in(episode, listed) {
            asked.insert(number, ());
        }
    }
    asked.into_keys().collect()
}

/// The season that ran when `episode` was aired: the last that had begun.
fn aired_in(episode: &DueEpisode, listed: &[ListedSeason]) -> Option<i64> {
    let day = episode.aired_on.as_ref()?;
    listed
        .iter()
        .take_while(|season| season.starts_on <= *day)
        .last()
        .map(|season| season.number)
}

/// What `answers` says of `episode`, of the season `number`: by its own number, else by the day it
/// was aired, when that is one episode's alone.
fn details_of<'a>(
    episode: &DueEpisode,
    number: i64,
    listed: &[ListedSeason],
    answers: &'a HashMap<i64, Option<SeasonDetails>>,
) -> Option<&'a EpisodeDetails> {
    let of = |season: i64| Some(&answers.get(&season)?.as_ref()?.episodes);
    if let Some(wanted) = episode.number {
        return of(number)?.iter().find(|one| one.number == wanted);
    }
    let mut that_day = of(aired_in(episode, listed)?)?
        .iter()
        .filter(|one| one.aired_on == episode.aired_on);
    let first = that_day.next();
    first.filter(|_| that_day.next().is_none())
}

/// Whether TMDB is to be asked at `at` for what was matched automatically to another source's
/// entry.
fn tmdb_is_due(stands: &Match, work: &ClearedWork, at: i64) -> bool {
    stands.matched_by == MatchedBy::Auto
        && stands
            .entry
            .is_some_and(|entry| entry.source != Source::Tmdb)
        && work.asks(Source::Tmdb)
        && stands
            .tmdb_asked_at
            .is_none_or(|asked| asked <= at - TMDB_ASKED_AGAIN_AFTER)
}

/// Those of `hits` that have `title`, as their own or their original one, and `year`, when given.
fn same_title(hits: &[Hit], title: &str, year: Option<i64>) -> Vec<i64> {
    hits.iter()
        .filter(|hit| year.is_none() || hit.year == year)
        .filter(|hit| {
            let titles = [Some(&hit.title), hit.original_title.as_ref()];
            titles.iter().flatten().any(|one| is_same(one, title))
        })
        .map(|hit| hit.id)
        .collect()
}

/// Whether two titles have the same letters and digits, and any at all.
fn is_same(one: &str, other: &str) -> bool {
    let key = loose_key(one);
    !key.is_empty() && key == loose_key(other)
}

/// `title`'s letters and digits alone, as a match key folds them: a file name can't hold the ":"
/// and "?" of many titles.
fn loose_key(title: &str) -> String {
    match_key(title)
        .chars()
        .filter(|c| c.is_alphanumeric())
        .collect()
}
