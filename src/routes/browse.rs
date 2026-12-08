//! What the browse lists show — a library's series, a series' books — filtered, ordered and cut to
//! the page a request asks for; the tags and authors a library's series can be filtered by; what is
//! known about one series or one book; and the book that follows a book in its series.

use std::{
    cmp::Reverse,
    collections::{HashMap, HashSet},
    sync::Arc,
};

use rusqlite::Connection;
use unicode_normalization::{char::is_combining_mark, UnicodeNormalization};

use crate::{
    data_models::books_model::{
        file_name, BookDetails, BookListQuery, BookOrder, BookSummary, FoundSeries, LibrarySeries,
        SeriesBook, SeriesDetails, SeriesListQuery, SeriesOrder, SeriesSummary,
    },
    database_related_scripts::{db_metadata, db_plan_to_read, db_reading_progress},
    db::Database,
    error_types::{AppErrors, DatabaseError},
    models::{AuthorAndTags, BookMetadata, BookSeriesMetadata, WithId, UNKNOWN_AUTHOR},
    routes::reading_modes,
};

/// The book `book_id` as `GET /books/{id}` answers it to `user_id`: its summary, its file's name,
/// its description and the fields set by hand, the mode the user opens it in and their progress.
pub fn book_details(
    conn: &Connection,
    user_id: i64,
    book_id: i64,
) -> Result<BookDetails, AppErrors> {
    let book = Database::get_entry_with_connection::<BookMetadata>(conn, book_id)?;
    let reading_mode = reading_modes::mode_for(conn, user_id, &book)?;
    let progress = db_reading_progress::find(conn, user_id, book_id)?.unwrap_or_default();
    Ok(BookDetails {
        file_name: file_name(&book.file_path),
        description: book.description.clone(),
        hand_edited: book.hand_edited.clone(),
        book: BookSummary::from(book),
        reading_mode,
        progress,
    })
}

/// The most entries a page holds.
// Many screens of covers in one answer, while a page of series with long descriptions stays under
// a megabyte.
const MAX_PAGE: u32 = 500;

/// A library's series as `GET /libraries/{id}/series` lists them — each with its number of books,
/// how many of them the user finished, its score, its initial and whether the user plans to read
/// it — with the filters, in the order and the page `query` asks for; 400 `invalid_request` for a
/// page it can't hold.
pub async fn series_of_library(
    db: Arc<Database>,
    user_id: i64,
    library_id: i64,
    query: SeriesListQuery,
) -> Result<Vec<WithId<LibrarySeries>>, AppErrors> {
    let SeriesListQuery {
        sort,
        finished,
        tag,
        author,
        limit,
        offset,
    } = query;
    let page = Page::new(limit, offset)?;
    let (tag, author) = (given(tag), given(author));
    let by_books = tag.is_some() || author.is_some();
    let (series, newest_books, books) = db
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
            let planned = db_plan_to_read::planned(conn, user_id)?;
            let newest_books = match sort {
                SeriesOrder::Name => HashMap::new(),
                SeriesOrder::Added => {
                    Database::newest_book_per_series_in_library_with_connection(conn, library_id)?
                }
            };
            let books = if by_books {
                Database::authors_and_tags_in_library_with_connection(conn, library_id)?
            } else {
                Vec::new()
            };
            let series = series
                .into_iter()
                .map(|one| WithId {
                    id: one.id,
                    data: library_series(
                        one.data,
                        one.id,
                        &book_counts,
                        &finished_counts,
                        &scores,
                        &planned,
                    ),
                })
                .collect::<Vec<_>>();
            Ok((series, newest_books, books))
        })
        .await?;
    let tagged = tag.map(|tag| {
        series_with(&books, |book| {
            book.tags.iter().any(|one| same_text(one, &tag))
        })
    });
    let by_author = author.map(|author| {
        series_with(&books, |book| {
            author_names(&book.author).any(|name| same_text(name, &author))
        })
    });
    let mut series: Vec<_> = series
        .into_iter()
        .filter(|one| {
            finished.is_none_or(|finished| is_finished(&one.data) == finished)
                && tagged.as_ref().is_none_or(|ids| ids.contains(&one.id))
                && by_author.as_ref().is_none_or(|ids| ids.contains(&one.id))
        })
        .collect();
    order_series(&mut series, sort, &newest_books);
    Ok(page.cut(series))
}

/// The series `series_id` as a library's series list sends it: its number of books, how many of
/// them the user finished and its score taken from those maps, each by series id, and whether it
/// is among the ones the user `planned`.
pub(crate) fn library_series(
    series: BookSeriesMetadata,
    series_id: i64,
    book_counts: &HashMap<i64, i64>,
    finished_counts: &HashMap<i64, i64>,
    scores: &HashMap<i64, i64>,
    planned: &HashSet<i64>,
) -> LibrarySeries {
    LibrarySeries {
        initial: initial(&series.name),
        name: series.name,
        start_release_year: series.start_release_year,
        end_release_year: series.end_release_year,
        book_count: book_counts.get(&series_id).copied().unwrap_or(0),
        finished_count: finished_counts.get(&series_id).copied().unwrap_or(0),
        score: scores.get(&series_id).copied(),
        planned: planned.contains(&series_id),
    }
}

/// `series`, in their order, as a search finds them and the plan to read lists them: each as a
/// library's series list sends it to `user_id`, counting its books in every library, with the
/// libraries it is in.
pub(crate) fn found_series(
    conn: &Connection,
    user_id: i64,
    series: Vec<WithId<BookSeriesMetadata>>,
) -> Result<Vec<WithId<FoundSeries>>, DatabaseError> {
    let book_counts = Database::count_books_per_series_with_connection(conn)?;
    let finished_counts = db_reading_progress::finished_per_series(conn, user_id)?;
    let scores = db_metadata::scores(conn)?;
    let planned = db_plan_to_read::planned(conn, user_id)?;
    let mut libraries = Database::libraries_per_series_with_connection(conn)?;
    Ok(series
        .into_iter()
        .map(|one| WithId {
            id: one.id,
            data: FoundSeries {
                library_ids: libraries.remove(&one.id).unwrap_or_default(),
                series: library_series(
                    one.data,
                    one.id,
                    &book_counts,
                    &finished_counts,
                    &scores,
                    &planned,
                ),
            },
        })
        .collect())
}

/// A series' books as `GET /series/{id}/books` lists them — each with the user's progress in it —
/// with the filter, in the order and the page `query` asks for; 400 `invalid_request` for a page it
/// can't hold.
pub async fn books_of_series(
    db: Arc<Database>,
    user_id: i64,
    series_id: i64,
    query: BookListQuery,
) -> Result<Vec<WithId<SeriesBook>>, AppErrors> {
    let BookListQuery {
        sort,
        finished,
        limit,
        offset,
    } = query;
    let page = Page::new(limit, offset)?;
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
        .filter(|book| finished.is_none_or(|finished| book.data.progress.finished == finished))
        .collect();
    order_books(&mut books, sort);
    Ok(page.cut(books))
}

/// The book after `book_id` in its series' reading order, as `GET /series/{id}/books` lists it to
/// `user_id`; none for a series' last book and for a book in no series, 404 `not_found` for one
/// that doesn't exist.
pub async fn next_book(
    db: Arc<Database>,
    user_id: i64,
    book_id: i64,
) -> Result<Option<WithId<SeriesBook>>, AppErrors> {
    let series = Arc::clone(&db)
        .read(move |conn| {
            Ok(Database::get_entry_with_connection::<BookMetadata>(conn, book_id)?.series)
        })
        .await?;
    let Some(series_id) = series else {
        return Ok(None);
    };
    // The whole list for one entry, so the next book is always the one the series' list shows
    // after it.
    let books = books_of_series(db, user_id, series_id, BookListQuery::default()).await?;
    Ok(books
        .into_iter()
        .skip_while(|book| book.id != book_id)
        .nth(1))
}

/// A series as `GET /series/{id}` answers it — its summary, how many of its books the user
/// finished, its match's provider and score, its books' authors and tags, each once in the order
/// the books in reading order first name them, whether it is sensitive by its own flag or by a
/// library's, whether the user plans to read it, and its initial and folded name as a library's
/// series list files and sorts it; 404 `not_found` for one that doesn't exist.
pub async fn series_details(
    db: Arc<Database>,
    user_id: i64,
    series_id: i64,
) -> Result<SeriesDetails, AppErrors> {
    db.read(move |conn| {
        let series = Database::get_entry_with_connection::<BookSeriesMetadata>(conn, series_id)?;
        let book_ids = Database::get_books_in_series_with_connection(conn, series_id)?;
        let books = Database::get_entries_batch_with_connection::<BookMetadata>(conn, &book_ids)?;
        let progress = db_reading_progress::of_series(conn, user_id, series_id)?;
        let (metadata_provider, score) = db_metadata::match_of(conn, series_id)?;
        let folded_name = folded(&series.name);
        Ok(SeriesDetails {
            initial: initial_of_folded(&folded_name),
            folded_name,
            finished_count: progress.values().filter(|one| one.finished).count() as i64,
            metadata_provider,
            score,
            authors: first_of_each(
                books
                    .iter()
                    .flat_map(|book| author_names(&book.data.author))
                    .map(String::from),
            ),
            tags: first_of_each(books.iter().flat_map(|book| book.data.tags.iter().cloned())),
            hand_edited: series.hand_edited.clone(),
            is_sensitive: series.is_sensitive,
            library_sensitive: Database::series_in_sensitive_library_with_connection(
                conn, series_id,
            )?,
            planned: db_plan_to_read::is_planned(conn, user_id, series_id)?,
            series: SeriesSummary::new(series, books.len() as i64),
        })
    })
    .await
}

/// The tags of a library's books, each once whatever its case, in folded order.
pub async fn tags_of_library(db: Arc<Database>, library_id: i64) -> Result<Vec<String>, AppErrors> {
    let books = authors_and_tags(db, library_id).await?;
    Ok(distinct(books.into_iter().flat_map(|book| book.tags)))
}

/// The authors of a library's books — one name each, never `Unknown Author` — each once whatever
/// its case, in folded order.
pub async fn authors_of_library(
    db: Arc<Database>,
    library_id: i64,
) -> Result<Vec<String>, AppErrors> {
    let books = authors_and_tags(db, library_id).await?;
    Ok(distinct(
        books
            .iter()
            .flat_map(|book| author_names(&book.author))
            .map(String::from),
    ))
}

async fn authors_and_tags(
    db: Arc<Database>,
    library_id: i64,
) -> Result<Vec<AuthorAndTags>, AppErrors> {
    db.read(move |conn| {
        Ok(Database::authors_and_tags_in_library_with_connection(
            conn, library_id,
        )?)
    })
    .await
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
pub(crate) fn folded(text: &str) -> String {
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
pub(crate) fn name_order(name: &str, id: i64) -> (bool, String, i64) {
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
            series.sort_by_cached_key(|one| name_order(&one.data.name, one.id));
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

/// A filter's value, trimmed; `None` when it was left out or is empty.
fn given(value: Option<String>) -> Option<String> {
    value
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

/// Whether the user finished every book of a series that has any.
fn is_finished(series: &LibrarySeries) -> bool {
    series.book_count > 0 && series.finished_count >= series.book_count
}

/// The ids of the series with a book that `matches`.
fn series_with(books: &[AuthorAndTags], matches: impl Fn(&AuthorAndTags) -> bool) -> HashSet<i64> {
    books
        .iter()
        .filter(|book| matches(book))
        .map(|book| book.series_id)
        .collect()
}

/// The names a book's `author` holds, one each, without `Unknown Author`.
// The scan and a provider's merge both join several names with ", " (`authors.rs`, `merge.rs`).
fn author_names(author: &str) -> impl Iterator<Item = &str> {
    author
        .split(',')
        .map(str::trim)
        .filter(|name| !name.is_empty() && *name != UNKNOWN_AUTHOR)
}

/// Whether `a` and `b` are the same text whatever their case.
fn same_text(a: &str, b: &str) -> bool {
    a.chars()
        .flat_map(char::to_lowercase)
        .eq(b.chars().flat_map(char::to_lowercase))
}

/// `values` each once whatever its case, in folded order; of two spellings, the one that sorts
/// first stays.
fn distinct(values: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut sorted: Vec<(String, String)> = values
        .into_iter()
        .map(|value| (folded(&value), value))
        .collect();
    sorted.sort();
    first_of_each(sorted.into_iter().map(|(_, value)| value))
}

/// `values` each once whatever its case, in the order they come; of two spellings, the one that
/// comes first stays.
fn first_of_each(values: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut seen = HashSet::new();
    values
        .into_iter()
        .filter(|value| seen.insert(value.to_lowercase()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::ReadingProgress;

    fn listed(id: i64, name: &str) -> WithId<LibrarySeries> {
        WithId {
            id,
            data: LibrarySeries {
                name: name.to_string(),
                start_release_year: None,
                end_release_year: None,
                book_count: 0,
                finished_count: 0,
                score: None,
                initial: initial(name),
                planned: false,
            },
        }
    }

    fn names(series: &[WithId<LibrarySeries>]) -> Vec<&str> {
        series.iter().map(|one| one.data.name.as_str()).collect()
    }

    fn book(id: i64, title: &str) -> WithId<SeriesBook> {
        WithId {
            id,
            data: SeriesBook {
                book: BookSummary {
                    title: title.to_string(),
                    display_title: None,
                    author: "Unknown Author".to_string(),
                    format: "cbz".to_string(),
                    tags: vec![],
                    has_description: false,
                    language: None,
                    page_count: None,
                    word_count: None,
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

    #[test]
    fn a_filter_left_out_or_empty_is_no_filter_and_one_given_is_trimmed() {
        assert_eq!(given(None), None);
        assert_eq!(given(Some(String::new())), None);
        assert_eq!(given(Some("  ".to_string())), None);
        assert_eq!(
            given(Some(" Action ".to_string())).as_deref(),
            Some("Action")
        );
    }

    #[test]
    fn a_series_is_finished_once_the_user_finished_each_of_its_books() {
        let with = |book_count, finished_count| {
            let mut one = listed(1, "Berserk").data;
            one.book_count = book_count;
            one.finished_count = finished_count;
            is_finished(&one)
        };

        assert!(with(3, 3));
        assert!(!with(3, 2));
        assert!(!with(3, 0));
        assert!(!with(0, 0), "a series without books is never finished");
    }

    #[test]
    fn an_author_field_holds_each_name_between_its_commas_but_never_unknown_author() {
        let names = |author| author_names(author).collect::<Vec<_>>();

        assert_eq!(
            names("Naoki Urasawa, Takashi Nagasaki"),
            ["Naoki Urasawa", "Takashi Nagasaki"]
        );
        assert_eq!(names("Kentarou Miura"), ["Kentarou Miura"]);
        assert_eq!(names(" A ,, B "), ["A", "B"]);
        assert!(names("Unknown Author").is_empty());
        assert!(names("").is_empty());
    }

    #[test]
    fn the_same_text_differs_in_case_at_most() {
        assert!(same_text("Action", "action"));
        assert!(same_text("ÄRGER", "ärger"));
        assert!(!same_text("Action", "Action Comedy"));
        assert!(!same_text("Arger", "Ärger"), "case only, not accents");
    }

    #[test]
    fn distinct_values_come_once_whatever_their_case_in_folded_order() {
        let values = [
            "drama",
            "Action",
            "action",
            "Ästhetik",
            "Drama",
            "Dark Fantasy",
        ];

        assert_eq!(
            distinct(values.map(String::from)),
            ["Action", "Ästhetik", "Dark Fantasy", "Drama"]
        );
    }

    #[test]
    fn the_first_of_each_value_stays_in_the_order_they_come_whatever_their_case() {
        let values = ["Seinen", "Action", "seinen", "Drama", "ACTION"];

        assert_eq!(
            first_of_each(values.map(String::from)),
            ["Seinen", "Action", "Drama"]
        );
    }
}
