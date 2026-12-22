//! The time a user listened to music: keeping the sessions their apps measured, and each month's
//! sum.

use std::sync::Arc;

use crate::{
    api_models::{ListeningSession, MusicStatistics},
    database_related_scripts::db_listening,
};
use bookserver_core::{
    db::Database,
    error_types::AppErrors,
    time_spent::{seconds_per_month, MOST_SESSIONS},
};

/// Keeps the user's sessions, all of them or none: 400 `invalid_request` for more than
/// [`MOST_SESSIONS`], or one that isn't a possible time.
pub async fn keep_sessions(
    db: Arc<Database>,
    user_id: i64,
    sessions: Vec<ListeningSession>,
    now: i64,
) -> Result<(), AppErrors> {
    if sessions.len() > MOST_SESSIONS {
        return Err(AppErrors::InvalidRequest);
    }
    let checked = sessions
        .into_iter()
        .map(|one| Ok((one.session.checked(now)?, one)))
        .collect::<Result<Vec<_>, AppErrors>>()?;
    db.transact(move |conn| {
        for (time, one) in checked {
            db_listening::add_session(conn, user_id, one.track_id, &one.session.id, time)?;
        }
        Ok(())
    })
    .await
}

/// The user's listening in each month of `year`.
pub async fn statistics(
    db: Arc<Database>,
    user_id: i64,
    year: i32,
) -> Result<MusicStatistics, AppErrors> {
    db.read(move |conn| {
        let sessions = db_listening::sessions(conn, user_id)?;
        let first_day = sessions
            .iter()
            .flat_map(|session| session.per_day())
            .map(|(day, _)| day)
            .min();
        Ok(MusicStatistics {
            year,
            first_year: first_day.map(|day| day.year_and_month().0),
            listening_seconds: seconds_per_month(sessions, year),
        })
    })
    .await
}

#[cfg(test)]
mod tests {
    use axum::{http::StatusCode, Router};
    use rusqlite::params;
    use serde_json::{json, Value};

    use crate::test_support::{
        album, count, library_with_directory, music_app, music_database, signed_in, track,
        AlbumRow, TrackRow,
    };
    use bookserver_core::test_support::{authorized, call, unix_now, TempDatabase};

    async fn send(
        app: &Router,
        method: &str,
        uri: &str,
        user: &str,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let uri = format!("/api/v1/music{uri}");
        let (status, _, body) = call(app, authorized(method, &uri, user, body)).await;
        (status, serde_json::from_slice(&body).unwrap_or(Value::Null))
    }

    fn one_track(temp: &TempDatabase) -> i64 {
        temp.db
            .setup_new_transaction(|conn| {
                let (_, directory) = library_with_directory(conn, "Music", "music", "/music");
                let album = album(
                    conn,
                    AlbumRow {
                        directory,
                        title: "Album",
                        album_artist: None,
                        year: None,
                        cover: None,
                    },
                );
                Ok(track(
                    conn,
                    TrackRow {
                        album,
                        directory,
                        file_path: "/music/one.flac",
                        title: "One",
                        disc: None,
                        number: None,
                        duration_ms: None,
                        artists: &[],
                    },
                ))
            })
            .unwrap()
    }

    fn session(id: &str, track_id: i64, started_at: i64, seconds: i64) -> Value {
        json!({ "id": id, "track_id": track_id, "started_at": started_at, "seconds": seconds,
                "utc_offset": 60 })
    }

    // 2026-02-28 22:50 UTC: ten minutes before March in Berlin.
    const END_OF_FEBRUARY: i64 = 1_772_323_200 - 4_200;

    #[tokio::test]
    async fn sessions_add_up_per_month_each_once_and_outlive_their_track() {
        let temp = music_database();
        let track = one_track(&temp);
        signed_in(&temp, "alice");
        signed_in(&temp, "bob");
        let app = music_app(&temp);
        let sent = json!({ "sessions": [
            session("a", track, END_OF_FEBRUARY, 900),
            session("b", track + 1, END_OF_FEBRUARY + 7_200, 60),
        ] });

        for _ in 0..2 {
            let (status, _) = send(
                &app,
                "POST",
                "/listening_sessions",
                "alice",
                Some(sent.clone()),
            )
            .await;
            assert_eq!(status, StatusCode::NO_CONTENT);
        }
        temp.db
            .setup_new_transaction(|conn| {
                conn.execute("DELETE FROM music_tracks WHERE id = ?1", params![track])
                    .unwrap();
                Ok(())
            })
            .unwrap();

        let (status, year) = send(&app, "GET", "/statistics?year=2026", "alice", None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            year,
            json!({ "year": 2026, "first_year": 2026,
                    "listening_seconds": [0, 600, 360, 0, 0, 0, 0, 0, 0, 0, 0, 0] })
        );
        let (_, before) = send(&app, "GET", "/statistics?year=2025", "alice", None).await;
        assert_eq!(before["listening_seconds"], json!([0i64; 12].to_vec()));
        let (_, bobs) = send(&app, "GET", "/statistics?year=2026", "bob", None).await;
        assert_eq!(
            (&bobs["first_year"], &bobs["listening_seconds"]),
            (&Value::Null, &json!([0i64; 12].to_vec()))
        );
    }

    #[tokio::test]
    async fn one_impossible_session_or_too_many_refuse_the_whole_request() {
        let temp = music_database();
        let track = one_track(&temp);
        signed_in(&temp, "alice");
        let app = music_app(&temp);
        let now = unix_now();
        let many: Vec<Value> = (0..501)
            .map(|n| session(&n.to_string(), track, now - 60, 1))
            .collect();

        for refused in [
            json!([
                session("a", track, now - 60, 60),
                session("b", track, now, 0)
            ]),
            json!(many),
        ] {
            let (status, answer) = send(
                &app,
                "POST",
                "/listening_sessions",
                "alice",
                Some(json!({ "sessions": refused })),
            )
            .await;
            assert_eq!(status, StatusCode::BAD_REQUEST);
            assert_eq!(answer["error"], "invalid_request");
        }
        assert_eq!(count(&temp.db, "music_listening_sessions"), 0);
    }
}
