//! Music's lists: a library's artists and albums, an artist's albums and an album's tracks, each
//! read whole, then ordered and paged in Rust as books' lists are. An album's main artists are its
//! album artist, else each of its tracks' first artist; the artist lists hold main artists alone.

use std::{
    collections::{BTreeSet, HashMap},
    sync::Arc,
};

use rusqlite::Connection;

use crate::{
    api_models::{
        AlbumEntry, AlbumListQuery, AlbumOrder, ArtistEntry, ArtistListQuery, ArtistName,
        ArtistOrder, TrackEntry,
    },
    database_related_scripts::db_music,
    music_models::{MusicAlbum, MusicAlbumMetadata, MusicArtist, MusicTrack, MusicTrackColumns},
};
use bookserver_core::{
    database_related_scripts::db_library_access::{self, sees_everything},
    db::Database,
    error_types::{AppErrors, DatabaseError},
    listing::{initial, name_order, Directed, Page, SortDirection},
    models::{LibraryMetadata, LibraryType, QuerySeparator, Role, UserMetadata, WithId},
};

/// 404 `not_found` for a library that holds no music: music's routes under a library serve music
/// libraries alone. An unknown id passes, for each route to answer as it does.
pub async fn music_library(db: Arc<Database>, library_id: i64) -> Result<(), AppErrors> {
    db.read(move |conn| {
        match Database::get_entry_with_connection::<LibraryMetadata>(conn, library_id) {
            Ok(library) if library.library_type != LibraryType::Music => {
                Err(DatabaseError::EntryNotFound.into())
            }
            Ok(_) | Err(DatabaseError::EntryNotFound) => Ok(()),
            Err(error) => Err(error.into()),
        }
    })
    .await
}

/// The main artists of the library `library_id`'s albums, each with how many of them they are a
/// main artist of, in `query`'s order and page; 400 `invalid_request` for a limit of 0 or over
/// `MAX_PAGE`.
pub async fn artists_of_library(
    db: Arc<Database>,
    library_id: i64,
    query: ArtistListQuery,
) -> Result<Vec<WithId<ArtistEntry>>, AppErrors> {
    let page = Page::new(query.limit, query.offset)?;
    let mut artists = db
        .read(move |conn| {
            let counts = db_music::main_artists_in_library(conn, library_id)?;
            let ids: Vec<i64> = counts.keys().copied().collect();
            Ok(artist_entries(conn, &ids, &counts)?)
        })
        .await?;
    let direction = query
        .direction
        .unwrap_or_else(|| query.sort.start_direction());
    match query.sort {
        ArtistOrder::Name => artists.sort_by_cached_key(|one| Directed {
            key: name_order(&one.data.name, one.id),
            direction,
        }),
        ArtistOrder::Albums => artists.sort_by_cached_key(|one| {
            (
                Directed {
                    key: one.data.album_count,
                    direction,
                },
                name_order(&one.data.name, one.id),
            )
        }),
    }
    Ok(page.cut(artists))
}

/// The artists `ids` names, in its order, each with their count in `album_counts`.
pub fn artist_entries(
    conn: &Connection,
    ids: &[i64],
    album_counts: &HashMap<i64, i64>,
) -> Result<Vec<WithId<ArtistEntry>>, DatabaseError> {
    let artists = Database::get_entries_batch_with_connection::<MusicArtist>(conn, ids)?;
    Ok(artists
        .into_iter()
        .map(|artist| WithId {
            id: artist.id,
            data: ArtistEntry {
                initial: initial(&artist.data.name),
                album_count: album_counts.get(&artist.id).copied().unwrap_or(0),
                name: artist.data.name,
            },
        })
        .collect())
}

/// Whether the user `user_id` is an admin, who is answered an album's match; an unknown user is
/// none.
pub fn is_admin(conn: &Connection, user_id: i64) -> Result<bool, DatabaseError> {
    match Database::get_entry_with_connection::<UserMetadata>(conn, user_id) {
        Ok(user) => Ok(user.role == Role::Admin),
        Err(DatabaseError::EntryNotFound) => Ok(false),
        Err(err) => Err(err),
    }
}

/// The library `library_id`'s albums in `query`'s order and page, as the user `user_id` is
/// answered them; 400 `invalid_request` for a limit of 0 or over `MAX_PAGE`.
pub async fn albums_of_library(
    db: Arc<Database>,
    user_id: i64,
    library_id: i64,
    query: AlbumListQuery,
) -> Result<Vec<WithId<AlbumEntry>>, AppErrors> {
    let page = Page::new(query.limit, query.offset)?;
    let mut albums = db
        .read(move |conn| {
            let ids = db_music::albums_in_library(conn, library_id)?;
            let albums = Database::get_entries_batch_with_connection::<MusicAlbum>(conn, &ids)?;
            Ok(album_entries(conn, albums, is_admin(conn, user_id)?)?)
        })
        .await?;
    let direction = query
        .direction
        .unwrap_or_else(|| query.sort.start_direction());
    order_albums(&mut albums, query.sort, direction);
    Ok(page.cut(albums))
}

/// Puts `albums` in `order`, running `direction`'s way: an album without what the order goes by
/// last either way, equal ones by title.
fn order_albums(albums: &mut [WithId<AlbumEntry>], order: AlbumOrder, direction: SortDirection) {
    match order {
        AlbumOrder::Title => albums.sort_by_cached_key(|one| Directed {
            key: name_order(&one.data.title, one.id),
            direction,
        }),
        AlbumOrder::Artist => albums.sort_by_cached_key(|one| {
            let artist = one
                .data
                .artist
                .as_ref()
                .map(|artist| name_order(&artist.name, artist.id));
            (
                artist.is_none(),
                Directed {
                    key: artist,
                    direction,
                },
                name_order(&one.data.title, one.id),
            )
        }),
        AlbumOrder::Year => albums.sort_by_cached_key(|one| {
            (
                one.data.year.is_none(),
                Directed {
                    key: one.data.year,
                    direction,
                },
                name_order(&one.data.title, one.id),
            )
        }),
        // Ids run in the order albums were found: AUTOINCREMENT never hands an id out twice.
        AlbumOrder::Added => albums.sort_by_key(|one| Directed {
            key: one.id,
            direction,
        }),
    }
}

/// `albums` as lists show them, in their order: each with its one main artist or the mark of
/// several, its tracks' count and length, whether it has a cover, and what MusicBrainz states of
/// it — with its match when `admin` asks.
pub fn album_entries(
    conn: &Connection,
    albums: Vec<WithId<MusicAlbum>>,
    admin: bool,
) -> Result<Vec<WithId<AlbumEntry>>, DatabaseError> {
    let ids: Vec<i64> = albums.iter().map(|album| album.id).collect();
    let tallies = db_music::album_tallies(conn, &ids)?;
    let mut matches: HashMap<i64, MusicAlbumMetadata> =
        Database::get_entries_batch_with_connection::<MusicAlbumMetadata>(conn, &ids)?
            .into_iter()
            .map(|row| (row.id, row.data))
            .collect();
    let main_artists = db_music::main_artists_of_albums(conn, &ids)?;
    let named: BTreeSet<i64> = main_artists
        .values()
        .filter(|artists| artists.len() == 1)
        .flatten()
        .copied()
        .collect();
    let names = artist_names(conn, &named.into_iter().collect::<Vec<_>>())?;
    Ok(albums
        .into_iter()
        .map(|album| {
            let main = main_artists.get(&album.id);
            let artist = main
                .filter(|artists| artists.len() == 1)
                .and_then(|artists| artists.first())
                .and_then(|id| names.get(id).cloned());
            let tally = tallies.get(&album.id).copied().unwrap_or_default();
            let found = matches.remove(&album.id);
            let found = found.as_ref();
            let shown = found.filter(|_| admin);
            WithId {
                id: album.id,
                data: AlbumEntry {
                    initial: initial(&album.data.title),
                    title: album.data.title,
                    artist,
                    various_artists: main.is_some_and(|artists| artists.len() > 1),
                    year: album.data.year.or(found.and_then(|row| row.year)),
                    genres: found.and_then(|row| row.genres.clone()),
                    release_type: found.and_then(|row| row.release_type.clone()),
                    track_count: tally.track_count,
                    duration_ms: tally.duration_ms,
                    has_cover: album.data.cover_image.is_some()
                        || found.is_some_and(|row| row.cover_image.is_some()),
                    matched: shown.map(|row| row.matched_by),
                    score: shown.map(|row| row.score),
                },
            }
        })
        .collect())
}

/// Each of the artists `ids` names, by id.
fn artist_names(conn: &Connection, ids: &[i64]) -> Result<HashMap<i64, ArtistName>, DatabaseError> {
    let artists = Database::get_entries_batch_with_connection::<MusicArtist>(conn, ids)?;
    Ok(artists
        .into_iter()
        .map(|artist| {
            let name = ArtistName {
                id: artist.id,
                name: artist.data.name,
            };
            (artist.id, name)
        })
        .collect())
}

/// The albums the artist `artist_id` is a main artist of — of the library `library` alone, when
/// given — as the user `user_id` is answered them, the oldest first, those without a year last,
/// equal ones by title; 404 `not_found` for an unknown artist or one with no album the user may
/// see, or for a library that holds no music or is hidden from them.
pub async fn albums_of_artist(
    db: Arc<Database>,
    user_id: i64,
    artist_id: i64,
    library: Option<i64>,
) -> Result<Vec<WithId<AlbumEntry>>, AppErrors> {
    if let Some(library_id) = library {
        music_library(Arc::clone(&db), library_id).await?;
    }
    let mut albums = db
        .read(move |conn| {
            Database::get_entry_with_connection::<MusicArtist>(conn, artist_id)?;
            if let Some(library_id) = library {
                if !db_library_access::sees_library(conn, user_id, library_id)? {
                    return Err(DatabaseError::EntryNotFound.into());
                }
            }
            let ids = db_music::albums_of_artist(conn, user_id, artist_id, library)?;
            if ids.is_empty() && library.is_none() && !sees_everything(conn, user_id)? {
                return Err(DatabaseError::EntryNotFound.into());
            }
            let albums = Database::get_entries_batch_with_connection::<MusicAlbum>(conn, &ids)?;
            Ok(album_entries(conn, albums, is_admin(conn, user_id)?)?)
        })
        .await?;
    order_albums(&mut albums, AlbumOrder::Year, SortDirection::Asc);
    Ok(albums)
}

/// The album `album_id`'s tracks by disc, then number — those without one last — then title; 404
/// `not_found` for an unknown album.
pub async fn tracks_of_album(
    db: Arc<Database>,
    album_id: i64,
) -> Result<Vec<WithId<TrackEntry>>, AppErrors> {
    db.read(move |conn| {
        Database::get_entry_with_connection::<MusicAlbum>(conn, album_id)?;
        let mut tracks = Database::search_for_multiple_rows_with_id_with_connection::<MusicTrack>(
            conn,
            &[MusicTrackColumns::AlbumId],
            &[&album_id],
            QuerySeparator::And,
        )?;
        tracks.sort_by_cached_key(|track| {
            let MusicTrack {
                disc_number,
                track_number,
                ..
            } = track.data;
            (
                disc_number.is_none(),
                disc_number,
                track_number.is_none(),
                track_number,
                name_order(&track.data.title, track.id),
            )
        });
        Ok(track_entries(conn, tracks)?)
    })
    .await
}

/// `tracks` as lists show them, in their order — one may come more than once — each with its
/// artists in order.
pub fn track_entries(
    conn: &Connection,
    tracks: Vec<WithId<MusicTrack>>,
) -> Result<Vec<WithId<TrackEntry>>, DatabaseError> {
    let ids: Vec<i64> = tracks.iter().map(|track| track.id).collect();
    let artists = db_music::artists_of_tracks(conn, &ids)?;
    Ok(tracks
        .into_iter()
        .map(|track| {
            let artists = artists
                .get(&track.id)
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .map(|(id, name)| ArtistName { id, name })
                .collect();
            WithId {
                id: track.id,
                data: TrackEntry {
                    title: track.data.title,
                    album_id: track.data.album_id,
                    disc_number: track.data.disc_number,
                    track_number: track.data.track_number,
                    duration_ms: track.data.duration_ms,
                    artists,
                },
            }
        })
        .collect())
}
