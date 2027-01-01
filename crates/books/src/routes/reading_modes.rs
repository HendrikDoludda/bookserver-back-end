//! Which mode a user reads a book in, and storing their choice for a series or a library.

use std::sync::Arc;

use rusqlite::Connection;

use crate::{
    book_errors::ReadingModeError,
    book_models::{BookFormat, BookMetadata, BookSeriesMetadata, ReadingMode},
    database_related_scripts::db_reading_modes::{self, SeriesLibrary},
};
use bookserver_core::{
    db::Database,
    error_types::{AppErrors, DatabaseError},
    models::{LibraryMetadata, LibraryType},
};

/// The mode `user_id` opens `book` in: their choice for its series, else their choice for one of
/// its series' libraries ([`library_mode`]), else the direction its file states, else right to
/// left in a manga library, else its reader's own way — scrolling for a PDF, left to right for the
/// rest.
pub fn mode_for(
    conn: &Connection,
    user_id: i64,
    book: &BookMetadata,
) -> Result<ReadingMode, DatabaseError> {
    let libraries = match book.series {
        Some(series_id) => {
            if let Some(chosen) = db_reading_modes::find(conn, user_id, series_id)? {
                return Ok(chosen);
            }
            db_reading_modes::libraries_of_series(conn, user_id, series_id)?
        }
        None => Vec::new(),
    };
    let in_manga_library = libraries
        .iter()
        .any(|library| library.library_type == LibraryType::Manga);
    Ok(library_mode(&libraries)
        .or(book.reading_direction.map(ReadingMode::from))
        .or(in_manga_library.then_some(ReadingMode::Rtl))
        .unwrap_or(match book.format {
            BookFormat::Pdf => ReadingMode::Continuous,
            BookFormat::Epub
            | BookFormat::Cbz
            | BookFormat::ImageComic
            | BookFormat::Audio
            | BookFormat::AudioFolder
            | BookFormat::None => ReadingMode::Ltr,
        }))
}

/// Of the user's modes for a series' `libraries`, given the oldest first, the one for the library
/// first by type — manga, comics, magazines, books, documents, others — and of two of one type,
/// the older.
fn library_mode(libraries: &[SeriesLibrary]) -> Option<ReadingMode> {
    libraries
        .iter()
        .filter_map(|library| Some((library.library_type, library.mode?)))
        .min_by_key(|(library_type, _)| type_rank(*library_type))
        .map(|(_, mode)| mode)
}

/// Where a library of `library_type` comes in [`library_mode`]'s order.
fn type_rank(library_type: LibraryType) -> u8 {
    match library_type {
        LibraryType::Manga => 0,
        LibraryType::Comics => 1,
        LibraryType::Magazines => 2,
        LibraryType::Books => 3,
        LibraryType::Audiobooks => 4,
        LibraryType::Documents => 5,
        LibraryType::Others => 6,
        LibraryType::Music => 7,
        LibraryType::Photos => 8,
        LibraryType::Reports => 9,
        LibraryType::Movies => 10,
        LibraryType::Shows => 11,
    }
}

/// Stores the mode `name` names as the user's choice for the series, and answers it: 400
/// `invalid_reading_mode` for a mode that doesn't exist, 404 `not_found` for a series that
/// doesn't.
pub async fn set_mode(
    db: Arc<Database>,
    user_id: i64,
    series_id: i64,
    name: &str,
) -> Result<ReadingMode, AppErrors> {
    let mode = ReadingMode::from_name(name).ok_or(ReadingModeError::InvalidReadingMode)?;
    db.transact(move |conn| {
        // The foreign key would refuse the row as well, but as a 500.
        Database::get_entry_with_connection::<BookSeriesMetadata>(conn, series_id)?;
        db_reading_modes::save(conn, user_id, series_id, mode)?;
        Ok(mode)
    })
    .await
}

/// Stores the mode `name` names as the user's choice for the library's series, and answers it: 400
/// `invalid_reading_mode` for a mode that doesn't exist, 404 `not_found` for a library that
/// doesn't.
pub async fn set_library_mode(
    db: Arc<Database>,
    user_id: i64,
    library_id: i64,
    name: &str,
) -> Result<ReadingMode, AppErrors> {
    let mode = ReadingMode::from_name(name).ok_or(ReadingModeError::InvalidReadingMode)?;
    db.transact(move |conn| {
        Database::get_entry_with_connection::<LibraryMetadata>(conn, library_id)?;
        db_reading_modes::save_for_library(conn, user_id, library_id, mode)?;
        Ok(mode)
    })
    .await
}

/// Takes the user's choice off the library, if they made one; 404 `not_found` for a library that
/// doesn't exist.
pub async fn clear_library_mode(
    db: Arc<Database>,
    user_id: i64,
    library_id: i64,
) -> Result<(), AppErrors> {
    db.transact(move |conn| {
        Database::get_entry_with_connection::<LibraryMetadata>(conn, library_id)?;
        db_reading_modes::remove_for_library(conn, user_id, library_id)?;
        Ok(())
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::book_models::{BookLanguage, HandEdited, ReadingDirection};
    use bookserver_core::test_support::{
        insert_user, memory_connection, module_error, TempDatabase,
    };

    fn insert_series(conn: &Connection, name: &str) -> i64 {
        conn.execute("INSERT INTO series (name) VALUES (?1)", [name])
            .unwrap();
        conn.last_insert_rowid()
    }

    /// A book of `format` in `series`, its file stating `direction`.
    fn book(
        format: BookFormat,
        series: Option<i64>,
        direction: Option<ReadingDirection>,
    ) -> BookMetadata {
        BookMetadata {
            title: "Berserk".to_string(),
            display_title: None,
            author: "Kentaro Miura".to_string(),
            cover_image: None,
            format,
            tags: vec![],
            description: None,
            file_path: "/books/Berserk v01".to_string(),
            language: BookLanguage::Japanese,
            page_count: None,
            word_count: None,
            duration_ms: None,
            narrator: None,
            series,
            volume_number: Some(1),
            chapter_number: None,
            page_number: None,
            file_hash: None,
            last_modified: None,
            file_size: None,
            reading_direction: direction,
            directory_id: None,
            fingerprint: None,
            details_version: 0,
            hand_edited: HandEdited::default(),
        }
    }

    #[test]
    fn without_a_choice_or_a_direction_a_pdf_scrolls_and_the_rest_go_left_to_right() {
        let conn = memory_connection();
        let alice = insert_user(&conn, "alice");
        let series = insert_series(&conn, "berserk");
        for (format, expected) in [
            (BookFormat::Pdf, ReadingMode::Continuous),
            (BookFormat::Cbz, ReadingMode::Ltr),
            (BookFormat::ImageComic, ReadingMode::Ltr),
            (BookFormat::Epub, ReadingMode::Ltr),
            (BookFormat::Audio, ReadingMode::Ltr),
            (BookFormat::AudioFolder, ReadingMode::Ltr),
            (BookFormat::None, ReadingMode::Ltr),
        ] {
            let mode = mode_for(&conn, alice, &book(format.clone(), Some(series), None));
            assert_eq!(mode.unwrap(), expected, "{format:?}");
        }
    }

    #[test]
    fn the_direction_the_file_states_beats_the_format() {
        let conn = memory_connection();
        let alice = insert_user(&conn, "alice");
        let series = insert_series(&conn, "berserk");

        for (direction, expected) in [
            (ReadingDirection::Rtl, ReadingMode::Rtl),
            (ReadingDirection::Ltr, ReadingMode::Ltr),
        ] {
            let book = book(BookFormat::Cbz, Some(series), Some(direction));
            assert_eq!(mode_for(&conn, alice, &book).unwrap(), expected);
        }
    }

    #[test]
    fn the_users_choice_for_the_series_beats_the_file_and_holds_only_for_them() {
        let conn = memory_connection();
        let alice = insert_user(&conn, "alice");
        let bob = insert_user(&conn, "bob");
        let series = insert_series(&conn, "berserk");
        let manga = book(BookFormat::Cbz, Some(series), Some(ReadingDirection::Rtl));
        let scan = book(BookFormat::Pdf, Some(series), None);

        db_reading_modes::save(&conn, alice, series, ReadingMode::Continuous).unwrap();

        assert_eq!(
            mode_for(&conn, alice, &manga).unwrap(),
            ReadingMode::Continuous
        );
        assert_eq!(
            mode_for(&conn, alice, &scan).unwrap(),
            ReadingMode::Continuous,
            "every book of the series"
        );
        assert_eq!(mode_for(&conn, bob, &manga).unwrap(), ReadingMode::Rtl);
        assert_eq!(
            mode_for(&conn, bob, &scan).unwrap(),
            ReadingMode::Continuous
        );
    }

    #[test]
    fn a_book_without_a_series_follows_its_file_and_format() {
        let conn = memory_connection();
        let alice = insert_user(&conn, "alice");

        let lone = book(BookFormat::Cbz, None, Some(ReadingDirection::Rtl));
        assert_eq!(mode_for(&conn, alice, &lone).unwrap(), ReadingMode::Rtl);
        let lone = book(BookFormat::Pdf, None, None);
        assert_eq!(
            mode_for(&conn, alice, &lone).unwrap(),
            ReadingMode::Continuous
        );
    }

    /// A library of `library_type`, named after it.
    fn insert_library(conn: &Connection, library_type: &str) -> i64 {
        conn.execute(
            "INSERT INTO library (library_name, library_type) VALUES (?1, ?1)",
            [library_type],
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
    fn a_series_in_a_manga_library_reads_right_to_left_unless_its_file_says_otherwise() {
        let conn = memory_connection();
        let alice = insert_user(&conn, "alice");
        let series = insert_series(&conn, "berserk");
        link(&conn, insert_library(&conn, "books"), series);
        link(&conn, insert_library(&conn, "manga"), series);

        for (format, direction, expected) in [
            (BookFormat::Cbz, None, ReadingMode::Rtl),
            (BookFormat::Pdf, None, ReadingMode::Rtl),
            (
                BookFormat::Cbz,
                Some(ReadingDirection::Ltr),
                ReadingMode::Ltr,
            ),
        ] {
            let book = book(format.clone(), Some(series), direction);
            assert_eq!(
                mode_for(&conn, alice, &book).unwrap(),
                expected,
                "{format:?} {direction:?}"
            );
        }
    }

    #[test]
    fn a_series_in_no_manga_library_keeps_its_formats_way() {
        let conn = memory_connection();
        let alice = insert_user(&conn, "alice");
        let series = insert_series(&conn, "berserk");
        link(&conn, insert_library(&conn, "comics"), series);

        let comic = book(BookFormat::Cbz, Some(series), None);
        assert_eq!(mode_for(&conn, alice, &comic).unwrap(), ReadingMode::Ltr);
        let scan = book(BookFormat::Pdf, Some(series), None);
        assert_eq!(
            mode_for(&conn, alice, &scan).unwrap(),
            ReadingMode::Continuous
        );
    }

    #[test]
    fn the_users_mode_for_a_library_beats_the_file_and_their_mode_for_the_series_beats_that() {
        let conn = memory_connection();
        let alice = insert_user(&conn, "alice");
        let bob = insert_user(&conn, "bob");
        let series = insert_series(&conn, "berserk");
        let manga = insert_library(&conn, "manga");
        link(&conn, manga, series);
        let rtl_file = book(BookFormat::Cbz, Some(series), Some(ReadingDirection::Rtl));
        db_reading_modes::save_for_library(&conn, alice, manga, ReadingMode::Continuous).unwrap();

        assert_eq!(
            mode_for(&conn, alice, &rtl_file).unwrap(),
            ReadingMode::Continuous,
            "the library's beats the file's"
        );
        assert_eq!(
            mode_for(&conn, bob, &rtl_file).unwrap(),
            ReadingMode::Rtl,
            "alice's alone"
        );

        db_reading_modes::save(&conn, alice, series, ReadingMode::Ltr).unwrap();
        assert_eq!(
            mode_for(&conn, alice, &rtl_file).unwrap(),
            ReadingMode::Ltr,
            "the series' own beats the library's"
        );
    }

    #[test]
    fn of_several_libraries_with_a_mode_the_first_by_type_wins_then_the_oldest() {
        let conn = memory_connection();
        let alice = insert_user(&conn, "alice");
        let series = insert_series(&conn, "berserk");
        let older_comics = insert_library(&conn, "comics");
        let books = insert_library(&conn, "books");
        let manga = insert_library(&conn, "manga");
        let newer_comics = insert_library(&conn, "comics");
        for library in [newer_comics, manga, books, older_comics] {
            link(&conn, library, series);
        }
        let scan = book(BookFormat::Pdf, Some(series), None);
        db_reading_modes::save_for_library(&conn, alice, books, ReadingMode::Ltr).unwrap();
        db_reading_modes::save_for_library(&conn, alice, newer_comics, ReadingMode::Rtl).unwrap();
        db_reading_modes::save_for_library(&conn, alice, older_comics, ReadingMode::Continuous)
            .unwrap();

        assert_eq!(
            mode_for(&conn, alice, &scan).unwrap(),
            ReadingMode::Continuous,
            "comics before books, and of two comics libraries the older"
        );

        db_reading_modes::save_for_library(&conn, alice, manga, ReadingMode::Ltr).unwrap();
        assert_eq!(
            mode_for(&conn, alice, &scan).unwrap(),
            ReadingMode::Ltr,
            "manga before comics"
        );
    }

    #[test]
    fn a_library_of_a_type_earlier_in_the_order_wins_however_young_it_is() {
        let order = [
            LibraryType::Manga,
            LibraryType::Comics,
            LibraryType::Magazines,
            LibraryType::Books,
            LibraryType::Audiobooks,
            LibraryType::Documents,
            LibraryType::Others,
        ];
        for pair in order.windows(2) {
            let libraries = [
                SeriesLibrary {
                    library_type: pair[1],
                    mode: Some(ReadingMode::Ltr),
                },
                SeriesLibrary {
                    library_type: pair[0],
                    mode: Some(ReadingMode::Rtl),
                },
            ];
            assert_eq!(
                library_mode(&libraries),
                Some(ReadingMode::Rtl),
                "{:?} before {:?}",
                pair[0],
                pair[1]
            );
        }
        let without_mode = SeriesLibrary {
            library_type: LibraryType::Manga,
            mode: None,
        };
        assert_eq!(library_mode(&[without_mode]), None);
    }

    fn add(temp: &TempDatabase) -> (i64, i64) {
        temp.db
            .setup_new_transaction(|conn| {
                Ok((insert_user(conn, "alice"), insert_series(conn, "berserk")))
            })
            .unwrap()
    }

    /// Alice and a manga library.
    fn add_library(temp: &TempDatabase) -> (i64, i64) {
        temp.db
            .setup_new_transaction(|conn| {
                Ok((insert_user(conn, "alice"), insert_library(conn, "manga")))
            })
            .unwrap()
    }

    fn stored_for_library(
        temp: &TempDatabase,
        user_id: i64,
        library_id: i64,
    ) -> Option<ReadingMode> {
        temp.db
            .setup_new_transaction(|conn| {
                Ok(db_reading_modes::library_modes(conn, user_id)?
                    .get(&library_id)
                    .copied())
            })
            .unwrap()
    }

    #[tokio::test]
    async fn a_library_mode_is_stored_answered_and_cleared() {
        let temp = TempDatabase::open();
        let (alice, library) = add_library(&temp);

        let answer = set_library_mode(Arc::clone(&temp.db), alice, library, "continuous").await;
        assert_eq!(answer.unwrap(), ReadingMode::Continuous);
        assert_eq!(
            stored_for_library(&temp, alice, library),
            Some(ReadingMode::Continuous)
        );

        for _ in 0..2 {
            clear_library_mode(Arc::clone(&temp.db), alice, library)
                .await
                .unwrap();
            assert_eq!(stored_for_library(&temp, alice, library), None);
        }
    }

    #[tokio::test]
    async fn a_library_mode_that_does_not_exist_or_a_library_that_does_not_is_refused() {
        let temp = TempDatabase::open();
        let (alice, library) = add_library(&temp);

        let answer = set_library_mode(Arc::clone(&temp.db), alice, library, "sideways").await;
        assert!(
            matches!(
                module_error::<ReadingModeError>(&answer),
                Some(ReadingModeError::InvalidReadingMode)
            ),
            "{answer:?}"
        );
        for answer in [
            set_library_mode(Arc::clone(&temp.db), alice, library + 1, "rtl")
                .await
                .map(|_| ()),
            clear_library_mode(Arc::clone(&temp.db), alice, library + 1).await,
        ] {
            assert!(
                matches!(
                    answer,
                    Err(AppErrors::Database(DatabaseError::EntryNotFound))
                ),
                "{answer:?}"
            );
        }
        assert_eq!(stored_for_library(&temp, alice, library), None);
    }

    fn stored(temp: &TempDatabase, user_id: i64, series_id: i64) -> Option<ReadingMode> {
        temp.db
            .setup_new_transaction(|conn| Ok(db_reading_modes::find(conn, user_id, series_id)?))
            .unwrap()
    }

    #[tokio::test]
    async fn a_mode_is_stored_and_answered_and_a_later_one_replaces_it() {
        let temp = TempDatabase::open();
        let (alice, series) = add(&temp);

        let answer = set_mode(Arc::clone(&temp.db), alice, series, "rtl").await;
        assert_eq!(answer.unwrap(), ReadingMode::Rtl);
        assert_eq!(stored(&temp, alice, series), Some(ReadingMode::Rtl));

        set_mode(Arc::clone(&temp.db), alice, series, "continuous")
            .await
            .unwrap();
        assert_eq!(stored(&temp, alice, series), Some(ReadingMode::Continuous));
    }

    #[tokio::test]
    async fn a_mode_that_does_not_exist_is_refused_and_stores_nothing() {
        let temp = TempDatabase::open();
        let (alice, series) = add(&temp);

        for name in ["sideways", "RTL", " rtl", ""] {
            let answer = set_mode(Arc::clone(&temp.db), alice, series, name).await;
            assert!(
                matches!(
                    module_error::<ReadingModeError>(&answer),
                    Some(ReadingModeError::InvalidReadingMode)
                ),
                "{name:?}: {answer:?}"
            );
        }
        assert_eq!(stored(&temp, alice, series), None);
    }

    #[tokio::test]
    async fn a_series_that_does_not_exist_is_not_found() {
        let temp = TempDatabase::open();
        let (alice, series) = add(&temp);

        let answer = set_mode(Arc::clone(&temp.db), alice, series + 1, "ltr").await;

        assert!(
            matches!(
                answer,
                Err(AppErrors::Database(DatabaseError::EntryNotFound))
            ),
            "{answer:?}"
        );
    }
}
