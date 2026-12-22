//! What a music search finds: the main artists whose name, the albums whose title, and the tracks
//! whose title or artists' names hold every word typed.

use std::sync::Arc;

use crate::{
    api_models::SearchResults,
    database_related_scripts::{db_music, db_music_search},
    music_models::{MusicAlbum, MusicTrack},
    routes::browse,
};
use bookserver_core::{db::Database, error_types::AppErrors, search_words};

/// The most artists, albums and tracks an answer holds, each.
const MOST_HITS: usize = 50;

/// The artists, albums and tracks `query` finds, best first, as the user `user_id` is answered
/// them; 400 `invalid_request` for a query of no or more than 200 characters once trimmed. A query
/// without a word holding a letter or a digit finds nothing.
pub async fn search(
    db: Arc<Database>,
    user_id: i64,
    query: &str,
) -> Result<SearchResults, AppErrors> {
    let Some(expression) = search_words::expression(query)? else {
        return Ok(SearchResults {
            artists: Vec::new(),
            albums: Vec::new(),
            tracks: Vec::new(),
        });
    };
    db.read(move |conn| {
        let artist_ids = db_music_search::artist_hits(conn, user_id, &expression, MOST_HITS)?;
        let album_counts = db_music::main_album_counts(conn, user_id, &artist_ids)?;
        let album_ids = db_music_search::album_hits(conn, user_id, &expression, MOST_HITS)?;
        let albums = Database::get_entries_batch_with_connection::<MusicAlbum>(conn, &album_ids)?;
        let track_ids = db_music_search::track_hits(conn, user_id, &expression, MOST_HITS)?;
        let tracks = Database::get_entries_batch_with_connection::<MusicTrack>(conn, &track_ids)?;
        Ok(SearchResults {
            artists: browse::artist_entries(conn, &artist_ids, &album_counts)?,
            albums: browse::album_entries(conn, albums, browse::is_admin(conn, user_id)?)?,
            tracks: browse::track_entries(conn, tracks)?,
        })
    })
    .await
}

#[cfg(test)]
mod tests {
    use rusqlite::Connection;

    use super::*;
    use crate::{
        database_related_scripts::db_music::set_track_artists,
        test_support::{
            album, artist, library_with_directory, music_database, track, AlbumRow, TrackRow,
        },
    };
    use bookserver_core::test_support::{insert_user, TempDatabase};

    /// Each id `results` holds: artists, albums, tracks.
    fn ids(results: &SearchResults) -> (Vec<i64>, Vec<i64>, Vec<i64>) {
        (
            results.artists.iter().map(|one| one.id).collect(),
            results.albums.iter().map(|one| one.id).collect(),
            results.tracks.iter().map(|one| one.id).collect(),
        )
    }

    /// The one user of [`catalog`], a member.
    const MEMBER: i64 = 1;

    async fn found(temp: &TempDatabase, query: &str) -> (Vec<i64>, Vec<i64>, Vec<i64>) {
        ids(&search(Arc::clone(&temp.db), MEMBER, query).await.unwrap())
    }

    fn write<T>(temp: &TempDatabase, operation: impl FnOnce(&Connection) -> T) -> T {
        temp.db
            .setup_new_transaction(|conn| Ok(operation(conn)))
            .unwrap()
    }

    /// Ids of a catalog to search.
    struct Ids {
        directory: i64,
        bjork: i64,
        mark_bell: i64,
        homogenic: i64,
        hunter: i64,
        joga: i64,
    }

    /// Björk's album Homogenic: Hunter by Björk and Mark Bell, Jóga by Björk.
    fn catalog(temp: &TempDatabase) -> Ids {
        write(temp, |conn| {
            insert_user(conn, "alice");
            let (_, directory) = library_with_directory(conn, "Music", "music", "/m");
            let [bjork, mark_bell] = ["Björk", "Mark Bell"].map(|name| artist(conn, name));
            let homogenic = album(
                conn,
                AlbumRow {
                    directory,
                    title: "Homogenic",
                    album_artist: Some(bjork),
                    year: None,
                    cover: None,
                },
            );
            let track_row = |file_path, title, artists| TrackRow {
                album: homogenic,
                directory,
                file_path,
                title,
                disc: None,
                number: None,
                duration_ms: None,
                artists,
            };
            let (both, alone) = ([bjork, mark_bell], [bjork]);
            let hunter = track(conn, track_row("/m/1.flac", "Hunter", &both));
            let joga = track(conn, track_row("/m/2.flac", "Jóga", &alone));
            Ids {
                directory,
                bjork,
                mark_bell,
                homogenic,
                hunter,
                joga,
            }
        })
    }

    #[tokio::test]
    async fn an_artist_an_album_and_a_track_are_found_by_their_words_in_any_case_or_accent() {
        let temp = music_database();
        let c = catalog(&temp);

        assert_eq!(
            found(&temp, "bjork").await,
            (vec![c.bjork], vec![], vec![c.joga, c.hunter]),
            "Jóga names Björk alone, so matches best"
        );
        assert_eq!(
            found(&temp, "HOMOGENIC").await,
            (vec![], vec![c.homogenic], vec![])
        );
        assert_eq!(found(&temp, "joga").await, (vec![], vec![], vec![c.joga]));
        assert_eq!(found(&temp, "Hunt").await, (vec![], vec![], vec![c.hunter]));
        assert_eq!(
            found(&temp, "bjö hunter").await,
            (vec![], vec![], vec![c.hunter]),
            "every word must match"
        );
    }

    #[tokio::test]
    async fn an_artist_only_ever_second_is_found_through_their_tracks_alone() {
        let temp = music_database();
        let c = catalog(&temp);

        assert_eq!(
            found(&temp, "mark bell").await,
            (vec![], vec![], vec![c.hunter])
        );
        let artists: Vec<i64> = found(&temp, "bell").await.0;
        assert!(!artists.contains(&c.mark_bell));
    }

    #[tokio::test]
    async fn an_answer_holds_the_entries_the_lists_show() {
        let temp = music_database();
        let c = catalog(&temp);

        let results = search(Arc::clone(&temp.db), MEMBER, "bjork").await.unwrap();

        assert_eq!(results.artists[0].data.name, "Björk");
        assert_eq!(results.artists[0].data.album_count, 1);
        let hunter = &results.tracks[1].data;
        assert_eq!(
            (hunter.title.as_str(), hunter.album_id),
            ("Hunter", c.homogenic)
        );
        let names: Vec<&str> = hunter.artists.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, ["Björk", "Mark Bell"]);
        let albums = search(Arc::clone(&temp.db), MEMBER, "homogenic")
            .await
            .unwrap()
            .albums;
        assert_eq!(albums[0].data.track_count, 2);
        assert_eq!(albums[0].data.artist.as_ref().map(|a| a.id), Some(c.bjork));
    }

    #[tokio::test]
    async fn the_index_follows_renames_new_artists_and_deletions() {
        let temp = music_database();
        let c = catalog(&temp);
        let guest = write(&temp, |conn| {
            conn.execute(
                "UPDATE music_albums SET title = 'Vespertine' WHERE id = ?1",
                [c.homogenic],
            )
            .unwrap();
            conn.execute(
                "UPDATE music_tracks SET title = 'Pagan Poetry' WHERE id = ?1",
                [c.joga],
            )
            .unwrap();
            conn.execute(
                "UPDATE music_artists SET name = 'Bjork G' WHERE id = ?1",
                [c.bjork],
            )
            .unwrap();
            let guest = artist(conn, "Guest");
            set_track_artists(conn, c.hunter, &[guest]).unwrap();
            guest
        });

        assert_eq!(found(&temp, "homogenic").await, (vec![], vec![], vec![]));
        assert_eq!(
            found(&temp, "vesper").await,
            (vec![], vec![c.homogenic], vec![])
        );
        assert_eq!(found(&temp, "joga").await, (vec![], vec![], vec![]));
        assert_eq!(found(&temp, "pagan").await, (vec![], vec![], vec![c.joga]));
        assert_eq!(found(&temp, "mark").await, (vec![], vec![], vec![]));
        assert_eq!(
            found(&temp, "guest").await,
            (vec![], vec![], vec![c.hunter])
        );
        assert_eq!(
            found(&temp, "bjork g").await,
            (vec![c.bjork], vec![], vec![c.joga])
        );

        write(&temp, |conn| {
            conn.execute("DELETE FROM music_tracks WHERE id = ?1", [c.hunter])
                .unwrap();
        });
        assert_eq!(found(&temp, "guest").await, (vec![], vec![], vec![]));
        let indexed: i64 = write(&temp, |conn| {
            conn.query_row(
                "SELECT COUNT(*) FROM music_tracks_fts WHERE rowid = ?1",
                [c.hunter],
                |row| row.get(0),
            )
            .unwrap()
        });
        assert_eq!(indexed, 0, "a deleted track leaves no row in the index");
        let guests = found(&temp, "guest").await.0;
        assert!(!guests.contains(&guest), "they lead no album");
    }

    #[tokio::test]
    async fn each_kind_holds_at_most_fifty_and_a_query_without_a_word_finds_nothing() {
        let temp = music_database();
        let c = catalog(&temp);
        write(&temp, |conn| {
            for number in 0..60 {
                album(
                    conn,
                    AlbumRow {
                        directory: c.directory,
                        title: &format!("Remix {number}"),
                        album_artist: None,
                        year: None,
                        cover: None,
                    },
                );
            }
        });

        assert_eq!(found(&temp, "remix").await.1.len(), MOST_HITS);
        assert_eq!(found(&temp, "?! --").await, (vec![], vec![], vec![]));
        for query in ["", "   ", &"x".repeat(201)] {
            assert!(
                matches!(
                    search(Arc::clone(&temp.db), MEMBER, query).await,
                    Err(AppErrors::InvalidRequest)
                ),
                "{query:?}"
            );
        }
    }

    #[test]
    fn the_migration_indexes_the_rows_already_there() {
        let temp = music_database();
        let c = catalog(&temp);
        write(&temp, |conn| {
            let added: Vec<(String, String)> = conn
                .prepare(
                    "SELECT type, name FROM sqlite_master WHERE type IN ('trigger', 'view') \
                     AND name LIKE 'music%search%' ORDER BY type",
                )
                .unwrap()
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap();
            assert_eq!(added.len(), 12, "{added:?}");
            for (kind, name) in added {
                conn.execute_batch(&format!("DROP {kind} {name}")).unwrap();
            }
            conn.execute_batch(
                "DROP TABLE music_artists_fts; DROP TABLE music_albums_fts; \
                 DROP TABLE music_tracks_fts;",
            )
            .unwrap();
            conn.execute_batch(include_str!("../../migrations/0003_search.sql"))
                .unwrap();
        });

        let runtime = tokio::runtime::Runtime::new().unwrap();
        assert_eq!(
            runtime.block_on(found(&temp, "bjork")),
            (vec![c.bjork], vec![], vec![c.joga, c.hunter])
        );
        assert_eq!(
            runtime.block_on(found(&temp, "homogenic")),
            (vec![], vec![c.homogenic], vec![])
        );
    }
}
