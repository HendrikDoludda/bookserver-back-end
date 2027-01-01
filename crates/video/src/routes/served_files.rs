//! The file on disk a video, a subtitle or a picture request reads, once its real location — every
//! symlink resolved — is known to lie where the server serves from: the video's directory, or the
//! cover folder.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use crate::{
    database_related_scripts::{
        db_video,
        db_video_metadata::{self, PictureSlot},
    },
    video_models::{Container, VideoFile},
};
use bookserver_core::{
    db::Database,
    error_types::{AppErrors, DatabaseError},
    models::Directory,
    scanner::cover_image_retriever::Covers,
    stream_reader::inside,
};

/// The file in the cover folder of `picture`: the one beside the files, else TMDB's. What has no such picture, and one that is gone or lies
/// elsewhere, answer `not_found`.
pub async fn picture_file(
    db: Arc<Database>,
    covers: &Covers,
    picture: PictureSlot,
) -> Result<PathBuf, AppErrors> {
    let name = db
        .read(move |conn| Ok(db_video_metadata::shown_picture(conn, picture)?))
        .await?
        .ok_or(DatabaseError::EntryNotFound)?;
    Ok(inside(&covers.path_of(&name), &covers.folder)
        .await
        .ok_or(DatabaseError::EntryNotFound)?)
}

/// The video file `file_id` and its media type. One that is gone or lies outside its directory
/// answers `not_found`.
pub async fn video_file(
    db: Arc<Database>,
    file_id: i64,
) -> Result<(PathBuf, &'static str), AppErrors> {
    let (file, directory) = db
        .read(move |conn| {
            let file = Database::get_entry_with_connection::<VideoFile>(conn, file_id)?;
            let directory =
                Database::get_entry_with_connection::<Directory>(conn, file.directory_id)?;
            Ok((file, directory))
        })
        .await?;
    let path = inside(Path::new(&file.file_path), Path::new(&directory.path))
        .await
        .ok_or(DatabaseError::EntryNotFound)?;
    Ok((path, media_type(file.container)))
}

fn media_type(container: Container) -> &'static str {
    match container {
        Container::Matroska => "video/x-matroska",
        Container::Mp4 => "video/mp4",
        Container::Avi => "video/x-msvideo",
        Container::MpegTs => "video/mp2t",
    }
}

/// The subtitle file that is the track `track_id`; a track inside a video is none, and answers
/// `not_found` as [`video_file`] does.
pub async fn subtitle_file(db: Arc<Database>, track_id: i64) -> Result<PathBuf, AppErrors> {
    let (path, directory) = db
        .read(move |conn| {
            let (path, directory) =
                db_video::subtitle_place(conn, track_id)?.ok_or(DatabaseError::EntryNotFound)?;
            let directory = Database::get_entry_with_connection::<Directory>(conn, directory)?;
            Ok((path, directory))
        })
        .await?;
    Ok(inside(Path::new(&path), Path::new(&directory.path))
        .await
        .ok_or(DatabaseError::EntryNotFound)?)
}
