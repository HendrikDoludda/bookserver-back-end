//! A user's playlists: named lists of tracks in an order of their own, a track there as often as
//! it is put. Each is its owner's alone: to anyone else it doesn't exist.

use std::{collections::HashMap, sync::Arc};

use rusqlite::Connection;

use crate::{
    api_models::{PlaylistEntry, TrackEntry},
    database_related_scripts::{db_music, db_visibility},
    music_models::{MusicPlaylist, MusicPlaylistColumns, MusicTrack},
    routes::browse,
};
use bookserver_core::{
    db::Database,
    error_types::{AppErrors, DatabaseError},
    listing::name_order,
    models::{QuerySeparator, WithId},
    routes::libraries::checked_name,
};

/// The most tracks a playlist holds: far beyond any listening, while the whole order still goes
/// in one request of well under a megabyte.
pub const MAX_TRACKS: usize = 10_000;

/// The playlists of the user `user_id`, by name.
pub async fn playlists_of(
    db: Arc<Database>,
    user_id: i64,
) -> Result<Vec<WithId<PlaylistEntry>>, AppErrors> {
    let mut playlists = db
        .read(move |conn| {
            let mine = Database::search_for_multiple_rows_with_id_with_connection::<MusicPlaylist>(
                conn,
                &[MusicPlaylistColumns::UserId],
                &[&user_id],
                QuerySeparator::And,
            )?;
            Ok(entries(conn, user_id, mine)?)
        })
        .await?;
    playlists.sort_by_cached_key(|one| name_order(&one.data.name, one.id));
    Ok(playlists)
}

/// A new, empty playlist of the user `user_id` named `name`; 400 `invalid_name` for a name of no
/// or more than 200 characters once trimmed.
pub async fn create(
    db: Arc<Database>,
    user_id: i64,
    name: &str,
) -> Result<WithId<PlaylistEntry>, AppErrors> {
    let name = checked_name(name)?;
    db.transact(move |conn| {
        let id = Database::insert_with_connection(conn, &MusicPlaylist { user_id, name })?;
        entry(conn, user_id, id)
    })
    .await
}

/// The playlist `id` of the user `user_id`, named `name` from now on; 400 `invalid_name` as
/// [`create`], 404 `not_found` for a playlist that isn't theirs.
pub async fn rename(
    db: Arc<Database>,
    user_id: i64,
    id: i64,
    name: &str,
) -> Result<WithId<PlaylistEntry>, AppErrors> {
    let name = checked_name(name)?;
    db.transact(move |conn| {
        owned(conn, user_id, id)?;
        Database::update_value_with_connection::<MusicPlaylist>(
            conn,
            MusicPlaylistColumns::Name,
            &name,
            id,
        )?;
        entry(conn, user_id, id)
    })
    .await
}

/// Deletes the playlist `id` of the user `user_id`, and its places with it; 404 `not_found` for a
/// playlist that isn't theirs.
pub async fn delete(db: Arc<Database>, user_id: i64, id: i64) -> Result<(), AppErrors> {
    db.transact(move |conn| {
        owned(conn, user_id, id)?;
        Database::remove_entry_with_connection::<MusicPlaylist>(conn, id)?;
        Ok(())
    })
    .await
}

/// The tracks of the playlist `id` of the user `user_id`, in its order; 404 `not_found` for a
/// playlist that isn't theirs.
pub async fn tracks_of(
    db: Arc<Database>,
    user_id: i64,
    id: i64,
) -> Result<Vec<WithId<TrackEntry>>, AppErrors> {
    db.read(move |conn| {
        owned(conn, user_id, id)?;
        tracks(conn, user_id, id)
    })
    .await
}

/// Makes `track_ids`, in this order, the tracks of the playlist `id` of the user `user_id`, and
/// answers them as [`tracks_of`] does; 404 `not_found` for a playlist that isn't theirs, 400
/// `invalid_request` for more than [`MAX_TRACKS`], or a track unknown or hidden from them.
pub async fn set_tracks(
    db: Arc<Database>,
    user_id: i64,
    id: i64,
    track_ids: Vec<i64>,
) -> Result<Vec<WithId<TrackEntry>>, AppErrors> {
    if track_ids.len() > MAX_TRACKS {
        return Err(AppErrors::InvalidRequest);
    }
    db.transact(move |conn| {
        owned(conn, user_id, id)?;
        let mut unique = track_ids.clone();
        unique.sort_unstable();
        unique.dedup();
        let visible = db_visibility::visible_directories(conn, user_id)?;
        let known = Database::get_entries_batch_with_connection::<MusicTrack>(conn, &unique)?
            .into_iter()
            .filter(|track| visible.contains(&track.data.directory_id))
            .count();
        if known != unique.len() {
            return Err(AppErrors::InvalidRequest);
        }
        // The caller's order can't name the tracks hidden from them: they stay, for when the
        // caller sees them again.
        let (_, hidden) = entries_by_sight(conn, user_id, id)?;
        let order: Vec<i64> = track_ids.into_iter().chain(hidden).collect();
        db_music::set_playlist_tracks(conn, id, &order)?;
        tracks(conn, user_id, id)
    })
    .await
}

/// The playlist `id`, when the user `user_id` owns it; `not_found` otherwise, as for one that
/// doesn't exist, so nobody learns which ids others' playlists have.
fn owned(conn: &Connection, user_id: i64, id: i64) -> Result<MusicPlaylist, AppErrors> {
    let playlist = Database::get_entry_with_connection::<MusicPlaylist>(conn, id)?;
    if playlist.user_id != user_id {
        return Err(DatabaseError::EntryNotFound.into());
    }
    Ok(playlist)
}

/// The playlist `id` of the user `user_id` as their list shows it.
fn entry(conn: &Connection, user_id: i64, id: i64) -> Result<WithId<PlaylistEntry>, AppErrors> {
    let playlist = owned(conn, user_id, id)?;
    let mut entries = entries(conn, user_id, vec![WithId { id, data: playlist }])?;
    entries.pop().ok_or(DatabaseError::EntryNotFound.into())
}

/// `playlists`, the user `user_id`'s, as their list shows them.
fn entries(
    conn: &Connection,
    user_id: i64,
    playlists: Vec<WithId<MusicPlaylist>>,
) -> Result<Vec<WithId<PlaylistEntry>>, DatabaseError> {
    let tallies = db_music::playlist_tallies(conn, user_id)?;
    Ok(playlists
        .into_iter()
        .map(|playlist| {
            let tally = tallies.get(&playlist.id).copied().unwrap_or_default();
            WithId {
                id: playlist.id,
                data: PlaylistEntry {
                    name: playlist.data.name,
                    track_count: tally.track_count,
                    duration_ms: tally.duration_ms,
                },
            }
        })
        .collect())
}

/// The tracks of the playlist `id` the user `user_id` sees, in its order.
fn tracks(conn: &Connection, user_id: i64, id: i64) -> Result<Vec<WithId<TrackEntry>>, AppErrors> {
    let (seen, _) = entries_by_sight(conn, user_id, id)?;
    Ok(browse::track_entries(conn, seen)?)
}

/// The playlist `id`'s tracks in its order: those the user `user_id` sees, and the ids of those
/// hidden from them.
fn entries_by_sight(
    conn: &Connection,
    user_id: i64,
    id: i64,
) -> Result<(Vec<WithId<MusicTrack>>, Vec<i64>), DatabaseError> {
    let order = db_music::playlist_tracks(conn, id)?;
    let rows: HashMap<i64, MusicTrack> =
        Database::get_entries_batch_with_connection::<MusicTrack>(conn, &order)?
            .into_iter()
            .map(|track| (track.id, track.data))
            .collect();
    let visible = db_visibility::visible_directories(conn, user_id)?;
    let (mut seen, mut hidden) = (Vec::new(), Vec::new());
    for id in order {
        match rows.get(&id) {
            Some(track) if visible.contains(&track.directory_id) => seen.push(WithId {
                id,
                data: track.clone(),
            }),
            Some(_) => hidden.push(id),
            None => {}
        }
    }
    Ok((seen, hidden))
}
