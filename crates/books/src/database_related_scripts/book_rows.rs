//! Books' models as the operation traits see them: each one's table and key, how a row reads and
//! how it is inserted, updated, searched and deleted.

use rusqlite::{params, types::Type, Connection, Row};
use serde_json::json;

use crate::{
    book_models::{
        BookChapter, BookChapterDatabaseColumns, BookDatabaseColumns, BookFormat, BookLanguage,
        BookLibraryDatabaseColumns, BookLibraryMetadata, BookMetadata, BookSeriesMetadata,
        Checkpoint, CheckpointDatabaseColumns, HandEdited, PdfAnnotation,
        PdfAnnotationDatabaseColumns, SeriesDatabaseColumns, SeriesLibraryConnection,
        SeriesMatchKey,
    },
    metadata::MetadataProvider,
};
use bookserver_core::{
    database_related_scripts::{
        db::{checked_unix_time, logged},
        db_delete::Delete,
        db_from_row::{read_optional_time, FromRow},
        db_search::Search,
        db_update::Update,
        extract::Extract,
        insert::Insert,
        table::{Keyed, Table},
    },
    error_types::DatabaseError,
};

// === Tables and keys =========================================================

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

impl Table for PdfAnnotation {
    const TABLE: &'static str = "pdf_annotations";
}

impl Keyed for PdfAnnotation {
    const KEY: &'static str = "id";
}

impl Table for BookSeriesMetadata {
    const TABLE: &'static str = "series";
}

impl Keyed for BookSeriesMetadata {
    const KEY: &'static str = "id";
}

impl Table for BookLibraryMetadata {
    const TABLE: &'static str = "library";
}

impl Keyed for BookLibraryMetadata {
    const KEY: &'static str = "id";
}

// === Rows read ===============================================================

/// The tags `books.tags` stores, joined by commas: each trimmed.
pub fn read_tags(stored: &str) -> Vec<String> {
    // `"".split(',')` yields one empty piece, so empty pieces are dropped: no tags reads back as
    // none.
    stored
        .split(',')
        .map(str::trim)
        .filter(|tag| !tag.is_empty())
        .map(String::from)
        .collect()
}

impl FromRow for BookMetadata {
    fn from_row(row: &Row) -> rusqlite::Result<Self> {
        let format: String = row.get("format")?;
        let language: String = row.get("language")?;

        let file_size: Option<u64> = row
            .get::<_, Option<i64>>("file_size")?
            .map(|size| size as u64);

        let time = read_optional_time(row, "last_modified")?;
        let tags = read_tags(&row.get::<_, String>("tags")?);

        Ok(Self {
            title: row.get("title")?,
            display_title: row.get("display_title")?,
            author: row.get("author")?,
            format: BookFormat::from_str(&format),
            language: BookLanguage::from_code(&language),
            cover_image: row.get("cover_image")?,
            description: row.get("description")?,
            tags,
            file_path: row.get("file_path")?,
            page_count: row.get("page_count")?,
            word_count: row.get("word_count")?,
            duration_ms: row.get("duration_ms")?,
            narrator: row.get("narrator")?,
            volume_number: row.get("volume_number")?,
            chapter_number: row.get("chapter_number")?,
            page_number: row.get("page_number")?,
            file_hash: row.get("file_hash")?,
            last_modified: time,
            file_size,
            series: row.get("series")?,
            reading_direction: row.get("reading_direction")?,
            directory_id: row.get("directory_id")?,
            fingerprint: row.get("fingerprint")?,
            details_version: row.get("details_version")?,
            hand_edited: HandEdited::read(&row.get::<_, String>("hand_edited")?),
        })
    }
}

impl FromRow for BookChapter {
    fn from_row(row: &Row) -> rusqlite::Result<Self> {
        Ok(Self {
            book_id: row.get("book_id")?,
            name: row.get("name")?,
            page: row.get("page")?,
        })
    }
}

impl FromRow for PdfAnnotation {
    fn from_row(row: &Row) -> rusqlite::Result<Self> {
        let rects: String = row.get("rects")?;
        Ok(Self {
            user_id: row.get("user_id")?,
            book_id: row.get("book_id")?,
            page: row.get("page")?,
            rects: serde_json::from_str(&rects).map_err(|error| {
                rusqlite::Error::FromSqlConversionFailure(0, Type::Text, Box::new(error))
            })?,
            comment: row.get("comment")?,
            created_at: row.get("created_at")?,
            updated_at: row.get("updated_at")?,
        })
    }
}

impl FromRow for Checkpoint {
    fn from_row(row: &Row) -> rusqlite::Result<Self> {
        Ok(Self {
            book_id: row.get("book_id")?,
            position: row.get("position")?,
            total: row.get("total")?,
            name: row.get("name")?,
            description: row.get("description")?,
            parent_id: row.get("parent_id")?,
        })
    }
}

impl FromRow for BookSeriesMetadata {
    fn from_row(row: &Row) -> rusqlite::Result<Self> {
        Ok(Self {
            name: row.get("name")?,
            match_key: row.get("match_key")?,
            description: row.get("description")?,
            cover_image: row.get("cover_image")?,
            start_release_year: row.get("start_release_year")?,
            end_release_year: row.get("end_release_year")?,
            is_sensitive: row.get("is_sensitive")?,
            hand_edited: HandEdited::read(&row.get::<_, String>("hand_edited")?),
        })
    }
}

impl FromRow for BookLibraryMetadata {
    fn from_row(row: &Row) -> rusqlite::Result<Self> {
        Ok(Self {
            cover_image: row.get("cover_image")?,
            adult_metadata: row.get("adult_metadata")?,
            metadata_provider: row
                .get::<_, Option<String>>("metadata_provider")?
                .and_then(|name| MetadataProvider::from_name(&name)),
        })
    }
}

// === Rows read by key ========================================================

impl Extract for BookMetadata {
    const COLUMNS: &'static str = "id, title, author, format, language, cover_image, \
        description, tags, file_path, page_count, volume_number, chapter_number, \
        page_number, file_hash, last_modified, file_size, series, reading_direction, \
        directory_id, fingerprint, display_title, word_count, details_version, hand_edited, \
        duration_ms, narrator";
}

impl Extract for BookChapter {
    const COLUMNS: &'static str = "id, book_id, name, page";
}

impl Extract for Checkpoint {
    const COLUMNS: &'static str = "id, book_id, position, total, name, description, parent_id";
}

impl Extract for PdfAnnotation {
    const COLUMNS: &'static str =
        "id, user_id, book_id, page, rects, comment, created_at, updated_at";
}

impl Extract for BookSeriesMetadata {
    const COLUMNS: &'static str = "id, name, match_key, description, cover_image, \
        start_release_year, end_release_year, is_sensitive, hand_edited";
}

impl Extract for BookLibraryMetadata {
    const COLUMNS: &'static str = "id, cover_image, adult_metadata, metadata_provider";
}

// === Inserts =================================================================

impl Insert for BookMetadata {
    fn insert(&self, conn: &Connection) -> Result<i64, DatabaseError> {
        let query = "INSERT INTO books (title, author, format, language, cover_image, \
            description, tags, file_path, page_count, volume_number, chapter_number, \
            page_number, file_hash, last_modified, file_size, series, reading_direction, \
            directory_id, fingerprint, display_title, word_count, details_version, hand_edited, \
            duration_ms, narrator) \
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, \
            ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25)";

        let params = params![
            self.title.clone(),
            self.author.clone(),
            self.format.as_str().to_string(),
            self.language.to_code(),
            self.cover_image.clone(),
            self.description.clone(),
            self.tags.join(","),
            self.file_path.clone(),
            self.page_count,
            self.volume_number,
            self.chapter_number,
            self.page_number,
            self.file_hash.clone(),
            self.last_modified.and_then(checked_unix_time),
            self.file_size.map(|size| size as i64),
            self.series,
            self.reading_direction,
            self.directory_id,
            self.fingerprint.clone(),
            self.display_title.clone(),
            self.word_count,
            self.details_version,
            self.hand_edited.stored(),
            self.duration_ms,
            self.narrator.clone()
        ];

        conn.execute(query, params).map_err(logged(
            "inserting into",
            "books",
            DatabaseError::InsertionFailure,
        ))?;
        let id = conn.last_insert_rowid();
        Ok(id)
    }
}

impl Insert for BookChapter {
    fn insert(&self, conn: &Connection) -> Result<i64, DatabaseError> {
        let query = "INSERT INTO book_chapters (book_id, name, page) VALUES (?1, ?2, ?3)";

        conn.execute(query, params![self.book_id, self.name, self.page])
            .map_err(logged(
                "inserting into",
                "book_chapters",
                DatabaseError::InsertionFailure,
            ))?;
        Ok(conn.last_insert_rowid())
    }
}

impl Insert for Checkpoint {
    fn insert(&self, conn: &Connection) -> Result<i64, DatabaseError> {
        let query = "INSERT INTO checkpoints (book_id, position, total, name, description, \
                     parent_id) VALUES (?1, ?2, ?3, ?4, ?5, ?6)";
        let params = params![
            self.book_id,
            self.position,
            self.total,
            self.name,
            self.description,
            self.parent_id
        ];
        conn.execute(query, params).map_err(logged(
            "inserting into",
            "checkpoints",
            DatabaseError::InsertionFailure,
        ))?;
        Ok(conn.last_insert_rowid())
    }
}

impl Insert for PdfAnnotation {
    fn insert(&self, conn: &Connection) -> Result<i64, DatabaseError> {
        let query = "INSERT INTO pdf_annotations (user_id, book_id, page, rects, comment, \
                     created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)";
        let params = params![
            self.user_id,
            self.book_id,
            self.page,
            json!(self.rects).to_string(),
            self.comment,
            self.created_at,
            self.updated_at
        ];
        conn.execute(query, params).map_err(logged(
            "inserting into",
            "pdf_annotations",
            DatabaseError::InsertionFailure,
        ))?;
        Ok(conn.last_insert_rowid())
    }
}

impl Insert for BookSeriesMetadata {
    fn insert(&self, conn: &Connection) -> Result<i64, DatabaseError> {
        let query = "INSERT INTO series (name, match_key, description, cover_image, \
            start_release_year, end_release_year, is_sensitive, hand_edited) \
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)";

        let params = params![
            self.name.clone(),
            self.match_key.clone(),
            self.description.clone(),
            self.cover_image.clone(),
            self.start_release_year,
            self.end_release_year,
            self.is_sensitive,
            self.hand_edited.stored()
        ];

        conn.execute(query, params).map_err(logged(
            "inserting into",
            "series",
            DatabaseError::InsertionFailure,
        ))?;
        let id = conn.last_insert_rowid();
        Ok(id)
    }
}

impl Insert for SeriesLibraryConnection {
    fn insert(&self, conn: &Connection) -> Result<i64, DatabaseError> {
        let query = "INSERT INTO library_elements (library_id, series_id) VALUES (?1, ?2)";

        let params = params![self.library_id, self.series_id];

        conn.execute(query, params).map_err(logged(
            "inserting into",
            "library_elements",
            DatabaseError::InsertionFailure,
        ))?;
        let id = conn.last_insert_rowid();
        Ok(id)
    }
}

impl Insert for SeriesMatchKey {
    fn insert(&self, conn: &Connection) -> Result<i64, DatabaseError> {
        let query = "INSERT INTO series_match_keys (series_id, match_key) VALUES (?1, ?2)";

        conn.execute(query, params![self.series_id, self.match_key])
            .map_err(logged(
                "inserting into",
                "series_match_keys",
                DatabaseError::InsertionFailure,
            ))?;
        Ok(conn.last_insert_rowid())
    }
}

// === Updates =================================================================

impl Update for BookMetadata {
    type Column = BookDatabaseColumns;
}

impl Update for BookChapter {
    type Column = BookChapterDatabaseColumns;
}

impl Update for Checkpoint {
    type Column = CheckpointDatabaseColumns;
}

impl Update for PdfAnnotation {
    type Column = PdfAnnotationDatabaseColumns;
}

impl Update for BookSeriesMetadata {
    type Column = SeriesDatabaseColumns;
}

impl Update for BookLibraryMetadata {
    type Column = BookLibraryDatabaseColumns;
}

// === Searches ================================================================

impl Search for BookChapter {
    type Column = BookChapterDatabaseColumns;
}

impl Search for Checkpoint {
    type Column = CheckpointDatabaseColumns;
}

impl Search for PdfAnnotation {
    type Column = PdfAnnotationDatabaseColumns;
}

impl Search for BookMetadata {
    type Column = BookDatabaseColumns;
}

impl Search for BookSeriesMetadata {
    type Column = SeriesDatabaseColumns;
}

// === Deletes =================================================================

impl Delete for BookMetadata {
    type Column = BookDatabaseColumns;
}

impl Delete for Checkpoint {
    type Column = CheckpointDatabaseColumns;
}

impl Delete for PdfAnnotation {
    type Column = PdfAnnotationDatabaseColumns;
}

impl Delete for BookChapter {
    type Column = BookChapterDatabaseColumns;
}

impl Delete for BookSeriesMetadata {
    type Column = SeriesDatabaseColumns;
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    use super::*;
    use crate::book_models::{HandField, ReadingDirection};
    use bookserver_core::{
        database_related_scripts::db::Database,
        models::{LibraryMetadata, LibraryType},
        test_support::{assert_tables_and_keys, keyed, memory_connection},
    };

    fn at(secs: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(secs)
    }

    #[test]
    fn every_books_models_table_exists_and_its_key_is_the_tables_primary_key() {
        assert_tables_and_keys(&[
            keyed::<BookMetadata>(),
            keyed::<BookChapter>(),
            keyed::<Checkpoint>(),
            keyed::<PdfAnnotation>(),
            keyed::<BookSeriesMetadata>(),
            keyed::<BookLibraryMetadata>(),
        ]);
    }

    #[test]
    fn a_series_match_key_is_stored_once_for_its_series() {
        let conn = memory_connection();
        conn.execute("INSERT INTO series (name) VALUES ('berserk')", [])
            .unwrap();
        let series_id = conn.last_insert_rowid();
        let key = SeriesMatchKey {
            series_id,
            match_key: "berserk deluxe".to_string(),
        };

        Database::insert_with_connection(&conn, &key).unwrap();

        let stored: (i64, String) = conn
            .query_row(
                "SELECT series_id, match_key FROM series_match_keys",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(stored, (series_id, "berserk deluxe".to_string()));
        assert!(matches!(
            Database::insert_with_connection(&conn, &key),
            Err(DatabaseError::InsertionFailure)
        ));
    }

    /// A book the way the scanner writes one when a file tells it nothing more.
    fn bare_book(file_path: &str) -> BookMetadata {
        BookMetadata {
            title: "The Long Road".to_string(),
            display_title: None,
            author: "Unknown Author".to_string(),
            cover_image: None,
            format: BookFormat::Cbz,
            tags: vec![],
            description: None,
            file_path: file_path.to_string(),
            language: BookLanguage::Other("unknown".to_string()),
            page_count: None,
            word_count: None,
            duration_ms: None,
            narrator: None,
            series: None,
            volume_number: None,
            chapter_number: None,
            page_number: None,
            file_hash: None,
            last_modified: None,
            file_size: None,
            reading_direction: None,
            directory_id: None,
            fingerprint: None,
            details_version: 0,
            hand_edited: HandEdited::default(),
        }
    }

    #[test]
    fn book_round_trip() {
        let conn = memory_connection();
        conn.execute("INSERT INTO series (name) VALUES ('a quiet sea')", [])
            .unwrap();
        let series_id = conn.last_insert_rowid();
        conn.execute("INSERT INTO directories (path) VALUES ('/books')", [])
            .unwrap();
        let directory_id = conn.last_insert_rowid();
        let book = BookMetadata {
            title: "A Quiet Sea".to_string(),
            display_title: Some("A Quiet Sea, Book Three: The Tide".to_string()),
            author: "R. Writer".to_string(),
            cover_image: Some("./cover_images/abc.jpg".to_string()),
            format: BookFormat::Epub,
            tags: vec!["sea".to_string(), "quiet".to_string()],
            description: Some("Twelve chapters".to_string()),
            file_path: "/books/A Quiet Sea v03 c12.epub".to_string(),
            language: BookLanguage::German,
            page_count: Some(240),
            word_count: Some(81_250),
            duration_ms: Some(41_400_123),
            narrator: Some("A. Reader".to_string()),
            series: Some(series_id),
            volume_number: Some(3),
            chapter_number: Some(12.0),
            page_number: Some(7),
            file_hash: Some("abc".to_string()),
            last_modified: Some(at(1_700_000_000)),
            file_size: Some(1_048_576),
            reading_direction: Some(ReadingDirection::Rtl),
            directory_id: Some(directory_id),
            fingerprint: Some("1234:5678".to_string()),
            details_version: 3,
            hand_edited: HandEdited::read("authors,tags"),
        };
        let id = Database::insert_with_connection(&conn, &book).unwrap();

        let stored = Database::get_entry_with_connection::<BookMetadata>(&conn, id).unwrap();
        assert_eq!(stored.title, "A Quiet Sea");
        assert_eq!(
            stored.display_title.as_deref(),
            Some("A Quiet Sea, Book Three: The Tide")
        );
        assert_eq!(stored.word_count, Some(81_250));
        assert_eq!(stored.duration_ms, Some(41_400_123));
        assert_eq!(stored.narrator.as_deref(), Some("A. Reader"));
        assert_eq!(stored.details_version, 3);
        assert_eq!(stored.hand_edited.stored(), "authors,tags");
        assert_eq!(stored.author, "R. Writer");
        assert_eq!(
            stored.cover_image.as_deref(),
            Some("./cover_images/abc.jpg")
        );
        assert_eq!(stored.format.as_str(), "epub");
        assert_eq!(stored.tags, ["sea", "quiet"]);
        assert_eq!(stored.description.as_deref(), Some("Twelve chapters"));
        assert_eq!(stored.file_path, "/books/A Quiet Sea v03 c12.epub");
        assert_eq!(stored.language.to_code(), "de");
        assert_eq!(stored.page_count, Some(240));
        assert_eq!(stored.series, Some(series_id));
        assert_eq!(stored.volume_number, Some(3));
        assert_eq!(stored.chapter_number, Some(12.0));
        assert_eq!(stored.page_number, Some(7));
        assert_eq!(stored.file_hash.as_deref(), Some("abc"));
        assert_eq!(stored.last_modified, Some(at(1_700_000_000)));
        assert_eq!(stored.file_size, Some(1_048_576));
        assert_eq!(stored.reading_direction, Some(ReadingDirection::Rtl));
        assert_eq!(stored.directory_id, Some(directory_id));
        assert_eq!(stored.fingerprint.as_deref(), Some("1234:5678"));
    }

    #[test]
    fn a_book_with_nothing_optional_round_trips() {
        let conn = memory_connection();
        let id = Database::insert_with_connection(&conn, &bare_book("/books/a.cbz")).unwrap();

        let stored = Database::get_entry_with_connection::<BookMetadata>(&conn, id).unwrap();
        assert!(
            stored.tags.is_empty(),
            "no tags must read back as none, got {:?}",
            stored.tags
        );
        assert_eq!(stored.last_modified, None);
        assert_eq!(stored.cover_image, None);
        assert_eq!(stored.description, None);
        assert_eq!(stored.page_count, None);
        assert_eq!(stored.series, None);
        assert_eq!(stored.file_hash, None);
        assert_eq!(stored.file_size, None);
        assert_eq!(stored.reading_direction, None);
        assert_eq!(stored.directory_id, None);
        assert_eq!(stored.fingerprint, None);
        assert_eq!(stored.display_title, None);
        assert_eq!(stored.word_count, None);
        assert_eq!(stored.duration_ms, None);
        assert_eq!(stored.narrator, None);
        assert_eq!(stored.details_version, 0);
        assert_eq!(stored.hand_edited, HandEdited::default());
    }

    #[test]
    fn a_file_time_before_1970_is_stored_as_unknown() {
        let conn = memory_connection();
        let mut book = bare_book("/books/old.cbz");
        book.last_modified = Some(UNIX_EPOCH - Duration::from_secs(24 * 60 * 60));

        let id = Database::insert_with_connection(&conn, &book).unwrap();

        let stored = Database::get_entry_with_connection::<BookMetadata>(&conn, id).unwrap();
        assert_eq!(stored.last_modified, None);
    }

    #[test]
    fn listing_books_pairs_each_with_its_id_and_skips_a_missing_one() {
        let conn = memory_connection();
        let first = Database::insert_with_connection(&conn, &bare_book("/books/a.cbz")).unwrap();
        let second = Database::insert_with_connection(&conn, &bare_book("/books/b.cbz")).unwrap();

        let mut listed = Database::get_entries_batch_with_connection::<BookMetadata>(
            &conn,
            &[second, 999, first],
        )
        .unwrap();
        listed.sort_by_key(|row| row.id);

        let found: Vec<(i64, &str)> = listed
            .iter()
            .map(|row| (row.id, row.data.file_path.as_str()))
            .collect();
        assert_eq!(found, [(first, "/books/a.cbz"), (second, "/books/b.cbz")]);
    }

    #[test]
    fn a_new_librarys_books_fields_are_the_defaults_and_round_trip_through_books_model() {
        let conn = memory_connection();
        let library = LibraryMetadata {
            name: "Favourites".to_string(),
            library_type: LibraryType::Comics,
            description: None,
            is_sensitive: false,
        };
        let id = Database::insert_with_connection(&conn, &library).unwrap();

        let fresh = Database::get_entry_with_connection::<BookLibraryMetadata>(&conn, id).unwrap();
        assert_eq!(
            fresh,
            BookLibraryMetadata::default(),
            "the columns' defaults"
        );

        let cover = Some("favourites.jpg".to_string());
        Database::update_multiple_values_with_connection::<BookLibraryMetadata>(
            &conn,
            &[
                BookLibraryDatabaseColumns::CoverImage,
                BookLibraryDatabaseColumns::AdultMetadata,
                BookLibraryDatabaseColumns::MetadataProvider,
            ],
            &[&cover, &true, &MetadataProvider::OpenLibrary.as_str()],
            id,
        )
        .unwrap();
        let listed =
            Database::get_all_entries_with_connection::<BookLibraryMetadata>(&conn).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, id);
        assert_eq!(
            listed[0].data,
            BookLibraryMetadata {
                cover_image: cover,
                adult_metadata: true,
                metadata_provider: Some(MetadataProvider::OpenLibrary),
            }
        );
        let core = Database::get_entry_with_connection::<LibraryMetadata>(&conn, id).unwrap();
        assert_eq!(
            core.name, "Favourites",
            "books' update leaves the core's fields"
        );
    }

    #[test]
    fn series_round_trip() {
        let conn = memory_connection();
        // What the scanner writes: only the name and its key.
        let scanned = BookSeriesMetadata {
            name: "The Long Road".to_string(),
            match_key: "the long road".to_string(),
            description: None,
            cover_image: None,
            start_release_year: None,
            end_release_year: None,
            is_sensitive: false,
            hand_edited: HandEdited::default(),
        };
        let mut set_by_hand = HandEdited::default();
        set_by_hand.set(HandField::Description, true);
        set_by_hand.set(HandField::Cover, true);
        let described = BookSeriesMetadata {
            name: "a quiet sea".to_string(),
            match_key: "a quiet sea".to_string(),
            description: Some("Twelve volumes".to_string()),
            cover_image: Some("./cover_images/sea.jpg".to_string()),
            start_release_year: Some(1999),
            end_release_year: Some(2004),
            is_sensitive: true,
            hand_edited: set_by_hand.clone(),
        };
        let scanned_id = Database::insert_with_connection(&conn, &scanned).unwrap();
        let described_id = Database::insert_with_connection(&conn, &described).unwrap();

        let stored =
            Database::get_entry_with_connection::<BookSeriesMetadata>(&conn, scanned_id).unwrap();
        assert_eq!(stored.name, "The Long Road");
        assert_eq!(stored.match_key, "the long road");
        assert_eq!(
            stored.description, None,
            "no description must not come back as an empty one"
        );
        assert_eq!(stored.cover_image, None);
        assert_eq!(stored.start_release_year, None);
        assert_eq!(stored.end_release_year, None);
        assert!(!stored.is_sensitive);
        assert_eq!(stored.hand_edited, HandEdited::default());

        let listed = Database::get_entries_batch_with_connection::<BookSeriesMetadata>(
            &conn,
            &[scanned_id, described_id],
        )
        .unwrap();
        assert_eq!(listed.len(), 2);
        let stored = &listed
            .iter()
            .find(|row| row.id == described_id)
            .expect("the described series is listed")
            .data;
        assert_eq!(stored.description.as_deref(), Some("Twelve volumes"));
        assert_eq!(
            stored.cover_image.as_deref(),
            Some("./cover_images/sea.jpg")
        );
        assert_eq!(stored.start_release_year, Some(1999));
        assert_eq!(stored.end_release_year, Some(2004));
        assert!(stored.is_sensitive);
        assert_eq!(stored.hand_edited, set_by_hand);
    }
}
