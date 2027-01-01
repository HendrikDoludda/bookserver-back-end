//! One movie or show looked up: found at TMDB where that is certain, described, and a show's
//! seasons with it. Used by the bulk pass and by an admin who chooses an entry.

use std::{
    collections::{BTreeMap, HashMap},
    future::Future,
    sync::Arc,
    time::SystemTime,
};

use super::{
    clear::{clear, ClearedWork},
    tmdb::{Details, EpisodeDetails, Hit, Language, ListedSeason, SeasonDetails, Tmdb},
    WorkId,
};
use crate::{
    database_related_scripts::db_video_metadata::{self, DueEpisode, DueSeason, Match},
    video_errors::VideoMetadataError,
    video_models::MatchedBy,
};
use bookserver_core::{
    db::{convert_system_time_to_unix_time, Database},
    error_types::{AppErrors, DatabaseError},
    providers::{cache::Kept, http::Caller, ProviderError},
    scanner::{cover_image_retriever::Covers, scan::match_key},
};

/// What a lookup works with, and for whom it waits for TMDB's next turn.
#[derive(Clone)]
pub struct LookUp {
    pub db: Arc<Database>,
    pub covers: Covers,
    pub tmdb: Tmdb,
    pub caller: Caller,
}

/// What looking up one title came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Matched,
    Unmatched,
    /// Deleted, changed by an admin, or its library marked sensitive while it was looked up.
    Skipped,
    /// TMDB failed — when it throttled, a second time — or its key is gone.
    ProviderFailed,
    /// Something else failed: the database, mostly.
    Failed,
}

impl From<AppErrors> for Outcome {
    fn from(err: AppErrors) -> Self {
        match err.module::<VideoMetadataError>() {
            Some(VideoMetadataError::Provider(_) | VideoMetadataError::KeyMissing) => {
                Outcome::ProviderFailed
            }
            Some(VideoMetadataError::SensitiveLibrary) => Outcome::Skipped,
            None if matches!(err, AppErrors::Database(DatabaseError::EntryNotFound)) => {
                Outcome::Skipped
            }
            _ => Outcome::Failed,
        }
    }
}

/// Asks once more when TMDB throttled the request: that moved its next turn to the time it named,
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
    /// old or in another language. Its pictures are left to `pictures::fetch_missing`.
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
        let tmdb_id = match stands {
            Some(Match { tmdb_id: None, .. }) => return Ok(Outcome::Skipped),
            Some(Match {
                tmdb_id: Some(tmdb_id),
                ..
            }) if is_current => *tmdb_id,
            _ => {
                let found = match stands.and_then(|before| before.tmdb_id) {
                    Some(tmdb_id) => self.details(&work, tmdb_id).await?,
                    None => self.find(&work, now).await?,
                };
                let matched_by = stands.map_or(MatchedBy::Auto, |before| before.matched_by);
                let Some(details) = found else {
                    return self.unmatched(&work, before).await;
                };
                let tmdb_id = details.tmdb_id;
                if !self.store(&work, details, matched_by, before, at).await? {
                    return Ok(Outcome::Skipped);
                }
                tmdb_id
            }
        };
        if let WorkId::Show(show_id) = id {
            self.seasons(&work, show_id, tmdb_id, at).await?;
        }
        Ok(Outcome::Matched)
    }

    /// Matches `work` to the entry `tmdb_id`, as an admin chose it: what TMDB says of the title
    /// itself is stored, its seasons and pictures are left to the next pass.
    pub async fn choose(
        &self,
        work: &ClearedWork,
        tmdb_id: i64,
        now: SystemTime,
    ) -> Result<(), AppErrors> {
        let details = self
            .details(work, tmdb_id)
            .await?
            .ok_or(VideoMetadataError::NotFound)?;
        let matched = Match {
            tmdb_id: Some(details.tmdb_id),
            matched_by: MatchedBy::Admin,
            name: work.name().to_string(),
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

    /// Stores `details` unless the match isn't `before` any more; whether it did.
    async fn store(
        &self,
        work: &ClearedWork,
        details: Details,
        matched_by: MatchedBy,
        before: Option<Match>,
        at: i64,
    ) -> Result<bool, AppErrors> {
        let (id, language) = (work.id(), work.language().clone());
        let tmdb_id = details.tmdb_id;
        let matched = Match {
            tmdb_id: Some(tmdb_id),
            matched_by,
            name: work.name().to_string(),
        };
        let is_new = before.as_ref().and_then(|before| before.tmdb_id) != Some(tmdb_id);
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
                "{id:?} ({:?}) was matched automatically to TMDB's entry {tmdb_id}",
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

    /// The entry `tmdb_id`; `None` when TMDB has none.
    async fn details(
        &self,
        work: &ClearedWork,
        tmdb_id: i64,
    ) -> Result<Option<Details>, AppErrors> {
        let asked = once_more_if_limited(|| self.tmdb.details(work, tmdb_id, self.caller)).await;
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

    /// The entry that is certainly `work`'s: the one an id in its files' names leads to, else the
    /// only one of its title and year, searched in the server's language, then in English.
    async fn find(
        &self,
        work: &ClearedWork,
        now: SystemTime,
    ) -> Result<Option<Details>, AppErrors> {
        let named = work.named();
        if let Some(tmdb_id) = named.tmdb {
            if let Some(details) = self.details(work, tmdb_id).await? {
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
                if let Some(details) = self.details(work, tmdb_id).await? {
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
            if let Some(tmdb_id) = only_hit(&found.hits, query, year) {
                return self.details(work, tmdb_id).await;
            }
        }
        Ok(None)
    }

    /// Asks for each season of the show that is due, and stores what TMDB says of it and its
    /// episodes.
    async fn seasons(
        &self,
        work: &ClearedWork,
        show_id: i64,
        tmdb_id: i64,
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
        let by_date = |season: &DueSeason| season.episodes.iter().any(|one| one.number.is_none());
        let listed = match due.iter().any(by_date) {
            true => once_more_if_limited(|| self.tmdb.seasons(work, tmdb_id, self.caller)).await?,
            false => Vec::new(),
        };
        // Two years of a show may lie in one of TMDB's seasons, which is asked for once.
        let mut answers: HashMap<i64, Option<SeasonDetails>> = HashMap::new();
        for season in due {
            for number in asked_of(&season, &listed) {
                if let std::collections::hash_map::Entry::Vacant(answer) = answers.entry(number) {
                    let asked = once_more_if_limited(|| {
                        self.tmdb.season(work, tmdb_id, number, self.caller)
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
                    if matched.and_then(|matched| matched.tmdb_id) != Some(tmdb_id) {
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

/// The one of `hits` that has `title`, as its own or its original one, and `year`, when given;
/// `None` for none and for several.
fn only_hit(hits: &[Hit], title: &str, year: Option<i64>) -> Option<i64> {
    let wanted = loose_key(title);
    if wanted.is_empty() {
        return None;
    }
    let mut same = hits.iter().filter(|hit| {
        let titles = [Some(&hit.title), hit.original_title.as_ref()];
        (year.is_none() || hit.year == year)
            && titles.iter().flatten().any(|one| loose_key(one) == wanted)
    });
    let first = same.next()?;
    same.next().is_none().then_some(first.tmdb_id)
}

/// `title`'s letters and digits alone, as a match key folds them: a file name can't hold the ":"
/// and "?" of many titles.
fn loose_key(title: &str) -> String {
    match_key(title)
        .chars()
        .filter(|c| c.is_alphanumeric())
        .collect()
}
