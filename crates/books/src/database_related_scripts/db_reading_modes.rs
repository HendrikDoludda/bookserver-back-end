//! The `reading_modes` and `library_reading_modes` tables — a user's mode for a series and for a
//! library — and how a `ReadingMode` and a book's `ReadingDirection` are stored. Their keys are two
//! columns (the user, and the series or the library), so they get these dedicated functions
//! instead of the generic `Extract` / `Update` traits.

use std::collections::HashMap;

use rusqlite::{
    params,
    types::{FromSql, FromSqlError, FromSqlResult, ToSqlOutput, ValueRef},
    Connection, OptionalExtension, ToSql,
};

use crate::book_models::{ReadingDirection, ReadingMode};
use bookserver_core::{
    database_related_scripts::db::logged, error_types::DatabaseError, models::LibraryType,
};

impl ToSql for ReadingMode {
    fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
        Ok(self.as_str().into())
    }
}

impl FromSql for ReadingMode {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        ReadingMode::from_name(value.as_str()?).ok_or(FromSqlError::InvalidType)
    }
}

impl ToSql for ReadingDirection {
    fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
        Ok(self.as_str().into())
    }
}

impl FromSql for ReadingDirection {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        match value.as_str()? {
            "rtl" => Ok(ReadingDirection::Rtl),
            "ltr" => Ok(ReadingDirection::Ltr),
            _ => Err(FromSqlError::InvalidType),
        }
    }
}

/// The mode the user chose for the series; `None` while they have chosen none.
pub fn find(
    conn: &Connection,
    user_id: i64,
    series_id: i64,
) -> Result<Option<ReadingMode>, DatabaseError> {
    conn.query_row(
        "SELECT mode FROM reading_modes WHERE user_id = ?1 AND series_id = ?2",
        params![user_id, series_id],
        |row| row.get(0),
    )
    .optional()
    .map_err(logged(
        "reading",
        "reading_modes",
        DatabaseError::QueryFailure,
    ))
}

/// Stores the user's mode for the series, replacing an earlier one.
pub fn save(
    conn: &Connection,
    user_id: i64,
    series_id: i64,
    mode: ReadingMode,
) -> Result<(), DatabaseError> {
    conn.execute(
        "INSERT INTO reading_modes (user_id, series_id, mode) VALUES (?1, ?2, ?3) \
         ON CONFLICT (user_id, series_id) DO UPDATE SET mode = excluded.mode",
        params![user_id, series_id, mode],
    )
    .map_err(logged(
        "inserting into",
        "reading_modes",
        DatabaseError::InsertionFailure,
    ))?;
    Ok(())
}

/// Gives each user's mode for series `from` to series `into` too, unless they have one for `into`.
pub fn carry_over(conn: &Connection, from: i64, into: i64) -> Result<(), DatabaseError> {
    conn.execute(
        "INSERT INTO reading_modes (user_id, series_id, mode) \
         SELECT user_id, ?2, mode FROM reading_modes WHERE series_id = ?1 \
         ON CONFLICT (user_id, series_id) DO NOTHING",
        params![from, into],
    )
    .map_err(logged(
        "inserting into",
        "reading_modes",
        DatabaseError::InsertionFailure,
    ))?;
    Ok(())
}

/// One library a series is in, with the user's mode for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SeriesLibrary {
    pub library_type: LibraryType,
    /// The user's mode for the library; `None` while they have chosen none.
    pub mode: Option<ReadingMode>,
}

/// The libraries the series is in, the oldest first, each with the user's mode for it.
pub fn libraries_of_series(
    conn: &Connection,
    user_id: i64,
    series_id: i64,
) -> Result<Vec<SeriesLibrary>, DatabaseError> {
    let mut stmt = conn
        .prepare(
            "SELECT library.library_type, library_reading_modes.mode \
             FROM library_elements \
             JOIN library ON library.id = library_elements.library_id \
             LEFT JOIN library_reading_modes \
               ON library_reading_modes.library_id = library.id \
               AND library_reading_modes.user_id = ?1 \
             WHERE library_elements.series_id = ?2 \
             ORDER BY library.id",
        )
        .map_err(logged(
            "reading",
            "library_reading_modes",
            DatabaseError::TaskPreparationFailure,
        ))?;
    let libraries = stmt
        .query_map(params![user_id, series_id], |row| {
            Ok(SeriesLibrary {
                library_type: LibraryType::from_str(&row.get::<_, String>(0)?),
                mode: row.get(1)?,
            })
        })
        .map_err(logged(
            "reading",
            "library_reading_modes",
            DatabaseError::QueryFailure,
        ))?;
    libraries.collect::<Result<_, _>>().map_err(logged(
        "reading",
        "library_reading_modes",
        DatabaseError::NextRowFailure,
    ))
}

/// The user's mode for each library they chose one for, by library id.
pub fn library_modes(
    conn: &Connection,
    user_id: i64,
) -> Result<HashMap<i64, ReadingMode>, DatabaseError> {
    let mut stmt = conn
        .prepare("SELECT library_id, mode FROM library_reading_modes WHERE user_id = ?1")
        .map_err(logged(
            "reading",
            "library_reading_modes",
            DatabaseError::TaskPreparationFailure,
        ))?;
    let modes = stmt
        .query_map([user_id], |row| Ok((row.get(0)?, row.get(1)?)))
        .map_err(logged(
            "reading",
            "library_reading_modes",
            DatabaseError::QueryFailure,
        ))?;
    modes.collect::<Result<_, _>>().map_err(logged(
        "reading",
        "library_reading_modes",
        DatabaseError::NextRowFailure,
    ))
}

/// Stores the user's mode for the library, replacing an earlier one.
pub fn save_for_library(
    conn: &Connection,
    user_id: i64,
    library_id: i64,
    mode: ReadingMode,
) -> Result<(), DatabaseError> {
    conn.execute(
        "INSERT INTO library_reading_modes (user_id, library_id, mode) VALUES (?1, ?2, ?3) \
         ON CONFLICT (user_id, library_id) DO UPDATE SET mode = excluded.mode",
        params![user_id, library_id, mode],
    )
    .map_err(logged(
        "inserting into",
        "library_reading_modes",
        DatabaseError::InsertionFailure,
    ))?;
    Ok(())
}

/// Takes the user's mode off the library, if they chose one.
pub fn remove_for_library(
    conn: &Connection,
    user_id: i64,
    library_id: i64,
) -> Result<(), DatabaseError> {
    conn.execute(
        "DELETE FROM library_reading_modes WHERE user_id = ?1 AND library_id = ?2",
        params![user_id, library_id],
    )
    .map_err(logged(
        "deleting from",
        "library_reading_modes",
        DatabaseError::QueryFailure,
    ))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use bookserver_core::test_support::{insert_user, memory_connection};

    fn insert_series(conn: &Connection, name: &str) -> i64 {
        conn.execute("INSERT INTO series (name) VALUES (?1)", [name])
            .unwrap();
        conn.last_insert_rowid()
    }

    fn rows(conn: &Connection) -> i64 {
        conn.query_row("SELECT COUNT(*) FROM reading_modes", [], |row| row.get(0))
            .unwrap()
    }

    #[test]
    fn a_mode_is_found_once_saved_and_a_later_save_replaces_it() {
        let conn = memory_connection();
        let alice = insert_user(&conn, "alice");
        let series = insert_series(&conn, "berserk");
        assert_eq!(find(&conn, alice, series).unwrap(), None);

        save(&conn, alice, series, ReadingMode::Rtl).unwrap();
        assert_eq!(find(&conn, alice, series).unwrap(), Some(ReadingMode::Rtl));

        save(&conn, alice, series, ReadingMode::Continuous).unwrap();
        assert_eq!(
            find(&conn, alice, series).unwrap(),
            Some(ReadingMode::Continuous)
        );
        assert_eq!(rows(&conn), 1, "a later save updates the one row");
    }

    #[test]
    fn a_mode_belongs_to_one_user_and_one_series() {
        let conn = memory_connection();
        let alice = insert_user(&conn, "alice");
        let bob = insert_user(&conn, "bob");
        let berserk = insert_series(&conn, "berserk");
        let monster = insert_series(&conn, "monster");

        save(&conn, alice, berserk, ReadingMode::Rtl).unwrap();
        save(&conn, bob, monster, ReadingMode::Ltr).unwrap();

        assert_eq!(find(&conn, alice, berserk).unwrap(), Some(ReadingMode::Rtl));
        assert_eq!(find(&conn, alice, monster).unwrap(), None);
        assert_eq!(find(&conn, bob, berserk).unwrap(), None);
        assert_eq!(find(&conn, bob, monster).unwrap(), Some(ReadingMode::Ltr));
    }

    #[test]
    fn a_mode_carries_over_unless_the_user_has_one_for_the_other_series() {
        let conn = memory_connection();
        let alice = insert_user(&conn, "alice");
        let bob = insert_user(&conn, "bob");
        let carol = insert_user(&conn, "carol");
        let from = insert_series(&conn, "hellboybprd");
        let into = insert_series(&conn, "Hellboy BPRD");
        save(&conn, alice, from, ReadingMode::Rtl).unwrap();
        save(&conn, bob, from, ReadingMode::Rtl).unwrap();
        save(&conn, bob, into, ReadingMode::Ltr).unwrap();

        carry_over(&conn, from, into).unwrap();

        assert_eq!(find(&conn, alice, into).unwrap(), Some(ReadingMode::Rtl));
        assert_eq!(
            find(&conn, bob, into).unwrap(),
            Some(ReadingMode::Ltr),
            "bob's own choice stays"
        );
        assert_eq!(find(&conn, carol, into).unwrap(), None);
        assert_eq!(
            find(&conn, alice, from).unwrap(),
            Some(ReadingMode::Rtl),
            "a copy: `from` keeps its modes until it is deleted"
        );
    }

    #[test]
    fn a_mode_for_a_series_that_does_not_exist_is_refused() {
        let conn = memory_connection();
        let alice = insert_user(&conn, "alice");

        assert!(matches!(
            save(&conn, alice, 999, ReadingMode::Ltr),
            Err(DatabaseError::InsertionFailure)
        ));
        assert_eq!(rows(&conn), 0);
    }

    #[test]
    fn modes_and_directions_are_stored_as_their_names_and_read_back() {
        let conn = memory_connection();
        for mode in [ReadingMode::Rtl, ReadingMode::Ltr, ReadingMode::Continuous] {
            let stored: String = conn
                .query_row("SELECT ?1", [mode], |row| row.get(0))
                .unwrap();
            assert_eq!(stored, mode.as_str());
            let read: ReadingMode = conn
                .query_row("SELECT ?1", [mode.as_str()], |row| row.get(0))
                .unwrap();
            assert_eq!(read, mode);
        }
        for direction in [ReadingDirection::Rtl, ReadingDirection::Ltr] {
            let stored: String = conn
                .query_row("SELECT ?1", [direction], |row| row.get(0))
                .unwrap();
            assert_eq!(stored, direction.as_str());
            let read: ReadingDirection = conn
                .query_row("SELECT ?1", [direction.as_str()], |row| row.get(0))
                .unwrap();
            assert_eq!(read, direction);
        }
    }

    #[test]
    fn other_text_is_an_error_not_a_mode_or_a_direction() {
        let conn = memory_connection();
        for text in ["sideways", "RTL", ""] {
            let mode = conn.query_row("SELECT ?1", [text], |row| row.get::<_, ReadingMode>(0));
            assert!(mode.is_err(), "{text:?} read as {mode:?}");
        }
        let direction = conn.query_row("SELECT 'continuous'", [], |row| {
            row.get::<_, ReadingDirection>(0)
        });
        assert!(direction.is_err(), "got {direction:?}");
    }

    fn insert_library(conn: &Connection, name: &str, library_type: &str) -> i64 {
        conn.execute(
            "INSERT INTO library (library_name, library_type) VALUES (?1, ?2)",
            [name, library_type],
        )
        .unwrap();
        conn.last_insert_rowid()
    }

    fn link(conn: &Connection, library_id: i64, series_id: i64) {
        conn.execute(
            "INSERT INTO library_elements (library_id, series_id) VALUES (?1, ?2)",
            [library_id, series_id],
        )
        .unwrap();
    }

    #[test]
    fn a_library_mode_is_listed_once_saved_replaced_by_a_later_one_and_gone_once_removed() {
        let conn = memory_connection();
        let alice = insert_user(&conn, "alice");
        let bob = insert_user(&conn, "bob");
        let manga = insert_library(&conn, "Manga", "manga");
        let comics = insert_library(&conn, "Comics", "comics");
        assert_eq!(library_modes(&conn, alice).unwrap(), HashMap::new());

        save_for_library(&conn, alice, manga, ReadingMode::Rtl).unwrap();
        save_for_library(&conn, alice, comics, ReadingMode::Ltr).unwrap();
        save_for_library(&conn, alice, manga, ReadingMode::Continuous).unwrap();
        save_for_library(&conn, bob, manga, ReadingMode::Rtl).unwrap();
        assert_eq!(
            library_modes(&conn, alice).unwrap(),
            HashMap::from([(manga, ReadingMode::Continuous), (comics, ReadingMode::Ltr)])
        );

        remove_for_library(&conn, alice, manga).unwrap();
        remove_for_library(&conn, alice, manga).unwrap();
        assert_eq!(
            library_modes(&conn, alice).unwrap(),
            HashMap::from([(comics, ReadingMode::Ltr)]),
            "removing twice is fine"
        );
        assert_eq!(
            library_modes(&conn, bob).unwrap(),
            HashMap::from([(manga, ReadingMode::Rtl)]),
            "bob's own stays"
        );
    }

    #[test]
    fn a_mode_for_a_library_that_does_not_exist_is_refused() {
        let conn = memory_connection();
        let alice = insert_user(&conn, "alice");

        assert!(matches!(
            save_for_library(&conn, alice, 999, ReadingMode::Ltr),
            Err(DatabaseError::InsertionFailure)
        ));
        assert_eq!(library_modes(&conn, alice).unwrap(), HashMap::new());
    }

    #[test]
    fn a_series_libraries_come_oldest_first_each_with_the_users_mode() {
        let conn = memory_connection();
        let alice = insert_user(&conn, "alice");
        let bob = insert_user(&conn, "bob");
        let berserk = insert_series(&conn, "berserk");
        let alone = insert_series(&conn, "alone");
        let manga = insert_library(&conn, "Manga", "manga");
        let books = insert_library(&conn, "Books", "books");
        let elsewhere = insert_library(&conn, "Elsewhere", "comics");
        link(&conn, books, berserk);
        link(&conn, manga, berserk);
        save_for_library(&conn, alice, books, ReadingMode::Ltr).unwrap();
        save_for_library(&conn, alice, elsewhere, ReadingMode::Rtl).unwrap();

        assert_eq!(
            libraries_of_series(&conn, alice, berserk).unwrap(),
            [
                SeriesLibrary {
                    library_type: LibraryType::Manga,
                    mode: None,
                },
                SeriesLibrary {
                    library_type: LibraryType::Books,
                    mode: Some(ReadingMode::Ltr),
                },
            ],
            "by age, not by when they were linked; not a library the series isn't in"
        );
        assert!(libraries_of_series(&conn, bob, berserk)
            .unwrap()
            .iter()
            .all(|library| library.mode.is_none()));
        assert!(libraries_of_series(&conn, alice, alone).unwrap().is_empty());
    }
}
