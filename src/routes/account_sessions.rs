//! A user's own sessions: the devices they are signed in on, and ending one of them.

use std::{cmp::Reverse, sync::Arc, time::SystemTime};

use crate::{
    data_models::authentication_model::DeviceSession,
    db::{convert_system_time_to_unix_time, Database},
    error_types::{AppErrors, DatabaseError},
    models::{QuerySeparator, Sessions, SessionsDatabaseColumns, WithId},
};

/// The sessions of `user_id` whose refresh token still works at `now` — the rest can't come back
/// and wait for the user's next login to be cleared — most recently used first, with the session
/// `current_session_id` marked.
pub async fn own_sessions(
    db: Arc<Database>,
    user_id: i64,
    current_session_id: i64,
    now: SystemTime,
) -> Result<Vec<WithId<DeviceSession>>, AppErrors> {
    db.read(move |conn| {
        let mut sessions: Vec<WithId<DeviceSession>> =
            Database::search_for_multiple_rows_with_connection::<Sessions>(
                conn,
                &[SessionsDatabaseColumns::UserId],
                &[&user_id],
                QuerySeparator::And,
            )?
            .into_iter()
            .filter(|session| session.refresh_token_expiration_date > now)
            .map(|session| WithId {
                id: session.session_id,
                data: DeviceSession {
                    current: session.session_id == current_session_id,
                    device_name: session.device_name,
                    platform: session.platform,
                    created_at: convert_system_time_to_unix_time(session.created_at),
                    last_used_at: convert_system_time_to_unix_time(session.last_used_at),
                },
            })
            .collect();
        sessions.sort_by_key(|session| Reverse((session.data.last_used_at, session.id)));
        Ok(sessions)
    })
    .await
}

/// Ends the session `session_id` of `user_id`; 404 `not_found` for one that isn't theirs, so
/// another user's ids can't be told from ids that don't exist.
pub async fn end_own_session(
    db: Arc<Database>,
    user_id: i64,
    session_id: i64,
) -> Result<(), AppErrors> {
    db.transact(move |conn| {
        let ended = Database::remove_entry_with_connection_based_on_columns::<Sessions>(
            conn,
            &[
                SessionsDatabaseColumns::SessionId,
                SessionsDatabaseColumns::UserId,
            ],
            &[&session_id, &user_id],
            QuerySeparator::And,
        )?;
        if ended == 0 {
            return Err(DatabaseError::EntryNotFound.into());
        }
        Ok(())
    })
    .await
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, UNIX_EPOCH};

    use rusqlite::params;

    use super::*;
    use crate::test_support::{insert_user, TempDatabase};

    const NOW: i64 = 2_000_000_000;

    fn at(secs: i64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(secs as u64)
    }

    /// A session of `user_id` on `device`, made at `created`, last used at `used`, whose refresh
    /// token works until `refresh_until`; answers its id.
    fn add_session(
        temp: &TempDatabase,
        user_id: i64,
        device: &str,
        created: i64,
        used: i64,
        refresh_until: i64,
    ) -> i64 {
        let device = device.to_string();
        temp.db
            .setup_new_transaction(move |conn| {
                conn.execute(
                    "INSERT INTO sessions (user_id, device_id, device_name, platform, \
                     refresh_token_hashed, refresh_token_valid_until, session_token_hashed, \
                     session_token_valid_until, created_at, last_used_at) \
                     VALUES (?1, ?2, ?2, 'ios', 'r-' || ?2 || ?1, ?3, 's-' || ?2 || ?1, ?3, ?4, ?5)",
                    params![user_id, device, refresh_until, created, used],
                )
                .unwrap();
                Ok(conn.last_insert_rowid())
            })
            .unwrap()
    }

    fn add_user(temp: &TempDatabase, username: &str) -> i64 {
        temp.db
            .setup_new_transaction(|conn| Ok(insert_user(conn, username)))
            .unwrap()
    }

    fn sessions_of(temp: &TempDatabase, user_id: i64) -> i64 {
        temp.db
            .read_now(move |conn| {
                Ok(conn
                    .query_row(
                        "SELECT COUNT(*) FROM sessions WHERE user_id = ?1",
                        [user_id],
                        |row| row.get(0),
                    )
                    .unwrap())
            })
            .unwrap()
    }

    #[tokio::test]
    async fn the_list_has_only_your_sessions_still_able_to_refresh_most_recently_used_first() {
        let temp = TempDatabase::open();
        let alice = add_user(&temp, "alice");
        let bob = add_user(&temp, "bob");
        let phone = add_session(&temp, alice, "phone", 100, NOW - 60, NOW + 10);
        let mac = add_session(&temp, alice, "mac", 200, NOW - 10, NOW + 10);
        add_session(&temp, alice, "old tablet", 50, NOW - 999, NOW);
        add_session(&temp, bob, "bob's phone", 300, NOW, NOW + 10);

        let sessions = own_sessions(Arc::clone(&temp.db), alice, phone, at(NOW))
            .await
            .unwrap();

        let listed: Vec<(i64, &str, &str, i64, i64, bool)> = sessions
            .iter()
            .map(|session| {
                (
                    session.id,
                    session.data.device_name.as_str(),
                    session.data.platform.as_str(),
                    session.data.created_at,
                    session.data.last_used_at,
                    session.data.current,
                )
            })
            .collect();
        assert_eq!(
            listed,
            [
                (mac, "mac", "ios", 200, NOW - 10, false),
                (phone, "phone", "ios", 100, NOW - 60, true),
            ]
        );
    }

    #[tokio::test]
    async fn sessions_used_at_the_same_moment_list_the_newer_first() {
        let temp = TempDatabase::open();
        let alice = add_user(&temp, "alice");
        let first = add_session(&temp, alice, "phone", 100, NOW, NOW + 10);
        let second = add_session(&temp, alice, "mac", 100, NOW, NOW + 10);

        let sessions = own_sessions(Arc::clone(&temp.db), alice, first, at(NOW))
            .await
            .unwrap();

        let ids: Vec<i64> = sessions.iter().map(|session| session.id).collect();
        assert_eq!(ids, [second, first]);
    }

    #[tokio::test]
    async fn the_answer_carries_no_token() {
        let temp = TempDatabase::open();
        let alice = add_user(&temp, "alice");
        let phone = add_session(&temp, alice, "phone", 100, NOW, NOW + 10);

        let sessions = own_sessions(Arc::clone(&temp.db), alice, phone, at(NOW))
            .await
            .unwrap();

        let json = serde_json::to_value(&sessions).unwrap();
        assert_eq!(
            json,
            serde_json::json!([{
                "id": phone,
                "device_name": "phone",
                "platform": "ios",
                "created_at": 100,
                "last_used_at": NOW,
                "current": true,
            }])
        );
    }

    #[tokio::test]
    async fn ending_one_of_your_sessions_leaves_the_others() {
        let temp = TempDatabase::open();
        let alice = add_user(&temp, "alice");
        let phone = add_session(&temp, alice, "phone", 100, NOW, NOW + 10);
        let mac = add_session(&temp, alice, "mac", 100, NOW, NOW + 10);

        end_own_session(Arc::clone(&temp.db), alice, phone)
            .await
            .unwrap();

        let left: Vec<i64> = own_sessions(Arc::clone(&temp.db), alice, mac, at(NOW))
            .await
            .unwrap()
            .iter()
            .map(|session| session.id)
            .collect();
        assert_eq!(left, [mac]);
    }

    #[tokio::test]
    async fn another_users_session_or_an_unknown_one_answers_not_found_and_stays() {
        let temp = TempDatabase::open();
        let alice = add_user(&temp, "alice");
        let bob = add_user(&temp, "bob");
        let bobs = add_session(&temp, bob, "phone", 100, NOW, NOW + 10);

        for id in [bobs, bobs + 1000] {
            let result = end_own_session(Arc::clone(&temp.db), alice, id).await;
            assert!(
                matches!(
                    result,
                    Err(AppErrors::Database(DatabaseError::EntryNotFound))
                ),
                "{id}"
            );
        }
        assert_eq!(sessions_of(&temp, bob), 1);
    }
}
