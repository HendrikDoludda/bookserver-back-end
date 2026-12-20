//! A provider's entry merged into a series and its books.

use rusqlite::{Connection, ToSql};

use super::{clear_with_provider, Candidate, ClearedSeries};
use crate::{
    book_models::{
        BookDatabaseColumns, BookMetadata, BookSeriesMetadata, HandField, SeriesDatabaseColumns,
        UNKNOWN_AUTHOR,
    },
    database_related_scripts::{db_books, db_metadata},
    routes::{covers::series_cover, library_management::RELEASE_YEARS},
};
use bookserver_core::{db::Database, error_types::AppErrors};

/// Who matched a series to an entry, as the match records it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatchedBy {
    /// An admin confirmed it.
    Admin,
    /// The bulk pass matched it.
    Auto,
}

/// Which of the series' and its books' fields a merged entry writes — in every mode, never one set
/// by hand.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MergeMode {
    /// Only the empty ones; the cover only for a series that shows none.
    FillGaps,
    /// Every one the entry has; the cover still only for a series that shows none.
    ReplaceDetails,
    /// Every one the entry has, the cover too.
    ReplaceAll,
}

impl MatchedBy {
    /// The name it is stored under.
    pub fn as_str(self) -> &'static str {
        match self {
            MatchedBy::Admin => "admin",
            MatchedBy::Auto => "auto",
        }
    }
}

/// Merges `candidate`, an entry of the series' provider, into the series — description, release
/// years and `cover`, the file name of the entry's cover fetched into the cover folder — and its
/// books — author and tags — writing the fields `mode` names but those set by hand, and records the
/// match as made by `matched_by`. A series "shows no cover" when it has neither its own nor a
/// book's. Meant for one transaction; a series' name and its books' languages never change.
pub fn merge(
    conn: &Connection,
    cleared: &ClearedSeries,
    candidate: &Candidate,
    cover: Option<&str>,
    matched_by: MatchedBy,
    mode: MergeMode,
    now: i64,
) -> Result<(), AppErrors> {
    // Cleared again in the transaction: while the provider was asked, the series may have been
    // deleted, or marked sensitive. Through the same provider, which the match then records.
    let series = clear_with_provider(conn, cleared.series_id(), Some(cleared.provider()))?;
    let series_id = series.series_id();
    let replace = mode != MergeMode::FillGaps;

    let stored = Database::get_entry_with_connection::<BookSeriesMetadata>(conn, series_id)?;
    let by_hand = &stored.hand_edited;
    let description = candidate
        .description
        .as_ref()
        .filter(|_| !by_hand.contains(HandField::Description))
        .filter(|_| replace || is_blank(stored.description.as_deref()));
    let (start, end) = release_years(&stored, candidate, replace);
    let cover = match cover {
        Some(cover)
            if !by_hand.contains(HandField::Cover)
                && (mode == MergeMode::ReplaceAll || series_cover(conn, series_id)?.is_none()) =>
        {
            Some(cover)
        }
        _ => None,
    };
    let mut columns = Vec::new();
    let mut values: Vec<&dyn ToSql> = Vec::new();
    if let Some(description) = &description {
        columns.push(SeriesDatabaseColumns::Description);
        values.push(description);
    }
    if let Some(start) = &start {
        columns.push(SeriesDatabaseColumns::StartReleaseYear);
        values.push(start);
    }
    if let Some(end) = &end {
        columns.push(SeriesDatabaseColumns::EndReleaseYear);
        values.push(end);
    }
    if let Some(cover) = &cover {
        columns.push(SeriesDatabaseColumns::CoverImage);
        values.push(cover);
    }
    if !columns.is_empty() {
        Database::update_multiple_values_with_connection::<BookSeriesMetadata>(
            conn, &columns, &values, series_id,
        )?;
    }

    let author = (!candidate.authors.is_empty()).then(|| candidate.authors.join(", "));
    let tags = stored_tags(&candidate.tags);
    let book_ids = db_books::books_in_series(conn, series_id)?;
    for book in Database::get_entries_batch_with_connection::<BookMetadata>(conn, &book_ids)? {
        let mut columns = Vec::new();
        let mut values: Vec<&dyn ToSql> = Vec::new();
        let by_hand = &book.data.hand_edited;
        let unnamed = is_blank(Some(&book.data.author)) || book.data.author == UNKNOWN_AUTHOR;
        if let Some(author) = author
            .as_ref()
            .filter(|_| !by_hand.contains(HandField::Authors))
            .filter(|_| replace || unnamed)
        {
            columns.push(BookDatabaseColumns::Author);
            values.push(author);
        }
        if let Some(tags) = tags
            .as_ref()
            .filter(|_| !by_hand.contains(HandField::Tags))
            .filter(|_| replace || book.data.tags.is_empty())
        {
            columns.push(BookDatabaseColumns::Tags);
            values.push(tags);
        }
        if !columns.is_empty() {
            Database::update_multiple_values_with_connection::<BookMetadata>(
                conn, &columns, &values, book.id,
            )?;
        }
    }

    db_metadata::set_source(
        conn,
        series_id,
        series.provider(),
        &candidate.external_id,
        matched_by,
        candidate.score,
        now,
    )?;
    Ok(())
}

/// The release years to write, `None` for the stored one to stay. A year outside 1–9999 or set by
/// hand is left out, and both are when the series would end before it starts — a year set by hand
/// counted as it is stored.
fn release_years(
    stored: &BookSeriesMetadata,
    candidate: &Candidate,
    replace: bool,
) -> (Option<i64>, Option<i64>) {
    let take = |field: HandField, had: Option<i64>, offered: Option<i64>| {
        offered
            .filter(|year| RELEASE_YEARS.contains(year))
            .filter(|_| !stored.hand_edited.contains(field))
            .filter(|_| replace || had.is_none())
    };
    let start = take(
        HandField::StartReleaseYear,
        stored.start_release_year,
        candidate.start_year,
    );
    let end = take(
        HandField::EndReleaseYear,
        stored.end_release_year,
        candidate.end_year,
    );
    match (
        start.or(stored.start_release_year),
        end.or(stored.end_release_year),
    ) {
        (Some(first), Some(last)) if first > last => (None, None),
        _ => (start, end),
    }
}

/// `tags` as `books.tags` stores them: joined by commas — so a comma inside a tag becomes a
/// space — each trimmed, and each once whatever its case; `None` for none.
pub(crate) fn stored_tags(tags: &[String]) -> Option<String> {
    let mut kept: Vec<String> = Vec::new();
    for tag in tags {
        let tag = tag.replace(',', " ");
        let tag = tag.split_whitespace().collect::<Vec<_>>().join(" ");
        let known = kept
            .iter()
            .any(|seen| seen.to_lowercase() == tag.to_lowercase());
        if !tag.is_empty() && !known {
            kept.push(tag);
        }
    }
    (!kept.is_empty()).then(|| kept.join(","))
}

fn is_blank(text: Option<&str>) -> bool {
    text.is_none_or(|text| text.trim().is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        book_errors::MetadataError,
        metadata::{clear, MetadataProvider},
    };
    use bookserver_core::{
        error_types::DatabaseError,
        test_support::{memory_connection, module_error},
    };
    use rusqlite::params;

    const NOW: i64 = 1_800_000_000;

    /// A series in a manga library, with these details.
    fn manga_series(
        conn: &Connection,
        description: Option<&str>,
        years: (Option<i64>, Option<i64>),
    ) -> i64 {
        conn.execute(
            "INSERT INTO library (library_name, library_type) VALUES ('Manga', 'manga')",
            [],
        )
        .unwrap();
        let library = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO series (name, match_key, description, start_release_year, end_release_year) \
             VALUES ('My Berserk', 'my berserk', ?1, ?2, ?3)",
            params![description, years.0, years.1],
        )
        .unwrap();
        let series = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO library_elements (library_id, series_id) VALUES (?1, ?2)",
            [library, series],
        )
        .unwrap();
        series
    }

    fn book(conn: &Connection, series: i64, title: &str, author: &str, tags: &str) -> i64 {
        conn.execute(
            "INSERT INTO books (title, author, format, language, tags, file_path, series) \
             VALUES (?1, ?2, 'cbz', 'ja', ?3, ?4, ?5)",
            params![title, author, tags, format!("/manga/{title}.cbz"), series],
        )
        .unwrap();
        conn.last_insert_rowid()
    }

    fn berserk() -> Candidate {
        Candidate {
            external_id: "30002".to_string(),
            title: "Berserk".to_string(),
            alternative_titles: vec![],
            start_year: Some(1989),
            end_year: None,
            description: Some("His name is Guts.".to_string()),
            cover_url: None,
            authors: vec!["Kentarou Miura".to_string(), "Studio Gaga".to_string()],
            tags: vec!["Action".to_string(), "Dark Fantasy".to_string()],
            score: None,
        }
    }

    fn nothing_but_an_id() -> Candidate {
        Candidate {
            start_year: None,
            description: None,
            authors: vec![],
            tags: vec![],
            ..berserk()
        }
    }

    /// How an admin's confirm and the bulk pass's fill merge an entry.
    const CONFIRM: (MatchedBy, MergeMode) = (MatchedBy::Admin, MergeMode::ReplaceAll);
    const FILL: (MatchedBy, MergeMode) = (MatchedBy::Auto, MergeMode::FillGaps);
    const REMATCH: (MatchedBy, MergeMode) = (MatchedBy::Auto, MergeMode::ReplaceDetails);

    fn merged(conn: &Connection, series: i64, candidate: &Candidate, how: (MatchedBy, MergeMode)) {
        merged_with_cover(conn, series, candidate, None, how);
    }

    fn merged_with_cover(
        conn: &Connection,
        series: i64,
        candidate: &Candidate,
        cover: Option<&str>,
        (by, mode): (MatchedBy, MergeMode),
    ) {
        let cleared = clear(conn, series).unwrap();
        merge(conn, &cleared, candidate, cover, by, mode, NOW).unwrap();
    }

    /// The series' name, description and release years.
    fn series_row(
        conn: &Connection,
        id: i64,
    ) -> (String, Option<String>, Option<i64>, Option<i64>) {
        conn.query_row(
            "SELECT name, description, start_release_year, end_release_year FROM series WHERE id = ?1",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .unwrap()
    }

    /// The book's author, tags as stored, and language.
    fn book_row(conn: &Connection, id: i64) -> (String, String, String) {
        conn.query_row(
            "SELECT author, tags, language FROM books WHERE id = ?1",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap()
    }

    fn source(conn: &Connection, series: i64) -> Option<(String, String, String, i64)> {
        conn.query_row(
            "SELECT provider, external_id, matched_by, matched_at FROM series_metadata_sources \
             WHERE series_id = ?1",
            [series],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .ok()
    }

    fn texts(row: (&str, &str, &str)) -> (String, String, String) {
        (row.0.to_string(), row.1.to_string(), row.2.to_string())
    }

    #[test]
    fn a_match_records_the_provider_its_lookup_asked_not_the_series_own() {
        let conn = memory_connection();
        let series = manga_series(&conn, None, (None, None));
        conn.execute(
            "INSERT INTO library (library_name, library_type) VALUES ('Favourites', 'books')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO library_elements (library_id, series_id) VALUES (?1, ?2)",
            [conn.last_insert_rowid(), series],
        )
        .unwrap();
        let asked =
            clear_with_provider(&conn, series, Some(MetadataProvider::OpenLibrary)).unwrap();
        assert_eq!(
            clear(&conn, series).unwrap().provider(),
            MetadataProvider::AniList,
            "its own"
        );

        merge(
            &conn,
            &asked,
            &berserk(),
            None,
            MatchedBy::Admin,
            MergeMode::ReplaceAll,
            NOW,
        )
        .unwrap();

        assert_eq!(source(&conn, series).unwrap().0, "openlibrary");
    }

    #[test]
    fn a_confirmed_entry_replaces_every_field_it_has_on_the_series_and_each_book() {
        let conn = memory_connection();
        let series = manga_series(&conn, Some("Mine"), (Some(1970), Some(2001)));
        let placeholder = book(&conn, series, "Vol 1", UNKNOWN_AUTHOR, "");
        let named = book(&conn, series, "Vol 2", "Someone", "own,tags");

        merged(&conn, series, &berserk(), CONFIRM);

        assert_eq!(
            series_row(&conn, series),
            (
                "My Berserk".to_string(),
                Some("His name is Guts.".to_string()),
                Some(1989),
                Some(2001)
            ),
            "the name stays, and the end year the entry doesn't have"
        );
        for book in [placeholder, named] {
            assert_eq!(
                book_row(&conn, book),
                texts(("Kentarou Miura, Studio Gaga", "Action,Dark Fantasy", "ja"))
            );
        }
        assert_eq!(
            source(&conn, series),
            Some((
                "anilist".to_string(),
                "30002".to_string(),
                "admin".to_string(),
                NOW
            ))
        );
    }

    #[test]
    fn an_automatic_match_fills_only_the_fields_that_are_empty() {
        let conn = memory_connection();
        let described = manga_series(&conn, Some("Mine"), (None, Some(2001)));
        let placeholder = book(&conn, described, "Vol 1", UNKNOWN_AUTHOR, "");
        let blank = book(&conn, described, "Vol 2", "  ", "");
        let named = book(&conn, described, "Vol 3", "Someone", "own");
        let empty = manga_series(&conn, Some(" "), (None, None));

        merged(&conn, described, &berserk(), FILL);
        merged(&conn, empty, &berserk(), FILL);

        assert_eq!(
            series_row(&conn, described).1.as_deref(),
            Some("Mine"),
            "a description is kept"
        );
        assert_eq!(
            series_row(&conn, described).2,
            Some(1989),
            "a missing year is filled"
        );
        assert_eq!(series_row(&conn, described).3, Some(2001));
        assert_eq!(
            series_row(&conn, empty).1.as_deref(),
            Some("His name is Guts."),
            "a blank one counts as empty"
        );
        for book in [placeholder, blank] {
            assert_eq!(
                book_row(&conn, book),
                texts(("Kentarou Miura, Studio Gaga", "Action,Dark Fantasy", "ja"))
            );
        }
        assert_eq!(book_row(&conn, named), texts(("Someone", "own", "ja")));
        assert_eq!(source(&conn, described).unwrap().2, "auto");
    }

    #[test]
    fn an_entry_without_a_field_leaves_that_field_as_it_is() {
        let conn = memory_connection();
        let series = manga_series(&conn, Some("Mine"), (Some(1970), None));
        let named = book(&conn, series, "Vol 1", "Someone", "own");

        merged(&conn, series, &nothing_but_an_id(), CONFIRM);

        assert_eq!(
            series_row(&conn, series),
            (
                "My Berserk".to_string(),
                Some("Mine".to_string()),
                Some(1970),
                None
            )
        );
        assert_eq!(book_row(&conn, named), texts(("Someone", "own", "ja")));
        assert_eq!(
            source(&conn, series).unwrap().1,
            "30002",
            "the match is recorded"
        );
    }

    /// The cover the series stores as its own, and the one it shows.
    fn covers_of(conn: &Connection, series: i64) -> (Option<String>, Option<String>) {
        let own = conn
            .query_row(
                "SELECT cover_image FROM series WHERE id = ?1",
                [series],
                |row| row.get(0),
            )
            .unwrap();
        (own, series_cover(conn, series).unwrap())
    }

    #[test]
    fn a_confirm_sets_the_fetched_cover_and_an_automatic_match_only_where_the_series_shows_none() {
        let conn = memory_connection();
        let chosen = manga_series(&conn, None, (None, None));
        conn.execute(
            "UPDATE series SET cover_image = 'chosen.png' WHERE id = ?1",
            [chosen],
        )
        .unwrap();
        let from_a_book = manga_series(&conn, None, (None, None));
        let volume = book(&conn, from_a_book, "Vol 1", "Someone", "");
        conn.execute(
            "UPDATE books SET cover_image = 'volume.png' WHERE id = ?1",
            [volume],
        )
        .unwrap();
        let bare = manga_series(&conn, None, (None, None));
        let shows =
            |own: Option<&str>, shown: &str| (own.map(str::to_string), Some(shown.to_string()));

        for series in [chosen, from_a_book, bare] {
            merged_with_cover(&conn, series, &berserk(), Some("fetched.jpg"), FILL);
        }

        assert_eq!(
            covers_of(&conn, chosen),
            shows(Some("chosen.png"), "chosen.png")
        );
        assert_eq!(
            covers_of(&conn, from_a_book),
            shows(None, "volume.png"),
            "a book's cover counts"
        );
        assert_eq!(
            covers_of(&conn, bare),
            shows(Some("fetched.jpg"), "fetched.jpg")
        );

        merged_with_cover(&conn, chosen, &berserk(), None, CONFIRM);
        assert_eq!(
            covers_of(&conn, chosen),
            shows(Some("chosen.png"), "chosen.png"),
            "no cover fetched, nothing replaced"
        );

        for series in [chosen, from_a_book] {
            merged_with_cover(&conn, series, &berserk(), Some("fetched.jpg"), CONFIRM);
            assert_eq!(
                covers_of(&conn, series),
                shows(Some("fetched.jpg"), "fetched.jpg")
            );
        }
    }

    #[test]
    fn a_rematch_replaces_every_detail_the_entry_has_but_sets_a_cover_only_where_none_shows() {
        let conn = memory_connection();
        let chosen = manga_series(&conn, Some("Mine"), (Some(1970), Some(2001)));
        let named = book(&conn, chosen, "Vol 1", "Someone", "own,tags");
        conn.execute(
            "UPDATE series SET cover_image = 'chosen.png' WHERE id = ?1",
            [chosen],
        )
        .unwrap();
        let from_a_book = manga_series(&conn, None, (None, None));
        let volume = book(&conn, from_a_book, "Vol 2", "Someone", "");
        conn.execute(
            "UPDATE books SET cover_image = 'volume.png' WHERE id = ?1",
            [volume],
        )
        .unwrap();
        let bare = manga_series(&conn, None, (None, None));

        for series in [chosen, from_a_book, bare] {
            merged_with_cover(&conn, series, &berserk(), Some("fetched.jpg"), REMATCH);
        }

        assert_eq!(
            series_row(&conn, chosen),
            (
                "My Berserk".to_string(),
                Some("His name is Guts.".to_string()),
                Some(1989),
                Some(2001)
            ),
            "replaced as a confirm replaces them"
        );
        assert_eq!(
            book_row(&conn, named),
            texts(("Kentarou Miura, Studio Gaga", "Action,Dark Fantasy", "ja"))
        );
        let shows =
            |own: Option<&str>, shown: &str| (own.map(str::to_string), Some(shown.to_string()));
        assert_eq!(
            covers_of(&conn, chosen),
            shows(Some("chosen.png"), "chosen.png")
        );
        assert_eq!(covers_of(&conn, from_a_book), shows(None, "volume.png"));
        assert_eq!(
            covers_of(&conn, bare),
            shows(Some("fetched.jpg"), "fetched.jpg")
        );
        assert_eq!(
            source(&conn, chosen).unwrap().2,
            "auto",
            "recorded as the bulk pass's"
        );
    }

    #[test]
    fn release_years_outside_1_to_9999_or_that_end_before_they_start_are_left_out() {
        let conn = memory_connection();
        let ends_early = manga_series(&conn, None, (None, Some(1980)));
        let open = manga_series(&conn, None, (None, None));

        merged(&conn, ends_early, &berserk(), CONFIRM);
        let odd = Candidate {
            start_year: Some(0),
            end_year: Some(10_000),
            ..berserk()
        };
        merged(&conn, open, &odd, CONFIRM);

        let years = |series| {
            let row = series_row(&conn, series);
            (row.2, row.3)
        };
        assert_eq!(
            years(ends_early),
            (None, Some(1980)),
            "1989 would start after 1980"
        );
        assert_eq!(years(open), (None, None));
        assert_eq!(
            series_row(&conn, open).1.as_deref(),
            Some("His name is Guts."),
            "the other fields are still merged"
        );
    }

    /// Marks the series' `fields` set by hand, and gives it its own cover.
    fn set_by_hand(conn: &Connection, series: i64, fields: &str) {
        conn.execute(
            "UPDATE series SET hand_edited = ?1, cover_image = 'chosen.png' WHERE id = ?2",
            params![fields, series],
        )
        .unwrap();
    }

    #[test]
    fn no_merge_writes_a_field_set_by_hand_in_any_mode() {
        for how in [CONFIRM, REMATCH, FILL] {
            let conn = memory_connection();
            let series = manga_series(&conn, Some("Typed by hand"), (Some(1990), Some(2021)));
            set_by_hand(
                &conn,
                series,
                "description,start_release_year,end_release_year,cover",
            );
            let typed = book(&conn, series, "Vol 1", "Kentaro Miura", "Seinen");
            conn.execute(
                "UPDATE books SET hand_edited = 'authors,tags' WHERE id = ?1",
                [typed],
            )
            .unwrap();
            let found = book(&conn, series, "Vol 2", "Unknown Author", "");

            merged_with_cover(&conn, series, &berserk(), Some("fetched.jpg"), how);

            let mode = how.1;
            assert_eq!(
                series_row(&conn, series),
                (
                    "My Berserk".to_string(),
                    Some("Typed by hand".to_string()),
                    Some(1990),
                    Some(2021)
                ),
                "{mode:?}"
            );
            assert_eq!(
                covers_of(&conn, series).0.as_deref(),
                Some("chosen.png"),
                "{mode:?}"
            );
            assert_eq!(
                book_row(&conn, typed),
                texts(("Kentaro Miura", "Seinen", "ja")),
                "{mode:?}"
            );
            assert_eq!(
                book_row(&conn, found),
                texts(("Kentarou Miura, Studio Gaga", "Action,Dark Fantasy", "ja")),
                "{mode:?}: what isn't set by hand is merged"
            );
            assert_eq!(source(&conn, series).unwrap().1, "30002", "{mode:?}");
        }
    }

    #[test]
    fn a_year_set_by_hand_stays_and_the_entry_s_other_year_must_fit_it() {
        let conn = memory_connection();
        let late_start = manga_series(&conn, None, (Some(2005), None));
        set_by_hand(&conn, late_start, "start_release_year");
        let early_start = manga_series(&conn, None, (Some(1985), None));
        set_by_hand(&conn, early_start, "start_release_year");
        let ends = Candidate {
            start_year: Some(1989),
            end_year: Some(2003),
            ..berserk()
        };

        for series in [late_start, early_start] {
            merged(&conn, series, &ends, REMATCH);
        }

        let years = |series| {
            let row = series_row(&conn, series);
            (row.2, row.3)
        };
        assert_eq!(
            years(late_start),
            (Some(2005), None),
            "2003 would end before the start set by hand"
        );
        assert_eq!(years(early_start), (Some(1985), Some(2003)));
    }

    #[test]
    fn tags_are_stored_joined_by_commas_each_once_with_a_comma_inside_turned_into_a_space() {
        let tags = |list: &[&str]| {
            stored_tags(&list.iter().map(|tag| tag.to_string()).collect::<Vec<_>>())
        };

        assert_eq!(
            tags(&[
                "Action",
                "Sword, Sorcery",
                " action ",
                "ACTION",
                "  ",
                "Drama"
            ])
            .as_deref(),
            Some("Action,Sword Sorcery,Drama")
        );
        assert_eq!(tags(&[]), None);
        assert_eq!(tags(&[" ", ","]), None);
    }

    #[test]
    fn a_series_deleted_or_marked_sensitive_since_it_was_cleared_gets_nothing() {
        let conn = memory_connection();
        let deleted = manga_series(&conn, None, (None, None));
        let flagged = manga_series(&conn, None, (None, None));
        let cleared_deleted = clear(&conn, deleted).unwrap();
        let cleared_flagged = clear(&conn, flagged).unwrap();

        conn.execute("DELETE FROM series WHERE id = ?1", [deleted])
            .unwrap();
        conn.execute(
            "UPDATE series SET is_sensitive = 1 WHERE id = ?1",
            [flagged],
        )
        .unwrap();

        assert!(matches!(
            merge(
                &conn,
                &cleared_deleted,
                &berserk(),
                None,
                MatchedBy::Admin,
                MergeMode::ReplaceAll,
                NOW
            ),
            Err(AppErrors::Database(DatabaseError::EntryNotFound))
        ));
        assert!(matches!(
            module_error::<MetadataError>(&merge(
                &conn,
                &cleared_flagged,
                &berserk(),
                None,
                MatchedBy::Admin,
                MergeMode::ReplaceAll,
                NOW
            )),
            Some(MetadataError::SensitiveItem)
        ));
        assert_eq!(series_row(&conn, flagged).1, None);
        let sources: i64 = conn
            .query_row("SELECT COUNT(*) FROM series_metadata_sources", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(sources, 0);
    }

    #[test]
    fn a_later_match_replaces_the_one_recorded() {
        let conn = memory_connection();
        let series = manga_series(&conn, None, (None, None));
        merged(&conn, series, &berserk(), FILL);
        let prototype = Candidate {
            external_id: "36408".to_string(),
            ..berserk()
        };

        let cleared = clear(&conn, series).unwrap();
        merge(
            &conn,
            &cleared,
            &prototype,
            None,
            MatchedBy::Admin,
            MergeMode::ReplaceAll,
            NOW + 60,
        )
        .unwrap();

        assert_eq!(
            source(&conn, series),
            Some((
                "anilist".to_string(),
                "36408".to_string(),
                "admin".to_string(),
                NOW + 60
            ))
        );
    }

    fn score(conn: &Connection, series: i64) -> Option<i64> {
        conn.query_row(
            "SELECT score FROM series_metadata_sources WHERE series_id = ?1",
            [series],
            |row| row.get(0),
        )
        .unwrap()
    }

    #[test]
    fn the_score_comes_with_the_match_in_either_mode_and_goes_with_it() {
        let conn = memory_connection();
        let confirmed = manga_series(&conn, None, (None, None));
        let automatic = manga_series(&conn, None, (None, None));
        let scored = Candidate {
            score: Some(87),
            ..berserk()
        };

        merged(&conn, confirmed, &scored, CONFIRM);
        merged(&conn, automatic, &scored, FILL);
        assert_eq!(score(&conn, confirmed), Some(87));
        assert_eq!(score(&conn, automatic), Some(87));

        let unscored = Candidate {
            external_id: "36408".to_string(),
            score: None,
            ..berserk()
        };
        merged(&conn, confirmed, &unscored, CONFIRM);
        assert_eq!(
            score(&conn, confirmed),
            None,
            "another entry's, which has none"
        );
    }
}
