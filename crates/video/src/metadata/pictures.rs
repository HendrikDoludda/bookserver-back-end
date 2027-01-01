//! The pictures the sources' answers name: fetched into the cover folder once, and deleted when nothing
//! names them any more.

use std::{sync::Arc, time::SystemTime};

use futures::future::join_all;

use super::{look_up::LookUp, WorkId};
use crate::{
    database_related_scripts::db_video_metadata::{self, PictureSlot, Wanted},
    video_models::Source,
};
use bookserver_core::{
    db::{convert_system_time_to_unix_time, Database},
    error_types::{AppErrors, DatabaseError},
    modules::Modules,
    scanner::cover_image_retriever::Covers,
};

/// How many pictures are fetched at once.
const AT_ONCE: usize = 4;

/// The image host failing this many pictures in a row is taken to be down. Many more than a few
/// that are gone for good, which every pass asks for again.
const FAILURES_IN_A_ROW: usize = 20;

impl LookUp {
    /// Fetches each picture its source has of `work`, its seasons and its episodes that isn't here yet
    /// and that no picture beside the files stands for. One that can't be had is logged, and tried
    /// again by the next pass.
    pub async fn fetch_missing(&self, work: WorkId, now: SystemTime) -> Result<(), AppErrors> {
        let wanted = Arc::clone(&self.db)
            .read(move |conn| Ok(db_video_metadata::missing_pictures(conn, work)?))
            .await?;
        self.fetch(wanted, now).await
    }

    /// As [`LookUp::fetch_missing`], the title's own poster and backdrop alone.
    pub async fn fetch_missing_of_title(
        &self,
        work: WorkId,
        now: SystemTime,
    ) -> Result<(), AppErrors> {
        let mut wanted = Arc::clone(&self.db)
            .read(move |conn| Ok(db_video_metadata::missing_pictures(conn, work)?))
            .await?;
        wanted.retain(|(slot, _)| {
            matches!(
                slot,
                PictureSlot::WorkPoster(_) | PictureSlot::WorkBackdrop(_)
            )
        });
        self.fetch(wanted, now).await
    }

    /// As [`LookUp::fetch_missing`], the portraits of the people of every title that isn't in a
    /// sensitive library.
    pub async fn fetch_missing_portraits(&self, now: SystemTime) -> Result<(), AppErrors> {
        let wanted = Arc::clone(&self.db)
            .read(|conn| Ok(db_video_metadata::missing_portraits(conn)?))
            .await?;
        self.fetch(wanted, now).await
    }

    /// Fetches those of `wanted` whose source may be asked now.
    async fn fetch(&self, mut wanted: Vec<Wanted>, now: SystemTime) -> Result<(), AppErrors> {
        let askable = Arc::clone(&self.db)
            .read(|conn| Ok(db_video_metadata::askable(conn)?))
            .await?;
        wanted.retain(|(_, path)| askable.contains(&path.source()));
        let now = convert_system_time_to_unix_time(now);
        let mut failures_in_a_row = 0;
        for some in wanted.chunks(AT_ONCE) {
            let fetched = some.iter().map(|one| self.fetch_one(one, now));
            for fetched in join_all(fetched).await {
                match fetched? {
                    true => failures_in_a_row = 0,
                    false => failures_in_a_row += 1,
                }
            }
            if failures_in_a_row >= FAILURES_IN_A_ROW {
                tracing::warn!(
                    "{failures_in_a_row} pictures in a row couldn't be had; the rest waits for the next pass"
                );
                break;
            }
        }
        Ok(())
    }

    /// Whether the picture could be had.
    async fn fetch_one(&self, (slot, path): &Wanted, now: i64) -> Result<bool, AppErrors> {
        let fetched = match path.source() {
            Source::Tmdb => self.tmdb.picture(path, slot.size()).await,
            Source::TvMaze => self.tvmaze.picture(path).await,
        };
        let Some(fetched) = fetched else {
            return Ok(false);
        };
        let naming = self.covers.hold_naming().await;
        let Some(image) = fetched.write(&self.covers, &naming).await else {
            return Ok(false);
        };
        let (slot, path) = (*slot, path.clone());
        let named = Arc::clone(&self.db)
            .transact(move |conn| {
                Ok(db_video_metadata::name_picture(
                    conn, slot, &path, &image, now,
                )?)
            })
            .await;
        // Released only after the commit: until then, a scan would take the new file for an orphan.
        drop(naming);
        named.map(|_| true)
    }
}

/// Deletes the people and genres no title names any more, and then each fetched picture file that no
/// row of `modules` names.
pub async fn remove_unused(
    db: &Arc<Database>,
    covers: &Covers,
    modules: &Modules,
) -> Result<(), AppErrors> {
    Arc::clone(db)
        .transact(|conn| Ok(db_video_metadata::remove_unused(conn)?))
        .await?;
    let (reader, covers, modules) = (Arc::clone(db), covers.clone(), modules.clone());
    let removed = tokio::task::spawn_blocking(move || {
        bookserver_core::scanner::scan::remove_covers(&reader, &covers, &modules, |conn, named| {
            Ok(db_video_metadata::unnamed_pictures(conn, named)?)
        })
    })
    .await
    .map_err(|err| {
        tracing::error!("Deleting unused pictures panicked: {err}");
        DatabaseError::TransactionFailure
    })??;
    if removed.is_empty() {
        return Ok(());
    }
    Arc::clone(db)
        .transact(move |conn| Ok(db_video_metadata::forget_pictures(conn, &removed)?))
        .await
}
