//! What a search finds: the series in a library whose name holds its words, or one of whose books
//! holds them in its title, authors or tags; and the other books of those libraries that hold them.

use std::{
    collections::{BTreeSet, HashMap},
    sync::Arc,
};

use crate::{
    data_models::books_model::{BookSummary, FoundSeries, SearchResults, StartedBook},
    database_related_scripts::{db_metadata, db_reading_progress, db_search_index},
    db::Database,
    error_types::AppErrors,
    models::{BookMetadata, BookSeriesMetadata, WithId},
    routes::browse,
};

/// As long as a series' name may be, so any name is a search.
const MAX_QUERY_CHARS: usize = 200;

/// Every word must match, so more than these narrow a search to nothing anyway.
const MOST_WORDS: usize = 10;

/// The most series, and the most books, an answer holds.
const MOST_HITS: usize = 50;

/// The best-matching books whose series a search takes: enough for any author's or tag's series,
/// while a word in thousands of books stays quick.
const BOOKS_CONSIDERED: usize = 1000;

/// The series and the books `query` finds, best first, each as `user_id` sees it; 400
/// `invalid_request` for a query of no or more than 200 characters once trimmed. A query without a
/// word holding a letter or a digit finds nothing.
pub async fn search(
    db: Arc<Database>,
    user_id: i64,
    query: &str,
) -> Result<SearchResults, AppErrors> {
    let query = query.trim();
    if !(1..=MAX_QUERY_CHARS).contains(&query.chars().count()) {
        return Err(AppErrors::InvalidRequest);
    }
    let Some(expression) = expression(query) else {
        return Ok(SearchResults {
            series: Vec::new(),
            books: Vec::new(),
        });
    };
    db.read(move |conn| {
        let series_ids =
            db_search_index::series_hits(conn, &expression, BOOKS_CONSIDERED, MOST_HITS)?;
        let book_ids = db_search_index::book_hits(conn, &expression, BOOKS_CONSIDERED, MOST_HITS)?;
        let series =
            Database::get_entries_batch_with_connection::<BookSeriesMetadata>(conn, &series_ids)?;
        let books = Database::get_entries_batch_with_connection::<BookMetadata>(conn, &book_ids)?;
        let their_series: Vec<i64> = books
            .iter()
            .filter_map(|book| book.data.series)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let names: HashMap<i64, String> =
            Database::get_entries_batch_with_connection::<BookSeriesMetadata>(conn, &their_series)?
                .into_iter()
                .map(|one| (one.id, one.data.name))
                .collect();
        let book_counts = Database::count_books_per_series_with_connection(conn)?;
        let finished_counts = db_reading_progress::finished_per_series(conn, user_id)?;
        let scores = db_metadata::scores(conn)?;
        let mut libraries = Database::libraries_per_series_with_connection(conn)?;
        let progress = db_reading_progress::of_books(conn, user_id, &book_ids)?;
        Ok(SearchResults {
            series: series
                .into_iter()
                .map(|one| WithId {
                    id: one.id,
                    data: FoundSeries {
                        library_ids: libraries.remove(&one.id).unwrap_or_default(),
                        series: browse::library_series(
                            one.data,
                            one.id,
                            &book_counts,
                            &finished_counts,
                            &scores,
                        ),
                    },
                })
                .collect(),
            books: books
                .into_iter()
                .map(|book| WithId {
                    id: book.id,
                    data: StartedBook {
                        series_name: book.data.series.and_then(|id| names.get(&id).cloned()),
                        progress: progress.get(&book.id).copied().unwrap_or_default(),
                        book: BookSummary::from(book.data),
                    },
                })
                .collect(),
        })
    })
    .await
}

/// The FTS5 expression `query` stands for: its first words holding a letter or a digit, each in
/// double quotes — a quote in it doubled — so nothing typed is FTS5 syntax, and each with `*`
/// after it, so a word typed in part finds the whole, but a number or a single character, which
/// match whole; none when no word is left.
fn expression(query: &str) -> Option<String> {
    let words: Vec<String> = query
        .split_whitespace()
        .filter(|word| word.chars().any(char::is_alphanumeric))
        .take(MOST_WORDS)
        .map(|word| {
            let quoted = format!("\"{}\"", word.replace('"', "\"\""));
            let letters: Vec<char> = word.chars().filter(|c| c.is_alphanumeric()).collect();
            let whole = letters.len() == 1 || letters.iter().all(char::is_ascii_digit);
            if whole {
                quoted
            } else {
                format!("{quoted}*")
            }
        })
        .collect();
    (!words.is_empty()).then(|| words.join(" "))
}

#[cfg(test)]
mod tests {
    use rusqlite::{params, Connection};

    use super::*;
    use crate::test_support::{insert_user, TempDatabase};

    #[test]
    fn each_word_is_quoted_and_begun_but_a_number_or_a_single_character() {
        assert_eq!(expression("harr pot").as_deref(), Some(r#""harr"* "pot"*"#));
        assert_eq!(
            expression("one piece 100").as_deref(),
            Some(r#""one"* "piece"* "100""#)
        );
        assert_eq!(
            expression("x #12 v12").as_deref(),
            Some(r##""x" "#12" "v12"*"##)
        );
        assert_eq!(
            expression(r#"say "hi""#).as_deref(),
            Some(r#""say"* """hi"""*"#),
            "a quote is doubled inside its word"
        );
    }

    #[test]
    fn words_without_a_letter_or_digit_go_and_ten_words_stay() {
        assert_eq!(
            expression(" - & Berserk ").as_deref(),
            Some(r#""Berserk"*"#)
        );
        assert_eq!(expression("?! -- ..."), None);
        let twelve: Vec<String> = (1..=12).map(|number| format!("w{number}")).collect();
        let kept = expression(&twelve.join(" ")).unwrap();
        assert_eq!(kept.split(' ').count(), MOST_WORDS);
        assert!(kept.ends_with(r#""w10"*"#), "{kept}");
    }

    fn library(conn: &Connection, name: &str) -> i64 {
        conn.execute(
            "INSERT INTO library (library_name, library_type) VALUES (?1, 'manga')",
            [name],
        )
        .unwrap();
        conn.last_insert_rowid()
    }

    /// A series named `name`, in `library` when there is one.
    fn series(conn: &Connection, name: &str, library: Option<i64>) -> i64 {
        conn.execute("INSERT INTO series (name) VALUES (?1)", [name])
            .unwrap();
        let id = conn.last_insert_rowid();
        if let Some(library) = library {
            conn.execute(
                "INSERT INTO library_elements (library_id, series_id) VALUES (?1, ?2)",
                [library, id],
            )
            .unwrap();
        }
        id
    }

    /// A book of `series` titled `title`, volume `volume`, by `author`, tagged `tags`.
    fn book(
        conn: &Connection,
        series: i64,
        title: &str,
        volume: Option<i64>,
        author: &str,
        tags: &str,
    ) -> i64 {
        conn.execute(
            "INSERT INTO books (title, author, format, language, tags, file_path, series, \
             volume_number) VALUES (?1, ?2, 'cbz', 'ja', ?3, ?4, ?5, ?6)",
            params![
                title,
                author,
                tags,
                format!("/books/{series}/{title} {volume:?} {}.cbz", rand_tag()),
                series,
                volume
            ],
        )
        .unwrap();
        conn.last_insert_rowid()
    }

    /// Something no other file path of a test holds.
    fn rand_tag() -> u64 {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        NEXT.fetch_add(1, Ordering::Relaxed)
    }

    struct Catalog {
        berserk: i64,
        berserk_books: Vec<i64>,
        one_piece: i64,
        one_piece_volumes: Vec<(i64, i64)>,
        pokemon: i64,
        harry_potter: i64,
        goblet: i64,
    }

    /// Berserk, One Piece and Pokémon Adventures in the library "Manga", Harry Potter in "Books",
    /// and a series "Hidden" by Berserk's author in no library.
    fn catalog(temp: &TempDatabase) -> Catalog {
        temp.db
            .setup_new_transaction(|conn| {
                let manga = library(conn, "Manga");
                let books = library(conn, "Books");
                let berserk = series(conn, "Berserk", Some(manga));
                let berserk_books = (1..=3)
                    .map(|volume| {
                        book(
                            conn,
                            berserk,
                            "Berserk",
                            Some(volume),
                            "Kentaro Miura",
                            "Seinen,Dark Fantasy",
                        )
                    })
                    .collect();
                let one_piece = series(conn, "One Piece", Some(manga));
                let one_piece_volumes = [1, 10, 100, 101]
                    .into_iter()
                    .map(|volume| {
                        (
                            volume,
                            book(
                                conn,
                                one_piece,
                                "One Piece",
                                Some(volume),
                                "Eiichiro Oda",
                                "Shonen",
                            ),
                        )
                    })
                    .collect();
                let pokemon = series(conn, "Pokémon Adventures", Some(manga));
                book(
                    conn,
                    pokemon,
                    "Pokémon Adventures",
                    Some(1),
                    "Hidenori Kusaka",
                    "",
                );
                let harry_potter = series(conn, "Harry Potter", Some(books));
                let goblet = book(
                    conn,
                    harry_potter,
                    "Harry Potter",
                    Some(4),
                    "J. K. Rowling",
                    "Fantasy",
                );
                conn.execute(
                    "UPDATE books SET display_title = 'Harry Potter and the Goblet of Fire' \
                     WHERE id = ?1",
                    [goblet],
                )
                .unwrap();
                let hidden = series(conn, "Hidden", None);
                book(
                    conn,
                    hidden,
                    "Hidden Treasure",
                    Some(1),
                    "Kentaro Miura",
                    "Seinen",
                );
                Ok(Catalog {
                    berserk,
                    berserk_books,
                    one_piece,
                    one_piece_volumes,
                    pokemon,
                    harry_potter,
                    goblet,
                })
            })
            .unwrap()
    }

    async fn found(temp: &TempDatabase, query: &str) -> (Vec<i64>, Vec<i64>) {
        let results = search(Arc::clone(&temp.db), 1, query).await.unwrap();
        (
            results.series.iter().map(|one| one.id).collect(),
            results.books.iter().map(|one| one.id).collect(),
        )
    }

    #[tokio::test]
    async fn an_author_finds_their_series_once_and_none_of_its_books_on_their_own() {
        let temp = TempDatabase::open();
        let catalog = catalog(&temp);

        assert_eq!(
            found(&temp, "miura").await,
            (vec![catalog.berserk], vec![]),
            "Hidden is in no library"
        );
        assert_eq!(
            found(&temp, "dark fantasy").await,
            (vec![catalog.berserk], vec![])
        );
    }

    #[tokio::test]
    async fn a_series_in_no_library_is_found_neither_by_its_name_nor_its_books() {
        let temp = TempDatabase::open();
        catalog(&temp);

        assert_eq!(found(&temp, "hidden").await, (vec![], vec![]));
        assert_eq!(found(&temp, "treasure").await, (vec![], vec![]));
    }

    #[tokio::test]
    async fn a_series_whose_name_matches_comes_before_one_found_through_its_books() {
        let temp = TempDatabase::open();
        let catalog = catalog(&temp);
        // In most series' names the word weighs next to nothing, so Berserk's few books outrank
        // every one of them: only the order by how a series was found puts the names first.
        let named: Vec<i64> = temp
            .db
            .setup_new_transaction(|conn| {
                let shelf = library(conn, "Shelf");
                Ok((1..=10)
                    .map(|number| series(conn, &format!("Miura Collection {number}"), Some(shelf)))
                    .collect())
            })
            .unwrap();

        let (series, _) = found(&temp, "miura").await;

        assert_eq!(series.len(), named.len() + 1);
        assert!(series[..named.len()].iter().all(|id| named.contains(id)));
        assert_eq!(series[named.len()], catalog.berserk);
    }

    #[tokio::test]
    async fn a_books_own_title_finds_that_book_with_its_series_name() {
        let temp = TempDatabase::open();
        let catalog = catalog(&temp);

        let results = search(Arc::clone(&temp.db), 1, "goblet").await.unwrap();

        assert!(results.series.is_empty());
        assert_eq!(results.books.len(), 1);
        assert_eq!(results.books[0].id, catalog.goblet);
        assert_eq!(
            results.books[0].data.series_name.as_deref(),
            Some("Harry Potter")
        );
    }

    #[tokio::test]
    async fn a_series_name_with_a_number_finds_that_volume_and_only_that_one() {
        let temp = TempDatabase::open();
        let catalog = catalog(&temp);
        let volume = |number: i64| {
            catalog
                .one_piece_volumes
                .iter()
                .find(|(volume, _)| *volume == number)
                .map(|(_, id)| *id)
                .unwrap()
        };

        assert_eq!(
            found(&temp, "one piece 100").await,
            (vec![], vec![volume(100)])
        );
        assert_eq!(
            found(&temp, "one piece 10").await,
            (vec![], vec![volume(10)]),
            "a number matches whole"
        );
        assert_eq!(
            found(&temp, "one piece").await,
            (vec![catalog.one_piece], vec![])
        );
    }

    #[tokio::test]
    async fn a_word_without_its_accents_or_typed_in_part_finds_its_series() {
        let temp = TempDatabase::open();
        let catalog = catalog(&temp);

        assert_eq!(
            found(&temp, "pokemon").await,
            (vec![catalog.pokemon], vec![])
        );
        assert_eq!(
            found(&temp, "harr pot").await,
            (vec![catalog.harry_potter], vec![])
        );
        assert_eq!(found(&temp, "BERS").await, (vec![catalog.berserk], vec![]));
    }

    #[tokio::test]
    async fn fts5_syntax_typed_is_searched_as_text() {
        let temp = TempDatabase::open();
        let catalog = catalog(&temp);

        for query in ["-berserk", "\"berserk", "berserk*", "berserk\""] {
            assert_eq!(
                found(&temp, query).await,
                (vec![catalog.berserk], vec![]),
                "{query}"
            );
        }
        for query in [
            "berserk AND",
            "title:berserk",
            "NEAR(berserk",
            "{title} : berserk",
            "OR",
        ] {
            assert!(
                search(Arc::clone(&temp.db), 1, query).await.is_ok(),
                "{query}"
            );
        }
    }

    #[tokio::test]
    async fn a_query_of_no_or_too_many_characters_is_refused_and_one_of_signs_finds_nothing() {
        let temp = TempDatabase::open();
        catalog(&temp);

        for query in [
            String::new(),
            " \t ".to_string(),
            "x".repeat(MAX_QUERY_CHARS + 1),
        ] {
            assert!(
                matches!(
                    search(Arc::clone(&temp.db), 1, &query).await,
                    Err(AppErrors::InvalidRequest)
                ),
                "{query:?}"
            );
        }
        let longest = format!(" {} ", "é".repeat(MAX_QUERY_CHARS));
        assert!(search(Arc::clone(&temp.db), 1, &longest).await.is_ok());
        assert_eq!(found(&temp, "?! - &").await, (vec![], vec![]));
    }

    #[tokio::test]
    async fn a_series_and_a_book_are_sent_as_their_lists_send_them_for_the_caller() {
        let temp = TempDatabase::open();
        let catalog = catalog(&temp);
        let (alice, bob) = temp
            .db
            .setup_new_transaction(|conn| {
                let alice = insert_user(conn, "alice");
                let bob = insert_user(conn, "bob");
                conn.execute(
                    "INSERT INTO reading_progress (user_id, book_id, position, total, finished, \
                     last_read_at) VALUES (?1, ?2, 9, 10, 1, 0), (?1, ?3, 4, 10, 0, 0)",
                    params![alice, catalog.berserk_books[0], catalog.goblet],
                )
                .unwrap();
                conn.execute(
                    "INSERT INTO series_metadata_sources (series_id, provider, external_id, \
                     matched_by, matched_at, score) VALUES (?1, 'anilist', '30002', 'auto', 0, 93)",
                    [catalog.berserk],
                )
                .unwrap();
                Ok((alice, bob))
            })
            .unwrap();

        let berserk = search(Arc::clone(&temp.db), alice, "miura").await.unwrap();
        let goblet = search(Arc::clone(&temp.db), alice, "goblet").await.unwrap();
        let bobs = search(Arc::clone(&temp.db), bob, "miura").await.unwrap();

        let found = &berserk.series[0].data;
        assert_eq!(
            (
                found.series.name.as_str(),
                found.series.book_count,
                found.series.finished_count,
                found.series.score,
                found.series.initial,
                found.library_ids.as_slice(),
            ),
            ("Berserk", 3, 1, Some(93), 'B', [1].as_slice())
        );
        assert_eq!(
            bobs.series[0].data.series.finished_count, 0,
            "what alice finished isn't bob's"
        );
        let progress = goblet.books[0].data.progress;
        assert_eq!((progress.position, progress.finished), (Some(4), false));
        assert_eq!(
            goblet.books[0].data.book.display_title.as_deref(),
            Some("Harry Potter and the Goblet of Fire")
        );
    }

    #[tokio::test]
    async fn at_most_50_series_and_50_books_come_back() {
        let temp = TempDatabase::open();
        temp.db
            .setup_new_transaction(|conn| {
                let shelf = library(conn, "Shelf");
                for number in 1..=60 {
                    series(conn, &format!("Saga {number}"), Some(shelf));
                }
                let anthology = series(conn, "Anthology", Some(shelf));
                for number in 1..=60 {
                    let story = book(
                        conn,
                        anthology,
                        "Anthology",
                        Some(number),
                        "Unknown Author",
                        "",
                    );
                    conn.execute(
                        "UPDATE books SET display_title = ?1 WHERE id = ?2",
                        params![format!("Story {number}"), story],
                    )
                    .unwrap();
                }
                Ok(())
            })
            .unwrap();

        let (sagas, _) = found(&temp, "saga").await;
        let (_, stories) = found(&temp, "story").await;

        assert_eq!((sagas.len(), stories.len()), (MOST_HITS, MOST_HITS));
    }

    #[tokio::test]
    async fn only_the_1000_best_books_bring_their_series_the_others_are_found_on_their_own() {
        let temp = TempDatabase::open();
        let (crowded, far, far_book) = temp
            .db
            .setup_new_transaction(|conn| {
                let shelf = library(conn, "Shelf");
                let crowded = series(conn, "Crowded", Some(shelf));
                for volume in 1..=BOOKS_CONSIDERED as i64 {
                    book(conn, crowded, "Zeta", Some(volume), "Unknown Author", "");
                }
                // Its one mention of the word among many others ranks it after all of those.
                let far = series(conn, "Far", Some(shelf));
                let far_book = book(
                    conn,
                    far,
                    "Omega Alpha Beta Gamma Delta Epsilon Eta Theta Iota Kappa",
                    Some(1),
                    "Unknown Author",
                    "zeta,lambda,mu,nu,xi,omicron,pi,rho,sigma,tau",
                );
                Ok((crowded, far, far_book))
            })
            .unwrap();

        let (series, books) = found(&temp, "zeta").await;

        assert_eq!(series, [crowded]);
        assert!(!series.contains(&far));
        assert_eq!(books, [far_book]);
    }
}
