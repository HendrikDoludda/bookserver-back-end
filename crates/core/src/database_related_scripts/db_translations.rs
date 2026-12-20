//! The translation catalog's queries — `locales`, `translation_keys` and the `translations`
//! junction — and how an `Audience` is stored. `translation_keys` has an integer key, but it is
//! only ever read and written together with the other two, so its queries live here as well.

use std::collections::BTreeMap;

use rusqlite::{
    params,
    types::{FromSql, FromSqlError, FromSqlResult, ToSqlOutput, ValueRef},
    Connection, OptionalExtension, ToSql,
};

use crate::{
    data_models::translations_model::{EditorText, Locale, ManagedLocale},
    database_related_scripts::db::logged,
    error_types::DatabaseError,
    models::Audience,
};

/// The language every key is written in first; a text missing in another language falls back
/// to it.
pub const SOURCE_LOCALE: &str = "en";

impl ToSql for Audience {
    fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
        Ok(self.as_str().into())
    }
}

impl FromSql for Audience {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        match value.as_str()? {
            "frontend" => Ok(Audience::Frontend),
            "backend" => Ok(Audience::Backend),
            _ => Err(FromSqlError::InvalidType),
        }
    }
}

/// One row of `translation_keys`.
#[derive(Debug, PartialEq)]
pub struct StoredKey {
    pub id: i64,
    pub namespace: String,
    pub name: String,
    pub audience: Audience,
    pub hint: Option<String>,
}

/// Adds a language unless one with this code exists, and answers whether it did; an existing
/// row keeps what it has.
pub fn insert_language_if_new(
    conn: &Connection,
    code: &str,
    display_name: &str,
    icon: Option<&str>,
    sort_order: i64,
) -> Result<bool, DatabaseError> {
    conn.execute(
        "INSERT INTO locales (code, display_name, icon, sort_order) VALUES (?1, ?2, ?3, ?4) \
         ON CONFLICT (code) DO NOTHING",
        params![code, display_name, icon, sort_order],
    )
    .map(|inserted| inserted > 0)
    .map_err(logged(
        "writing",
        "locales",
        DatabaseError::InsertionFailure,
    ))
}

/// Makes `code` the default language while there is none, if it is enabled.
pub fn make_default_if_none(conn: &Connection, code: &str) -> Result<(), DatabaseError> {
    conn.execute(
        "UPDATE locales SET is_default = TRUE \
         WHERE code = ?1 AND enabled AND NOT EXISTS (SELECT 1 FROM locales WHERE is_default)",
        [code],
    )
    .map_err(logged("writing", "locales", DatabaseError::UpdatingFailure))?;
    Ok(())
}

/// Every key, in no particular order.
pub fn all_keys(conn: &Connection) -> Result<Vec<StoredKey>, DatabaseError> {
    let mut stmt = conn
        .prepare("SELECT id, namespace, name, audience, hint FROM translation_keys")
        .map_err(logged(
            "reading",
            "translation_keys",
            DatabaseError::TaskPreparationFailure,
        ))?;
    let rows = stmt
        .query_map([], |row| {
            Ok(StoredKey {
                id: row.get("id")?,
                namespace: row.get("namespace")?,
                name: row.get("name")?,
                audience: row.get("audience")?,
                hint: row.get("hint")?,
            })
        })
        .map_err(logged(
            "reading",
            "translation_keys",
            DatabaseError::QueryFailure,
        ))?;
    rows.collect::<Result<_, _>>().map_err(logged(
        "reading",
        "translation_keys",
        DatabaseError::NextRowFailure,
    ))
}

/// Adds a key and answers its id.
pub fn insert_key(
    conn: &Connection,
    namespace: &str,
    name: &str,
    audience: Audience,
    hint: Option<&str>,
) -> Result<i64, DatabaseError> {
    conn.execute(
        "INSERT INTO translation_keys (namespace, name, audience, hint) VALUES (?1, ?2, ?3, ?4)",
        params![namespace, name, audience, hint],
    )
    .map_err(logged(
        "writing",
        "translation_keys",
        DatabaseError::InsertionFailure,
    ))?;
    Ok(conn.last_insert_rowid())
}

pub fn update_key(
    conn: &Connection,
    id: i64,
    audience: Audience,
    hint: Option<&str>,
) -> Result<(), DatabaseError> {
    conn.execute(
        "UPDATE translation_keys SET audience = ?1, hint = ?2 WHERE id = ?3",
        params![audience, hint, id],
    )
    .map_err(logged(
        "writing",
        "translation_keys",
        DatabaseError::UpdatingFailure,
    ))?;
    Ok(())
}

/// Deletes a key; the foreign key's cascade takes its texts with it.
pub fn delete_key(conn: &Connection, id: i64) -> Result<(), DatabaseError> {
    conn.execute("DELETE FROM translation_keys WHERE id = ?1", [id])
        .map_err(logged(
            "deleting from",
            "translation_keys",
            DatabaseError::ConnectionExecutableFailure,
        ))?;
    Ok(())
}

/// A language's text for a key, as stored.
#[derive(Debug, PartialEq)]
pub struct StoredText {
    pub value: String,
    /// Written by an admin: the sync at start neither replaces nor deletes it.
    pub by_admin: bool,
}

/// A language's texts, by key id.
pub fn texts_of(conn: &Connection, code: &str) -> Result<BTreeMap<i64, StoredText>, DatabaseError> {
    let mut stmt = conn
        .prepare("SELECT key_id, value, by_admin FROM translations WHERE locale_code = ?1")
        .map_err(logged(
            "reading",
            "translations",
            DatabaseError::TaskPreparationFailure,
        ))?;
    let rows = stmt
        .query_map([code], |row| {
            let text = StoredText {
                value: row.get("value")?,
                by_admin: row.get("by_admin")?,
            };
            Ok((row.get("key_id")?, text))
        })
        .map_err(logged(
            "reading",
            "translations",
            DatabaseError::QueryFailure,
        ))?;
    rows.collect::<Result<_, _>>().map_err(logged(
        "reading",
        "translations",
        DatabaseError::NextRowFailure,
    ))
}

/// Stores a language's text for a key as the shipped files have it, replacing the one it had —
/// an admin's too.
pub fn save_text(
    conn: &Connection,
    code: &str,
    key_id: i64,
    value: &str,
) -> Result<(), DatabaseError> {
    conn.execute(
        "INSERT INTO translations (locale_code, key_id, value) VALUES (?1, ?2, ?3) \
         ON CONFLICT (locale_code, key_id) DO UPDATE SET value = excluded.value, by_admin = FALSE",
        params![code, key_id, value],
    )
    .map_err(logged(
        "writing",
        "translations",
        DatabaseError::InsertionFailure,
    ))?;
    Ok(())
}

/// Stores a language's text for a key as an admin's, replacing the one it had.
pub fn save_admin_text(
    conn: &Connection,
    code: &str,
    key_id: i64,
    value: &str,
) -> Result<(), DatabaseError> {
    conn.execute(
        "INSERT INTO translations (locale_code, key_id, value, by_admin) \
         VALUES (?1, ?2, ?3, TRUE) \
         ON CONFLICT (locale_code, key_id) DO UPDATE SET value = excluded.value, by_admin = TRUE",
        params![code, key_id, value],
    )
    .map_err(logged(
        "writing",
        "translations",
        DatabaseError::InsertionFailure,
    ))?;
    Ok(())
}

/// The id of the key `namespace`/`name`, if there is one.
pub fn key_id(
    conn: &Connection,
    namespace: &str,
    name: &str,
) -> Result<Option<i64>, DatabaseError> {
    conn.query_row(
        "SELECT id FROM translation_keys WHERE namespace = ?1 AND name = ?2",
        params![namespace, name],
        |row| row.get(0),
    )
    .optional()
    .map_err(logged(
        "reading",
        "translation_keys",
        DatabaseError::QueryFailure,
    ))
}

pub fn delete_text(conn: &Connection, code: &str, key_id: i64) -> Result<(), DatabaseError> {
    conn.execute(
        "DELETE FROM translations WHERE locale_code = ?1 AND key_id = ?2",
        params![code, key_id],
    )
    .map_err(logged(
        "deleting from",
        "translations",
        DatabaseError::ConnectionExecutableFailure,
    ))?;
    Ok(())
}

/// The enabled languages, in their sort order.
pub fn enabled_locales(conn: &Connection) -> Result<Vec<Locale>, DatabaseError> {
    let mut stmt = conn
        .prepare(
            "SELECT code, display_name, icon, is_default FROM locales \
             WHERE enabled ORDER BY sort_order, code",
        )
        .map_err(logged(
            "reading",
            "locales",
            DatabaseError::TaskPreparationFailure,
        ))?;
    let rows = stmt
        .query_map([], |row| {
            Ok(Locale {
                code: row.get("code")?,
                display_name: row.get("display_name")?,
                icon: row.get("icon")?,
                is_default: row.get("is_default")?,
            })
        })
        .map_err(logged("reading", "locales", DatabaseError::QueryFailure))?;
    rows.collect::<Result<_, _>>().map_err(logged(
        "reading",
        "locales",
        DatabaseError::NextRowFailure,
    ))
}

/// Whether there is a language `code`, offered or not.
pub fn language_exists(conn: &Connection, code: &str) -> Result<bool, DatabaseError> {
    conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM locales WHERE code = ?1)",
        [code],
        |row| row.get(0),
    )
    .map_err(logged("reading", "locales", DatabaseError::QueryFailure))
}

// A language's row, and how many of the keys with a text in ?1, the source language, it has a text
// of its own for.
const MANAGED_LOCALE: &str = "SELECT l.code, l.display_name, l.icon, l.is_default, l.enabled, \
     l.sort_order, \
     (SELECT COUNT(*) FROM translations t \
      JOIN translations e ON e.key_id = t.key_id AND e.locale_code = ?1 \
      WHERE t.locale_code = l.code) AS translated, \
     (SELECT COUNT(*) FROM translations WHERE locale_code = ?1) AS total \
     FROM locales l";

fn managed_locale_from(row: &rusqlite::Row<'_>) -> rusqlite::Result<ManagedLocale> {
    Ok(ManagedLocale {
        code: row.get("code")?,
        display_name: row.get("display_name")?,
        icon: row.get("icon")?,
        is_default: row.get("is_default")?,
        enabled: row.get("enabled")?,
        sort_order: row.get("sort_order")?,
        translated: row.get("translated")?,
        total: row.get("total")?,
    })
}

/// Every language, offered or not, in its sort order, with how much of the source it translates.
pub fn managed_locales(conn: &Connection) -> Result<Vec<ManagedLocale>, DatabaseError> {
    let mut stmt = conn
        .prepare(&format!("{MANAGED_LOCALE} ORDER BY l.sort_order, l.code"))
        .map_err(logged(
            "reading",
            "locales",
            DatabaseError::TaskPreparationFailure,
        ))?;
    let rows = stmt
        .query_map([SOURCE_LOCALE], managed_locale_from)
        .map_err(logged("reading", "locales", DatabaseError::QueryFailure))?;
    rows.collect::<Result<_, _>>().map_err(logged(
        "reading",
        "locales",
        DatabaseError::NextRowFailure,
    ))
}

/// The language `code` as `managed_locales` lists it, if there is one.
pub fn managed_locale(
    conn: &Connection,
    code: &str,
) -> Result<Option<ManagedLocale>, DatabaseError> {
    conn.query_row(
        &format!("{MANAGED_LOCALE} WHERE l.code = ?2"),
        params![SOURCE_LOCALE, code],
        managed_locale_from,
    )
    .optional()
    .map_err(logged("reading", "locales", DatabaseError::QueryFailure))
}

/// Adds a language as an admin does: not offered yet, and after every other.
pub fn add_language(
    conn: &Connection,
    code: &str,
    display_name: &str,
    icon: Option<&str>,
) -> Result<(), DatabaseError> {
    conn.execute(
        "INSERT INTO locales (code, display_name, icon, enabled, sort_order) \
         SELECT ?1, ?2, ?3, FALSE, COALESCE(MAX(sort_order), 0) + 1 FROM locales",
        params![code, display_name, icon],
    )
    .map_err(logged(
        "writing",
        "locales",
        DatabaseError::InsertionFailure,
    ))?;
    Ok(())
}

/// Writes a language's name, its icon, whether the server offers it, and its place in the order.
pub fn update_language(
    conn: &Connection,
    code: &str,
    display_name: &str,
    icon: Option<&str>,
    enabled: bool,
    sort_order: i64,
) -> Result<(), DatabaseError> {
    conn.execute(
        "UPDATE locales SET display_name = ?2, icon = ?3, enabled = ?4, sort_order = ?5 \
         WHERE code = ?1",
        params![code, display_name, icon, enabled, sort_order],
    )
    .map_err(logged("writing", "locales", DatabaseError::UpdatingFailure))?;
    Ok(())
}

/// Makes the language `code` the default in place of the one that was.
pub fn make_default(conn: &Connection, code: &str) -> Result<(), DatabaseError> {
    // The old default first: SQLite checks `one_default_locale` row by row, so a single UPDATE of
    // both rows could hold two defaults midway.
    conn.execute(
        "UPDATE locales SET is_default = FALSE WHERE is_default AND code <> ?1",
        [code],
    )
    .and_then(|_| {
        conn.execute(
            "UPDATE locales SET is_default = TRUE WHERE code = ?1",
            [code],
        )
    })
    .map_err(logged("writing", "locales", DatabaseError::UpdatingFailure))?;
    Ok(())
}

// Each key with its text in ?2, the source language, its hint, and its text in the language ?1.
const EDITOR_TEXT: &str = "SELECT k.namespace, k.name, k.hint, e.value AS english, \
     t.value AS text \
     FROM translation_keys k \
     LEFT JOIN translations e ON e.key_id = k.id AND e.locale_code = ?2 \
     LEFT JOIN translations t ON t.key_id = k.id AND t.locale_code = ?1";

fn editor_text_from(row: &rusqlite::Row<'_>) -> rusqlite::Result<EditorText> {
    Ok(EditorText {
        namespace: row.get("namespace")?,
        name: row.get("name")?,
        english: row.get("english")?,
        hint: row.get("hint")?,
        text: row.get("text")?,
    })
}

/// Every key, by namespace and name, with its English text, its hint and the language `code`'s
/// own text.
pub fn editor_texts(conn: &Connection, code: &str) -> Result<Vec<EditorText>, DatabaseError> {
    let mut stmt = conn
        .prepare(&format!("{EDITOR_TEXT} ORDER BY k.namespace, k.name"))
        .map_err(logged(
            "reading",
            "translations",
            DatabaseError::TaskPreparationFailure,
        ))?;
    let rows = stmt
        .query_map(params![code, SOURCE_LOCALE], editor_text_from)
        .map_err(logged(
            "reading",
            "translations",
            DatabaseError::QueryFailure,
        ))?;
    rows.collect::<Result<_, _>>().map_err(logged(
        "reading",
        "translations",
        DatabaseError::NextRowFailure,
    ))
}

/// The key `key_id` as `editor_texts` lists it for the language `code`.
pub fn editor_text(
    conn: &Connection,
    code: &str,
    key_id: i64,
) -> Result<EditorText, DatabaseError> {
    conn.query_row(
        &format!("{EDITOR_TEXT} WHERE k.id = ?3"),
        params![code, SOURCE_LOCALE, key_id],
        editor_text_from,
    )
    .map_err(logged(
        "reading",
        "translations",
        DatabaseError::QueryFailure,
    ))
}

/// Whether the server offers the language `code`.
pub fn is_enabled(conn: &Connection, code: &str) -> Result<bool, DatabaseError> {
    conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM locales WHERE code = ?1 AND enabled)",
        [code],
        |row| row.get(0),
    )
    .map_err(logged("reading", "locales", DatabaseError::QueryFailure))
}

/// Every frontend text in the language `code` as (namespace, name, text); where `code` has no
/// text for a key, the source language's.
pub fn frontend_texts(
    conn: &Connection,
    code: &str,
) -> Result<Vec<(String, String, String)>, DatabaseError> {
    let mut stmt = conn
        .prepare(
            "SELECT k.namespace, k.name, COALESCE(t.value, f.value) AS value \
             FROM translation_keys k \
             LEFT JOIN translations t ON t.key_id = k.id AND t.locale_code = ?1 \
             LEFT JOIN translations f ON f.key_id = k.id AND f.locale_code = ?2 \
             WHERE k.audience = ?3 AND COALESCE(t.value, f.value) IS NOT NULL",
        )
        .map_err(logged(
            "reading",
            "translations",
            DatabaseError::TaskPreparationFailure,
        ))?;
    let rows = stmt
        .query_map(params![code, SOURCE_LOCALE, Audience::Frontend], |row| {
            Ok((row.get("namespace")?, row.get("name")?, row.get("value")?))
        })
        .map_err(logged(
            "reading",
            "translations",
            DatabaseError::QueryFailure,
        ))?;
    rows.collect::<Result<_, _>>().map_err(logged(
        "reading",
        "translations",
        DatabaseError::NextRowFailure,
    ))
}

/// The language the server writes to the user `user_id` in: their setting while the server
/// offers it, else the default language, else the source language.
pub fn recipient_locale(conn: &Connection, user_id: i64) -> Result<String, DatabaseError> {
    conn.query_row(
        "SELECT COALESCE( \
             (SELECT s.locale FROM user_settings s JOIN locales l ON l.code = s.locale \
              WHERE s.user_id = ?1 AND l.enabled), \
             (SELECT code FROM locales WHERE is_default), \
             ?2)",
        params![user_id, SOURCE_LOCALE],
        |row| row.get(0),
    )
    .map_err(logged("reading", "locales", DatabaseError::QueryFailure))
}

/// The text of `namespace`/`name` in the language `code`, else in the source language; `None`
/// when the key has neither.
pub fn text(
    conn: &Connection,
    code: &str,
    namespace: &str,
    name: &str,
) -> Result<Option<String>, DatabaseError> {
    conn.query_row(
        "SELECT COALESCE(t.value, f.value) FROM translation_keys k \
         LEFT JOIN translations t ON t.key_id = k.id AND t.locale_code = ?1 \
         LEFT JOIN translations f ON f.key_id = k.id AND f.locale_code = ?2 \
         WHERE k.namespace = ?3 AND k.name = ?4",
        params![code, SOURCE_LOCALE, namespace, name],
        |row| row.get::<_, Option<String>>(0),
    )
    .optional()
    .map(Option::flatten)
    .map_err(logged(
        "reading",
        "translations",
        DatabaseError::QueryFailure,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{
        insert_language, insert_texts, insert_user, memory_connection, migrated_connection,
    };

    #[test]
    fn the_recipients_language_is_their_offered_setting_else_the_default() {
        let conn = memory_connection();
        let alice = insert_user(&conn, "alice");
        let language = || recipient_locale(&conn, alice).unwrap();

        assert_eq!(language(), "en", "no setting: the default");
        conn.execute(
            "INSERT INTO user_settings (user_id, locale) VALUES (?1, 'de')",
            [alice],
        )
        .unwrap();
        assert_eq!(language(), "de");

        conn.execute("UPDATE locales SET enabled = FALSE WHERE code = 'de'", [])
            .unwrap();
        assert_eq!(language(), "en", "a setting the server no longer offers");

        conn.execute_batch(
            "UPDATE locales SET enabled = TRUE WHERE code = 'de';
             UPDATE user_settings SET locale = NULL;
             UPDATE locales SET is_default = FALSE WHERE code = 'en';
             UPDATE locales SET is_default = TRUE WHERE code = 'de';",
        )
        .unwrap();
        assert_eq!(language(), "de", "no setting: the default, now German");

        conn.execute("UPDATE locales SET is_default = FALSE", [])
            .unwrap();
        assert_eq!(language(), "en", "no default at all: the source language");
    }

    #[test]
    fn a_text_falls_back_to_the_source_language_and_an_unknown_key_has_none() {
        let conn = migrated_connection();
        for (code, order) in [("en", 1), ("qaa", 2)] {
            insert_language(&conn, code, order);
        }
        insert_texts(
            &conn,
            "backend",
            "mail",
            "subject",
            &[("en", "Code"), ("qaa", "Kode")],
        );
        insert_texts(&conn, "backend", "mail", "body", &[("en", "Only English")]);

        let text_in = |code: &str, name: &str| text(&conn, code, "mail", name).unwrap();
        assert_eq!(text_in("qaa", "subject").as_deref(), Some("Kode"));
        assert_eq!(text_in("qaa", "body").as_deref(), Some("Only English"));
        assert_eq!(text_in("en", "subject").as_deref(), Some("Code"));
        assert_eq!(text_in("qaa", "footer"), None);
    }

    #[test]
    fn an_audience_is_stored_as_its_name_and_read_back() {
        let conn = migrated_connection();
        for audience in [Audience::Frontend, Audience::Backend] {
            let stored: String = conn
                .query_row("SELECT ?1", [audience], |row| row.get(0))
                .unwrap();
            assert_eq!(stored, audience.as_str());
            let read: Audience = conn
                .query_row("SELECT ?1", [audience.as_str()], |row| row.get(0))
                .unwrap();
            assert_eq!(read, audience);
        }
    }

    #[test]
    fn an_unknown_audience_is_an_error() {
        let conn = migrated_connection();
        let read = conn.query_row("SELECT 'admin'", [], |row| row.get::<_, Audience>(0));
        assert!(read.is_err(), "got {read:?}");
    }

    fn default_language(conn: &Connection) -> Option<String> {
        conn.query_row("SELECT code FROM locales WHERE is_default", [], |row| {
            row.get(0)
        })
        .ok()
    }

    #[test]
    fn a_language_becomes_the_default_only_while_none_is_and_only_when_enabled() {
        let conn = migrated_connection();
        insert_language_if_new(&conn, "qaa", "Disabled", None, 1).unwrap();
        conn.execute("UPDATE locales SET enabled = FALSE WHERE code = 'qaa'", [])
            .unwrap();
        make_default_if_none(&conn, "qaa").unwrap();
        assert_eq!(default_language(&conn), None, "a disabled language");

        insert_language_if_new(&conn, "qab", "First", None, 2).unwrap();
        insert_language_if_new(&conn, "qac", "Second", None, 3).unwrap();
        make_default_if_none(&conn, "qab").unwrap();
        make_default_if_none(&conn, "qac").unwrap();
        assert_eq!(default_language(&conn).as_deref(), Some("qab"));
    }

    #[test]
    fn an_admin_s_text_is_marked_whether_it_is_new_or_replaces_one_and_a_shipped_one_unmarks_it() {
        let conn = migrated_connection();
        insert_language(&conn, "qaa", 1);
        insert_texts(&conn, "frontend", "test", "title", &[("qaa", "Shipped")]);
        insert_texts(&conn, "frontend", "test", "subtitle", &[]);
        let id = |name: &str| key_id(&conn, "test", name).unwrap().unwrap();
        let (title, subtitle) = (id("title"), id("subtitle"));
        assert_eq!(key_id(&conn, "test", "footer").unwrap(), None);
        let text = |value: &str, by_admin: bool| StoredText {
            value: value.to_string(),
            by_admin,
        };
        assert_eq!(
            texts_of(&conn, "qaa").unwrap()[&title],
            text("Shipped", false)
        );

        save_admin_text(&conn, "qaa", title, "Mine").unwrap();
        save_admin_text(&conn, "qaa", subtitle, "Also mine").unwrap();
        let texts = texts_of(&conn, "qaa").unwrap();
        assert_eq!(texts[&title], text("Mine", true));
        assert_eq!(texts[&subtitle], text("Also mine", true));

        save_text(&conn, "qaa", title, "Shipped").unwrap();
        assert_eq!(
            texts_of(&conn, "qaa").unwrap()[&title],
            text("Shipped", false)
        );
    }

    #[test]
    fn the_default_moves_to_the_language_named_whichever_row_comes_first() {
        let conn = migrated_connection();
        for (code, order) in [("qaa", 1), ("qab", 2)] {
            insert_language(&conn, code, order);
        }
        make_default(&conn, "qaa").unwrap();
        assert_eq!(default_language(&conn).as_deref(), Some("qaa"));

        make_default(&conn, "qab").unwrap();
        assert_eq!(default_language(&conn).as_deref(), Some("qab"));
        make_default(&conn, "qaa").unwrap();
        assert_eq!(default_language(&conn).as_deref(), Some("qaa"));
        make_default(&conn, "qaa").unwrap();
        assert_eq!(
            default_language(&conn).as_deref(),
            Some("qaa"),
            "named again"
        );
    }

    #[test]
    fn an_existing_language_keeps_its_row() {
        let conn = migrated_connection();
        assert!(insert_language_if_new(&conn, "qaa", "Mine", Some("📕"), 1).unwrap());
        assert!(!insert_language_if_new(&conn, "qaa", "Shipped", None, 9).unwrap());

        let row: (String, Option<String>, i64) = conn
            .query_row(
                "SELECT display_name, icon, sort_order FROM locales WHERE code = 'qaa'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(row, ("Mine".to_string(), Some("📕".to_string()), 1));
    }
}
