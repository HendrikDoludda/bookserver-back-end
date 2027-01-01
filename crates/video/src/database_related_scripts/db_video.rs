//! The queries on video's tables the operation traits can't express: a file's episodes, tracks and
//! chapters, what no file plays any more, and the cover files the rows name.

use std::collections::HashSet;

use rusqlite::{params, Connection, Params, Row};

use crate::{
    database_related_scripts::{db_video_metadata, video_rows::WorkRow},
    video_models::{Chapter, Episode, Movie, Season, Show, Track, TrackSource},
};
use bookserver_core::{
    database_related_scripts::{db::logged, table::Table},
    error_types::DatabaseError,
    models::WithId,
};

/// The rows `query` answers, each read with `read`; a failure is logged as one of `table`.
pub(crate) fn rows<T>(
    conn: &Connection,
    table: &'static str,
    query: &str,
    params: impl Params,
    read: impl FnMut(&Row) -> rusqlite::Result<T>,
) -> Result<Vec<T>, DatabaseError> {
    conn.prepare(query)
        .and_then(|mut statement| statement.query_map(params, read)?.collect())
        .map_err(logged("reading", table, DatabaseError::QueryFailure))
}

pub(super) fn change(
    conn: &Connection,
    table: &'static str,
    query: &str,
    params: impl Params,
) -> Result<usize, DatabaseError> {
    conn.execute(query, params)
        .map_err(logged("changing", table, DatabaseError::UpdatingFailure))
}

// === What a file holds =======================================================

/// The ids of the episodes the file `file_id` holds, in order.
pub fn episodes_of_file(conn: &Connection, file_id: i64) -> Result<Vec<i64>, DatabaseError> {
    rows(
        conn,
        "video_file_episodes",
        "SELECT episode_id FROM video_file_episodes WHERE file_id = ?1 ORDER BY position",
        [file_id],
        |row| row.get(0),
    )
}

/// Makes `episodes` all that the file `file_id` holds, in their order.
pub fn set_episodes(
    conn: &Connection,
    file_id: i64,
    episodes: &[i64],
) -> Result<(), DatabaseError> {
    const TABLE: &str = "video_file_episodes";
    change(
        conn,
        TABLE,
        "DELETE FROM video_file_episodes WHERE file_id = ?1",
        [file_id],
    )?;
    for (position, episode) in episodes.iter().enumerate() {
        change(
            conn,
            TABLE,
            "INSERT INTO video_file_episodes (file_id, episode_id, position) VALUES (?1, ?2, ?3)",
            params![file_id, episode, position as i64],
        )?;
    }
    Ok(())
}

/// Replaces the tracks of the file `file_id` with `tracks`.
pub fn set_tracks(conn: &Connection, file_id: i64, tracks: &[Track]) -> Result<(), DatabaseError> {
    const TABLE: &str = "video_tracks";
    change(
        conn,
        TABLE,
        "DELETE FROM video_tracks WHERE file_id = ?1",
        [file_id],
    )?;
    for track in tracks {
        let (stream_index, file_path) = match &track.source {
            TrackSource::Stream(index) => (Some(*index), None),
            TrackSource::File(path) => (None, Some(path)),
        };
        change(
            conn,
            TABLE,
            "INSERT INTO video_tracks (file_id, kind, stream_index, file_path, codec, profile, \
             language, title, width, height, frame_rate, interlaced, hdr, dolby_vision_profile, \
             dolby_vision_compatibility, channels, is_default, is_forced, is_hearing_impaired) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, \
             ?18, ?19)",
            params![
                file_id,
                track.kind,
                stream_index,
                file_path,
                track.codec,
                track.profile,
                track.language,
                track.title,
                track.width,
                track.height,
                track.frame_rate,
                track.interlaced,
                track.hdr,
                track.dolby_vision_profile,
                track.dolby_vision_compatibility,
                track.channels,
                track.is_default,
                track.is_forced,
                track.is_hearing_impaired
            ],
        )?;
    }
    Ok(())
}

/// The tracks of the file `file_id`: its streams in their order, then the files beside it.
pub fn tracks_of(conn: &Connection, file_id: i64) -> Result<Vec<WithId<Track>>, DatabaseError> {
    rows(
        conn,
        "video_tracks",
        "SELECT * FROM video_tracks WHERE file_id = ?1 \
         ORDER BY stream_index IS NULL, stream_index, file_path",
        [file_id],
        |row| {
            let source = match row.get("stream_index")? {
                Some(index) => TrackSource::Stream(index),
                None => TrackSource::File(row.get("file_path")?),
            };
            let track = Track {
                kind: row.get("kind")?,
                source,
                codec: row.get("codec")?,
                profile: row.get("profile")?,
                language: row.get("language")?,
                title: row.get("title")?,
                width: row.get("width")?,
                height: row.get("height")?,
                frame_rate: row.get("frame_rate")?,
                interlaced: row.get("interlaced")?,
                hdr: row.get("hdr")?,
                dolby_vision_profile: row.get("dolby_vision_profile")?,
                dolby_vision_compatibility: row.get("dolby_vision_compatibility")?,
                channels: row.get("channels")?,
                is_default: row.get("is_default")?,
                is_forced: row.get("is_forced")?,
                is_hearing_impaired: row.get("is_hearing_impaired")?,
            };
            Ok(WithId {
                id: row.get("id")?,
                data: track,
            })
        },
    )
}

/// The path of the subtitle file that is the track `track_id`, and its video's directory; `None`
/// for a track inside a video.
pub fn subtitle_place(
    conn: &Connection,
    track_id: i64,
) -> Result<Option<(String, i64)>, DatabaseError> {
    let found = rows(
        conn,
        "video_tracks",
        "SELECT tracks.file_path, files.directory_id FROM video_tracks AS tracks \
         JOIN video_files AS files ON files.id = tracks.file_id \
         WHERE tracks.id = ?1 AND tracks.file_path IS NOT NULL",
        [track_id],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    Ok(found.into_iter().next())
}

/// Replaces the chapters of the file `file_id` with `chapters`.
pub fn set_chapters(
    conn: &Connection,
    file_id: i64,
    chapters: &[Chapter],
) -> Result<(), DatabaseError> {
    const TABLE: &str = "video_chapters";
    change(
        conn,
        TABLE,
        "DELETE FROM video_chapters WHERE file_id = ?1",
        [file_id],
    )?;
    for (position, chapter) in chapters.iter().enumerate() {
        change(
            conn,
            TABLE,
            "INSERT INTO video_chapters (file_id, position, start_ms, title) \
             VALUES (?1, ?2, ?3, ?4)",
            params![file_id, position as i64, chapter.start_ms, chapter.title],
        )?;
    }
    Ok(())
}

pub fn chapters_of(conn: &Connection, file_id: i64) -> Result<Vec<Chapter>, DatabaseError> {
    rows(
        conn,
        "video_chapters",
        "SELECT start_ms, title FROM video_chapters WHERE file_id = ?1 ORDER BY position",
        [file_id],
        |row| {
            Ok(Chapter {
                start_ms: row.get(0)?,
                title: row.get(1)?,
            })
        },
    )
}

// === Movies and shows as wholes ==============================================

/// The paths of the files that play the movie or show `id` of `W`, each with its directory.
pub fn files_of_work<W: WorkFiles>(
    conn: &Connection,
    id: i64,
) -> Result<Vec<(i64, String)>, DatabaseError> {
    rows(conn, W::TABLE, W::FILES, [id], |row| {
        Ok((row.get(0)?, row.get(1)?))
    })
}

/// A movie or a show, with how its files and its file's owner are found.
pub trait WorkFiles: WorkRow {
    /// The `(directory_id, file_path)` of each file of the one `?1`.
    const FILES: &'static str;
    /// The one the file `?1` plays.
    const OF_FILE: &'static str;
}

impl WorkFiles for Movie {
    const FILES: &'static str =
        "SELECT directory_id, file_path FROM video_files WHERE movie_id = ?1";
    const OF_FILE: &'static str =
        "SELECT movie_id FROM video_files WHERE id = ?1 AND movie_id IS NOT NULL";
}

impl WorkFiles for Show {
    const FILES: &'static str = "SELECT DISTINCT files.directory_id, files.file_path \
        FROM video_files AS files \
        JOIN video_file_episodes AS links ON links.file_id = files.id \
        JOIN video_episodes AS episodes ON episodes.id = links.episode_id \
        JOIN video_seasons AS seasons ON seasons.id = episodes.season_id \
        WHERE seasons.show_id = ?1";
    const OF_FILE: &'static str = "SELECT seasons.show_id \
        FROM video_file_episodes AS links \
        JOIN video_episodes AS episodes ON episodes.id = links.episode_id \
        JOIN video_seasons AS seasons ON seasons.id = episodes.season_id \
        WHERE links.file_id = ?1 LIMIT 1";
}

/// The movie or show of `W` the file `file_id` plays, if it plays one.
pub fn work_of_file<W: WorkFiles>(
    conn: &Connection,
    file_id: i64,
) -> Result<Option<i64>, DatabaseError> {
    let found = rows(conn, W::TABLE, W::OF_FILE, [file_id], |row| row.get(0))?;
    Ok(found.first().copied())
}

/// Deletes every movie, episode, season and show no file plays any more, of any directory.
pub fn remove_emptied(conn: &Connection) -> Result<(), DatabaseError> {
    for (table, query) in [
        (
            Movie::TABLE,
            "DELETE FROM video_movies WHERE NOT EXISTS \
             (SELECT 1 FROM video_files WHERE movie_id = video_movies.id)",
        ),
        (
            Episode::TABLE,
            "DELETE FROM video_episodes WHERE NOT EXISTS \
             (SELECT 1 FROM video_file_episodes WHERE episode_id = video_episodes.id)",
        ),
        (
            Season::TABLE,
            "DELETE FROM video_seasons WHERE NOT EXISTS \
             (SELECT 1 FROM video_episodes WHERE season_id = video_seasons.id)",
        ),
        (
            Show::TABLE,
            "DELETE FROM video_shows WHERE NOT EXISTS \
             (SELECT 1 FROM video_seasons WHERE show_id = video_shows.id)",
        ),
    ] {
        change(conn, table, query, [])?;
    }
    Ok(())
}

/// Whether a directory of the library `library_id` holds a movie or show of `W`.
pub fn library_holds<W: WorkRow>(
    conn: &Connection,
    library_id: i64,
) -> Result<bool, DatabaseError> {
    let table = W::TABLE;
    let query = format!(
        "SELECT 1 FROM {table} JOIN directories ON directories.id = {table}.directory_id \
         WHERE directories.library_id = ?1 LIMIT 1"
    );
    Ok(!rows(conn, table, &query, [library_id], |_| Ok(()))?.is_empty())
}

/// The movie or show of the directory `directory_id` stored by `match_key`: its id, and the title
/// the lists show.
pub fn named<W: WorkRow>(
    conn: &Connection,
    directory_id: i64,
    match_key: &str,
) -> Result<Option<(i64, String)>, DatabaseError> {
    let (table, in_metadata) = (W::TABLE, W::IN_METADATA);
    let query = format!(
        "SELECT works.id, COALESCE(known.title, works.title) FROM {table} AS works \
         LEFT JOIN video_metadata AS known ON known.{in_metadata} = works.id \
         WHERE works.directory_id = ?1 AND works.match_key = ?2"
    );
    let found = rows(
        conn,
        table,
        &query,
        params![directory_id, match_key],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    Ok(found.into_iter().next())
}

/// Whether the show `show_id` has the episode `number`, or the one of the day `aired_on`, in its
/// season `season`.
pub fn has_episode(
    conn: &Connection,
    show_id: i64,
    season: i64,
    number: Option<i64>,
    aired_on: Option<&str>,
) -> Result<bool, DatabaseError> {
    let found = rows(
        conn,
        Episode::TABLE,
        "SELECT 1 FROM video_episodes AS episodes \
         JOIN video_seasons AS seasons ON seasons.id = episodes.season_id \
         WHERE seasons.show_id = ?1 AND seasons.number = ?2 \
         AND (episodes.number = ?3 OR episodes.aired_on = ?4)",
        params![show_id, season, number, aired_on],
        |_| Ok(()),
    )?;
    Ok(!found.is_empty())
}

/// A file of a movie, as its pictures are looked for.
pub struct MoviePlace {
    pub movie_id: i64,
    pub file_path: String,
}

/// The files of movies in the directory `directory_id`, by path.
pub fn movie_places(
    conn: &Connection,
    directory_id: i64,
) -> Result<Vec<MoviePlace>, DatabaseError> {
    rows(
        conn,
        "video_files",
        "SELECT movie_id, file_path FROM video_files \
         WHERE directory_id = ?1 AND movie_id IS NOT NULL ORDER BY file_path",
        [directory_id],
        |row| {
            Ok(MoviePlace {
                movie_id: row.get(0)?,
                file_path: row.get(1)?,
            })
        },
    )
}

/// An episode a file holds, as its pictures are looked for.
pub struct EpisodePlace {
    pub show_id: i64,
    pub season_id: i64,
    pub season: i64,
    pub episode_id: i64,
    pub file_path: String,
}

/// The episodes the files in the directory `directory_id` hold, by path.
pub fn episode_places(
    conn: &Connection,
    directory_id: i64,
) -> Result<Vec<EpisodePlace>, DatabaseError> {
    rows(
        conn,
        "video_files",
        "SELECT seasons.show_id, seasons.id, seasons.number, episodes.id, files.file_path \
         FROM video_files AS files \
         JOIN video_file_episodes AS links ON links.file_id = files.id \
         JOIN video_episodes AS episodes ON episodes.id = links.episode_id \
         JOIN video_seasons AS seasons ON seasons.id = episodes.season_id \
         WHERE files.directory_id = ?1 ORDER BY files.file_path, links.position",
        [directory_id],
        |row| {
            Ok(EpisodePlace {
                show_id: row.get(0)?,
                season_id: row.get(1)?,
                season: row.get(2)?,
                episode_id: row.get(3)?,
                file_path: row.get(4)?,
            })
        },
    )
}

/// Every cover file video's rows name.
pub fn cover_names(conn: &Connection) -> Result<HashSet<String>, DatabaseError> {
    let names = rows(
        conn,
        "video's pictures",
        "SELECT poster_image AS name FROM video_movies WHERE name IS NOT NULL \
         UNION SELECT backdrop_image AS name FROM video_movies WHERE name IS NOT NULL \
         UNION SELECT poster_image AS name FROM video_shows WHERE name IS NOT NULL \
         UNION SELECT backdrop_image AS name FROM video_shows WHERE name IS NOT NULL \
         UNION SELECT poster_image AS name FROM video_seasons WHERE name IS NOT NULL \
         UNION SELECT still_image AS name FROM video_episodes WHERE name IS NOT NULL",
        [],
        |row| row.get(0),
    )?;
    let mut names: HashSet<String> = names.into_iter().collect();
    names.extend(db_video_metadata::picture_names(conn)?);
    Ok(names)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        test_support::{ids, insert_directory, sound_file, video_connection, work},
        video_models::{Hdr, TrackKind, VideoFile},
    };
    use bookserver_core::db::Database;

    fn tracks(conn: &Connection, file: i64) -> Vec<Track> {
        let tracks = tracks_of(conn, file).unwrap().into_iter();
        tracks.map(|track| track.data).collect()
    }

    fn insert_movie(conn: &Connection, directory: i64, title: &str) -> i64 {
        Database::insert_with_connection(conn, &Movie(work(directory, title))).unwrap()
    }

    /// A show of one season with one episode; the ids of all three.
    fn insert_show(conn: &Connection, directory: i64, title: &str) -> (i64, i64, i64) {
        let show = Database::insert_with_connection(conn, &Show(work(directory, title))).unwrap();
        let season = Season {
            show_id: show,
            number: 1,
            poster_image: None,
            pictures_fingerprint: None,
        };
        let season = Database::insert_with_connection(conn, &season).unwrap();
        (show, season, insert_episode(conn, season, 1).unwrap())
    }

    fn insert_episode(conn: &Connection, season: i64, number: i64) -> Result<i64, DatabaseError> {
        let episode = Episode {
            season_id: season,
            number: Some(number),
            aired_on: None,
            title: None,
            still_image: None,
            pictures_fingerprint: None,
        };
        Database::insert_with_connection(conn, &episode)
    }

    fn insert_file(conn: &Connection, directory: i64, path: &str, movie: Option<i64>) -> i64 {
        let file = VideoFile {
            movie_id: movie,
            ..sound_file(directory, path)
        };
        Database::insert_with_connection(conn, &file).unwrap()
    }

    fn count(conn: &Connection, table: &str) -> usize {
        conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
            row.get::<_, i64>(0)
        })
        .unwrap() as usize
    }

    #[test]
    fn a_files_tracks_read_back_streams_first_and_are_replaced_whole() {
        let conn = video_connection();
        let directory = insert_directory(&conn, "/video");
        let file = insert_file(&conn, directory, "/video/a.mkv", None);
        let picture = Track {
            profile: Some("Main 10".to_string()),
            width: Some(3840),
            height: Some(2160),
            frame_rate: Some(23.976),
            interlaced: true,
            hdr: Some(Hdr::Hdr10),
            dolby_vision_profile: Some(8),
            dolby_vision_compatibility: Some(1),
            is_default: true,
            ..Track::new(TrackKind::Video, TrackSource::Stream(0), "hevc".to_string())
        };
        let sound = Track {
            language: Some("en".to_string()),
            title: Some("Commentary".to_string()),
            channels: Some(6),
            ..Track::new(TrackKind::Audio, TrackSource::Stream(1), "ac3".to_string())
        };
        let beside = Track {
            is_forced: true,
            is_hearing_impaired: true,
            ..Track::new(
                TrackKind::Subtitle,
                TrackSource::File("/video/a.en.srt".to_string()),
                "srt".to_string(),
            )
        };

        set_tracks(
            &conn,
            file,
            &[beside.clone(), sound.clone(), picture.clone()],
        )
        .unwrap();
        assert_eq!(tracks(&conn, file), [picture.clone(), sound, beside]);

        set_tracks(&conn, file, std::slice::from_ref(&picture)).unwrap();
        assert_eq!(tracks(&conn, file), [picture]);
    }

    #[test]
    fn a_files_chapters_and_episodes_keep_their_order_and_are_replaced_whole() {
        let conn = video_connection();
        let directory = insert_directory(&conn, "/video");
        let file = insert_file(&conn, directory, "/video/a.mkv", None);
        let (_, season, first) = insert_show(&conn, directory, "Lost");
        let second = insert_episode(&conn, season, 2).unwrap();
        let chapter = |start_ms, title: Option<&str>| Chapter {
            start_ms,
            title: title.map(str::to_string),
        };
        let chapters = [chapter(0, Some("Intro")), chapter(90_000, None)];

        set_chapters(&conn, file, &chapters).unwrap();
        set_episodes(&conn, file, &[second, first]).unwrap();
        assert_eq!(chapters_of(&conn, file).unwrap(), chapters);
        assert_eq!(episodes_of_file(&conn, file).unwrap(), [second, first]);

        set_chapters(&conn, file, &[]).unwrap();
        set_episodes(&conn, file, &[first]).unwrap();
        assert!(chapters_of(&conn, file).unwrap().is_empty());
        assert_eq!(episodes_of_file(&conn, file).unwrap(), [first]);
    }

    #[test]
    fn a_movies_and_a_shows_files_are_found_and_each_files_own_movie_or_show() {
        let conn = video_connection();
        let directory = insert_directory(&conn, "/video");
        let heat = insert_movie(&conn, directory, "Heat");
        let (lost, season, first) = insert_show(&conn, directory, "Lost");
        let second = insert_episode(&conn, season, 2).unwrap();
        let movie_file = insert_file(&conn, directory, "/video/Heat.mkv", Some(heat));
        let both = insert_file(&conn, directory, "/video/Lost.mkv", None);
        set_episodes(&conn, both, &[first, second]).unwrap();

        let heats = [(directory, "/video/Heat.mkv".to_string())];
        let losts = [(directory, "/video/Lost.mkv".to_string())];
        assert_eq!(files_of_work::<Movie>(&conn, heat).unwrap(), heats);
        assert_eq!(
            files_of_work::<Show>(&conn, lost).unwrap(),
            losts,
            "a file of two episodes is listed once"
        );
        assert_eq!(
            work_of_file::<Movie>(&conn, movie_file).unwrap(),
            Some(heat)
        );
        assert_eq!(work_of_file::<Show>(&conn, movie_file).unwrap(), None);
        assert_eq!(work_of_file::<Show>(&conn, both).unwrap(), Some(lost));
        assert_eq!(work_of_file::<Movie>(&conn, both).unwrap(), None);
    }

    #[test]
    fn what_no_file_plays_any_more_goes_up_to_the_show_and_the_rest_stays() {
        let conn = video_connection();
        let directory = insert_directory(&conn, "/video");
        let kept_movie = insert_movie(&conn, directory, "Heat");
        insert_file(&conn, directory, "/video/Heat.mkv", Some(kept_movie));
        insert_movie(&conn, directory, "Gone");
        let (kept_show, season, kept_episode) = insert_show(&conn, directory, "Lost");
        insert_episode(&conn, season, 2).unwrap();
        let file = insert_file(&conn, directory, "/video/Lost.mkv", None);
        set_episodes(&conn, file, &[kept_episode]).unwrap();
        insert_show(&conn, directory, "Gone too");

        remove_emptied(&conn).unwrap();

        assert_eq!(ids(&conn, "video_movies"), [kept_movie]);
        assert_eq!(ids(&conn, "video_shows"), [kept_show]);
        assert_eq!(ids(&conn, "video_seasons"), [season]);
        assert_eq!(ids(&conn, "video_episodes"), [kept_episode]);
    }

    #[test]
    fn a_movie_or_an_episode_that_still_has_a_file_cant_be_deleted() {
        let conn = video_connection();
        let directory = insert_directory(&conn, "/video");
        let movie = insert_movie(&conn, directory, "Heat");
        insert_file(&conn, directory, "/video/Heat.mkv", Some(movie));
        let (_, _, episode) = insert_show(&conn, directory, "Lost");
        let file = insert_file(&conn, directory, "/video/Lost.mkv", None);
        set_episodes(&conn, file, &[episode]).unwrap();

        for (table, id) in [("video_movies", movie), ("video_episodes", episode)] {
            let deleted = conn.execute(&format!("DELETE FROM {table} WHERE id = ?1"), [id]);
            assert!(deleted.is_err(), "{table}");
        }
    }

    #[test]
    fn removing_a_directory_removes_everything_in_it_and_nothing_else() {
        let conn = video_connection();
        let (removed, kept) = (insert_directory(&conn, "/a"), insert_directory(&conn, "/b"));
        for (directory, root) in [(removed, "/a"), (kept, "/b")] {
            let movie = insert_movie(&conn, directory, "Heat");
            let file = insert_file(&conn, directory, &format!("{root}/Heat.mkv"), Some(movie));
            set_chapters(
                &conn,
                file,
                &[Chapter {
                    start_ms: 0,
                    title: None,
                }],
            )
            .unwrap();
            let track = Track::new(TrackKind::Video, TrackSource::Stream(0), "h264".to_string());
            set_tracks(&conn, file, &[track]).unwrap();
            let (_, _, episode) = insert_show(&conn, directory, "Lost");
            let file = insert_file(&conn, directory, &format!("{root}/Lost.mkv"), None);
            set_episodes(&conn, file, &[episode]).unwrap();
        }

        conn.execute("DELETE FROM directories WHERE id = ?1", [removed])
            .unwrap();

        for (table, left) in [
            ("video_movies", 1),
            ("video_shows", 1),
            ("video_seasons", 1),
            ("video_episodes", 1),
            ("video_files", 2),
            ("video_file_episodes", 1),
            ("video_tracks", 1),
            ("video_chapters", 1),
        ] {
            assert_eq!(count(&conn, table), left, "{table}");
        }
        assert_eq!(files_of_work::<Movie>(&conn, 2).unwrap()[0].0, kept);
    }

    #[test]
    fn a_title_is_stored_once_a_directory_and_an_episode_once_a_season() {
        let conn = video_connection();
        let (one, other) = (insert_directory(&conn, "/a"), insert_directory(&conn, "/b"));
        insert_movie(&conn, one, "Heat");
        let (_, season, _) = insert_show(&conn, one, "Lost");

        let again = Database::insert_with_connection(&conn, &Movie(work(one, "Heat")));
        assert!(again.is_err());
        insert_movie(&conn, other, "Heat");
        assert!(insert_episode(&conn, season, 1).is_err());
        assert!(insert_episode(&conn, season, 2).is_ok());
    }

    #[test]
    fn an_episode_has_a_number_or_a_date_and_never_both_or_neither() {
        let conn = video_connection();
        let directory = insert_directory(&conn, "/video");
        let (_, season, _) = insert_show(&conn, directory, "News");
        let insert = |number: Option<i64>, aired_on: Option<&str>| {
            conn.execute(
                "INSERT INTO video_episodes (season_id, number, aired_on) VALUES (?1, ?2, ?3)",
                params![season, number, aired_on],
            )
        };

        assert!(insert(None, Some("2024-05-01")).is_ok());
        assert!(insert(None, Some("2024-05-02")).is_ok());
        assert!(insert(None, Some("2024-05-01")).is_err(), "twice");
        assert!(insert(None, None).is_err(), "neither");
        assert!(insert(Some(9), Some("2024-05-03")).is_err(), "both");
        assert!(insert(None, Some("01.05.2024")).is_err(), "another form");
    }

    #[test]
    fn a_track_is_a_stream_or_a_subtitle_file_and_never_both() {
        let conn = video_connection();
        let directory = insert_directory(&conn, "/video");
        let file = insert_file(&conn, directory, "/video/a.mkv", None);
        let insert = |kind: &str, stream: Option<i64>, path: Option<&str>| {
            conn.execute(
                "INSERT INTO video_tracks (file_id, kind, stream_index, file_path, codec,                  is_default, is_forced, is_hearing_impaired) VALUES (?1, ?2, ?3, ?4, 'x', 0, 0, 0)",
                params![file, kind, stream, path],
            )
        };

        assert!(insert("subtitle", None, Some("/video/a.srt")).is_ok());
        assert!(insert("audio", Some(1), None).is_ok());
        assert!(insert("audio", Some(1), None).is_err(), "a stream twice");
        assert!(insert("audio", None, Some("/video/a.ac3")).is_err());
        assert!(insert("subtitle", Some(2), Some("/video/b.srt")).is_err());
        assert!(insert("subtitle", None, None).is_err());
        assert!(insert("data", Some(3), None).is_err());
    }

    #[test]
    fn every_picture_a_row_names_is_named_and_an_empty_library_names_none() {
        let conn = video_connection();
        assert!(cover_names(&conn).unwrap().is_empty());
        let directory = insert_directory(&conn, "/video");
        insert_movie(&conn, directory, "Heat");
        insert_show(&conn, directory, "Lost");
        for (table, column) in [
            ("video_movies", "poster_image"),
            ("video_movies", "backdrop_image"),
            ("video_shows", "poster_image"),
            ("video_shows", "backdrop_image"),
            ("video_seasons", "poster_image"),
            ("video_episodes", "still_image"),
        ] {
            conn.execute(
                &format!("UPDATE {table} SET {column} = ?1"),
                [format!("{table}.{column}")],
            )
            .unwrap();
        }

        let names = cover_names(&conn).unwrap();

        assert_eq!(names.len(), 6, "{names:?}");
        assert!(names.contains("video_episodes.still_image"));
    }
}
