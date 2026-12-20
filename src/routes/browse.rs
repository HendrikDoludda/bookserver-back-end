//! What the browse lists show — a library's series, a series' books — filtered, ordered and cut to
//! the page a request asks for; the tags and authors a library's series can be filtered by; what is
//! known about one series or one book; the book that follows a book in its series; and the book
//! of a series a user is on.

use std::{
    cmp::Ordering,
    collections::{HashMap, HashSet},
    sync::Arc,
};

use rusqlite::Connection;
use unicode_normalization::{char::is_combining_mark, UnicodeNormalization};

use crate::{
    book_models::{AuthorAndTags, BookMetadata, BookSeriesMetadata, UNKNOWN_AUTHOR},
    data_models::books_model::{
        file_name, BookDetails, BookListQuery, BookOrder, BookSummary, FoundSeries, LibrarySeries,
        SeriesBook, SeriesDetails, SeriesListQuery, SeriesOrder, SeriesSummary, SortDirection,
    },
    database_related_scripts::{
        db_metadata, db_plan_to_read, db_reading_progress, db_series_scores,
    },
    db::Database,
    error_types::{AppErrors, DatabaseError},
    models::WithId,
    routes::{reading_modes, series_scores},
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
        direction,
        finished,
        tag,
        author,
        limit,
        offset,
    } = query;
    let page = Page::new(limit, offset)?;
    let (tag, author) = (given(tag), given(author));
    let by_books = tag.is_some() || author.is_some();
    let (series, sort_values, books) = db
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
            let sort_values = match sort {
                SeriesOrder::Added => SortValues {
                    newest_books: Database::newest_book_per_series_in_library_with_connection(
                        conn, library_id,
                    )?,
                    ..SortValues::default()
                },
                SeriesOrder::MyScore => SortValues {
                    my_scores: db_series_scores::of_user(conn, user_id)?,
                    ..SortValues::default()
                },
                SeriesOrder::Modified => SortValues {
                    newest_modified:
                        Database::newest_modified_per_series_in_library_with_connection(
                            conn, library_id,
                        )?,
                    ..SortValues::default()
                },
                SeriesOrder::Name | SeriesOrder::Year | SeriesOrder::Books | SeriesOrder::Score => {
                    SortValues::default()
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
            Ok((series, sort_values, books))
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
    let direction = direction.unwrap_or(sort.start_direction());
    order_series(&mut series, sort, direction, &sort_values);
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
        direction,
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
    order_books(
        &mut books,
        sort,
        direction.unwrap_or(sort.start_direction()),
    );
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

/// The book of the series `user_id` is on, as `GET /series/{id}/books` lists it with their
/// progress ([`book_on`]); none for a series without books, 404 `not_found` for one that doesn't
/// exist.
pub async fn current_book(
    db: Arc<Database>,
    user_id: i64,
    series_id: i64,
) -> Result<Option<WithId<SeriesBook>>, AppErrors> {
    let last_read = Arc::clone(&db)
        .read(move |conn| {
            Database::get_entry_with_connection::<BookSeriesMetadata>(conn, series_id)?;
            Ok(db_reading_progress::last_read_in_series(
                conn, user_id, series_id,
            )?)
        })
        .await?;
    // The whole list, so "after" means after in the order the series' list shows.
    let books = books_of_series(db, user_id, series_id, BookListQuery::default()).await?;
    Ok(book_on(books, last_read))
}

/// Of a series' `books` in list order, the one the user is on: the book they read last while
/// unfinished, else the first unfinished one after it — from the start when they read none in
/// the series — else the first.
fn book_on(books: Vec<WithId<SeriesBook>>, last_read: Option<i64>) -> Option<WithId<SeriesBook>> {
    let unfinished = |book: &WithId<SeriesBook>| !book.data.progress.finished;
    let on = match last_read.and_then(|last| books.iter().position(|book| book.id == last)) {
        Some(at) if unfinished(&books[at]) => Some(at),
        Some(at) => books
            .iter()
            .skip(at + 1)
            .position(unfinished)
            .map(|after| at + 1 + after),
        None => books.iter().position(unfinished),
    };
    books.into_iter().nth(on.unwrap_or(0))
}

/// A series as `GET /series/{id}` answers it — its summary, how many of its books the user
/// finished, its match's provider and score, the user's own score and every user's averaged, its
/// books' authors and tags, each once in the order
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
            scores: series_scores::scores_of(conn, user_id, series_id)?,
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

/// A sort key read in `direction`: [`SortDirection::Desc`] puts the largest first.
#[derive(PartialEq, Eq)]
struct Directed<K> {
    key: K,
    direction: SortDirection,
}

impl<K: Ord> Ord for Directed<K> {
    fn cmp(&self, other: &Self) -> Ordering {
        match self.direction {
            SortDirection::Asc => self.key.cmp(&other.key),
            SortDirection::Desc => other.key.cmp(&self.key),
        }
    }
}

impl<K: Ord> PartialOrd for Directed<K> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// What a library's series are ordered by beyond their own fields, each by series id and read
/// only for the order that needs it.
#[derive(Default)]
struct SortValues {
    /// Each series' newest book id, for [`SeriesOrder::Added`].
    newest_books: HashMap<i64, i64>,
    /// The calling user's own score for each series they scored, for [`SeriesOrder::MyScore`].
    my_scores: HashMap<i64, i64>,
    /// When each series' most recently changed book file was modified, for
    /// [`SeriesOrder::Modified`].
    newest_modified: HashMap<i64, i64>,
}

/// Puts a library's series in `order`, running `direction`'s way, with `values` for the orders
/// that need them. The series without what the order goes by — a book, a year, a score, a file's
/// time — come last either way.
fn order_series(
    series: &mut [WithId<LibrarySeries>],
    order: SeriesOrder,
    direction: SortDirection,
    values: &SortValues,
) {
    let SortValues {
        newest_books,
        my_scores,
        newest_modified,
    } = values;
    match order {
        SeriesOrder::Name => series.sort_by_cached_key(|one| Directed {
            key: name_order(&one.data.name, one.id),
            direction,
        }),
        // Ids run in the order books were added: a book keeps its row through every change
        // (`folder_scanner.rs`), and AUTOINCREMENT never hands an id out twice.
        SeriesOrder::Added => series.sort_by_key(|one| {
            let newest = newest_books.get(&one.id).copied();
            (
                newest.is_none(),
                Directed {
                    key: (newest, one.id),
                    direction,
                },
            )
        }),
        SeriesOrder::Year => by_value(series, direction, |one| one.data.start_release_year),
        SeriesOrder::Books => by_value(series, direction, |one| Some(one.data.book_count)),
        SeriesOrder::Score => by_value(series, direction, |one| one.data.score),
        SeriesOrder::MyScore => by_value(series, direction, |one| my_scores.get(&one.id).copied()),
        SeriesOrder::Modified => by_value(series, direction, |one| {
            newest_modified.get(&one.id).copied()
        }),
    }
}

/// Puts `series` in the order of their `value`, running `direction`'s way: the ones without a
/// value last either way, equal ones by name.
fn by_value(
    series: &mut [WithId<LibrarySeries>],
    direction: SortDirection,
    value: impl Fn(&WithId<LibrarySeries>) -> Option<i64>,
) {
    series.sort_by_cached_key(|one| {
        let value = value(one);
        (
            value.is_none(),
            Directed {
                key: value,
                direction,
            },
            name_order(&one.data.name, one.id),
        )
    });
}

/// Puts a series' books, which come in reading order, in `order`, running `direction`'s way.
fn order_books(books: &mut [WithId<SeriesBook>], order: BookOrder, direction: SortDirection) {
    match order {
        BookOrder::ReadingOrder => {
            if direction == SortDirection::Desc {
                books.reverse();
            }
        }
        // A stable sort, so the books of one title stay in reading order either way.
        BookOrder::Title => books.sort_by_cached_key(|book| Directed {
            key: folded(&book.data.book.title),
            direction,
        }),
        BookOrder::Added => books.sort_by_key(|book| Directed {
            key: book.id,
            direction,
        }),
        // Stable as well, so the books of one time stay in reading order either way.
        BookOrder::Modified => books.sort_by_key(|book| {
            let modified = book.data.book.last_modified;
            (
                modified.is_none(),
                Directed {
                    key: modified,
                    direction,
                },
            )
        }),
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
    use crate::book_models::ReadingProgress;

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
                    narrator: None,
                    format: "cbz".to_string(),
                    tags: vec![],
                    has_description: false,
                    language: None,
                    page_count: None,
                    word_count: None,
                    duration_ms: None,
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

        order_series(
            &mut series,
            SeriesOrder::Name,
            SortDirection::Asc,
            &SortValues::default(),
        );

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
        let values = SortValues {
            newest_books: HashMap::from([(1, 10), (2, 30), (3, 20)]),
            ..SortValues::default()
        };

        order_series(
            &mut series,
            SeriesOrder::Added,
            SortDirection::Desc,
            &values,
        );
        assert_eq!(names(&series), ["b", "c", "a", "e", "d"]);

        order_series(&mut series, SeriesOrder::Added, SortDirection::Asc, &values);
        assert_eq!(names(&series), ["a", "c", "b", "d", "e"]);
    }

    #[test]
    fn by_name_backwards_runs_z_to_a_with_the_hash_names_last() {
        let mut series = vec![
            listed(1, "Zelda"),
            listed(2, "20th Century Boys"),
            listed(3, "apfel"),
            listed(4, "Über Alles"),
        ];

        order_series(
            &mut series,
            SeriesOrder::Name,
            SortDirection::Desc,
            &SortValues::default(),
        );

        assert_eq!(
            names(&series),
            ["Zelda", "Über Alles", "apfel", "20th Century Boys"]
        );
    }

    /// Series named `a` to `f`: `with` gives each its value, by name.
    fn valued(with: impl Fn(&str, &mut LibrarySeries)) -> Vec<WithId<LibrarySeries>> {
        ["f", "e", "d", "c", "b", "a"]
            .into_iter()
            .enumerate()
            .map(|(index, name)| {
                let mut one = listed(index as i64 + 1, name);
                with(name, &mut one.data);
                one
            })
            .collect()
    }

    fn ordered(
        mut series: Vec<WithId<LibrarySeries>>,
        order: SeriesOrder,
        direction: SortDirection,
    ) -> Vec<String> {
        order_series(&mut series, order, direction, &SortValues::default());
        series.into_iter().map(|one| one.data.name).collect()
    }

    #[test]
    fn by_year_either_way_the_series_without_one_last_and_one_year_s_by_name() {
        let series = || {
            valued(|name, one| {
                one.start_release_year = match name {
                    "a" | "d" => Some(2001),
                    "b" => Some(1989),
                    "e" => Some(2015),
                    _ => None,
                };
                // Years of the last release don't count.
                one.end_release_year = Some(2030);
            })
        };

        assert_eq!(
            ordered(series(), SeriesOrder::Year, SortDirection::Desc),
            ["e", "a", "d", "b", "c", "f"]
        );
        assert_eq!(
            ordered(series(), SeriesOrder::Year, SortDirection::Asc),
            ["b", "a", "d", "e", "c", "f"]
        );
    }

    #[test]
    fn by_number_of_books_either_way_and_equal_numbers_by_name() {
        let series = || {
            valued(|name, one| {
                one.book_count = match name {
                    "a" => 3,
                    "b" | "e" => 12,
                    "c" => 1,
                    _ => 0,
                };
                // Read books don't count.
                one.finished_count = 1;
            })
        };

        assert_eq!(
            ordered(series(), SeriesOrder::Books, SortDirection::Desc),
            ["b", "e", "a", "c", "d", "f"]
        );
        assert_eq!(
            ordered(series(), SeriesOrder::Books, SortDirection::Asc),
            ["d", "f", "c", "a", "b", "e"]
        );
    }

    #[test]
    fn by_score_either_way_the_series_without_one_last_and_equal_scores_by_name() {
        let series = || {
            valued(|name, one| {
                one.score = match name {
                    "a" => Some(0),
                    "c" | "f" => Some(86),
                    "d" => Some(100),
                    _ => None,
                };
            })
        };

        assert_eq!(
            ordered(series(), SeriesOrder::Score, SortDirection::Desc),
            ["d", "c", "f", "a", "b", "e"]
        );
        assert_eq!(
            ordered(series(), SeriesOrder::Score, SortDirection::Asc),
            ["a", "c", "f", "d", "b", "e"]
        );
    }

    #[test]
    fn by_your_score_either_way_the_series_you_did_not_score_last_and_equal_scores_by_name() {
        // `valued` numbers `f` to `a` from 1 to 6.
        let values = SortValues {
            my_scores: HashMap::from([(6, 1), (4, 7), (1, 7), (3, 10)]),
            ..SortValues::default()
        };
        let ordered = |direction| {
            let mut series = valued(|_, one| {
                // The provider's score doesn't count.
                one.score = Some(50);
            });
            order_series(&mut series, SeriesOrder::MyScore, direction, &values);
            series
                .into_iter()
                .map(|one| one.data.name)
                .collect::<Vec<_>>()
        };

        assert_eq!(ordered(SortDirection::Desc), ["d", "c", "f", "a", "b", "e"]);
        assert_eq!(ordered(SortDirection::Asc), ["a", "c", "f", "d", "b", "e"]);
    }

    #[test]
    fn each_order_starts_the_way_a_person_expects() {
        for (order, direction) in [
            (SeriesOrder::Name, SortDirection::Asc),
            (SeriesOrder::Added, SortDirection::Desc),
            (SeriesOrder::Year, SortDirection::Desc),
            (SeriesOrder::Books, SortDirection::Desc),
            (SeriesOrder::Score, SortDirection::Desc),
            (SeriesOrder::MyScore, SortDirection::Desc),
        ] {
            assert_eq!(order.start_direction(), direction, "{order:?}");
        }
        for (order, direction) in [
            (BookOrder::ReadingOrder, SortDirection::Asc),
            (BookOrder::Title, SortDirection::Asc),
            (BookOrder::Added, SortDirection::Desc),
        ] {
            assert_eq!(order.start_direction(), direction, "{order:?}");
        }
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

        let ordered = |order, direction| {
            let mut books = reading_order();
            order_books(&mut books, order, direction);
            ids(&books)
        };

        assert_eq!(
            ordered(BookOrder::ReadingOrder, SortDirection::Asc),
            [4, 2, 7, 1]
        );
        assert_eq!(ordered(BookOrder::Title, SortDirection::Asc), [2, 4, 7, 1]);
        assert_eq!(ordered(BookOrder::Added, SortDirection::Desc), [7, 4, 2, 1]);
    }

    #[test]
    fn books_backwards_from_the_last_in_reading_order_z_to_a_by_title_or_the_oldest_first() {
        let reading_order = || {
            vec![
                book(4, "Berserk"),
                book(2, "Ärger"),
                book(7, "berserk"),
                book(1, "Zelda"),
            ]
        };
        let ordered = |order| {
            let mut books = reading_order();
            order_books(&mut books, order, SortDirection::Desc);
            books.iter().map(|book| book.id).collect::<Vec<_>>()
        };

        assert_eq!(ordered(BookOrder::ReadingOrder), [1, 7, 2, 4]);
        // One title's books stay in reading order.
        assert_eq!(ordered(BookOrder::Title), [1, 4, 7, 2]);

        let mut books = reading_order();
        order_books(&mut books, BookOrder::Added, SortDirection::Asc);
        assert_eq!(
            books.iter().map(|book| book.id).collect::<Vec<_>>(),
            [1, 2, 4, 7]
        );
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
    fn the_book_you_are_on_is_the_last_read_unfinished_else_the_next_unfinished_else_the_first() {
        // Books 1 to 4 in list order, the ids in `finished` finished.
        let on = |finished: &[i64], last_read: Option<i64>| {
            let books = (1..=4)
                .map(|id| {
                    let mut one = book(id, &format!("v{id}"));
                    one.data.progress.finished = finished.contains(&id);
                    one
                })
                .collect();
            book_on(books, last_read).map(|book| book.id)
        };

        assert_eq!(on(&[], None), Some(1), "never read");
        assert_eq!(on(&[1], Some(2)), Some(2), "in the middle of one");
        assert_eq!(on(&[1, 2], Some(2)), Some(3), "just finished one");
        assert_eq!(
            on(&[1, 2, 3], Some(2)),
            Some(4),
            "past those marked by hand"
        );
        assert_eq!(on(&[1, 2], None), Some(3), "marked by hand alone");
        assert_eq!(on(&[1, 2, 3, 4], Some(4)), Some(1), "all finished");
        assert_eq!(
            on(&[2, 3, 4], Some(2)),
            Some(1),
            "nothing unfinished after it"
        );
        assert_eq!(
            on(&[], Some(99)),
            Some(1),
            "read last in a book now elsewhere"
        );
        assert_eq!(book_on(vec![], Some(1)).map(|book| book.id), None);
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
