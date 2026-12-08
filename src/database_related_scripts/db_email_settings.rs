//! The `email_settings` table: the mail settings an admin set in the app, one row at most.

use std::fmt;

use rusqlite::{params, types::Type, Connection, OptionalExtension};

use crate::{database_related_scripts::db::logged, error_types::DatabaseError, models::SmtpTls};

/// The app's mail settings as the table keeps them, the password sealed. Its `Debug` leaves the
/// sealed password out.
#[derive(Clone, PartialEq, Eq)]
pub struct StoredEmailSettings {
    pub host: String,
    pub port: u16,
    pub tls: SmtpTls,
    /// The username and the sealed password; `None` for a server that takes mail without a login.
    pub login: Option<(String, String)>,
    pub from_address: String,
    pub from_name: String,
}

impl fmt::Debug for StoredEmailSettings {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("StoredEmailSettings")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("tls", &self.tls)
            .field(
                "username",
                &self.login.as_ref().map(|(username, _)| username),
            )
            .field("from_address", &self.from_address)
            .field("from_name", &self.from_name)
            .finish_non_exhaustive()
    }
}

/// The mail settings an admin set in the app; `None` when there are none.
pub fn stored(conn: &Connection) -> Result<Option<StoredEmailSettings>, DatabaseError> {
    conn.query_row(
        "SELECT host, port, tls, username, sealed_password, from_address, from_name \
         FROM email_settings WHERE id = 1",
        [],
        |row| {
            let tls: String = row.get(2)?;
            let tls = SmtpTls::from_name(&tls).ok_or_else(|| {
                rusqlite::Error::FromSqlConversionFailure(2, Type::Text, "no TLS mode".into())
            })?;
            let login = match (row.get(3)?, row.get(4)?) {
                (Some(username), Some(sealed)) => Some((username, sealed)),
                _ => None,
            };
            Ok(StoredEmailSettings {
                host: row.get(0)?,
                port: row.get(1)?,
                tls,
                login,
                from_address: row.get(5)?,
                from_name: row.get(6)?,
            })
        },
    )
    .optional()
    .map_err(logged(
        "reading",
        "email_settings",
        DatabaseError::QueryFailure,
    ))
}

/// Keeps `settings` as the app's, at `now`, in place of any before.
pub fn keep(
    conn: &Connection,
    settings: &StoredEmailSettings,
    now: i64,
) -> Result<(), DatabaseError> {
    let (username, sealed_password) = match &settings.login {
        Some((username, sealed)) => (Some(username), Some(sealed)),
        None => (None, None),
    };
    conn.execute(
        "INSERT INTO email_settings (id, host, port, tls, username, sealed_password, \
         from_address, from_name, set_at) VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8) \
         ON CONFLICT (id) DO UPDATE SET host = excluded.host, port = excluded.port, \
         tls = excluded.tls, username = excluded.username, \
         sealed_password = excluded.sealed_password, from_address = excluded.from_address, \
         from_name = excluded.from_name, set_at = excluded.set_at",
        params![
            settings.host,
            settings.port,
            settings.tls.as_str(),
            username,
            sealed_password,
            settings.from_address,
            settings.from_name,
            now
        ],
    )
    .map(|_| ())
    .map_err(logged(
        "inserting into",
        "email_settings",
        DatabaseError::InsertionFailure,
    ))
}

/// Forgets the mail settings set in the app, if there are any.
pub fn forget(conn: &Connection) -> Result<(), DatabaseError> {
    conn.execute("DELETE FROM email_settings", [])
        .map(|_| ())
        .map_err(logged(
            "deleting from",
            "email_settings",
            DatabaseError::OperationFailure,
        ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::memory_connection;

    fn settings(login: Option<(&str, &str)>, tls: SmtpTls) -> StoredEmailSettings {
        StoredEmailSettings {
            host: "smtp.example.org".to_string(),
            port: 587,
            tls,
            login: login.map(|(username, sealed)| (username.to_string(), sealed.to_string())),
            from_address: "books@example.org".to_string(),
            from_name: "Bücher".to_string(),
        }
    }

    fn set_at(conn: &Connection) -> i64 {
        conn.query_row("SELECT set_at FROM email_settings", [], |row| row.get(0))
            .unwrap()
    }

    #[test]
    fn settings_are_kept_as_given_and_replace_the_ones_before() {
        let conn = memory_connection();
        assert_eq!(stored(&conn).unwrap(), None);

        let with_login = settings(Some(("books@example.org", "c2VhbGVk")), SmtpTls::StartTls);
        keep(&conn, &with_login, 100).unwrap();
        assert_eq!(stored(&conn).unwrap(), Some(with_login));
        assert_eq!(set_at(&conn), 100);

        let without = settings(None, SmtpTls::Off);
        keep(&conn, &without, 200).unwrap();
        assert_eq!(
            stored(&conn).unwrap(),
            Some(without),
            "the login goes with it"
        );
        assert_eq!(set_at(&conn), 200);

        forget(&conn).unwrap();
        assert_eq!(stored(&conn).unwrap(), None);
        forget(&conn).unwrap();
    }

    #[test]
    fn a_login_without_encryption_is_never_kept() {
        let conn = memory_connection();
        let refused = settings(Some(("books", "c2VhbGVk")), SmtpTls::Off);

        assert!(matches!(
            keep(&conn, &refused, 100),
            Err(DatabaseError::InsertionFailure)
        ));
        assert_eq!(stored(&conn).unwrap(), None);
    }

    #[test]
    fn the_debug_view_leaves_the_sealed_password_out() {
        let shown = format!(
            "{:?}",
            settings(Some(("books", "c2VhbGVk")), SmtpTls::Implicit)
        );

        assert!(
            shown.contains("books") && shown.contains("smtp.example.org"),
            "{shown}"
        );
        assert!(!shown.contains("c2VhbGVk"), "{shown}");
    }
}
