//! The file on disk an album's cover or a track request reads, once its real location — every
//! symlink resolved — is known to lie where the server serves from: the cover folder, or the
//! track's directory.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use crate::music_models::{MusicAlbum, MusicAlbumMetadata, MusicTrack};
use bookserver_core::{
    db::Database,
    error_types::{AppErrors, DatabaseError},
    models::Directory,
    scanner::cover_image_retriever::Covers,
    stream_reader::inside,
};

/// The cover file of the album `album_id` — its files', else MusicBrainz's — once it lies inside
/// the cover folder. An unknown album, one without a cover, and one whose cover lies elsewhere or
/// is gone answer `not_found`.
pub async fn cover_file(
    db: Arc<Database>,
    covers: &Covers,
    album_id: i64,
) -> Result<PathBuf, AppErrors> {
    let name = db
        .read(move |conn| {
            let album = Database::get_entry_with_connection::<MusicAlbum>(conn, album_id)?;
            if album.cover_image.is_some() {
                return Ok(album.cover_image);
            }
            match Database::get_entry_with_connection::<MusicAlbumMetadata>(conn, album_id) {
                Ok(found) => Ok(found.cover_image),
                Err(DatabaseError::EntryNotFound) => Ok(None),
                Err(err) => Err(err.into()),
            }
        })
        .await?;
    let name = name.ok_or(DatabaseError::EntryNotFound)?;
    Ok(inside(&covers.path_of(&name), &covers.folder)
        .await
        .ok_or(DatabaseError::EntryNotFound)?)
}

/// The file of the track `track_id`, once it lies inside the track's directory. An unknown track,
/// and one whose file lies elsewhere or is gone, answer `not_found`.
pub async fn track_file(db: Arc<Database>, track_id: i64) -> Result<PathBuf, AppErrors> {
    let (track, directory) = db
        .read(move |conn| {
            let track = Database::get_entry_with_connection::<MusicTrack>(conn, track_id)?;
            let directory =
                Database::get_entry_with_connection::<Directory>(conn, track.directory_id)?;
            Ok((track, directory))
        })
        .await?;
    Ok(
        inside(Path::new(&track.file_path), Path::new(&directory.path))
            .await
            .ok_or(DatabaseError::EntryNotFound)?,
    )
}
