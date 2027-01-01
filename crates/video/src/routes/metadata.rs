//! What an admin does about the sources of details: finding a movie's or a show's entry, choosing
//! and forgetting it, the titles without one, the bulk pass and the settings.

use std::{sync::Arc, time::SystemTime};

use crate::{
    data_models::metadata_model::{
        Candidate, CandidateQuery, Candidates, ChangedSettings, ChosenEntry, MetadataSettings,
        PassStatus, TitleKind, UnmatchedTitle,
    },
    database_related_scripts::db_video_metadata,
    metadata::{
        bulk_pass,
        clear::{clear, ClearedWork},
        described::{EntryId, Hits, PicturePath},
        look_up::LookUp,
        pictures,
        tmdb::Language,
        VideoMetadata, WorkId,
    },
    video_errors::VideoMetadataError,
    video_models::Source,
};
use bookserver_core::{
    db::{convert_system_time_to_unix_time, Database},
    error_types::AppErrors,
    modules::Modules,
    providers::{cache::Kept, http::Caller},
    scanner::cover_image_retriever::Covers,
};

/// The most characters an admin's search holds.
const MAX_QUERY_CHARS: usize = 200;

/// What every request about the sources works with.
pub struct Desk {
    pub db: Arc<Database>,
    pub covers: Covers,
    pub modules: Modules,
    pub metadata: VideoMetadata,
}

impl Desk {
    fn look_up(&self) -> LookUp {
        LookUp {
            db: Arc::clone(&self.db),
            covers: self.covers.clone(),
            tmdb: self.metadata.tmdb.clone(),
            tvmaze: self.metadata.tvmaze.clone(),
            caller: Caller::Admin,
        }
    }

    async fn cleared(&self, work: WorkId) -> Result<ClearedWork, AppErrors> {
        Arc::clone(&self.db)
            .read(move |conn| clear(conn, work))
            .await
    }

    /// `work`, cleared to be looked up at `source`.
    async fn cleared_for(&self, work: WorkId, source: Source) -> Result<ClearedWork, AppErrors> {
        if matches!((work, source), (WorkId::Movie(_), Source::TvMaze)) {
            return Err(AppErrors::InvalidRequest);
        }
        let cleared = self.cleared(work).await?;
        cleared.check(source)?;
        Ok(cleared)
    }

    /// The entries the source `asked` names, TMDB without one, finds for `work`, best first: for its
    /// words, else for the title and year of the files, and for the title alone when that finds
    /// nothing. 404 `not_found` for an unknown one, 409 `sensitive_library` in a sensitive library,
    /// `provider_key_missing` without TMDB's key and `provider_switched_off` while TVmaze is off,
    /// 400 `invalid_request` for a movie at TVmaze and `invalid_query` for words of no or more than
    /// 200 characters once trimmed.
    pub async fn candidates(
        &self,
        work: WorkId,
        asked: CandidateQuery,
        now: SystemTime,
    ) -> Result<Candidates, AppErrors> {
        let source = asked.source.unwrap_or(Source::Tmdb);
        let work = self.cleared_for(work, source).await?;
        let words = asked.query.as_deref().map(str::trim);
        let (query, year) = match words {
            Some(words) if words.is_empty() || words.chars().count() > MAX_QUERY_CHARS => {
                return Err(VideoMetadataError::InvalidQuery.into());
            }
            Some(words) => (words, None),
            None => (work.title(), work.year()),
        };
        let mut found = self.search(&work, source, query, year, now).await?;
        if found.hits.is_empty() && year.is_some() {
            found = self.search(&work, source, query, None, now).await?;
        }
        let thumbnail = |poster: &PicturePath| match source {
            Source::Tmdb => self.metadata.tmdb.thumbnail(poster),
            Source::TvMaze => self.metadata.tvmaze.thumbnail(poster),
        };
        Ok(Candidates {
            query: query.to_string(),
            candidates: found
                .hits
                .into_iter()
                .map(|hit| Candidate {
                    poster_url: hit.poster.as_ref().map(thumbnail),
                    source,
                    entry_id: hit.id,
                    tmdb_id: (source == Source::Tmdb).then_some(hit.id),
                    title: hit.title,
                    original_title: hit.original_title,
                    year: hit.year,
                    overview: hit.overview,
                })
                .collect(),
        })
    }

    /// Only TMDB can be asked for the shows of one `year`; TVmaze's hits say theirs.
    async fn search(
        &self,
        work: &ClearedWork,
        source: Source,
        query: &str,
        year: Option<i64>,
        now: SystemTime,
    ) -> Result<Hits, AppErrors> {
        let (db, caller) = (&self.db, Caller::Admin);
        match source {
            Source::Tmdb => {
                let (tmdb, language) = (&self.metadata.tmdb, work.language());
                tmdb.search(db, work, query, year, language, caller, Kept::Use, now)
                    .await
            }
            Source::TvMaze => {
                let tvmaze = &self.metadata.tvmaze;
                tvmaze.search(db, work, query, caller, now).await
            }
        }
    }

    /// Matches `work` to the entry `chosen` in place of any match before: what its source says of
    /// the title and its poster are here when it returns, its seasons and portraits follow in the
    /// background. 404 `candidate_not_found` for an entry the source doesn't have, otherwise as
    /// [`Desk::candidates`] refuses.
    pub async fn choose(
        &self,
        work: WorkId,
        chosen: ChosenEntry,
        now: SystemTime,
    ) -> Result<(), AppErrors> {
        let entry: EntryId = chosen.entry().ok_or(AppErrors::InvalidRequest)?;
        let cleared = self.cleared_for(work, entry.source).await?;
        let look_up = self.look_up();
        look_up.choose(&cleared, entry, now).await?;
        look_up.fetch_missing_of_title(work, now).await?;
        tracing::info!("{work:?} was matched by an admin to {entry}");
        self.queue_pass().await;
        Ok(())
    }

    /// Forgets `work`'s match and all its source said of it, and keeps every pass from looking it up
    /// again; 404 `not_found` for an unknown one.
    pub async fn forget(&self, work: WorkId, now: SystemTime) -> Result<(), AppErrors> {
        let at = convert_system_time_to_unix_time(now);
        Arc::clone(&self.db)
            .transact(move |conn| {
                let name = db_video_metadata::name_of(conn, work)?;
                Ok(db_video_metadata::keep_unmatched(conn, work, &name, at)?)
            })
            .await?;
        pictures::remove_unused(&self.db, &self.covers, &self.modules).await
    }

    /// Starts a pass, and answers the status that shows it running; 409 `provider_key_missing`
    /// while no source may be asked, `metadata_scan_in_progress` while one runs.
    pub async fn scan(&self) -> Result<PassStatus, AppErrors> {
        bulk_pass::start(&self.metadata, &self.db, &self.covers, &self.modules).await
    }

    async fn queue_pass(&self) {
        bulk_pass::queue(&self.metadata, &self.db, &self.covers, &self.modules).await;
    }

    /// Has TMDB asked in the language of `changed` from now on, all fetched again in it, and TVmaze
    /// asked or not; 400 `invalid_request` for what names no language.
    pub async fn change_settings(
        &self,
        changed: ChangedSettings,
    ) -> Result<MetadataSettings, AppErrors> {
        let language = Language::parse(&changed.language).ok_or(AppErrors::InvalidRequest)?;
        Arc::clone(&self.db)
            .transact(move |conn| {
                db_video_metadata::set_language(conn, &language)?;
                if let Some(on) = changed.tvmaze {
                    db_video_metadata::set_asks_tvmaze(conn, on)?;
                }
                Ok(())
            })
            .await?;
        self.queue_pass().await;
        settings(Arc::clone(&self.db)).await
    }
}

pub async fn settings(db: Arc<Database>) -> Result<MetadataSettings, AppErrors> {
    db.read(|conn| {
        Ok(MetadataSettings {
            language: db_video_metadata::language(conn)?.as_str().to_string(),
            tvmaze: db_video_metadata::asks_tvmaze(conn)?,
            shows_from: db_video_metadata::askable(conn)?,
        })
    })
    .await
}

/// The movies, then the shows that are matched to no entry, by title; those in a sensitive library
/// are never looked up, and left out.
pub async fn unmatched(db: Arc<Database>) -> Result<Vec<UnmatchedTitle>, AppErrors> {
    let found = db
        .read(|conn| Ok(db_video_metadata::unmatched(conn)?))
        .await?;
    Ok(found
        .into_iter()
        .map(|title| UnmatchedTitle {
            kind: match title.work {
                WorkId::Movie(_) => TitleKind::Movie,
                WorkId::Show(_) => TitleKind::Show,
            },
            id: title.work.row(),
            title: title.title,
            year: title.year,
            library_id: title.library_id,
            left_alone: title.left_alone,
        })
        .collect())
}
