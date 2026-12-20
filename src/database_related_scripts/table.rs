use crate::data_models::book_models::{
    BookChapter, BookLibraryMetadata, BookMetadata, BookSeriesMetadata, CachedAnswer, Checkpoint,
};
use crate::data_models::models::{
    Directory, LibraryMetadata, RecoveryCodes, Sessions, UserMetadata, UserSettings, TOTP,
};

/// The table a model's rows live in, named once for every operation trait.
pub trait Table {
    const TABLE: &'static str;
}

/// A table whose rows one column identifies.
pub trait Keyed: Table {
    const KEY: &'static str;
}

impl Table for BookMetadata {
    const TABLE: &'static str = "books";
}

impl Keyed for BookMetadata {
    const KEY: &'static str = "id";
}

impl Table for BookChapter {
    const TABLE: &'static str = "book_chapters";
}

impl Keyed for BookChapter {
    const KEY: &'static str = "id";
}

impl Table for Checkpoint {
    const TABLE: &'static str = "checkpoints";
}

impl Keyed for Checkpoint {
    const KEY: &'static str = "id";
}

impl Table for Directory {
    const TABLE: &'static str = "directories";
}

impl Keyed for Directory {
    const KEY: &'static str = "id";
}

impl Table for BookSeriesMetadata {
    const TABLE: &'static str = "series";
}

impl Keyed for BookSeriesMetadata {
    const KEY: &'static str = "id";
}

impl Table for LibraryMetadata {
    const TABLE: &'static str = "library";
}

impl Keyed for LibraryMetadata {
    const KEY: &'static str = "id";
}

impl Table for BookLibraryMetadata {
    const TABLE: &'static str = "library";
}

impl Keyed for BookLibraryMetadata {
    const KEY: &'static str = "id";
}

impl Table for UserMetadata {
    const TABLE: &'static str = "users";
}

impl Keyed for UserMetadata {
    const KEY: &'static str = "id";
}

impl Table for TOTP {
    const TABLE: &'static str = "totp";
}

impl Keyed for TOTP {
    const KEY: &'static str = "user_id";
}

impl Table for UserSettings {
    const TABLE: &'static str = "user_settings";
}

impl Keyed for UserSettings {
    const KEY: &'static str = "user_id";
}

impl Table for RecoveryCodes {
    const TABLE: &'static str = "recovery_codes";
}

impl Keyed for RecoveryCodes {
    const KEY: &'static str = "recovery_id";
}

impl Table for Sessions {
    const TABLE: &'static str = "sessions";
}

impl Keyed for Sessions {
    const KEY: &'static str = "session_id";
}

impl Table for CachedAnswer {
    const TABLE: &'static str = "metadata_cache";
}

#[cfg(test)]
mod tests {
    use rusqlite::Connection;

    use super::*;
    use crate::test_support::migrated_connection;

    /// Each column of `table` with whether it is part of its primary key; none for no table.
    fn columns(conn: &Connection, table: &str) -> Vec<(String, bool)> {
        let mut statement = conn
            .prepare(&format!("PRAGMA table_info({table})"))
            .unwrap();
        statement
            .query_map([], |row| {
                Ok((row.get("name")?, row.get::<_, i64>("pk")? > 0))
            })
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    fn keyed<T: Keyed>() -> (&'static str, Option<&'static str>) {
        (T::TABLE, Some(T::KEY))
    }

    #[test]
    fn every_models_table_exists_and_its_key_is_the_tables_primary_key() {
        let conn = migrated_connection();
        for (table, key) in [
            keyed::<BookMetadata>(),
            keyed::<BookChapter>(),
            keyed::<Checkpoint>(),
            keyed::<Directory>(),
            keyed::<BookSeriesMetadata>(),
            keyed::<LibraryMetadata>(),
            keyed::<BookLibraryMetadata>(),
            keyed::<UserMetadata>(),
            keyed::<TOTP>(),
            keyed::<UserSettings>(),
            keyed::<RecoveryCodes>(),
            keyed::<Sessions>(),
            (CachedAnswer::TABLE, None),
        ] {
            let columns = columns(&conn, table);
            assert!(!columns.is_empty(), "the schema has no table {table}");
            if let Some(key) = key {
                let primary: Vec<&str> = columns
                    .iter()
                    .filter(|(_, primary)| *primary)
                    .map(|(name, _)| name.as_str())
                    .collect();
                assert_eq!(primary, [key], "{table}'s primary key");
            }
        }
    }
}
