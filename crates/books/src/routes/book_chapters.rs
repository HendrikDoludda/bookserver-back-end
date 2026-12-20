//! The chapters an admin adds to a book by hand — a name and the page it starts on — which every
//! user's contents list shows beside the book's own: listing a book's, and adding, changing and
//! removing one.

use std::sync::Arc;

use crate::{
    book_errors::CatalogError,
    book_models::{BookChapter, BookChapterDatabaseColumns, BookFormat, BookMetadata},
    data_models::books_model::{ChapterChanges, NewChapter},
};
use bookserver_core::{
    db::Database,
    error_types::{AppErrors, DatabaseError},
    models::{QuerySeparator, WithId},
    routes::libraries::checked_name,
};

/// Whether `book` has the page `page`: from 0, and below the book's `page_count` when it has one.
/// A flowing EPUB — an EPUB without one — and an audio book have no pages.
pub(crate) fn has_page(book: &BookMetadata, page: i64) -> bool {
    if book.format.is_audio() {
        return false;
    }
    match book.page_count {
        Some(count) => (0..i64::from(count)).contains(&page),
        None => !is_flowing(book) && page >= 0,
    }
}

/// Whether `book` is a flowing EPUB, whose places are blocks rather than pages.
pub(crate) fn is_flowing(book: &BookMetadata) -> bool {
    matches!(book.format, BookFormat::Epub) && book.page_count.is_none()
}

/// `page` as a chapter of `book` starts on it: one the book has ([`has_page`]).
fn checked_page(book: &BookMetadata, page: i64) -> Result<i64, CatalogError> {
    if has_page(book, page) {
        Ok(page)
    } else {
        Err(CatalogError::InvalidChapterPage)
    }
}

/// The chapters added to the book `book_id`, by page, those of one page in the order they were
/// added. 404 for an unknown book.
pub async fn chapters_of(
    db: Arc<Database>,
    book_id: i64,
) -> Result<Vec<WithId<BookChapter>>, AppErrors> {
    db.read(move |conn| {
        Database::get_entry_with_connection::<BookMetadata>(conn, book_id)?;
        let mut chapters =
            Database::search_for_multiple_rows_with_id_with_connection::<BookChapter>(
                conn,
                &[BookChapterDatabaseColumns::BookId],
                &[&book_id],
                QuerySeparator::And,
            )?;
        chapters.sort_by_key(|chapter| (chapter.data.page, chapter.id));
        Ok(chapters)
    })
    .await
}

/// Adds `new` to the book `book_id` and answers it. 400 `invalid_name` for a name not 1 to 200
/// characters once trimmed, `invalid_chapter_page` for a page the book doesn't have
/// ([`checked_page`]); 404 for an unknown book.
pub async fn add_chapter(
    db: Arc<Database>,
    book_id: i64,
    new: NewChapter,
) -> Result<WithId<BookChapter>, AppErrors> {
    let name = checked_name(&new.name)?;
    db.transact(move |conn| {
        let book = Database::get_entry_with_connection::<BookMetadata>(conn, book_id)?;
        let chapter = BookChapter {
            book_id,
            name,
            page: checked_page(&book, new.page)?,
        };
        let id = Database::insert_with_connection(conn, &chapter)?;
        Ok(WithId { id, data: chapter })
    })
    .await
}

/// Applies `changes` to the chapter `chapter_id` and answers it. 400 `invalid_request` for changes
/// that name neither field, else as [`add_chapter`] refuses them; 404 for an unknown chapter.
pub async fn change_chapter(
    db: Arc<Database>,
    chapter_id: i64,
    changes: ChapterChanges,
) -> Result<WithId<BookChapter>, AppErrors> {
    let ChapterChanges { name, page } = changes;
    if name.is_none() && page.is_none() {
        return Err(AppErrors::InvalidRequest);
    }
    let name = name.as_deref().map(checked_name).transpose()?;
    db.transact(move |conn| {
        let mut chapter = Database::get_entry_with_connection::<BookChapter>(conn, chapter_id)?;
        if let Some(page) = page {
            let book = Database::get_entry_with_connection::<BookMetadata>(conn, chapter.book_id)?;
            chapter.page = checked_page(&book, page)?;
        }
        if let Some(name) = name {
            chapter.name = name;
        }
        Database::update_multiple_values_with_connection::<BookChapter>(
            conn,
            &[
                BookChapterDatabaseColumns::Name,
                BookChapterDatabaseColumns::Page,
            ],
            &[&chapter.name, &chapter.page],
            chapter_id,
        )?;
        Ok(WithId {
            id: chapter_id,
            data: chapter,
        })
    })
    .await
}

/// Removes the chapter `chapter_id`. 404 for an unknown chapter.
pub async fn remove_chapter(db: Arc<Database>, chapter_id: i64) -> Result<(), AppErrors> {
    db.transact(move |conn| {
        let removed = Database::remove_entry_with_connection::<BookChapter>(conn, chapter_id)?;
        if removed == 0 {
            return Err(DatabaseError::EntryNotFound.into());
        }
        Ok(())
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use bookserver_core::{
        error_types::LibraryError,
        test_support::{module_error, TempDatabase},
    };

    /// A book of `format` with `page_count` pages, with plain SQL; answers its id.
    fn book(temp: &TempDatabase, format: &str, page_count: Option<i64>) -> i64 {
        temp.db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "INSERT INTO books (title, author, format, language, tags, file_path, \
                     page_count) VALUES ('Scan', 'Unknown Author', ?1, 'Unknown', '', \
                     '/books/' || (SELECT COUNT(*) FROM books), ?2)",
                    rusqlite::params![format, page_count],
                )
                .unwrap();
                Ok(conn.last_insert_rowid())
            })
            .unwrap()
    }

    fn stored(temp: &TempDatabase, book_id: i64) -> BookMetadata {
        temp.db.get_entry::<BookMetadata>(book_id).unwrap()
    }

    fn new(name: &str, page: i64) -> NewChapter {
        NewChapter {
            name: name.to_string(),
            page,
        }
    }

    fn refused_page(result: Result<impl std::fmt::Debug, AppErrors>) -> bool {
        matches!(
            module_error::<CatalogError>(&result),
            Some(CatalogError::InvalidChapterPage)
        )
    }

    fn not_found(result: Result<impl std::fmt::Debug, AppErrors>) -> bool {
        matches!(
            result,
            Err(AppErrors::Database(DatabaseError::EntryNotFound))
        )
    }

    #[test]
    fn a_chapter_starts_on_a_page_from_0_and_below_the_count_when_the_book_has_one() {
        let temp = TempDatabase::open();
        let pdf = stored(&temp, book(&temp, "pdf", Some(10)));
        let unmeasured_pdf = stored(&temp, book(&temp, "pdf", None));
        let fixed_layout = stored(&temp, book(&temp, "epub", Some(3)));
        let flowing = stored(&temp, book(&temp, "epub", None));
        let comic = stored(&temp, book(&temp, "cbz", Some(1)));
        let m4b = stored(&temp, book(&temp, "audio", None));
        let tracks = stored(&temp, book(&temp, "audio_folder", None));

        for (book, page, fits) in [
            (&pdf, 0, true),
            (&pdf, 9, true),
            (&pdf, 10, false),
            (&pdf, -1, false),
            (&unmeasured_pdf, 0, true),
            (&unmeasured_pdf, 10_000, true),
            (&unmeasured_pdf, -1, false),
            (&fixed_layout, 2, true),
            (&fixed_layout, 3, false),
            (&flowing, 0, false),
            (&comic, 0, true),
            (&comic, 1, false),
            (&m4b, 0, false),
            (&tracks, 0, false),
            (&tracks, 5, false),
        ] {
            assert_eq!(
                checked_page(book, page).is_ok(),
                fits,
                "{:?} of {:?} at {page}",
                book.format,
                book.page_count
            );
        }
    }

    #[tokio::test]
    async fn a_books_chapters_come_by_page_those_of_one_page_as_they_were_added() {
        let temp = TempDatabase::open();
        let scan = book(&temp, "pdf", Some(20));
        let other = book(&temp, "pdf", Some(20));
        for (book_id, name, page) in [
            (scan, "Epilogue", 18),
            (scan, "Prologue", 0),
            (other, "Elsewhere", 1),
            (scan, "Part One", 4),
            (scan, "Chapter 1", 4),
        ] {
            add_chapter(temp.db.clone(), book_id, new(name, page))
                .await
                .unwrap();
        }

        let chapters = chapters_of(temp.db.clone(), scan).await.unwrap();

        assert_eq!(
            chapters
                .iter()
                .map(|chapter| (chapter.data.name.as_str(), chapter.data.page))
                .collect::<Vec<_>>(),
            [
                ("Prologue", 0),
                ("Part One", 4),
                ("Chapter 1", 4),
                ("Epilogue", 18)
            ]
        );
        assert!(not_found(chapters_of(temp.db.clone(), other + 100).await));
        assert!(chapters_of(temp.db.clone(), book(&temp, "cbz", None))
            .await
            .unwrap()
            .is_empty());
    }

    #[tokio::test]
    async fn a_chapter_is_added_with_its_name_trimmed_and_answered_with_its_id() {
        let temp = TempDatabase::open();
        let scan = book(&temp, "pdf", Some(20));

        let added = add_chapter(temp.db.clone(), scan, new("  The Fall \n", 7))
            .await
            .unwrap();

        assert_eq!(
            added.data,
            BookChapter {
                book_id: scan,
                name: "The Fall".to_string(),
                page: 7,
            }
        );
        assert_eq!(
            temp.db.get_entry::<BookChapter>(added.id).unwrap(),
            added.data
        );
    }

    #[tokio::test]
    async fn a_chapter_is_refused_a_name_of_no_or_201_characters_a_page_outside_its_book_and_a_book_that_is_not_there(
    ) {
        let temp = TempDatabase::open();
        let scan = book(&temp, "pdf", Some(20));
        let flowing = book(&temp, "epub", None);
        let audio = book(&temp, "audio_folder", None);
        let invalid_name = |result: Result<WithId<BookChapter>, AppErrors>| {
            matches!(result, Err(AppErrors::Library(LibraryError::InvalidName)))
        };

        assert!(invalid_name(
            add_chapter(temp.db.clone(), scan, new(" \t", 0)).await
        ));
        assert!(invalid_name(
            add_chapter(temp.db.clone(), scan, new(&"a".repeat(201), 0)).await
        ));
        assert!(add_chapter(temp.db.clone(), scan, new(&"a".repeat(200), 0))
            .await
            .is_ok());
        assert!(refused_page(
            add_chapter(temp.db.clone(), scan, new("Past the end", 20)).await
        ));
        assert!(refused_page(
            add_chapter(temp.db.clone(), flowing, new("Flowing", 0)).await
        ));
        assert!(refused_page(
            add_chapter(temp.db.clone(), audio, new("Heard", 0)).await
        ));
        assert!(not_found(
            add_chapter(temp.db.clone(), audio + 1, new("Nowhere", 0)).await
        ));
        assert_eq!(chapters_of(temp.db.clone(), scan).await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn a_change_sets_the_name_the_page_or_both_and_leaves_the_rest() {
        let temp = TempDatabase::open();
        let scan = book(&temp, "pdf", Some(20));
        let chapter = add_chapter(temp.db.clone(), scan, new("Prologue", 0))
            .await
            .unwrap()
            .id;
        let change = |name: Option<&str>, page: Option<i64>| ChapterChanges {
            name: name.map(str::to_string),
            page,
        };

        let renamed = change_chapter(temp.db.clone(), chapter, change(Some(" Foreword "), None))
            .await
            .unwrap();
        assert_eq!(
            (renamed.data.name.as_str(), renamed.data.page),
            ("Foreword", 0)
        );

        let moved = change_chapter(temp.db.clone(), chapter, change(None, Some(19)))
            .await
            .unwrap();
        assert_eq!(
            (moved.data.name.as_str(), moved.data.page),
            ("Foreword", 19)
        );

        let both = change_chapter(temp.db.clone(), chapter, change(Some("Intro"), Some(1)))
            .await
            .unwrap();
        assert_eq!(both.id, chapter);
        assert_eq!(
            temp.db.get_entry::<BookChapter>(chapter).unwrap(),
            BookChapter {
                book_id: scan,
                name: "Intro".to_string(),
                page: 1,
            }
        );
    }

    #[tokio::test]
    async fn a_change_of_nothing_a_page_outside_the_book_or_a_chapter_not_there_is_refused_and_changes_nothing(
    ) {
        let temp = TempDatabase::open();
        let scan = book(&temp, "pdf", Some(20));
        let chapter = add_chapter(temp.db.clone(), scan, new("Prologue", 3))
            .await
            .unwrap()
            .id;

        assert!(matches!(
            change_chapter(temp.db.clone(), chapter, ChapterChanges::default()).await,
            Err(AppErrors::InvalidRequest)
        ));
        let past_the_end = ChapterChanges {
            name: Some("Renamed".to_string()),
            page: Some(20),
        };
        assert!(refused_page(
            change_chapter(temp.db.clone(), chapter, past_the_end).await
        ));
        let blank = ChapterChanges {
            name: Some("  ".to_string()),
            page: None,
        };
        assert!(matches!(
            change_chapter(temp.db.clone(), chapter, blank).await,
            Err(AppErrors::Library(LibraryError::InvalidName))
        ));
        let renamed = ChapterChanges {
            name: Some("Renamed".to_string()),
            page: None,
        };
        assert!(not_found(
            change_chapter(temp.db.clone(), chapter + 1, renamed).await
        ));

        assert_eq!(
            temp.db.get_entry::<BookChapter>(chapter).unwrap(),
            BookChapter {
                book_id: scan,
                name: "Prologue".to_string(),
                page: 3,
            }
        );
    }

    #[tokio::test]
    async fn a_removed_chapter_is_gone_and_removing_it_again_is_not_found() {
        let temp = TempDatabase::open();
        let scan = book(&temp, "pdf", Some(20));
        let kept = add_chapter(temp.db.clone(), scan, new("Kept", 1))
            .await
            .unwrap()
            .id;
        let removed = add_chapter(temp.db.clone(), scan, new("Removed", 2))
            .await
            .unwrap()
            .id;

        remove_chapter(temp.db.clone(), removed).await.unwrap();

        assert!(not_found(remove_chapter(temp.db.clone(), removed).await));
        assert_eq!(
            chapters_of(temp.db.clone(), scan)
                .await
                .unwrap()
                .iter()
                .map(|chapter| chapter.id)
                .collect::<Vec<_>>(),
            [kept]
        );
    }
}
