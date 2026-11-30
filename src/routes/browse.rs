//! What the browse lists show — a library's series, a series' books — in the order and the page a
//! request asks for.

use std::{cmp::Reverse, collections::HashMap, sync::Arc};

use unicode_normalization::{char::is_combining_mark, UnicodeNormalization};

use crate::{
    data_models::books_model::{
        BookListQuery, BookOrder, BookSummary, LibrarySeries, SeriesBook, SeriesListQuery,
        SeriesOrder, SeriesSummary,
    },
    database_related_scripts::{db_metadata, db_reading_progress},
    db::Database,
    error_types::AppErrors,
    models::{BookMetadata, BookSeriesMetadata, WithId},
};

/// The most entries a page holds.
// Many screens of covers in one answer, while a page of series with long descriptions stays under
// a megabyte.
const MAX_PAGE: u32 = 500;

/// A library's series as `GET /libraries/{id}/series` lists them — each with its number of books,
/// how many of them the user finished, its score and its initial — in the order and the page
/// `query` asks for; 400 `invalid_request` for a page it can't hold.
pub async fn series_of_library(
    db: Arc<Database>,
    user_id: i64,
    library_id: i64,
    query: SeriesListQuery,
) -> Result<Vec<WithId<LibrarySeries>>, AppErrors> {
    let page = Page::new(query.limit, query.offset)?;
    let order = query.sort;
    let (mut series, newest_books) = db
        .read(move |conn| {
            let series_ids =
                Database::get_series_entries_in_library_with_connection(conn, library_id)?;
            let series = Database::get_entries_batch_with_connection::<BookSeriesMetadata>(
                conn,
                &series_ids,
            )?;
            let book_counts =
                Database::count_books_per_series_in_library_with_connection(conn, library_id)?;
            let finished_counts =
                db_reading_progress::finished_per_series_in_library(conn, user_id, library_id)?;
            let scores = db_metadata::scores_in_library(conn, library_id)?;
            let newest_books = match order {
                SeriesOrder::Name => HashMap::new(),
                SeriesOrder::Added => {
                    Database::newest_book_per_series_in_library_with_connection(conn, library_id)?
                }
            };
            let series = series
                .into_iter()
                .map(|one| WithId {
                    id: one.id,
                    data: LibrarySeries {
                        initial: initial(&one.data.name),
                        finished_count: finished_counts.get(&one.id).copied().unwrap_or(0),
                        score: scores.get(&one.id).copied(),
                        series: SeriesSummary::new(
                            one.data,
                            book_counts.get(&one.id).copied().unwrap_or(0),
                        ),
                    },
                })
                .collect::<Vec<_>>();
            Ok((series, newest_books))
        })
        .await?;
    order_series(&mut series, order, &newest_books);
    Ok(page.cut(series))
}

/// A series' books as `GET /series/{id}/books` lists them — each with the user's progress in it —
/// in the order and the page `query` asks for; 400 `invalid_request` for a page it can't hold.
pub async fn books_of_series(
    db: Arc<Database>,
    user_id: i64,
    series_id: i64,
    query: BookListQuery,
) -> Result<Vec<WithId<SeriesBook>>, AppErrors> {
    let page = Page::new(query.limit, query.offset)?;
    let (books, progress) = db
        .read(move |conn| {
            let book_ids = Database::get_books_in_series_with_connection(conn, series_id)?;
            let books =
                Database::get_entries_batch_with_connection::<BookMetadata>(conn, &book_ids)?;
            let progress = db_reading_progress::of_series(conn, user_id, series_id)?;
            Ok((books, progress))
        })
        .await?;
    let mut books: Vec<_> = books
        .into_iter()
        .map(|book| WithId {
            id: book.id,
            data: SeriesBook {
                progress: progress.get(&book.id).copied().unwrap_or_default(),
                book: BookSummary::from(book.data),
            },
        })
        .collect();
    order_books(&mut books, query.sort);
    Ok(page.cut(books))
}

/// The part of a list a request asks for: from `offset` on, at most `limit` entries — every one
/// without a limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Page {
    offset: usize,
    limit: Option<usize>,
}

impl Page {
    /// The page `limit` and `offset` name; 400 `invalid_request` for a limit of 0 or over
    /// [`MAX_PAGE`].
    fn new(limit: Option<u32>, offset: Option<u32>) -> Result<Self, AppErrors> {
        if limit.is_some_and(|limit| !(1..=MAX_PAGE).contains(&limit)) {
            return Err(AppErrors::InvalidRequest);
        }
        Ok(Page {
            offset: offset.unwrap_or(0) as usize,
            limit: limit.map(|limit| limit as usize),
        })
    }

    /// The entries of `items` on this page, in their order.
    fn cut<T>(self, items: Vec<T>) -> Vec<T> {
        let from_offset = items.into_iter().skip(self.offset);
        match self.limit {
            Some(limit) => from_offset.take(limit).collect(),
            None => from_offset.collect(),
        }
    }
}

/// `text` as names and titles sort: lowercased, decomposed, its accents and other marks dropped —
/// "Über" sorts as "uber".
fn folded(text: &str) -> String {
    text.to_lowercase()
        .nfd()
        .filter(|character| !is_combining_mark(*character))
        .collect()
}

/// The letter the A–Z bar lists `name` under: `A` to `Z` by its folded first character, `#` for
/// anything else — a digit, a sign, another script.
fn initial(name: &str) -> char {
    initial_of_folded(&folded(name))
}

fn initial_of_folded(folded: &str) -> char {
    match folded.chars().next() {
        Some(letter @ 'a'..='z') => letter.to_ascii_uppercase(),
        _ => '#',
    }
}

/// How a name sorts: the names under `#` first, then by the folded name; `id` puts equal names in
/// one order.
fn name_order(name: &str, id: i64) -> (bool, String, i64) {
    let folded = folded(name);
    (initial_of_folded(&folded) != '#', folded, id)
}

/// Puts a library's series in `order`. `newest_books` holds each series' newest book id for
/// [`SeriesOrder::Added`], which puts the series without books last.
fn order_series(
    series: &mut [WithId<LibrarySeries>],
    order: SeriesOrder,
    newest_books: &HashMap<i64, i64>,
) {
    match order {
        SeriesOrder::Name => {
            series.sort_by_cached_key(|one| name_order(&one.data.series.name, one.id));
        }
        // Ids run in the order books were added: a book keeps its row through every change
        // (`folder_scanner.rs`), and AUTOINCREMENT never hands an id out twice.
        SeriesOrder::Added => {
            series.sort_by_key(|one| (Reverse(newest_books.get(&one.id).copied()), Reverse(one.id)))
        }
    }
}

/// Puts a series' books, which come in reading order, in `order`.
fn order_books(books: &mut [WithId<SeriesBook>], order: BookOrder) {
    match order {
        BookOrder::ReadingOrder => {}
        // A stable sort, so the books of one title stay in reading order.
        BookOrder::Title => books.sort_by_cached_key(|book| folded(&book.data.book.title)),
        BookOrder::Added => books.sort_by_key(|book| Reverse(book.id)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::ReadingProgress;

    fn listed(id: i64, name: &str) -> WithId<LibrarySeries> {
        WithId {
            id,
            data: LibrarySeries {
                series: SeriesSummary {
                    name: name.to_string(),
                    description: None,
                    start_release_year: None,
                    end_release_year: None,
                    book_count: 0,
                },
                finished_count: 0,
                score: None,
                initial: initial(name),
            },
        }
    }

    fn names(series: &[WithId<LibrarySeries>]) -> Vec<&str> {
        series
            .iter()
            .map(|one| one.data.series.name.as_str())
            .collect()
    }

    fn book(id: i64, title: &str) -> WithId<SeriesBook> {
        WithId {
            id,
            data: SeriesBook {
                book: BookSummary {
                    title: title.to_string(),
                    author: "Unknown Author".to_string(),
                    format: "cbz".to_string(),
                    tags: vec![],
                    description: None,
                    language: None,
                    page_count: None,
                    series: Some(1),
                    volume_number: None,
                    chapter_number: None,
                    page_number: None,
                    last_modified: None,
                    file_size: None,
                },
                progress: ReadingProgress::default(),
            },
        }
    }

    #[test]
    fn a_name_folds_its_case_and_its_accents_away() {
        assert_eq!(folded("Über Alles"), "uber alles");
        assert_eq!(folded("ÉLAN"), "elan");
        assert_eq!(folded("Ōkami"), "okami");
        // As older macOS disks store it: the "U" and its mark apart.
        assert_eq!(folded("U\u{308}ber"), "uber");
        assert_eq!(folded("İstanbul"), "istanbul");
        assert_eq!(folded("Straße"), "straße");
    }

    #[test]
    fn a_name_is_listed_under_its_folded_first_letter_or_else_under_hash() {
        for (name, letter) in [
            ("Berserk", 'B'),
            ("berserk", 'B'),
            ("Über Alles", 'U'),
            ("élan", 'E'),
            ("20th Century Boys", '#'),
            (".hack//Sign", '#'),
            ("ベルセルク", '#'),
            ("", '#'),
        ] {
            assert_eq!(initial(name), letter, "{name}");
        }
    }

    #[test]
    fn by_name_the_hash_names_come_first_and_an_accented_name_sorts_with_its_letter() {
        let mut series = vec![
            listed(1, "Zelda"),
            listed(2, "Über Alles"),
            listed(3, "apfel"),
            listed(4, "20th Century Boys"),
            listed(5, "Uber Alles"),
            listed(6, "ベルセルク"),
            listed(7, "Berserk"),
        ];

        order_series(&mut series, SeriesOrder::Name, &HashMap::new());

        assert_eq!(
            names(&series),
            [
                "20th Century Boys",
                "ベルセルク",
                "apfel",
                "Berserk",
                "Über Alles",
                "Uber Alles",
                "Zelda",
            ]
        );
    }

    #[test]
    fn recently_added_puts_the_newest_book_s_series_first_and_those_without_books_last() {
        let mut series = vec![
            listed(1, "a"),
            listed(2, "b"),
            listed(3, "c"),
            listed(4, "d"),
            listed(5, "e"),
        ];
        let newest_books = HashMap::from([(1, 10), (2, 30), (3, 20)]);

        order_series(&mut series, SeriesOrder::Added, &newest_books);

        assert_eq!(names(&series), ["b", "c", "a", "e", "d"]);
    }

    #[test]
    fn books_by_title_keep_reading_order_within_a_title_and_recently_added_puts_the_newest_first() {
        // In reading order, as the database reads them.
        let reading_order = || {
            vec![
                book(4, "Berserk"),
                book(2, "Ärger"),
                book(7, "berserk"),
                book(1, "Zelda"),
            ]
        };
        let ids =
            |books: &[WithId<SeriesBook>]| books.iter().map(|book| book.id).collect::<Vec<_>>();

        let mut books = reading_order();
        order_books(&mut books, BookOrder::ReadingOrder);
        assert_eq!(ids(&books), [4, 2, 7, 1]);

        let mut books = reading_order();
        order_books(&mut books, BookOrder::Title);
        assert_eq!(ids(&books), [2, 4, 7, 1]);

        let mut books = reading_order();
        order_books(&mut books, BookOrder::Added);
        assert_eq!(ids(&books), [7, 4, 2, 1]);
    }

    #[test]
    fn a_page_holds_at_most_its_limit_from_its_offset_on() {
        let cut = |limit, offset| {
            Page::new(limit, offset)
                .unwrap()
                .cut(vec!['a', 'b', 'c', 'd'])
        };

        assert_eq!(cut(None, None), ['a', 'b', 'c', 'd']);
        assert_eq!(cut(Some(2), None), ['a', 'b']);
        assert_eq!(cut(Some(2), Some(1)), ['b', 'c']);
        assert_eq!(cut(Some(2), Some(3)), ['d']);
        assert_eq!(cut(None, Some(2)), ['c', 'd']);
        assert_eq!(cut(Some(MAX_PAGE), None), ['a', 'b', 'c', 'd']);
        assert!(cut(Some(2), Some(9)).is_empty());
    }

    #[test]
    fn a_page_of_nothing_or_of_more_than_max_page_is_refused() {
        for limit in [0, MAX_PAGE + 1, u32::MAX] {
            assert!(
                matches!(Page::new(Some(limit), None), Err(AppErrors::InvalidRequest)),
                "{limit}"
            );
        }
    }
}
