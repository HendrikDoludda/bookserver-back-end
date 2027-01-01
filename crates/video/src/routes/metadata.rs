//! What an admin does about TMDB: finding a movie's or a show's entry, choosing and forgetting it,
//! the titles without one, the bulk pass and the language.

use std::{sync::Arc, time::SystemTime};

use crate::{
    data_models::metadata_model::{
        Candidate, CandidateQuery, Candidates, MetadataSettings, PassStatus, TitleKind,
        UnmatchedTitle,
    },
    database_related_scripts::db_video_metadata,
    metadata::{
        bulk_pass,
        clear::{clear, ClearedWork},
        look_up::LookUp,
        pictures,
        tmdb::{Hits, Language},
        VideoMetadata, WorkId,
    },
    video_errors::VideoMetadataError,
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

/// What every request about TMDB works with.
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
            caller: Caller::Admin,
        }
    }

    async fn cleared(&self, work: WorkId) -> Result<ClearedWork, AppErrors> {
        Arc::clone(&self.db)
            .read(move |conn| clear(conn, work))
            .await
    }

    /// The entries TMDB finds for `work`, best first: for the words of `asked`, else for the title
    /// and year of its files, and for the title alone when that finds nothing. 404 `not_found` for
    /// an unknown one, 409 `sensitive_library` in a sensitive library and `provider_key_missing`
    /// without a key, 400 `invalid_query` for words of no or more than 200 characters once trimmed.
    pub async fn candidates(
        &self,
        work: WorkId,
        asked: CandidateQuery,
        now: SystemTime,
    ) -> Result<Candidates, AppErrors> {
        let work = self.cleared(work).await?;
        let words = asked.query.as_deref().map(str::trim);
        let (query, year) = match words {
            Some(words) if words.is_empty() || words.chars().count() > MAX_QUERY_CHARS => {
                return Err(VideoMetadataError::InvalidQuery.into());
            }
            Some(words) => (words, None),
            None => (work.title(), work.year()),
        };
        let mut found = self.search(&work, query, year, now).await?;
        if found.hits.is_empty() && year.is_some() {
            found = self.search(&work, query, None, now).await?;
        }
        let tmdb = &self.metadata.tmdb;
        Ok(Candidates {
            query: query.to_string(),
            candidates: found
                .hits
                .into_iter()
                .map(|hit| Candidate {
                    poster_url: hit.poster.as_ref().map(|poster| tmdb.thumbnail(poster)),
                    tmdb_id: hit.tmdb_id,
                    title: hit.title,
                    original_title: hit.original_title,
                    year: hit.year,
                    overview: hit.overview,
                })
                .collect(),
        })
    }

    async fn search(
        &self,
        work: &ClearedWork,
        query: &str,
        year: Option<i64>,
        now: SystemTime,
    ) -> Result<Hits, AppErrors> {
        let language = work.language();
        self.metadata
            .tmdb
            .search(
                &self.db,
                work,
                query,
                year,
                language,
                Caller::Admin,
                Kept::Use,
                now,
            )
            .await
    }

    /// Matches `work` to TMDB's entry `tmdb_id` in place of any match before: what TMDB says of
    /// the title and its poster are here when it returns, its seasons and portraits follow in the
    /// background. 404 `candidate_not_found` for an entry TMDB doesn't have, otherwise as
    /// [`Desk::candidates`] refuses.
    pub async fn choose(
        &self,
        work: WorkId,
        tmdb_id: i64,
        now: SystemTime,
    ) -> Result<(), AppErrors> {
        let cleared = self.cleared(work).await?;
        let look_up = self.look_up();
        look_up.choose(&cleared, tmdb_id, now).await?;
        look_up.fetch_missing_of_title(work, now).await?;
        tracing::info!("{work:?} was matched by an admin to TMDB's entry {tmdb_id}");
        self.queue_pass().await;
        Ok(())
    }

    /// Forgets `work`'s match and all TMDB said of it, and keeps every pass from looking it up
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
    /// without a key, `metadata_scan_in_progress` while one runs.
    pub async fn scan(&self) -> Result<PassStatus, AppErrors> {
        bulk_pass::start(&self.metadata, &self.db, &self.covers, &self.modules).await
    }

    async fn queue_pass(&self) {
        bulk_pass::queue(&self.metadata, &self.db, &self.covers, &self.modules).await;
    }

    /// Has TMDB asked in `settings`' language from now on, and all fetched again in it; 400
    /// `invalid_request` for what names no language.
    pub async fn change_settings(
        &self,
        settings: MetadataSettings,
    ) -> Result<MetadataSettings, AppErrors> {
        let language = Language::parse(&settings.language).ok_or(AppErrors::InvalidRequest)?;
        Arc::clone(&self.db)
            .transact(move |conn| Ok(db_video_metadata::set_language(conn, &language)?))
            .await?;
        self.queue_pass().await;
        Ok(settings)
    }
}

pub async fn settings(db: Arc<Database>) -> Result<MetadataSettings, AppErrors> {
    let language = db
        .read(|conn| Ok(db_video_metadata::language(conn)?))
        .await?;
    Ok(MetadataSettings {
        language: language.as_str().to_string(),
    })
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
