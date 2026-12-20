use crate::data_models::book_models::{
    BookChapter, BookMetadata, BookSeriesMetadata, Checkpoint, SeriesLibraryConnection,
    SeriesMatchKey,
};
use crate::data_models::models::{
    Directory, Invite, LibraryMetadata, RecoveryCodes, Sessions, UserMetadata, UserSettings, TOTP,
};
use crate::database_related_scripts::db::{
    checked_unix_time, convert_system_time_to_unix_time, logged,
};
use crate::error_types::DatabaseError;
use rusqlite::{params, Connection};

/// Write a model as a new row. Returns the new row's id (`last_insert_rowid`).
pub trait Insert {
    fn insert(&self, conn: &Connection) -> Result<i64, DatabaseError>;
}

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

impl Insert for Invite {
    fn insert(&self, conn: &Connection) -> Result<i64, DatabaseError> {
        let query = "INSERT INTO invites (code_hash, created_by, created_at, expires_at, used_by) \
                     VALUES (?1, ?2, ?3, ?4, ?5)";
        let params = params![
            self.code_hash,
            self.created_by,
            convert_system_time_to_unix_time(self.created_at),
            convert_system_time_to_unix_time(self.expires_at),
            self.used_by
        ];
        conn.execute(query, params).map_err(logged(
            "inserting into",
            "invites",
            DatabaseError::InsertionFailure,
        ))?;
        Ok(conn.last_insert_rowid())
    }
}

impl Insert for Directory {
    fn insert(&self, conn: &Connection) -> Result<i64, DatabaseError> {
        let query = "INSERT INTO directories (path, library_id, scanned, created_at) \
            VALUES (?1, ?2, ?3, ?4)";

        let params = params![
            self.path,
            self.library_id,
            self.scanned,
            convert_system_time_to_unix_time(self.created_at)
        ];

        conn.execute(query, params).map_err(logged(
            "inserting into",
            "directories",
            DatabaseError::InsertionFailure,
        ))?;
        let id = conn.last_insert_rowid();
        Ok(id)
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

impl Insert for LibraryMetadata {
    fn insert(&self, conn: &Connection) -> Result<i64, DatabaseError> {
        let query = "INSERT INTO library (library_name, library_type, description, is_sensitive) \
            VALUES (?1, ?2, ?3, ?4)";

        let params = params![
            self.name.clone(),
            self.library_type.as_str(),
            self.description.clone(),
            self.is_sensitive,
        ];

        conn.execute(query, params).map_err(logged(
            "inserting into",
            "library",
            DatabaseError::InsertionFailure,
        ))?;
        let id = conn.last_insert_rowid();
        Ok(id)
    }
}

impl Insert for UserMetadata {
    fn insert(&self, conn: &Connection) -> Result<i64, DatabaseError> {
        let query = "INSERT INTO users (username, password_hash, email, email_verified, \
            role, created_at, last_login, disabled_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)";

        let params = params![
            self.username,
            self.password_hash,
            self.email,
            self.email_verified,
            self.role,
            convert_system_time_to_unix_time(self.created_at),
            self.last_login.map(convert_system_time_to_unix_time),
            self.disabled_at.map(convert_system_time_to_unix_time),
        ];

        conn.execute(query, params).map_err(logged(
            "inserting into",
            "users",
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

impl Insert for Sessions {
    fn insert(&self, conn: &Connection) -> Result<i64, DatabaseError> {
        let query = "INSERT INTO sessions (user_id, device_id, device_name, platform, \
            refresh_token_hashed, refresh_token_valid_until, session_token_hashed, \
            session_token_valid_until, created_at, last_used_at) \
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)";
        let refresh_valid_until =
            convert_system_time_to_unix_time(self.refresh_token_expiration_date);
        let session_valid_until =
            convert_system_time_to_unix_time(self.session_token_expiration_date);
        let created_at = convert_system_time_to_unix_time(self.created_at);
        let last_used = convert_system_time_to_unix_time(self.last_used_at);
        let params = params![
            self.user_id,
            self.device_id,
            self.device_name,
            self.platform,
            self.refresh_token,
            refresh_valid_until,
            self.session_token,
            session_valid_until,
            created_at,
            last_used,
        ];
        conn.execute(query, params).map_err(logged(
            "inserting into",
            "sessions",
            DatabaseError::InsertionFailure,
        ))?;
        let id = conn.last_insert_rowid();
        Ok(id)
    }
}

impl Insert for TOTP {
    fn insert(&self, conn: &Connection) -> Result<i64, DatabaseError> {
        let query = "INSERT INTO totp (user_id, authentication_secret, confirmed, \
            last_used_step, failed_attempts, lockouts, last_failed_at, created_at) \
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)";

        let params = params![
            self.user_id,
            self.authentication_secret,
            self.confirmed,
            self.last_used_step,
            self.failed_attempts,
            self.lockouts,
            self.last_failed_at.map(convert_system_time_to_unix_time),
            convert_system_time_to_unix_time(self.created_at),
        ];

        conn.execute(query, params).map_err(logged(
            "inserting into",
            "totp",
            DatabaseError::InsertionFailure,
        ))?;
        let id = conn.last_insert_rowid();
        Ok(id)
    }
}

impl Insert for UserSettings {
    fn insert(&self, conn: &Connection) -> Result<i64, DatabaseError> {
        let query = "INSERT INTO user_settings (user_id, locale) VALUES (?1, ?2)";

        conn.execute(query, params![self.user_id, self.locale])
            .map_err(logged(
                "inserting into",
                "user_settings",
                DatabaseError::InsertionFailure,
            ))?;
        let id = conn.last_insert_rowid();
        Ok(id)
    }
}

impl Insert for RecoveryCodes {
    fn insert(&self, conn: &Connection) -> Result<i64, DatabaseError> {
        let query = "INSERT INTO recovery_codes (user_id, code_hash, used) VALUES (?1, ?2, ?3)";

        let params = params![self.user_id, self.code_hashed, self.used];
        conn.execute(query, params).map_err(logged(
            "inserting into",
            "recovery_codes",
            DatabaseError::InsertionFailure,
        ))?;
        let id = conn.last_insert_rowid();
        Ok(id)
    }
}

// Round trips: write a row through the model and read it back by its key — for the auth
// tables also update and delete it by its key, the path every auth handler takes.
#[cfg(test)]
mod tests {
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    use super::*;
    use crate::{
        book_models::{
            BookFormat, BookLanguage, BookLibraryDatabaseColumns, BookLibraryMetadata, HandEdited,
            HandField, ReadingDirection,
        },
        database_related_scripts::db::Database,
        metadata::MetadataProvider,
        models::{
            LibraryType, QuerySeparator, RecoveryCodesColumns, Role, SessionsDatabaseColumns,
            TOTPDatabaseColumns, UserDatabaseColumns, UserSettingsDatabaseColumns,
        },
        test_support::{capture_logs, insert_user, memory_connection},
    };

    #[test]
    fn a_failed_insert_is_logged_with_its_table_and_cause() {
        let conn = memory_connection();
        Database::insert_with_connection(&conn, &user("alice", "alice@example.com")).unwrap();

        let mut result = None;
        let logs = capture_logs(|| {
            result = Some(Database::insert_with_connection(
                &conn,
                &user("alice", "alice@example.com"),
            ));
        });

        assert!(matches!(result, Some(Err(DatabaseError::InsertionFailure))));
        assert!(
            logs.contains("inserting into users failed: UNIQUE constraint failed"),
            "{logs}"
        );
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
    fn directory_round_trip() {
        let conn = memory_connection();
        conn.execute(
            "INSERT INTO library (library_name, library_type) VALUES ('Manga', 'comics')",
            [],
        )
        .unwrap();
        let library_id = conn.last_insert_rowid();
        let with_library = Directory {
            path: "/books/manga".to_string(),
            library_id: Some(library_id),
            scanned: true,
            created_at: at(1_700_000_000),
        };
        let without = Directory {
            path: "/media/movies".to_string(),
            library_id: None,
            scanned: false,
            created_at: at(1_700_000_060),
        };
        let first = Database::insert_with_connection(&conn, &with_library).unwrap();
        let second = Database::insert_with_connection(&conn, &without).unwrap();

        let stored = Database::get_all_entries_with_connection::<Directory>(&conn).unwrap();
        let found: Vec<(i64, &str, Option<i64>, bool, SystemTime)> = stored
            .iter()
            .map(|row| {
                (
                    row.id,
                    row.data.path.as_str(),
                    row.data.library_id,
                    row.data.scanned,
                    row.data.created_at,
                )
            })
            .collect();
        assert_eq!(
            found,
            [
                (
                    first,
                    "/books/manga",
                    Some(library_id),
                    true,
                    at(1_700_000_000)
                ),
                (second, "/media/movies", None, false, at(1_700_000_060)),
            ]
        );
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
    fn library_round_trip() {
        let conn = memory_connection();
        // What the scanner writes: no description.
        let scanned = LibraryMetadata {
            name: "/books".to_string(),
            library_type: LibraryType::Books,
            description: None,
            is_sensitive: false,
        };
        let curated = LibraryMetadata {
            name: "Favourites".to_string(),
            library_type: LibraryType::Comics,
            description: Some("The best ones".to_string()),
            is_sensitive: true,
        };
        let scanned_id = Database::insert_with_connection(&conn, &scanned).unwrap();
        let curated_id = Database::insert_with_connection(&conn, &curated).unwrap();

        let stored =
            Database::get_entry_with_connection::<LibraryMetadata>(&conn, scanned_id).unwrap();
        assert_eq!(stored.name, "/books");
        assert_eq!(stored.library_type.as_str(), "books");
        assert_eq!(stored.description, None);
        assert!(!stored.is_sensitive);

        // The list endpoint's path: every row in one query, each with its id.
        let listed = Database::get_entries_batch_with_connection::<LibraryMetadata>(
            &conn,
            &[scanned_id, curated_id],
        )
        .unwrap();
        assert_eq!(listed.len(), 2);
        let stored = &listed
            .iter()
            .find(|row| row.id == curated_id)
            .expect("the curated library is listed")
            .data;
        assert_eq!(stored.name, "Favourites");
        assert_eq!(stored.library_type.as_str(), "comics");
        assert_eq!(stored.description.as_deref(), Some("The best ones"));
        assert!(stored.is_sensitive);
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

    // Whole seconds only: the columns store unix seconds, so anything finer is dropped.
    fn at(secs: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(secs)
    }

    fn user(username: &str, email: &str) -> UserMetadata {
        UserMetadata {
            user_id: 0,
            username: username.to_string(),
            password_hash: "hash".to_string(),
            email: email.to_string(),
            email_verified: true,
            role: Role::Admin,
            created_at: at(1_700_000_000),
            last_login: None,
            disabled_at: None,
        }
    }

    #[test]
    fn user_round_trip() {
        let conn = memory_connection();
        let id =
            Database::insert_with_connection(&conn, &user("alice", "alice@example.com")).unwrap();

        let stored = Database::get_entry_with_connection::<UserMetadata>(&conn, id).unwrap();
        assert_eq!(stored.user_id, id);
        assert_eq!(stored.username, "alice");
        assert_eq!(stored.email, "alice@example.com");
        assert!(
            stored.email_verified,
            "the verified flag must reach the database"
        );
        assert_eq!(stored.role, Role::Admin, "the role must reach the database");
        assert_eq!(stored.created_at, at(1_700_000_000));
        assert_eq!(stored.last_login, None);

        let changed = Database::update_value_with_connection::<UserMetadata>(
            &conn,
            UserDatabaseColumns::LastLogin,
            &1_700_000_500_i64,
            id,
        )
        .unwrap();
        assert_eq!(changed, 1);
        let stored = Database::get_entry_with_connection::<UserMetadata>(&conn, id).unwrap();
        assert_eq!(stored.last_login, Some(at(1_700_000_500)));

        let removed = Database::remove_entry_with_connection::<UserMetadata>(&conn, id).unwrap();
        assert_eq!(removed, 1);
        assert!(matches!(
            Database::get_entry_with_connection::<UserMetadata>(&conn, id),
            Err(DatabaseError::EntryNotFound)
        ));
    }

    #[test]
    fn a_user_written_with_the_column_defaults_reads_back() {
        let conn = memory_connection();
        let id = insert_user(&conn, "alice");

        let stored = Database::get_entry_with_connection::<UserMetadata>(&conn, id).unwrap();
        let now = SystemTime::now();
        assert!(stored.created_at <= now && stored.created_at > now - Duration::from_secs(60));
        assert_eq!(stored.last_login, None);
        assert_eq!(stored.role, Role::Member);
        assert!(!stored.email_verified);
    }

    #[test]
    fn a_user_is_found_by_the_id_column() {
        let conn = memory_connection();
        let id = insert_user(&conn, "alice");

        let found = Database::search_for_single_row_with_connection::<UserMetadata>(
            &conn,
            &[UserDatabaseColumns::UserId],
            &[&id],
            QuerySeparator::And,
        )
        .unwrap()
        .expect("the user exists");
        assert_eq!(found.username, "alice");
    }

    #[test]
    fn email_and_username_ignore_case() {
        let conn = memory_connection();
        Database::insert_with_connection(&conn, &user("Alice", "Alice@Example.com")).unwrap();

        let found = Database::search_for_single_row_with_connection::<UserMetadata>(
            &conn,
            &[UserDatabaseColumns::Email],
            &[&"alice@example.com"],
            QuerySeparator::And,
        )
        .unwrap();
        assert!(found.is_some(), "an email lookup must ignore case");

        let same_email = Database::insert_with_connection(&conn, &user("bob", "ALICE@EXAMPLE.COM"));
        assert!(
            same_email.is_err(),
            "an email differing only in case is taken"
        );

        let same_name =
            Database::insert_with_connection(&conn, &user("ALICE", "other@example.com"));
        assert!(
            same_name.is_err(),
            "a username differing only in case is taken"
        );
    }

    #[test]
    fn session_round_trip() {
        let conn = memory_connection();
        let user_id = insert_user(&conn, "alice");
        let session = Sessions {
            session_id: 0,
            user_id,
            device_id: "device-1".to_string(),
            device_name: "phone".to_string(),
            platform: "ios".to_string(),
            refresh_token: "refresh-hash".to_string(),
            session_token: "session-hash".to_string(),
            refresh_token_expiration_date: at(1_702_592_000),
            session_token_expiration_date: at(1_700_000_900),
            created_at: at(1_700_000_000),
            last_used_at: at(1_700_000_000),
        };
        let id = Database::insert_with_connection(&conn, &session).unwrap();

        let stored = Database::get_entry_with_connection::<Sessions>(&conn, id).unwrap();
        assert_eq!(stored.session_id, id);
        assert_eq!(stored.user_id, user_id);
        assert_eq!(stored.device_id, "device-1");
        assert_eq!(stored.device_name, "phone");
        assert_eq!(stored.platform, "ios");
        assert_eq!(stored.refresh_token, "refresh-hash");
        assert_eq!(stored.session_token, "session-hash");
        assert_eq!(stored.refresh_token_expiration_date, at(1_702_592_000));
        assert_eq!(stored.session_token_expiration_date, at(1_700_000_900));
        assert_eq!(stored.created_at, at(1_700_000_000));
        assert_eq!(stored.last_used_at, at(1_700_000_000));

        let changed = Database::update_value_with_connection::<Sessions>(
            &conn,
            SessionsDatabaseColumns::LastUsedAt,
            &1_700_000_600_i64,
            id,
        )
        .unwrap();
        assert_eq!(changed, 1);
        let stored = Database::get_entry_with_connection::<Sessions>(&conn, id).unwrap();
        assert_eq!(stored.last_used_at, at(1_700_000_600));

        let removed = Database::remove_entry_with_connection::<Sessions>(&conn, id).unwrap();
        assert_eq!(removed, 1);
        assert!(matches!(
            Database::get_entry_with_connection::<Sessions>(&conn, id),
            Err(DatabaseError::EntryNotFound)
        ));
    }

    #[test]
    fn totp_round_trip() {
        let conn = memory_connection();
        let user_id = insert_user(&conn, "alice");
        let totp = TOTP {
            user_id,
            authentication_secret: "secret".to_string(),
            confirmed: true,
            last_used_step: Some(56_666_666),
            failed_attempts: 3,
            lockouts: 2,
            last_failed_at: Some(at(1_700_000_100)),
            created_at: at(1_700_000_000),
        };
        Database::insert_with_connection(&conn, &totp).unwrap();

        let stored = Database::get_entry_with_connection::<TOTP>(&conn, user_id).unwrap();
        assert_eq!(stored.user_id, user_id);
        assert_eq!(stored.authentication_secret, "secret");
        assert!(
            stored.confirmed,
            "the confirmed flag must reach the database"
        );
        assert_eq!(stored.last_used_step, Some(56_666_666));
        assert_eq!(stored.failed_attempts, 3);
        assert_eq!(stored.lockouts, 2);
        assert_eq!(stored.last_failed_at, Some(at(1_700_000_100)));
        assert_eq!(stored.created_at, at(1_700_000_000));

        let changed = Database::update_value_with_connection::<TOTP>(
            &conn,
            TOTPDatabaseColumns::AuthenticationSecret,
            &"new-secret",
            user_id,
        )
        .unwrap();
        assert_eq!(changed, 1);
        let stored = Database::get_entry_with_connection::<TOTP>(&conn, user_id).unwrap();
        assert_eq!(stored.authentication_secret, "new-secret");

        let removed = Database::remove_entry_with_connection::<TOTP>(&conn, user_id).unwrap();
        assert_eq!(removed, 1);
    }

    #[test]
    fn recovery_code_round_trip() {
        let conn = memory_connection();
        let user_id = insert_user(&conn, "alice");
        let code = RecoveryCodes {
            recovery_id: 0,
            user_id,
            code_hashed: "code-hash".to_string(),
            used: false,
        };
        let id = Database::insert_with_connection(&conn, &code).unwrap();

        let stored = Database::get_entry_with_connection::<RecoveryCodes>(&conn, id).unwrap();
        assert_eq!(stored.recovery_id, id);
        assert_eq!(stored.user_id, user_id);
        assert_eq!(stored.code_hashed, "code-hash");
        assert!(!stored.used);

        let changed = Database::update_value_with_connection::<RecoveryCodes>(
            &conn,
            RecoveryCodesColumns::Used,
            &true,
            id,
        )
        .unwrap();
        assert_eq!(changed, 1);
        let stored = Database::get_entry_with_connection::<RecoveryCodes>(&conn, id).unwrap();
        assert!(stored.used);

        let removed = Database::remove_entry_with_connection::<RecoveryCodes>(&conn, id).unwrap();
        assert_eq!(removed, 1);
    }

    #[test]
    fn user_settings_round_trip() {
        let conn = memory_connection();
        let alice = insert_user(&conn, "alice");
        let bob = insert_user(&conn, "bob");
        let chosen = UserSettings {
            user_id: alice,
            locale: Some("en".to_string()),
        };
        let not_chosen = UserSettings {
            user_id: bob,
            locale: None,
        };
        Database::insert_with_connection(&conn, &chosen).unwrap();
        Database::insert_with_connection(&conn, &not_chosen).unwrap();

        let stored = |user_id| Database::get_entry_with_connection::<UserSettings>(&conn, user_id);
        assert_eq!(stored(alice).unwrap(), chosen);
        assert_eq!(
            stored(bob).unwrap(),
            not_chosen,
            "no locale must not come back as an empty one"
        );

        let changed = Database::update_value_with_connection::<UserSettings>(
            &conn,
            UserSettingsDatabaseColumns::Locale,
            &"de",
            alice,
        )
        .unwrap();
        assert_eq!(changed, 1);
        assert_eq!(stored(alice).unwrap().locale.as_deref(), Some("de"));

        let removed = Database::remove_entry_with_connection::<UserSettings>(&conn, alice).unwrap();
        assert_eq!(removed, 1);
        assert!(matches!(stored(alice), Err(DatabaseError::EntryNotFound)));
        assert!(stored(bob).is_ok(), "only alice's row goes");
    }
}
