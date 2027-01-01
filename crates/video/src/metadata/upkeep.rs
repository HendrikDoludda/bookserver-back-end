//! The upkeep TMDB's terms demand: nothing it said is kept longer than 6 months. It runs whether
//! or not video is switched on and a key is set, as the terms ask for neither. What TVmaze said may
//! stay.

use std::{
    sync::Arc,
    time::{Duration, SystemTime},
};

use super::{bulk_pass, pictures, VideoMetadata};
use crate::database_related_scripts::db_video_metadata;
use bookserver_core::{
    db::{convert_system_time_to_unix_time, Database},
    error_types::AppErrors,
    modules::{ModuleId, ModuleSwitches, Modules},
    scanner::cover_image_retriever::Covers,
};

const EVERY: Duration = Duration::from_secs(24 * 60 * 60);

/// Deletes what is too old now and once a day, and has a pass fetch again what will be.
pub async fn keep_up(
    metadata: VideoMetadata,
    db: Arc<Database>,
    covers: Covers,
    modules: Modules,
    switches: ModuleSwitches,
) {
    let mut days = tokio::time::interval(EVERY);
    loop {
        days.tick().await;
        // Logged where it became a `DatabaseError`; the next day tries again.
        let _ = expire(&db, &covers, &modules, SystemTime::now()).await;
        if switches.is_on(ModuleId::Video) {
            bulk_pass::queue(&metadata, &db, &covers, &modules).await;
        }
    }
}

/// Deletes all TMDB said that is too old at `now`, and its pictures.
pub async fn expire(
    db: &Arc<Database>,
    covers: &Covers,
    modules: &Modules,
    now: SystemTime,
) -> Result<(), AppErrors> {
    let at = convert_system_time_to_unix_time(now);
    Arc::clone(db)
        .transact(move |conn| Ok(db_video_metadata::expire(conn, at)?))
        .await?;
    pictures::remove_unused(db, covers, modules).await
}
