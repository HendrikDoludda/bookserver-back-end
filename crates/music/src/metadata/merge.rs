//! An album's MusicBrainz match: what looking the album up needs to know of it, and storing or
//! forgetting the release it is matched to — in a row of its own, so the album's own fields, which
//! its files' tags fill, never change.

use rusqlite::Connection;

use super::{
    musicbrainz::{Release, Search, VARIOUS_ARTISTS},
    ReleaseId,
};
use crate::{
    database_related_scripts::db_music,
    music_errors::MusicMetadataError,
    music_models::{MatchedBy, MusicAlbum, MusicAlbumMetadata, MusicArtist},
    scanner::described::text,
};
use bookserver_core::{
    db::Database,
    error_types::{AppErrors, DatabaseError},
};

/// An album cleared to be looked up: in no sensitive library.
#[derive(Debug, Clone, PartialEq)]
pub struct ClearedAlbum {
    pub album_id: i64,
    pub title: String,
    /// Its one main artist's name; `None` for none or several.
    pub artist: Option<String>,
    /// No album artist, and its tracks' first artists are several.
    pub various_artists: bool,
    pub track_count: i64,
    /// A cover of its own files.
    pub has_own_cover: bool,
    /// The release its tags name.
    pub tagged_release: Option<ReleaseId>,
}

impl ClearedAlbum {
    /// The artist MusicBrainz credits its release to: its one main artist, `Various Artists`
    /// for an album of several; `None` for an album that names none.
    pub fn credited_artist(&self) -> Option<&str> {
        match (&self.artist, self.various_artists) {
            (Some(artist), _) => Some(artist),
            (None, true) => Some(VARIOUS_ARTISTS),
            (None, false) => None,
        }
    }

    /// What MusicBrainz is searched for to find it: its title and its credited artist.
    pub fn search(&self) -> Search<'_> {
        Search::Album {
            title: &self.title,
            artist: self.credited_artist(),
        }
    }
}

/// The album `album_id`, cleared to be looked up: 404 `not_found` for an unknown one, 409
/// `sensitive_library` for one in a sensitive library.
pub fn clear(conn: &Connection, album_id: i64) -> Result<ClearedAlbum, AppErrors> {
    let album = Database::get_entry_with_connection::<MusicAlbum>(conn, album_id)?;
    if db_music::album_is_sensitive(conn, album_id)? {
        return Err(MusicMetadataError::SensitiveLibrary.into());
    }
    let main = db_music::main_artists_of_albums(conn, &[album_id])?
        .remove(&album_id)
        .unwrap_or_default();
    let artist = match main.iter().collect::<Vec<_>>()[..] {
        [&artist_id] => {
            Some(Database::get_entry_with_connection::<MusicArtist>(conn, artist_id)?.name)
        }
        _ => None,
    };
    let track_count = db_music::album_tallies(conn, &[album_id])?
        .get(&album_id)
        .map_or(0, |tally| tally.track_count);
    Ok(ClearedAlbum {
        album_id,
        title: album.title,
        artist,
        various_artists: main.len() > 1,
        track_count,
        has_own_cover: album.cover_image.is_some(),
        tagged_release: album
            .tagged_release_id
            .as_deref()
            .and_then(ReleaseId::parse),
    })
}

/// Makes `release` — `cover` the file name of its cover fetched into the cover folder — the
/// album's MusicBrainz match, scored `score` and made by `matched_by` at `now`, in place of any
/// before. Its year is the one its release group first came out, else its own. Meant for one
/// transaction.
pub fn store(
    conn: &Connection,
    album_id: i64,
    release: &Release,
    cover: Option<&str>,
    matched_by: MatchedBy,
    score: i64,
    now: i64,
) -> Result<(), DatabaseError> {
    Database::remove_entry_with_connection::<MusicAlbumMetadata>(conn, album_id)?;
    Database::insert_with_connection(
        conn,
        &MusicAlbumMetadata {
            album_id,
            release_id: release.release_id.to_string(),
            year: release.first_year.or(release.year),
            genres: text(&release.genres.join(", ")),
            release_type: release.release_type.clone(),
            cover_image: cover.map(String::from),
            score: score.clamp(0, 100),
            matched_by,
            matched_at: now,
        },
    )?;
    Ok(())
}

/// Forgets the album `album_id`'s MusicBrainz match, if it has one; 404 `not_found` for an
/// unknown album.
pub fn forget(conn: &Connection, album_id: i64) -> Result<(), DatabaseError> {
    Database::get_entry_with_connection::<MusicAlbum>(conn, album_id)?;
    Database::remove_entry_with_connection::<MusicAlbumMetadata>(conn, album_id)?;
    Ok(())
}

/// Whether the album `album_id` is matched to a MusicBrainz release.
pub fn is_matched(conn: &Connection, album_id: i64) -> Result<bool, DatabaseError> {
    match Database::get_entry_with_connection::<MusicAlbumMetadata>(conn, album_id) {
        Ok(_) => Ok(true),
        Err(DatabaseError::EntryNotFound) => Ok(false),
        Err(err) => Err(err),
    }
}

#[cfg(test)]
mod tests {
    use rusqlite::params;

    use super::*;
    use crate::{
        metadata::musicbrainz::tests::{refusal, HOMOGENIC, POST},
        test_support::{
            album, artist, library_with_directory, music_modules, track, AlbumRow, TrackRow,
        },
    };
    use bookserver_core::test_support::migrated_with;

    fn connection() -> Connection {
        migrated_with(&music_modules())
    }

    fn release(id: &str) -> Release {
        Release {
            release_id: ReleaseId::parse(id).unwrap(),
            title: "Homogenic".to_string(),
            artist: Some("Björk".to_string()),
            year: Some(2004),
            first_year: Some(1997),
            country: Some("GB".to_string()),
            format: Some("CD".to_string()),
            track_count: Some(10),
            release_type: Some("Album".to_string()),
            release_group_id: Some("g".to_string()),
            genres: vec!["electronic".to_string(), "trip hop".to_string()],
            score: Some(90),
        }
    }

    fn stored(conn: &Connection, album_id: i64) -> Option<MusicAlbumMetadata> {
        match Database::get_entry_with_connection::<MusicAlbumMetadata>(conn, album_id) {
            Ok(row) => Some(row),
            Err(DatabaseError::EntryNotFound) => None,
            Err(err) => panic!("{err}"),
        }
    }

    #[test]
    fn a_cleared_album_names_its_one_main_artist_track_count_own_cover_and_tagged_release() {
        let conn = connection();
        let (_, directory) = library_with_directory(&conn, "Music", "music", "/music");
        let bjork = artist(&conn, "Björk");
        let id = album(
            &conn,
            AlbumRow {
                directory,
                title: "Homogenic",
                album_artist: Some(bjork),
                year: None,
                cover: Some("own.jpg"),
            },
        );
        conn.execute(
            "UPDATE music_albums SET tagged_release_id = ?1 WHERE id = ?2",
            params![HOMOGENIC, id],
        )
        .unwrap();
        for (number, path) in [(1, "/music/1.flac"), (2, "/music/2.flac")] {
            track(
                &conn,
                TrackRow {
                    album: id,
                    directory,
                    file_path: path,
                    title: "t",
                    disc: None,
                    number: Some(number),
                    duration_ms: None,
                    artists: &[bjork],
                },
            );
        }

        let cleared = clear(&conn, id).unwrap();

        assert_eq!(
            cleared,
            ClearedAlbum {
                album_id: id,
                title: "Homogenic".to_string(),
                artist: Some("Björk".to_string()),
                various_artists: false,
                track_count: 2,
                has_own_cover: true,
                tagged_release: ReleaseId::parse(HOMOGENIC),
            }
        );
        assert_eq!(
            cleared.search(),
            Search::Album {
                title: "Homogenic",
                artist: Some("Björk")
            }
        );
    }

    #[test]
    fn an_album_of_several_artists_is_credited_to_various_artists_and_one_of_none_to_nobody() {
        let conn = connection();
        let (_, directory) = library_with_directory(&conn, "Music", "music", "/music");
        let [a, b] = ["A", "B"].map(|name| artist(&conn, name));
        let row = |title| AlbumRow {
            directory,
            title,
            album_artist: None,
            year: None,
            cover: None,
        };
        let mix = album(&conn, row("Mix"));
        let bare = album(&conn, row("Bare"));
        for (album_id, path, artists) in [
            (mix, "/music/1.flac", vec![a]),
            (mix, "/music/2.flac", vec![b]),
            (bare, "/music/3.flac", vec![]),
        ] {
            track(
                &conn,
                TrackRow {
                    album: album_id,
                    directory,
                    file_path: path,
                    title: "t",
                    disc: None,
                    number: None,
                    duration_ms: None,
                    artists: &artists,
                },
            );
        }

        let mix = clear(&conn, mix).unwrap();
        let bare = clear(&conn, bare).unwrap();

        assert_eq!((mix.artist.as_deref(), mix.various_artists), (None, true));
        assert_eq!(mix.credited_artist(), Some("Various Artists"));
        assert_eq!(bare.credited_artist(), None);
        assert_eq!(
            bare.search(),
            Search::Album {
                title: "Bare",
                artist: None
            }
        );
    }

    #[test]
    fn an_album_of_a_sensitive_library_or_none_known_is_not_cleared() {
        let conn = connection();
        let (library, directory) = library_with_directory(&conn, "Music", "music", "/music");
        conn.execute(
            "UPDATE library SET is_sensitive = TRUE WHERE id = ?1",
            [library],
        )
        .unwrap();
        let id = album(
            &conn,
            AlbumRow {
                directory,
                title: "Hidden",
                album_artist: None,
                year: None,
                cover: None,
            },
        );

        let sensitive = clear(&conn, id).unwrap_err();
        let unknown = clear(&conn, 404).unwrap_err();

        assert_eq!(refusal(&sensitive).1, "sensitive_library");
        assert!(matches!(
            unknown,
            AppErrors::Database(DatabaseError::EntryNotFound)
        ));
    }

    #[test]
    fn a_stored_match_replaces_the_one_before_and_forgetting_leaves_the_album_as_it_was() {
        let conn = connection();
        let (_, directory) = library_with_directory(&conn, "Music", "music", "/music");
        let id = album(
            &conn,
            AlbumRow {
                directory,
                title: "Homogenic",
                album_artist: None,
                year: Some(2001),
                cover: None,
            },
        );
        let own = Database::get_entry_with_connection::<MusicAlbum>(&conn, id).unwrap();

        store(&conn, id, &release(POST), None, MatchedBy::Auto, 80, 10).unwrap();
        store(
            &conn,
            id,
            &release(HOMOGENIC),
            Some("mb.jpg"),
            MatchedBy::Admin,
            100,
            20,
        )
        .unwrap();

        assert!(is_matched(&conn, id).unwrap());
        assert_eq!(
            stored(&conn, id),
            Some(MusicAlbumMetadata {
                album_id: id,
                release_id: HOMOGENIC.to_string(),
                year: Some(1997),
                genres: Some("electronic, trip hop".to_string()),
                release_type: Some("Album".to_string()),
                cover_image: Some("mb.jpg".to_string()),
                score: 100,
                matched_by: MatchedBy::Admin,
                matched_at: 20,
            })
        );
        assert_eq!(
            Database::get_entry_with_connection::<MusicAlbum>(&conn, id).unwrap(),
            own
        );

        forget(&conn, id).unwrap();
        forget(&conn, id).unwrap();

        assert_eq!(stored(&conn, id), None);
        assert!(!is_matched(&conn, id).unwrap());
        assert!(matches!(
            forget(&conn, 404),
            Err(DatabaseError::EntryNotFound)
        ));
    }

    #[test]
    fn a_release_without_a_first_year_keeps_its_own() {
        let conn = connection();
        let (_, directory) = library_with_directory(&conn, "Music", "music", "/music");
        let id = album(
            &conn,
            AlbumRow {
                directory,
                title: "Post",
                album_artist: None,
                year: None,
                cover: None,
            },
        );
        let release = Release {
            first_year: None,
            genres: Vec::new(),
            ..release(POST)
        };

        store(&conn, id, &release, None, MatchedBy::Auto, 150, 1).unwrap();

        let row = stored(&conn, id).unwrap();
        assert_eq!((row.year, row.genres, row.score), (Some(2004), None, 100));
    }
}
