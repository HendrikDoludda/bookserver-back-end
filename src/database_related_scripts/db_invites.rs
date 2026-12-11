//! The `invites` table beyond the generic `Insert`: whether an invite is still open — unused and
//! within its time — is `used_by IS NULL` and `expires_at > now`, which the generic traits can't
//! express. Times are unix seconds.

use rusqlite::{params, Connection, OptionalExtension};

use crate::{
    data_models::users_model::OpenInvite, database_related_scripts::db::logged,
    error_types::DatabaseError,
};

/// The invites still open at `now`, newest first, with who made each.
pub fn open(conn: &Connection, now: i64) -> Result<Vec<OpenInvite>, DatabaseError> {
    conn.prepare(
        "SELECT i.id, u.username, i.created_at, i.expires_at FROM invites i \
         JOIN users u ON u.id = i.created_by \
         WHERE i.used_by IS NULL AND i.expires_at > ?1 \
         ORDER BY i.created_at DESC, i.id DESC",
    )
    .and_then(|mut statement| {
        statement
            .query_map([now], |row| {
                Ok(OpenInvite {
                    id: row.get(0)?,
                    created_by: row.get(1)?,
                    created_at: row.get(2)?,
                    expires_at: row.get(3)?,
                })
            })?
            .collect()
    })
    .map_err(logged("reading", "invites", DatabaseError::QueryFailure))
}

/// The id of the invite open at `now` whose code hashes to `code_hash`.
pub fn open_with_code(
    conn: &Connection,
    code_hash: &str,
    now: i64,
) -> Result<Option<i64>, DatabaseError> {
    conn.query_row(
        "SELECT id FROM invites WHERE code_hash = ?1 AND used_by IS NULL AND expires_at > ?2",
        params![code_hash, now],
        |row| row.get(0),
    )
    .optional()
    .map_err(logged("reading", "invites", DatabaseError::QueryFailure))
}

/// Marks the invite as the one `user_id` signed up with; false when it wasn't open at `now`.
pub fn use_up(
    conn: &Connection,
    invite_id: i64,
    user_id: i64,
    now: i64,
) -> Result<bool, DatabaseError> {
    let changed = conn
        .execute(
            "UPDATE invites SET used_by = ?2 \
             WHERE id = ?1 AND used_by IS NULL AND expires_at > ?3",
            params![invite_id, user_id, now],
        )
        .map_err(logged(
            "updating",
            "invites",
            DatabaseError::UpdatingFailure,
        ))?;
    Ok(changed == 1)
}

/// Opens again the invite `user_id` signed up with, while the account is unverified: the
/// account is about to go because its code mail failed.
pub fn release_from_unverified(conn: &Connection, user_id: i64) -> Result<(), DatabaseError> {
    conn.execute(
        "UPDATE invites SET used_by = NULL WHERE used_by = ?1 \
         AND ?1 IN (SELECT id FROM users WHERE email_verified = 0)",
        [user_id],
    )
    .map_err(logged(
        "updating",
        "invites",
        DatabaseError::UpdatingFailure,
    ))?;
    Ok(())
}

/// Deletes an invite nobody signed up with yet; false when there is none with this id.
pub fn withdraw(conn: &Connection, invite_id: i64) -> Result<bool, DatabaseError> {
    let deleted = conn
        .execute(
            "DELETE FROM invites WHERE id = ?1 AND used_by IS NULL",
            [invite_id],
        )
        .map_err(logged(
            "deleting from",
            "invites",
            DatabaseError::QueryFailure,
        ))?;
    Ok(deleted == 1)
}

/// Deletes the invites that ran out unused by `now`.
pub fn drop_expired(conn: &Connection, now: i64) -> Result<usize, DatabaseError> {
    conn.execute(
        "DELETE FROM invites WHERE used_by IS NULL AND expires_at <= ?1",
        [now],
    )
    .map_err(logged(
        "deleting from",
        "invites",
        DatabaseError::QueryFailure,
    ))
}
