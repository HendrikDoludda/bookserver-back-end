//! Playing a file as it is or converted: the decision for a device, the stream that follows from
//! it, and what an admin sets and sees of it.

use std::sync::Arc;

use crate::{
    conversion::{
        command::{Job, PictureAs},
        decision::{decide, Stream, Way},
        encoders::Ability,
        parts::{Parts, PART_MS},
        sessions::{Conversions, Order, Part},
    },
    data_models::conversion_model::{
        ConversionOverview, ConversionSettings, Pictures, PlaybackAnswer, PlaybackRequest, Reason,
        RunningConversion,
    },
    database_related_scripts::{db_conversion, db_video, db_visibility},
    routes::served_files::video_file,
    scanner::ffprobe::Ffprobe,
    video_errors::ConversionError,
    video_models::{Track, TrackSource, VideoFile},
};
use bookserver_core::{
    db::Database,
    error_types::{AppErrors, DatabaseError},
    models::{UserMetadata, WithId},
};

/// How many pictures are converted at a time until an admin says otherwise.
const AT_ONCE: i64 = 2;
const MOST_AT_ONCE: i64 = 16;

/// What playbacks need of the server.
#[derive(Clone)]
pub struct Playbacks {
    pub db: Arc<Database>,
    pub ffprobe: Ffprobe,
    /// `None` on a server that converts nothing.
    pub conversions: Option<Conversions>,
}

/// Who plays a file, and on which device's sign-in.
pub struct Viewer {
    pub user_id: i64,
    pub session_id: i64,
}

impl Playbacks {
    /// How `viewer`'s device plays the file `file_id`, its stream started if it is converted.
    /// What the request names must be a track of the file: 404 `not_found` otherwise.
    pub async fn play(
        &self,
        viewer: Viewer,
        file_id: i64,
        request: PlaybackRequest,
    ) -> Result<PlaybackAnswer, AppErrors> {
        let (file, tracks, stored) = Arc::clone(&self.db)
            .read(move |conn| {
                Ok((
                    Database::get_entry_with_connection::<VideoFile>(conn, file_id)?,
                    db_video::tracks_of(conn, file_id)?,
                    db_conversion::settings(conn)?,
                ))
            })
            .await?;
        for id in [request.audio_track_id, request.subtitle_track_id] {
            if id.is_some_and(|id| !tracks.iter().any(|track| track.id == id)) {
                return Err(DatabaseError::EntryNotFound.into());
            }
        }
        let ability = self.ability();
        let settings = effective(stored, ability);
        let decision = decide(&file, &tracks, &request, settings.pictures, ability);
        if decision.unmet.contains(&Reason::Device) {
            return Err(ConversionError::NotConverted.into());
        }
        let as_it_is = PlaybackAnswer {
            playback_id: None,
            reasons: Vec::new(),
            unmet: decision.unmet.iter().copied().collect(),
            converts_picture: decision.converts_picture,
            converts_sound: decision.converts_sound,
            subtitle_track_ids: Vec::new(),
            drawn_subtitle_track_id: None,
        };
        let (Way::Stream(stream), Some(conversions)) = (decision.way, &self.conversions) else {
            return Ok(as_it_is);
        };
        let reasons: Vec<Reason> = decision.reasons.into_iter().collect();
        let Some((job, parts)) = self.prepared(file_id, &file, &tracks, &stream).await? else {
            return Ok(PlaybackAnswer {
                unmet: [as_it_is.unmet, reasons].concat(),
                ..as_it_is
            });
        };
        let order = Order {
            user_id: viewer.user_id,
            device: viewer.session_id,
            file_id,
            job,
            parts,
        };
        let id = conversions.start(order, at_once(settings))?;
        Ok(PlaybackAnswer {
            playback_id: Some(id),
            reasons,
            subtitle_track_ids: stream.subtitles.iter().map(|(id, _)| *id).collect(),
            drawn_subtitle_track_id: stream.drawn,
            ..as_it_is
        })
    }

    /// What ffmpeg is to do for `stream`, and the parts it comes in; `None` for a picture to be
    /// copied whose keyframes can't be found.
    async fn prepared(
        &self,
        file_id: i64,
        file: &VideoFile,
        tracks: &[WithId<Track>],
        stream: &Stream,
    ) -> Result<Option<(Job, Parts)>, AppErrors> {
        let (path, _) = video_file(Arc::clone(&self.db), file_id).await?;
        let length = file.duration_ms.unwrap_or_default();
        let (picture_as, parts) = match &stream.converted {
            Some(converted) => (PictureAs::Converted(converted.clone()), Parts::even(length)),
            None => {
                let (ffprobe, path, picture) = (self.ffprobe.clone(), path.clone(), stream.picture);
                let keyframes = tokio::task::spawn_blocking(move || {
                    ffprobe.keyframes(&path, picture, PART_MS, length)
                });
                let Some(keyframes) = keyframes.await.unwrap_or_default() else {
                    return Ok(None);
                };
                let hevc = tracks.iter().any(|track| {
                    track.data.source == TrackSource::Stream(stream.picture)
                        && track.data.codec == "hevc"
                });
                (
                    PictureAs::Copied { hevc },
                    Parts::at_keyframes(&keyframes, length),
                )
            }
        };
        let job = Job {
            path,
            picture: stream.picture,
            picture_as,
            sound: stream.sound,
            subtitles: stream.subtitles.iter().map(|(_, stream)| *stream).collect(),
        };
        Ok(Some((job, parts)))
    }

    /// The conversions, and how many pictures they may convert, once `user_id` is known to play
    /// `id` and still to see its file; 404 `not_found` otherwise.
    async fn of_viewer(&self, id: &str, user_id: i64) -> Result<(&Conversions, usize), AppErrors> {
        let conversions = self.conversions.as_ref().ok_or(ConversionError::NotFound)?;
        let file_id = conversions.file_of(id, user_id)?;
        let (sees, stored) = Arc::clone(&self.db)
            .read(move |conn| {
                Ok((
                    db_visibility::sees::<VideoFile>(conn, user_id, file_id)?,
                    db_conversion::settings(conn)?,
                ))
            })
            .await?;
        if !sees {
            conversions.stop(id, user_id)?;
            return Err(ConversionError::NotFound.into());
        }
        Ok((conversions, at_once(effective(stored, self.ability()))))
    }

    pub async fn playlist(&self, id: &str, user_id: i64) -> Result<String, AppErrors> {
        let (conversions, _) = self.of_viewer(id, user_id).await?;
        Ok(conversions.playlist(id, user_id)?)
    }

    pub async fn head(&self, id: &str, user_id: i64) -> Result<Vec<u8>, AppErrors> {
        let (conversions, at_once) = self.of_viewer(id, user_id).await?;
        let head = conversions.head(id, user_id, at_once).await?;
        Ok(head.to_vec())
    }

    pub async fn part(&self, id: &str, user_id: i64, number: usize) -> Result<Part, AppErrors> {
        let (conversions, at_once) = self.of_viewer(id, user_id).await?;
        Ok(conversions.part(id, user_id, number, at_once).await?)
    }

    /// Ends the playback `id` of `user_id`.
    pub fn stop(&self, id: &str, user_id: i64) -> Result<(), AppErrors> {
        let conversions = self.conversions.as_ref().ok_or(ConversionError::NotFound)?;
        Ok(conversions.stop(id, user_id)?)
    }

    /// Ends the conversion `id` of whoever plays it.
    pub fn stop_anyones(&self, id: &str) -> Result<(), AppErrors> {
        let conversions = self.conversions.as_ref().ok_or(ConversionError::NotFound)?;
        Ok(conversions.stop_anyones(id)?)
    }

    pub async fn overview(&self) -> Result<ConversionOverview, AppErrors> {
        let stored = Arc::clone(&self.db)
            .read(|conn| Ok(db_conversion::settings(conn)?))
            .await?;
        let ability = self.ability();
        Ok(ConversionOverview {
            settings: effective(stored, ability),
            encoder: ability.map(|ability| ability.encoder),
            converts_hdr: ability.is_some_and(|ability| ability.tone_mapper.is_some()),
        })
    }

    /// Conversions under way go on as they are.
    pub async fn change_settings(
        &self,
        settings: ConversionSettings,
    ) -> Result<ConversionOverview, AppErrors> {
        if !(1..=MOST_AT_ONCE).contains(&settings.at_once) {
            return Err(ConversionError::InvalidLimit.into());
        }
        Arc::clone(&self.db)
            .transact(move |conn| Ok(db_conversion::set_settings(conn, settings)?))
            .await?;
        self.overview().await
    }

    /// The conversions under way, the oldest first.
    pub async fn running(&self) -> Result<Vec<RunningConversion>, AppErrors> {
        let Some(conversions) = &self.conversions else {
            return Ok(Vec::new());
        };
        let running = conversions.running();
        Arc::clone(&self.db)
            .read(move |conn| {
                let mut listed = Vec::new();
                for one in running {
                    // One whose file a scan just removed plays on to its end, namelessly.
                    let Some(played) = db_conversion::played_by(conn, one.file_id)? else {
                        continue;
                    };
                    let user =
                        Database::get_entry_with_connection::<UserMetadata>(conn, one.user_id)?;
                    listed.push(RunningConversion {
                        id: one.id,
                        username: user.username,
                        title: played.title,
                        season_number: played.season_number,
                        episode_number: played.episode_number,
                        picture: one.picture,
                        running_seconds: one.started.as_secs(),
                    });
                }
                Ok(listed)
            })
            .await
    }

    fn ability(&self) -> Option<Ability> {
        self.conversions.as_ref()?.converter().ability()
    }
}

/// What holds: what an admin `stored`, else what suits this computer's `ability`. Without a
/// graphics chip a picture takes the whole processor, so an admin has to ask for it.
fn effective(stored: Option<ConversionSettings>, ability: Option<Ability>) -> ConversionSettings {
    stored.unwrap_or(ConversionSettings {
        pictures: match ability.is_some_and(|ability| ability.encoder.is_hardware()) {
            true => Pictures::Hd,
            false => Pictures::Off,
        },
        at_once: AT_ONCE,
    })
}

fn at_once(settings: ConversionSettings) -> usize {
    usize::try_from(settings.at_once).unwrap_or(1)
}
