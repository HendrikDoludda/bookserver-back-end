//! The search index — `books_fts`, the words of each book's titles, authors, tags and numbers, and
//! `series_fts`, those of each series' name, both kept in step by triggers (migration 21) — and
//! the only code that reads it: `MATCH` is SQL the generic functions can't express.

use rusqlite::{params, Connection};

use bookserver_core::{database_related_scripts::db::logged, error_types::DatabaseError};

/// The series in a library the user `?5` sees that `?1`, an FTS5 expression, finds: those whose name matches, as
/// `by_name`; then those not among them that one of the `?3` best books matching `?2` belongs to,
/// as `by_books`, each with its best book's rank — every hit in `hits`.
const SERIES_HITS: &str = "
    WITH in_library AS (
        SELECT series_id FROM library_elements
        WHERE library_id IN (SELECT library_id FROM visible_libraries WHERE user_id = ?5)
    ),
    by_name AS (
        SELECT rowid AS series_id, rank FROM series_fts
        WHERE series_fts MATCH ?1 AND rowid IN in_library
    ),
    by_books AS (
        SELECT books.series AS series_id, min(found.rank) AS rank
        FROM (
            SELECT rowid AS id, rank FROM books_fts WHERE books_fts MATCH ?2
            ORDER BY rank LIMIT ?3
        ) AS found
        JOIN books ON books.id = found.id
        WHERE books.series IN in_library
        GROUP BY books.series
    ),
    hits AS (
        SELECT series_id, 0 AS through_books, rank FROM by_name
        UNION ALL
        SELECT series_id, 1, rank FROM by_books
        WHERE series_id NOT IN (SELECT series_id FROM by_name)
    )";

/// The ids of at most `limit` series in a library `user_id` sees that `expression`, an FTS5 expression, finds,
/// best first: those whose name matches, then those a book of matches on its title, authors or
/// tags — of the `books_considered` best such books —, by their best book.
pub fn series_hits(
    conn: &Connection,
    user_id: i64,
    expression: &str,
    books_considered: usize,
    limit: usize,
) -> Result<Vec<i64>, DatabaseError> {
    ids(
        conn,
        &format!(
            "{SERIES_HITS} SELECT series_id FROM hits \
             ORDER BY through_books, rank, series_id LIMIT ?4"
        ),
        user_id,
        expression,
        books_considered,
        limit,
        "series_fts",
    )
}

/// The ids of at most `limit` books whose words match `expression`, an FTS5 expression, best first:
/// only those of a series in a library `user_id` sees, and of none [`series_hits`] finds — all of them, not only
/// those it sends.
pub fn book_hits(
    conn: &Connection,
    user_id: i64,
    expression: &str,
    books_considered: usize,
    limit: usize,
) -> Result<Vec<i64>, DatabaseError> {
    ids(
        conn,
        &format!(
            "{SERIES_HITS} SELECT found.id FROM (
                SELECT rowid AS id, rank FROM books_fts WHERE books_fts MATCH ?1
            ) AS found
            JOIN books ON books.id = found.id
            WHERE books.series IN in_library
            AND books.series NOT IN (SELECT series_id FROM hits)
            ORDER BY found.rank, found.id LIMIT ?4"
        ),
        user_id,
        expression,
        books_considered,
        limit,
        "books_fts",
    )
}

/// The ids a search query answers: its `?1` is `expression`, `?2` the same restricted to a book's
/// title, authors and tags.
fn ids(
    conn: &Connection,
    sql: &str,
    user_id: i64,
    expression: &str,
    books_considered: usize,
    limit: usize,
    table: &'static str,
) -> Result<Vec<i64>, DatabaseError> {
    let through_books = format!("{{title author tags}} : ({expression})");
    let books_considered = i64::try_from(books_considered).unwrap_or(i64::MAX);
    let limit = i64::try_from(limit).unwrap_or(i64::MAX);
    conn.prepare_cached(sql)
        .and_then(|mut statement| {
            statement
                .query_map(
                    params![expression, through_books, books_considered, limit, user_id],
                    |row| row.get(0),
                )?
                .collect()
        })
        .map_err(logged("searching", table, DatabaseError::QueryFailure))
}

/// The ids of at most `limit` books whose words match `expression`, an FTS5 query, best first.
#[cfg(test)]
pub fn matching_books(
    conn: &Connection,
    expression: &str,
    limit: usize,
) -> Result<Vec<i64>, DatabaseError> {
    matching(
        conn,
        "SELECT rowid FROM books_fts WHERE books_fts MATCH ?1 ORDER BY rank LIMIT ?2",
        expression,
        limit,
        "books_fts",
    )
}

/// The ids of at most `limit` series whose name matches `expression`, an FTS5 query, best first.
#[cfg(test)]
pub fn matching_series(
    conn: &Connection,
    expression: &str,
    limit: usize,
) -> Result<Vec<i64>, DatabaseError> {
    matching(
        conn,
        "SELECT rowid FROM series_fts WHERE series_fts MATCH ?1 ORDER BY rank LIMIT ?2",
        expression,
        limit,
        "series_fts",
    )
}

#[cfg(test)]
fn matching(
    conn: &Connection,
    sql: &str,
    expression: &str,
    limit: usize,
    table: &'static str,
) -> Result<Vec<i64>, DatabaseError> {
    let limit = i64::try_from(limit).unwrap_or(i64::MAX);
    conn.prepare_cached(sql)
        .and_then(|mut statement| {
            statement
                .query_map(params![expression, limit], |row| row.get(0))?
                .collect()
        })
        .map_err(logged("searching", table, DatabaseError::QueryFailure))
}

#[cfg(test)]
mod tests {
    use std::{fs, sync::Arc, time::SystemTime};

    use super::*;
    use crate::{
        data_models::books_model::{BookChanges, SeriesChanges},
        metadata::{
            clear,
            merge::{merge, MatchedBy, MergeMode},
            Candidate,
        },
        routes::{
            book_management::change_book,
            library_management::{change_series, delete_series, merge_series},
        },
        test_support::{books_modules, BookFiles},
    };
    use bookserver_core::{
        data_models::scan_model::ScanScope,
        db::configure,
        models::Directory,
        routes::directory_management::remove_directory,
        scanner::{cover_image_retriever::Covers, heartbeat::Heartbeat},
        test_support::{memory_connection, TempDatabase, TempDir},
    };

    fn books(conn: &Connection, expression: &str) -> Vec<i64> {
        matching_books(conn, expression, 100).unwrap()
    }

    fn series(conn: &Connection, expression: &str) -> Vec<i64> {
        matching_series(conn, expression, 100).unwrap()
    }

    fn insert_book(conn: &Connection, file_path: &str, title: &str, author: &str) -> i64 {
        conn.execute(
            "INSERT INTO books (title, author, format, language, tags, file_path) \
             VALUES (?1, ?2, 'cbz', 'ja', '', ?3)",
            params![title, author, file_path],
        )
        .unwrap();
        conn.last_insert_rowid()
    }

    fn insert_series(conn: &Connection, name: &str) -> i64 {
        conn.execute("INSERT INTO series (name) VALUES (?1)", [name])
            .unwrap();
        conn.last_insert_rowid()
    }

    #[test]
    fn a_book_is_found_by_its_titles_authors_tags_and_numbers_never_as_unknown_author() {
        let conn = memory_connection();
        let berserk = insert_book(&conn, "/b.cbz", "Berserk", "Kentaro Miura, Kouji Mori");
        conn.execute(
            "UPDATE books SET display_title = 'The Black Swordsman', tags = 'Seinen,Dark Fantasy', \
             volume_number = 41, chapter_number = 351.5 WHERE id = ?1",
            [berserk],
        )
        .unwrap();
        let unknown = insert_book(&conn, "/u.cbz", "Untitled", "Unknown Author");

        for word in [
            "berserk",
            "swordsman",
            "miura",
            "mori",
            "seinen",
            "fantasy",
            "41",
            "351",
        ] {
            assert_eq!(books(&conn, &format!("\"{word}\"")), [berserk], "{word}");
        }
        assert_eq!(books(&conn, "\"untitled\""), [unknown]);
        assert!(
            books(&conn, "\"unknown\"").is_empty(),
            "an unknown author is no word of a book"
        );
    }

    #[test]
    fn a_word_typed_without_its_accents_in_any_case_or_only_begun_finds_it() {
        let conn = memory_connection();
        let pokemon = insert_book(&conn, "/p.cbz", "Pokémon Adventures", "Hidenori Kusaka");
        let harry = insert_book(&conn, "/h.epub", "Harry Potter", "J. K. Rowling");
        // Two diacritics on one letter, which only `remove_diacritics 2` takes off.
        let vietnamese = insert_book(&conn, "/v.epub", "Tiếng Việt", "Unknown Author");
        let adventures = insert_series(&conn, "Pokémon Adventures");
        let named = insert_series(&conn, "Tiếng Việt");

        assert_eq!(books(&conn, "\"pokemon\""), [pokemon]);
        assert_eq!(books(&conn, "\"tieng\" \"viet\""), [vietnamese]);
        assert_eq!(books(&conn, "\"POKEMON\""), [pokemon]);
        assert_eq!(books(&conn, "\"harr\"* \"pot\"*"), [harry]);
        assert!(
            books(&conn, "\"harr\"").is_empty(),
            "without its * a word matches whole words only"
        );
        assert_eq!(series(&conn, "\"pokemon\" \"adv\"*"), [adventures]);
        assert_eq!(series(&conn, "\"tieng\" \"viet\""), [named]);
    }

    #[test]
    fn the_index_follows_every_change_and_delete_of_a_book_and_a_series() {
        let conn = memory_connection();
        let book = insert_book(&conn, "/b.cbz", "Berserk", "Kentaro Miura");
        let named = insert_series(&conn, "berserk");

        // Each indexed column alone, so each must fire the trigger on its own.
        for (change, word) in [
            ("display_title = 'Golden Age'", "golden"),
            ("tags = 'Seinen'", "seinen"),
            ("volume_number = 7", "7"),
            ("chapter_number = 12.5", "12"),
            ("title = 'Guts'", "guts"),
            ("author = 'Unknown Author'", "golden"),
        ] {
            conn.execute(&format!("UPDATE books SET {change} WHERE id = ?1"), [book])
                .unwrap();
            assert_eq!(books(&conn, &format!("\"{word}\"")), [book], "{change}");
        }
        conn.execute("UPDATE series SET name = 'Guts' WHERE id = ?1", [named])
            .unwrap();

        assert!(
            books(&conn, "\"berserk\"").is_empty(),
            "a title it no longer has"
        );
        assert!(books(&conn, "\"miura\"").is_empty(), "nor an author");
        assert!(series(&conn, "\"berserk\"").is_empty());
        assert_eq!(series(&conn, "\"guts\""), [named]);

        conn.execute(
            "UPDATE books SET description = 'Unindexed words' WHERE id = ?1",
            [book],
        )
        .unwrap();
        assert!(books(&conn, "\"unindexed\"").is_empty());
        assert_eq!(books(&conn, "\"golden\""), [book]);

        conn.execute("DELETE FROM books WHERE id = ?1", [book])
            .unwrap();
        conn.execute("DELETE FROM series WHERE id = ?1", [named])
            .unwrap();
        assert!(books(&conn, "\"berserk\"").is_empty());
        assert!(series(&conn, "\"guts\"").is_empty());
    }

    #[test]
    fn a_folder_removed_takes_its_books_out_of_the_index() {
        let conn = memory_connection();
        conn.execute("INSERT INTO directories (path) VALUES ('/books')", [])
            .unwrap();
        let folder = conn.last_insert_rowid();
        let book = insert_book(&conn, "/books/Berserk v01.cbz", "Berserk", "Kentaro Miura");
        conn.execute(
            "UPDATE books SET directory_id = ?1 WHERE id = ?2",
            [folder, book],
        )
        .unwrap();

        conn.execute("DELETE FROM directories WHERE id = ?1", [folder])
            .unwrap();

        assert!(
            books(&conn, "\"berserk\"").is_empty(),
            "deleted by the cascade"
        );
    }

    #[test]
    fn a_replace_takes_the_book_it_replaces_out_of_the_index_only_with_recursive_triggers() {
        for recursive in [false, true] {
            let conn = memory_connection();
            if !recursive {
                conn.execute_batch("PRAGMA recursive_triggers = OFF")
                    .unwrap();
            }
            let replaced = insert_book(&conn, "/a.cbz", "Berserk", "Kentaro Miura");

            // Its file path is taken: SQLite deletes that book, then inserts this one anew.
            conn.execute(
                "INSERT OR REPLACE INTO books (title, author, format, language, tags, file_path) \
                 VALUES ('Monster', 'Naoki Urasawa', 'cbz', 'ja', '', '/a.cbz')",
                [],
            )
            .unwrap();

            let ghost = if recursive { vec![] } else { vec![replaced] };
            assert_eq!(books(&conn, "\"berserk\""), ghost, "recursive {recursive}");
            assert_eq!(books(&conn, "\"monster\"").len(), 1);
        }
    }

    #[test]
    fn a_scan_indexes_every_book_it_adds_and_follows_a_reparse_and_a_move() {
        let temp = TempDatabase::open();
        let folder = TempDir::new();
        let covers = Covers::in_folder(temp.covers.path()).unwrap();
        temp.db
            .insert(&Directory {
                path: folder.path().to_string_lossy().into_owned(),
                library_id: None,
                scanned: true,
                created_at: SystemTime::now(),
            })
            .unwrap();
        for name in [
            "Berserk v01.cbz",
            "Pokémon Adventures v02.cbz",
            "One Piece c100.cbz",
        ] {
            folder.write_cbz(name, &[("001.jpg", name.as_bytes())]);
        }
        let scan = || {
            crate::test_support::scan_with_books(
                &temp.db,
                &covers,
                &ScanScope::All,
                &Heartbeat::default(),
                &mut |_| {},
            )
            .unwrap()
        };
        let read = |sql: &str| -> Vec<(i64, String)> {
            temp.db
                .read_now(|conn| {
                    Ok(conn
                        .prepare(sql)
                        .unwrap()
                        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
                        .unwrap()
                        .collect::<Result<_, _>>()
                        .unwrap())
                })
                .unwrap()
        };
        let found = |expression: &str| {
            temp.db
                .read_now(|conn| Ok(books(conn, expression)))
                .unwrap()
        };
        let found_series = |expression: &str| {
            temp.db
                .read_now(|conn| Ok(series(conn, expression)))
                .unwrap()
        };

        scan();
        let stored = read("SELECT id, title FROM books ORDER BY id");
        assert_eq!(stored.len(), 3);
        for (id, title) in &stored {
            let words: Vec<String> = title
                .split_whitespace()
                .map(|word| format!("\"{word}\""))
                .collect();
            assert_eq!(found(&words.join(" ")), [*id], "{title}");
        }
        let id_of = |title: &str| {
            stored
                .iter()
                .find(|(_, stored)| stored == title)
                .map(|(id, _)| *id)
                .unwrap()
        };
        let berserk = id_of("Berserk");
        assert_eq!(found("\"100\""), [id_of("One Piece")], "a chapter's number");

        // As older name rules stored it: the next scan parses its name again.
        temp.db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "UPDATE books SET title = 'Berserk Old' WHERE id = ?1",
                    [berserk],
                )
                .unwrap();
                Ok(())
            })
            .unwrap();
        assert_eq!(found("\"old\""), [berserk]);
        scan();
        assert!(found("\"old\"").is_empty());
        assert_eq!(found("\"berserk\""), [berserk]);

        fs::create_dir_all(folder.path().join("Guts")).unwrap();
        fs::rename(
            folder.path().join("Berserk v01.cbz"),
            folder.path().join("Guts").join("Guts v01.cbz"),
        )
        .unwrap();
        scan();
        assert_eq!(
            found("\"guts\""),
            [berserk],
            "the same row, by its new name"
        );
        assert!(found("\"berserk\"").is_empty());
        assert_eq!(found_series("\"guts\"").len(), 1);
        assert!(
            found_series("\"berserk\"").is_empty(),
            "the series it left went once empty"
        );
    }

    /// A library "Manga" holding the series "berserk", whose books 1 and 2 lie in the folder
    /// "/books"; answers the series and the books.
    fn berserk_in_a_manga_library(temp: &TempDatabase) -> (i64, i64, i64) {
        temp.db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "INSERT INTO library (library_name, library_type) VALUES ('Manga', 'manga')",
                    [],
                )
                .unwrap();
                let library = conn.last_insert_rowid();
                conn.execute(
                    "INSERT INTO series (name, match_key) VALUES ('berserk', 'berserk')",
                    [],
                )
                .unwrap();
                let series = conn.last_insert_rowid();
                conn.execute(
                    "INSERT INTO library_elements (library_id, series_id) VALUES (?1, ?2)",
                    [library, series],
                )
                .unwrap();
                conn.execute("INSERT INTO directories (path) VALUES ('/books')", [])
                    .unwrap();
                let folder = conn.last_insert_rowid();
                let book = |volume: i64| {
                    conn.execute(
                        "INSERT INTO books (title, author, format, language, tags, file_path, \
                         series, volume_number, directory_id) \
                         VALUES ('Berserk', 'Unknown Author', 'cbz', 'ja', '', ?1, ?2, ?3, ?4)",
                        params![
                            format!("/books/Berserk v0{volume}.cbz"),
                            series,
                            volume,
                            folder
                        ],
                    )
                    .unwrap();
                    conn.last_insert_rowid()
                };
                let (first, second) = (book(1), book(2));
                Ok((series, first, second))
            })
            .unwrap()
    }

    fn rename(name: &str) -> SeriesChanges {
        SeriesChanges {
            name: Some(name.to_string()),
            description: None,
            start_release_year: None,
            end_release_year: None,
            is_sensitive: None,
        }
    }

    #[tokio::test]
    async fn the_writers_of_book_and_series_details_keep_the_index() {
        let temp = TempDatabase::open();
        let (berserk, first, second) = berserk_in_a_manga_library(&temp);
        let found = |expression: &str| {
            temp.db
                .read_now(|conn| Ok(books(conn, expression)))
                .unwrap()
        };
        let found_series = |expression: &str| {
            temp.db
                .read_now(|conn| Ok(series(conn, expression)))
                .unwrap()
        };

        let typed = BookChanges {
            display_title: Some(Some("The Black Swordsman".to_string())),
            authors: Some(Some(vec!["Kentaro Miura".to_string()])),
            ..BookChanges::default()
        };
        change_book(Arc::clone(&temp.db), 1, first, typed)
            .await
            .unwrap();
        assert_eq!(found("\"swordsman\""), [first]);
        assert_eq!(found("\"miura\""), [first]);

        let entry = Candidate {
            external_id: "30002".to_string(),
            title: "Berserk".to_string(),
            alternative_titles: vec![],
            start_year: None,
            end_year: None,
            description: None,
            cover_url: None,
            authors: vec!["Kouji Mori".to_string()],
            tags: vec!["Seinen".to_string()],
            score: None,
        };
        temp.db
            .setup_new_transaction(|conn| {
                let cleared = clear(conn, berserk)?;
                merge(
                    conn,
                    &cleared,
                    &entry,
                    None,
                    MatchedBy::Auto,
                    MergeMode::ReplaceDetails,
                    1_800_000_000,
                )
            })
            .unwrap();
        assert_eq!(found("\"mori\""), [second], "the authors not set by hand");
        assert_eq!(found("\"seinen\"").len(), 2);

        change_series(Arc::clone(&temp.db), berserk, rename("Berserk Deluxe"))
            .await
            .unwrap();
        assert_eq!(found_series("\"deluxe\""), [berserk]);

        let guts = temp
            .db
            .setup_new_transaction(|conn| Ok(insert_series(conn, "Guts")))
            .unwrap();
        merge_series(Arc::clone(&temp.db), berserk, guts)
            .await
            .unwrap();
        assert!(found_series("\"guts\"").is_empty(), "merged, it is gone");

        let empty = temp
            .db
            .setup_new_transaction(|conn| Ok(insert_series(conn, "Empty")))
            .unwrap();
        delete_series(Arc::clone(&temp.db), empty).await.unwrap();
        assert!(found_series("\"empty\"").is_empty());

        let folder: i64 = temp
            .db
            .read_now(|conn| {
                Ok(conn
                    .query_row("SELECT id FROM directories", [], |row| row.get(0))
                    .unwrap())
            })
            .unwrap();
        remove_directory(Arc::clone(&temp.db), books_modules(), folder)
            .await
            .unwrap();
        assert!(found("\"berserk\"").is_empty(), "its books went with it");
        assert!(
            found_series("\"deluxe\"").is_empty(),
            "and the series left without books"
        );
    }

    #[test]
    fn a_backup_made_with_vacuum_into_keeps_the_index() {
        let temp = TempDatabase::open();
        let book = temp
            .db
            .setup_new_transaction(|conn| {
                Ok(insert_book(conn, "/b.cbz", "Berserk", "Kentaro Miura"))
            })
            .unwrap();
        let backups = TempDir::new();
        fs::create_dir_all(backups.path()).unwrap();
        let copy = backups.path().join("backup.sqlite");

        let live = Connection::open(temp.path()).unwrap();
        configure(&live).unwrap();
        live.execute("VACUUM INTO ?1", [copy.to_string_lossy()])
            .unwrap();

        let restored = Connection::open(&copy).unwrap();
        configure(&restored).unwrap();
        assert_eq!(books(&restored, "\"berserk\" \"miura\""), [book]);
        let added = insert_book(&restored, "/m.cbz", "Monster", "Naoki Urasawa");
        assert_eq!(
            books(&restored, "\"monster\""),
            [added],
            "its triggers came along"
        );
    }

    #[test]
    fn a_broken_expression_is_a_query_failure() {
        let conn = memory_connection();
        let logs = bookserver_core::test_support::capture_logs(|| {
            assert!(matches!(
                matching_books(&conn, "\"unclosed", 10),
                Err(DatabaseError::QueryFailure)
            ));
        });
        assert!(logs.contains("searching books_fts failed"), "{logs}");
    }

    #[test]
    fn at_most_the_limit_comes_back_best_first() {
        let conn = memory_connection();
        let once = insert_book(&conn, "/1.cbz", "Berserk", "Kentaro Miura");
        let twice = insert_book(&conn, "/2.cbz", "Berserk Berserk", "Kentaro Miura");
        insert_book(&conn, "/3.cbz", "Berserk Deluxe Edition", "Kentaro Miura");

        assert_eq!(matching_books(&conn, "\"berserk\"", 2).unwrap().len(), 2);
        assert_eq!(
            matching_books(&conn, "\"berserk\"", 1).unwrap(),
            [twice],
            "the book that says it most"
        );
        assert!(books(&conn, "\"berserk\"").contains(&once));
    }
}
