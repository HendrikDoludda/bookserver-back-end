//! What an admin changes about a book by hand — its display title, authors, description, tags and
//! numbers — each change marked so no scan or online match writes that field again, until the
//! admin empties it, which hands it back to them.

use std::sync::Arc;

use rusqlite::ToSql;

use crate::{
    book_errors::CatalogError,
    book_models::{BookDatabaseColumns, BookFormat, BookMetadata, HandField, UNKNOWN_AUTHOR},
    data_models::books_model::{BookChanges, BookDetails},
    db::Database,
    error_types::AppErrors,
    metadata::merge::stored_tags,
    routes::browse,
    scanner::{authors, descriptions, titles},
};

/// Tags enough for any book; a list past them is a paste gone wrong.
const MOST_TAGS: usize = 50;

/// Far longer than a tag gets.
const MAX_TAG_CHARS: usize = 100;

/// A book's changes, checked and tidied as they are stored: `None` leaves a field as it is,
/// `Some(None)` clears it.
#[derive(Debug, Default, PartialEq)]
struct Checked {
    display_title: Option<Option<String>>,
    /// The names joined by ", ", as `books.author` stores them.
    authors: Option<Option<String>>,
    description: Option<Option<String>>,
    /// Joined by ",", as `books.tags` stores them.
    tags: Option<Option<String>>,
    volume_number: Option<Option<i64>>,
    chapter_number: Option<Option<f64>>,
}

/// `changes` as they are stored: a text trimmed — a title on one line — a blank one, no authors,
/// `Unknown Author` and no tags counting as `null`. `InvalidBookDetails` for a value past its limit
/// or a number below 0, `InvalidRequest` for changes that name no field.
fn checked(changes: BookChanges) -> Result<Checked, AppErrors> {
    let BookChanges {
        display_title,
        authors,
        description,
        tags,
        volume_number,
        chapter_number,
    } = changes;
    if display_title.is_none()
        && authors.is_none()
        && description.is_none()
        && tags.is_none()
        && volume_number.is_none()
        && chapter_number.is_none()
    {
        return Err(AppErrors::InvalidRequest);
    }
    let invalid = || AppErrors::from(CatalogError::InvalidBookDetails);
    let within = |text: Option<String>, max_chars: usize| -> Result<Option<String>, AppErrors> {
        match text {
            Some(text) if text.chars().count() > max_chars => Err(invalid()),
            text => Ok(text),
        }
    };
    let title = |title: Option<String>| {
        let line = title.map(|title| title.split_whitespace().collect::<Vec<_>>().join(" "));
        within(
            line.filter(|line| !line.is_empty()),
            titles::MAX_TITLE_CHARS,
        )
    };
    let description_of = |text: Option<String>| {
        let text = text.map(|text| text.trim().to_string());
        within(
            text.filter(|text| !text.is_empty()),
            descriptions::MAX_DESCRIPTION_CHARS,
        )
    };
    let numbered = |number: Option<i64>| match number {
        Some(number) if number < 0 => Err(invalid()),
        number => Ok(number),
    };
    let chapter = |number: Option<f64>| match number {
        Some(number) if number < 0.0 => Err(invalid()),
        number => Ok(number),
    };
    Ok(Checked {
        display_title: display_title.map(title).transpose()?,
        authors: authors
            .map(|names| stored_authors(names.unwrap_or_default()))
            .transpose()?,
        description: description.map(description_of).transpose()?,
        tags: tags
            .map(|tags| checked_tags(tags.unwrap_or_default()))
            .transpose()?,
        volume_number: volume_number.map(numbered).transpose()?,
        chapter_number: chapter_number.map(chapter).transpose()?,
    })
}

/// `names` as `books.author` stores them: each tidied as the scan tidies a file's names — its
/// whitespace collapsed, a comma in it a space, since the stored names are joined by commas —
/// each once, `Unknown Author` and blanks left out; `None` when none is left.
fn stored_authors(names: Vec<String>) -> Result<Option<String>, AppErrors> {
    let mut kept: Vec<String> = Vec::new();
    for name in names {
        let name = name
            .replace(',', " ")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        if name.is_empty() || name.eq_ignore_ascii_case(UNKNOWN_AUTHOR) || kept.contains(&name) {
            continue;
        }
        if name.chars().count() > authors::MAX_NAME_CHARS {
            return Err(CatalogError::InvalidBookDetails.into());
        }
        kept.push(name);
    }
    if kept.len() > authors::MOST_AUTHORS {
        return Err(CatalogError::InvalidBookDetails.into());
    }
    Ok((!kept.is_empty()).then(|| kept.join(", ")))
}

/// `tags` as `books.tags` stores them (`stored_tags`); `None` when none is left.
fn checked_tags(tags: Vec<String>) -> Result<Option<String>, AppErrors> {
    let Some(stored) = stored_tags(&tags) else {
        return Ok(None);
    };
    let kept: Vec<&str> = stored.split(',').collect();
    if kept.len() > MOST_TAGS || kept.iter().any(|tag| tag.chars().count() > MAX_TAG_CHARS) {
        return Err(CatalogError::InvalidBookDetails.into());
    }
    Ok(Some(stored))
}

/// Whether the scan reads a title, authors and a description from a book of `format`.
fn states_details(format: &BookFormat) -> bool {
    matches!(
        format,
        BookFormat::Epub
            | BookFormat::Cbz
            | BookFormat::ImageComic
            | BookFormat::Audio
            | BookFormat::AudioFolder
    )
}

/// Applies an admin's changes to the book `book_id` and answers it as `GET /books/{id}` answers
/// `user_id`. A value sets its field and marks it set by hand; `null` — or a blank text, no
/// authors, `Unknown Author`, no tags — clears the field and its mark, the authors back to
/// `Unknown Author`. Clearing a display title, the authors or a description that a book's file can
/// state has the next scan read the file's details again, so they come back from it.
pub async fn change_book(
    db: Arc<Database>,
    user_id: i64,
    book_id: i64,
    changes: BookChanges,
) -> Result<BookDetails, AppErrors> {
    let changes = checked(changes)?;
    db.transact(move |conn| {
        // Read first: an unknown id answers 404 instead of quietly changing nothing.
        let book = Database::get_entry_with_connection::<BookMetadata>(conn, book_id)?;
        let unknown_author = UNKNOWN_AUTHOR.to_string();
        let no_tags = String::new();
        let unread = 0_i64;
        let mut marks = book.hand_edited;
        let mut columns = Vec::new();
        let mut values: Vec<&dyn ToSql> = Vec::new();
        if let Some(title) = &changes.display_title {
            columns.push(BookDatabaseColumns::DisplayTitle);
            values.push(title);
            marks.set(HandField::DisplayTitle, title.is_some());
        }
        if let Some(names) = &changes.authors {
            columns.push(BookDatabaseColumns::Author);
            values.push(names.as_ref().unwrap_or(&unknown_author));
            marks.set(HandField::Authors, names.is_some());
        }
        if let Some(description) = &changes.description {
            columns.push(BookDatabaseColumns::Description);
            values.push(description);
            marks.set(HandField::Description, description.is_some());
        }
        if let Some(tags) = &changes.tags {
            columns.push(BookDatabaseColumns::Tags);
            values.push(tags.as_ref().unwrap_or(&no_tags));
            marks.set(HandField::Tags, tags.is_some());
        }
        if let Some(volume) = &changes.volume_number {
            columns.push(BookDatabaseColumns::VolumeNumber);
            values.push(volume);
            marks.set(HandField::VolumeNumber, volume.is_some());
        }
        if let Some(chapter) = &changes.chapter_number {
            columns.push(BookDatabaseColumns::ChapterNumber);
            values.push(chapter);
            marks.set(HandField::ChapterNumber, chapter.is_some());
        }
        let handed_back = [
            &changes.display_title,
            &changes.authors,
            &changes.description,
        ]
        .into_iter()
        .any(|field| matches!(field, Some(None)));
        if handed_back && states_details(&book.format) {
            columns.push(BookDatabaseColumns::DetailsVersion);
            values.push(&unread);
        }
        let marks = marks.stored();
        columns.push(BookDatabaseColumns::HandEdited);
        values.push(&marks);
        Database::update_multiple_values_with_connection::<BookMetadata>(
            conn, &columns, &values, book_id,
        )?;
        browse::book_details(conn, user_id, book_id)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{module_error, TempDatabase};

    fn texts(list: &[&str]) -> Vec<String> {
        list.iter().map(|text| text.to_string()).collect()
    }

    fn rejected(changes: BookChanges) -> bool {
        matches!(
            module_error::<CatalogError>(&checked(changes)),
            Some(CatalogError::InvalidBookDetails)
        )
    }

    #[test]
    fn a_field_left_out_stays_a_value_sets_it_and_null_or_blank_clears_it() {
        let changes = BookChanges {
            description: Some(Some("  Twelve chapters.\n".to_string())),
            tags: Some(None),
            ..BookChanges::default()
        };
        assert_eq!(
            checked(changes).unwrap(),
            Checked {
                description: Some(Some("Twelve chapters.".to_string())),
                tags: Some(None),
                ..Checked::default()
            }
        );

        let blank = BookChanges {
            display_title: Some(Some(" \n ".to_string())),
            authors: Some(Some(texts(&[" ", "unknown author"]))),
            description: Some(Some("\t".to_string())),
            tags: Some(Some(texts(&[" , "]))),
            volume_number: Some(None),
            chapter_number: Some(None),
        };
        assert_eq!(
            checked(blank).unwrap(),
            Checked {
                display_title: Some(None),
                authors: Some(None),
                description: Some(None),
                tags: Some(None),
                volume_number: Some(None),
                chapter_number: Some(None),
            }
        );
        assert_eq!(
            checked(BookChanges {
                authors: Some(Some(vec![])),
                tags: Some(Some(vec![])),
                ..BookChanges::default()
            })
            .unwrap(),
            Checked {
                authors: Some(None),
                tags: Some(None),
                ..Checked::default()
            }
        );

        assert!(matches!(
            checked(BookChanges::default()),
            Err(AppErrors::InvalidRequest)
        ));
    }

    #[test]
    fn a_title_goes_on_one_line_and_holds_at_most_500_characters() {
        let title = |text: String| BookChanges {
            display_title: Some(Some(text)),
            ..BookChanges::default()
        };
        assert_eq!(
            checked(title(" The  Lantern\nKeepers ".to_string()))
                .unwrap()
                .display_title,
            Some(Some("The Lantern Keepers".to_string()))
        );
        let longest = "é".repeat(titles::MAX_TITLE_CHARS);
        assert_eq!(
            checked(title(longest.clone())).unwrap().display_title,
            Some(Some(longest)),
            "characters are counted, not bytes"
        );
        assert!(rejected(title("x".repeat(titles::MAX_TITLE_CHARS + 1))));
    }

    #[test]
    fn authors_are_tidied_as_the_scan_tidies_them_a_comma_becoming_a_space() {
        let authors = |names: &[&str]| {
            checked(BookChanges {
                authors: Some(Some(texts(names))),
                ..BookChanges::default()
            })
            .unwrap()
            .authors
        };
        assert_eq!(
            authors(&["Miura, Kentaro", " Kouji  Mori "]),
            Some(Some("Miura Kentaro, Kouji Mori".to_string())),
            "stored names are split at every comma"
        );
        assert_eq!(
            authors(&["Mike Mignola", "Mike  Mignola", "", "Unknown Author"]),
            Some(Some("Mike Mignola".to_string()))
        );
    }

    #[test]
    fn at_most_ten_authors_of_at_most_200_characters_are_taken() {
        let authors = |names: Vec<String>| BookChanges {
            authors: Some(Some(names)),
            ..BookChanges::default()
        };
        let ten: Vec<String> = (1..=10).map(|number| format!("Writer {number}")).collect();
        let mut ten_and_a_repeat = ten.clone();
        ten_and_a_repeat.push("Writer 1".to_string());
        assert_eq!(
            checked(authors(ten_and_a_repeat)).unwrap().authors,
            Some(Some(ten.join(", "))),
            "a name given twice counts once"
        );
        let mut eleven = ten.clone();
        eleven.push("Writer 11".to_string());
        assert!(rejected(authors(eleven)));

        let longest = "y".repeat(authors::MAX_NAME_CHARS);
        assert!(checked(authors(vec![longest])).is_ok());
        assert!(rejected(authors(vec![
            "x".repeat(authors::MAX_NAME_CHARS + 1)
        ])));
    }

    #[test]
    fn a_description_holds_at_most_10_000_characters() {
        let description = |text: String| BookChanges {
            description: Some(Some(text)),
            ..BookChanges::default()
        };
        let longest = format!(
            "First.\n\n{}",
            "x".repeat(descriptions::MAX_DESCRIPTION_CHARS - 8)
        );
        assert_eq!(
            checked(description(longest.clone())).unwrap().description,
            Some(Some(longest)),
            "its paragraphs stay"
        );
        assert!(rejected(description(
            "x".repeat(descriptions::MAX_DESCRIPTION_CHARS + 1)
        )));
    }

    #[test]
    fn tags_are_stored_as_a_merge_stores_them_at_most_50_of_100_characters() {
        let tags = |list: Vec<String>| BookChanges {
            tags: Some(Some(list)),
            ..BookChanges::default()
        };
        assert_eq!(
            checked(tags(texts(&[
                "Dark  Fantasy",
                "dark fantasy",
                "Action, Adventure"
            ])))
            .unwrap()
            .tags,
            Some(Some("Dark Fantasy,Action Adventure".to_string()))
        );
        let fifty: Vec<String> = (1..=MOST_TAGS)
            .map(|number| format!("tag {number}"))
            .collect();
        assert!(checked(tags(fifty.clone())).is_ok());
        let mut fifty_one = fifty;
        fifty_one.push("one more".to_string());
        assert!(rejected(tags(fifty_one)));
        assert!(checked(tags(vec!["t".repeat(MAX_TAG_CHARS)])).is_ok());
        assert!(rejected(tags(vec!["t".repeat(MAX_TAG_CHARS + 1)])));
    }

    #[test]
    fn volume_and_chapter_numbers_start_at_0() {
        let numbers = |volume, chapter| BookChanges {
            volume_number: Some(Some(volume)),
            chapter_number: Some(Some(chapter)),
            ..BookChanges::default()
        };
        assert_eq!(
            checked(numbers(0, 0.0)).unwrap(),
            Checked {
                volume_number: Some(Some(0)),
                chapter_number: Some(Some(0.0)),
                ..Checked::default()
            }
        );
        assert!(checked(numbers(4, 12.5)).is_ok());
        assert!(rejected(numbers(-1, 1.0)));
        assert!(rejected(numbers(1, -0.5)));
    }

    fn add_book(temp: &TempDatabase, format: &str, file_path: &str) -> i64 {
        temp.db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "INSERT INTO books (title, author, format, language, tags, file_path, \
                     details_version) VALUES ('Berserk', 'Kentaro Miura', ?1, 'ja', 'Seinen', \
                     ?2, 2)",
                    [format, file_path],
                )
                .unwrap();
                Ok(conn.last_insert_rowid())
            })
            .unwrap()
    }

    fn stored(temp: &TempDatabase, book_id: i64) -> BookMetadata {
        temp.db
            .setup_new_transaction(|conn| {
                Ok(Database::get_entry_with_connection::<BookMetadata>(
                    conn, book_id,
                )?)
            })
            .unwrap()
    }

    fn marked(fields: &[HandField]) -> crate::book_models::HandEdited {
        let mut marks = crate::book_models::HandEdited::default();
        for field in fields {
            marks.set(*field, true);
        }
        marks
    }

    #[tokio::test]
    async fn a_value_marks_its_field_and_a_later_change_keeps_the_fields_it_leaves_out() {
        let temp = TempDatabase::open();
        let book = add_book(&temp, "cbz", "/books/Berserk v01.cbz");

        let answer = change_book(
            temp.db.clone(),
            1,
            book,
            BookChanges {
                authors: Some(Some(texts(&["Kentaro Miura", "Kouji Mori"]))),
                volume_number: Some(Some(41)),
                ..BookChanges::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(answer.book.author, "Kentaro Miura, Kouji Mori");
        assert_eq!(answer.book.volume_number, Some(41));
        assert_eq!(
            answer.hand_edited,
            marked(&[HandField::Authors, HandField::VolumeNumber])
        );
        assert_eq!(answer.file_name.as_deref(), Some("Berserk v01.cbz"));

        let answer = change_book(
            temp.db.clone(),
            1,
            book,
            BookChanges {
                description: Some(Some("Guts and the Band of the Hawk.".to_string())),
                ..BookChanges::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(
            answer.description.as_deref(),
            Some("Guts and the Band of the Hawk.")
        );
        let book = stored(&temp, book);
        assert_eq!(book.author, "Kentaro Miura, Kouji Mori");
        assert_eq!(book.volume_number, Some(41));
        assert_eq!(book.tags, ["Seinen"], "left out, it stays");
        assert_eq!(
            book.hand_edited,
            marked(&[
                HandField::Authors,
                HandField::Description,
                HandField::VolumeNumber
            ])
        );
        assert_eq!(book.details_version, 2, "nothing was handed back");
    }

    #[tokio::test]
    async fn emptying_a_field_clears_it_and_its_mark_and_the_file_is_read_again() {
        let temp = TempDatabase::open();
        let book = add_book(&temp, "epub", "/books/Berserk v01.epub");
        let every_field = BookChanges {
            display_title: Some(Some("The Black Swordsman".to_string())),
            authors: Some(Some(texts(&["Kentaro Miura"]))),
            description: Some(Some("Guts.".to_string())),
            tags: Some(Some(texts(&["Dark Fantasy"]))),
            volume_number: Some(Some(1)),
            chapter_number: Some(Some(0.5)),
        };
        change_book(temp.db.clone(), 1, book, every_field)
            .await
            .unwrap();

        let emptied = BookChanges {
            display_title: Some(None),
            authors: Some(Some(texts(&["Unknown Author"]))),
            description: Some(Some("  ".to_string())),
            tags: Some(Some(vec![])),
            volume_number: Some(None),
            chapter_number: Some(None),
        };
        let answer = change_book(temp.db.clone(), 1, book, emptied)
            .await
            .unwrap();
        assert_eq!(
            answer.hand_edited,
            crate::book_models::HandEdited::default()
        );

        let book = stored(&temp, book);
        assert_eq!(book.display_title, None);
        assert_eq!(book.author, UNKNOWN_AUTHOR);
        assert_eq!(book.description, None);
        assert!(book.tags.is_empty());
        assert_eq!((book.volume_number, book.chapter_number), (None, None));
        assert_eq!(book.hand_edited.stored(), "");
        assert_eq!(
            book.details_version, 0,
            "the next scan reads the file's details again"
        );
    }

    #[tokio::test]
    async fn only_emptying_what_a_file_can_state_has_it_read_again() {
        let temp = TempDatabase::open();
        let epub = add_book(&temp, "epub", "/books/Berserk v01.epub");
        let numbers_and_tags = BookChanges {
            tags: Some(None),
            volume_number: Some(None),
            chapter_number: Some(None),
            ..BookChanges::default()
        };
        change_book(temp.db.clone(), 1, epub, numbers_and_tags)
            .await
            .unwrap();
        assert_eq!(
            stored(&temp, epub).details_version,
            2,
            "no file states them"
        );

        for (format, path, read_again) in [
            ("pdf", "/books/Berserk v02.pdf", false),
            ("cbz", "/books/Berserk v03.cbz", true),
            ("image_comic", "/books/Berserk v04", true),
            ("audio", "/books/Berserk v05.m4b", true),
            ("audio_folder", "/books/Berserk v06", true),
        ] {
            let emptied = [
                BookChanges {
                    display_title: Some(None),
                    ..BookChanges::default()
                },
                BookChanges {
                    authors: Some(None),
                    ..BookChanges::default()
                },
                BookChanges {
                    description: Some(None),
                    ..BookChanges::default()
                },
            ];
            for (copy, emptied) in emptied.into_iter().enumerate() {
                let book = add_book(&temp, format, &format!("{path} copy {copy}"));
                change_book(temp.db.clone(), 1, book, emptied)
                    .await
                    .unwrap();
                let expected = if read_again { 0 } else { 2 };
                assert_eq!(
                    stored(&temp, book).details_version,
                    expected,
                    "{format}, field {copy}"
                );
            }
        }
    }

    #[tokio::test]
    async fn a_scan_keeps_what_was_set_by_hand_and_reads_an_emptied_field_back_from_the_file() {
        use crate::{
            data_models::scan_model::ScanScope,
            models::Directory,
            scanner::{cover_image_retriever::Covers, folder_scanner, heartbeat::Heartbeat},
            test_support::{package_document, TempDir},
        };
        let temp = TempDatabase::open();
        let folder = TempDir::new();
        folder.write_epub(
            "Dune.epub",
            "content.opf",
            &package_document(
                "<dc:title>Dune</dc:title><dc:creator>Frank Herbert</dc:creator>\
                 <dc:description>Spice.</dc:description>",
                "",
            ),
            &[],
        );
        temp.db
            .insert(&Directory {
                path: folder.path().to_string_lossy().into_owned(),
                library_id: None,
                scanned: true,
                created_at: std::time::SystemTime::now(),
            })
            .unwrap();
        let covers = Covers::in_folder(temp.covers.path(), None).unwrap();
        // The scan blocks on the cover folder's naming, which only a blocking thread may.
        let scan = || {
            let (db, covers) = (Arc::clone(&temp.db), covers.clone());
            tokio::task::spawn_blocking(move || {
                folder_scanner::scan(
                    &db,
                    &covers,
                    &ScanScope::All,
                    &Heartbeat::default(),
                    &mut |_| {},
                )
                .unwrap()
            })
        };
        scan().await.unwrap();
        let book: i64 = temp
            .db
            .setup_new_transaction(|conn| {
                Ok(conn
                    .query_row("SELECT id FROM books", [], |row| row.get(0))
                    .unwrap())
            })
            .unwrap();

        let typed = BookChanges {
            display_title: Some(Some("Dune, Typed".to_string())),
            description: Some(Some("Typed by hand.".to_string())),
            authors: Some(None),
            ..BookChanges::default()
        };
        change_book(temp.db.clone(), 1, book, typed).await.unwrap();
        let report = scan().await.unwrap();

        assert_eq!(report.updated, 1, "the emptied authors were read again");
        let book = stored(&temp, book);
        assert_eq!(book.author, "Frank Herbert");
        assert_eq!(book.display_title.as_deref(), Some("Dune, Typed"));
        assert_eq!(book.description.as_deref(), Some("Typed by hand."));
        assert_eq!(
            book.hand_edited,
            marked(&[HandField::DisplayTitle, HandField::Description])
        );
    }

    #[tokio::test]
    async fn an_unknown_book_or_a_value_past_its_limit_changes_nothing() {
        let temp = TempDatabase::open();
        let book = add_book(&temp, "cbz", "/books/Berserk v01.cbz");
        let authors = || BookChanges {
            authors: Some(Some(texts(&["Kouji Mori"]))),
            ..BookChanges::default()
        };

        let unknown = change_book(temp.db.clone(), 1, book + 1, authors()).await;
        assert!(matches!(
            unknown,
            Err(AppErrors::Database(
                crate::error_types::DatabaseError::EntryNotFound
            ))
        ));

        let past_limit = BookChanges {
            volume_number: Some(Some(-1)),
            ..authors()
        };
        let refused = change_book(temp.db.clone(), 1, book, past_limit).await;
        assert!(matches!(
            module_error::<CatalogError>(&refused),
            Some(CatalogError::InvalidBookDetails)
        ));
        let book = stored(&temp, book);
        assert_eq!(book.author, "Kentaro Miura", "nothing of it is stored");
        assert_eq!(book.hand_edited.stored(), "");
    }
}
