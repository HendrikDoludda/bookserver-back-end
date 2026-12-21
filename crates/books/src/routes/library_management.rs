//! Books' part of libraries and directories, and what an admin changes about series: a library's
//! fields in its answers and a change to them, the books a removed directory takes along, which
//! series a library holds, editing and deleting series, and the covers both show.

use std::{
    collections::{BTreeSet, HashMap},
    ops::RangeInclusive,
    sync::Arc,
};

use rusqlite::{Connection, ToSql};
use serde_json::{Map, Value};

use crate::{
    book_errors::{CatalogError, MetadataError},
    book_models::{
        BookDatabaseColumns, BookLibraryDatabaseColumns, BookLibraryMetadata, BookMetadata,
        BookSeriesMetadata, HandField, SeriesDatabaseColumns, SeriesLibraryConnection,
        SeriesMatchKey,
    },
    book_module::LIBRARY_TYPES,
    data_models::books_model::{
        BookLibraryChanges, BookLibraryFields, SeriesChanges, SeriesListing, SeriesSummary,
    },
    database_related_scripts::{
        db_books, db_plan_to_read, db_reading_modes, db_reading_progress, db_series_scores,
    },
    metadata::{provider_of_library, providers_for},
    routes::covers,
};
use bookserver_core::{
    db::Database,
    error_types::{AppErrors, DatabaseError},
    listing,
    models::{LibraryMetadata, LibraryType, QuerySeparator, WithId},
    modules::{fields_of, read_fields},
    routes::libraries::{checked_description, checked_name},
};

/// Four-digit years: no release lies outside them, and a typo such as 20255 is caught.
pub(crate) const RELEASE_YEARS: RangeInclusive<i64> = 1..=9999;

/// 404 `not_found` for a library of a type books doesn't read: books' routes under a library serve
/// its own alone. An unknown id passes, for each route to answer as it does.
pub async fn books_library(db: Arc<Database>, library_id: i64) -> Result<(), AppErrors> {
    db.read(move |conn| {
        match Database::get_entry_with_connection::<LibraryMetadata>(conn, library_id) {
            Ok(library) if !LIBRARY_TYPES.contains(&library.library_type) => {
                Err(DatabaseError::EntryNotFound.into())
            }
            Ok(_) | Err(DatabaseError::EntryNotFound) => Ok(()),
            Err(error) => Err(error.into()),
        }
    })
    .await
}

/// Books' part of each library's answer (`Module::library_fields`): its adult switch and
/// provider, how many series and books it holds, how many of those books `user_id` finished and the
/// mode they chose for it.
pub fn library_fields(
    conn: &Connection,
    user_id: i64,
    libraries: &[WithId<LibraryMetadata>],
) -> Result<HashMap<i64, Map<String, Value>>, AppErrors> {
    let mut books: HashMap<i64, BookLibraryMetadata> =
        Database::get_all_entries_with_connection::<BookLibraryMetadata>(conn)?
            .into_iter()
            .map(|row| (row.id, row.data))
            .collect();
    let series_counts = db_books::count_series_per_library(conn)?;
    let book_counts = db_books::count_books_per_library(conn)?;
    let finished_counts = db_reading_progress::finished_per_library(conn, user_id)?;
    let modes = db_reading_modes::library_modes(conn, user_id)?;
    let count = |counts: &HashMap<i64, i64>, id| counts.get(&id).copied().unwrap_or(0);
    Ok(libraries
        .iter()
        .map(|library| {
            // Missing only for one deleted since the core read it: `read` runs no transaction.
            let own = books.remove(&library.id).unwrap_or_default();
            let fields = BookLibraryFields {
                adult_metadata: own.adult_metadata,
                metadata_provider: provider_of_library(
                    library.data.library_type,
                    own.metadata_provider,
                ),
                series_count: count(&series_counts, library.id),
                book_count: count(&book_counts, library.id),
                finished_count: count(&finished_counts, library.id),
                reading_mode: modes.get(&library.id).copied(),
            };
            (library.id, fields_of(&fields))
        })
        .collect())
}

/// Checks and stores books' fields of a change to a library (`Module::change_library`), whose type
/// after the change is `library_type`: a provider that type lacks is refused, and a chosen one it
/// lacks is dropped when the change names none. Answers whether the change named a field of
/// books'.
pub fn change_library_fields(
    conn: &Connection,
    library_id: i64,
    library_type: LibraryType,
    body: &Map<String, Value>,
) -> Result<bool, AppErrors> {
    let BookLibraryChanges {
        adult_metadata,
        metadata_provider,
    } = read_fields(body)?;
    let named = adult_metadata.is_some() || metadata_provider.is_some();
    let stored = Database::get_entry_with_connection::<BookLibraryMetadata>(conn, library_id)?;
    let providers = providers_for(library_type);
    let provider = match metadata_provider {
        Some(Some(asked)) if !providers.contains(&asked) => {
            return Err(MetadataError::InvalidProvider.into());
        }
        Some(asked) => Some(asked.map(|provider| provider.as_str())),
        None if stored
            .metadata_provider
            .is_some_and(|chosen| !providers.contains(&chosen)) =>
        {
            Some(None)
        }
        None => None,
    };
    let mut columns = Vec::new();
    let mut values: Vec<&dyn ToSql> = Vec::new();
    if let Some(adult_metadata) = &adult_metadata {
        columns.push(BookLibraryDatabaseColumns::AdultMetadata);
        values.push(adult_metadata);
    }
    if let Some(provider) = &provider {
        columns.push(BookLibraryDatabaseColumns::MetadataProvider);
        values.push(provider);
    }
    // An UPDATE without a column to set is no statement.
    if !columns.is_empty() {
        Database::update_multiple_values_with_connection::<BookLibraryMetadata>(
            conn, &columns, &values, library_id,
        )?;
    }
    Ok(named)
}

/// Every series in the order browse lists names, with its folded name, its number of books and the
/// libraries it is in.
pub async fn all_series(db: Arc<Database>) -> Result<Vec<WithId<SeriesListing>>, AppErrors> {
    db.read(|conn| {
        let mut series = Database::get_all_entries_with_connection::<BookSeriesMetadata>(conn)?;
        series.sort_by_cached_key(|one| listing::name_order(&one.data.name, one.id));
        let book_counts = db_books::count_books_per_series(conn)?;
        let mut libraries = db_books::libraries_per_series(conn)?;
        Ok(series
            .into_iter()
            .map(|one| WithId {
                id: one.id,
                data: SeriesListing {
                    folded_name: listing::folded(&one.data.name),
                    series: SeriesSummary::new(
                        one.data,
                        book_counts.get(&one.id).copied().unwrap_or(0),
                    ),
                    library_ids: libraries.remove(&one.id).unwrap_or_default(),
                },
            })
            .collect())
    })
    .await
}

/// Puts a series into a library; one that is already there stays as it is.
pub async fn add_series(
    db: Arc<Database>,
    library_id: i64,
    series_id: i64,
) -> Result<(), AppErrors> {
    db.transact(move |conn| {
        existing(conn, library_id, series_id)?;
        // Inside the IMMEDIATE transaction no other writer can add the same pair between the
        // read and the insert.
        if !db_books::library_holds_series(conn, library_id, series_id)? {
            Database::insert_with_connection(
                conn,
                &SeriesLibraryConnection {
                    series_id,
                    library_id,
                },
            )?;
        }
        Ok(())
    })
    .await
}

/// Takes a series out of a library; the series and its books stay.
pub async fn remove_series(
    db: Arc<Database>,
    library_id: i64,
    series_id: i64,
) -> Result<(), AppErrors> {
    db.transact(move |conn| {
        existing(conn, library_id, series_id)?;
        db_books::remove_entry_from_library_elements(conn, series_id, library_id)?;
        Ok(())
    })
    .await
}

/// Applies an admin's changes to a series and answers it as a library's series list sends it. A
/// body that changes nothing is refused. A description or year sent marks it set by hand; `null`,
/// or a blank description, clears it and its mark.
pub async fn change_series(
    db: Arc<Database>,
    series_id: i64,
    changes: SeriesChanges,
) -> Result<WithId<SeriesSummary>, AppErrors> {
    let SeriesChanges {
        name,
        description,
        start_release_year,
        end_release_year,
        is_sensitive,
    } = changes;
    if name.is_none()
        && description.is_none()
        && start_release_year.is_none()
        && end_release_year.is_none()
        && is_sensitive.is_none()
    {
        return Err(AppErrors::InvalidRequest);
    }
    let name = name.as_deref().map(checked_name).transpose()?;
    // A hand-set field always holds a value, so a fill can never write one: blank counts as `null`.
    let description = description.map(|text| text.filter(|text| !text.trim().is_empty()));
    checked_description(description.as_ref().and_then(|text| text.as_deref()))?;
    let mut years_sent = [start_release_year, end_release_year]
        .into_iter()
        .flatten()
        .flatten();
    if years_sent.any(|year| !RELEASE_YEARS.contains(&year)) {
        return Err(CatalogError::InvalidReleaseYears.into());
    }

    db.transact(move |conn| {
        let stored = Database::get_entry_with_connection::<BookSeriesMetadata>(conn, series_id)?;
        // A year sent alone is compared with the other one as it is stored.
        let start = start_release_year.unwrap_or(stored.start_release_year);
        let end = end_release_year.unwrap_or(stored.end_release_year);
        if matches!((start, end), (Some(start), Some(end)) if start > end) {
            return Err(CatalogError::InvalidReleaseYears.into());
        }
        let mut marks = stored.hand_edited.clone();
        let mut columns = Vec::new();
        let mut values: Vec<&dyn ToSql> = Vec::new();
        if let Some(name) = &name {
            columns.push(SeriesDatabaseColumns::Name);
            values.push(name);
        }
        if let Some(description) = &description {
            columns.push(SeriesDatabaseColumns::Description);
            values.push(description);
            marks.set(HandField::Description, description.is_some());
        }
        if let Some(year) = &start_release_year {
            columns.push(SeriesDatabaseColumns::StartReleaseYear);
            values.push(year);
            marks.set(HandField::StartReleaseYear, year.is_some());
        }
        if let Some(year) = &end_release_year {
            columns.push(SeriesDatabaseColumns::EndReleaseYear);
            values.push(year);
            marks.set(HandField::EndReleaseYear, year.is_some());
        }
        if let Some(is_sensitive) = &is_sensitive {
            columns.push(SeriesDatabaseColumns::IsSensitive);
            values.push(is_sensitive);
        }
        let marks = marks.stored();
        columns.push(SeriesDatabaseColumns::HandEdited);
        values.push(&marks);
        Database::update_multiple_values_with_connection::<BookSeriesMetadata>(
            conn, &columns, &values, series_id,
        )?;
        series_summary(conn, series_id)
    })
    .await
}

/// Deletes a series that holds no books, together with its library links, reading modes, plans and
/// scores; a series with books is refused.
pub async fn delete_series(db: Arc<Database>, series_id: i64) -> Result<(), AppErrors> {
    db.transact(move |conn| {
        Database::get_entry_with_connection::<BookSeriesMetadata>(conn, series_id)?;
        if !db_books::books_in_series(conn, series_id)?.is_empty() {
            return Err(CatalogError::SeriesNotEmpty.into());
        }
        Database::remove_entry_with_connection::<BookSeriesMetadata>(conn, series_id)?;
        Ok(())
    })
    .await
}

/// Books' part of removing the directory `directory_id` (`Module::removing_directory`): its books,
/// and the series they leave without books.
pub fn remove_directory_books(conn: &Connection, directory_id: i64) -> Result<(), AppErrors> {
    let series = db_books::series_of_directory(conn, directory_id)?;
    Database::remove_entry_with_connection_based_on_columns::<BookMetadata>(
        conn,
        &[BookDatabaseColumns::DirectoryId],
        &[&directory_id],
        QuerySeparator::And,
    )?;
    for series_id in series {
        if db_books::books_in_series(conn, series_id)?.is_empty() {
            Database::remove_entry_with_connection::<BookSeriesMetadata>(conn, series_id)?;
        }
    }
    Ok(())
}

/// Merges series `series_id` into series `into_id` and answers the kept series as a library's
/// series list sends it. The merged series' books, libraries, reading modes, plans, scores and keys
/// move over, its fields fill only what the kept series leaves empty, and it is deleted. Merging a
/// series into itself is refused, and so is one that would mix audio books with other books: 409
/// `mixed_series`.
pub async fn merge_series(
    db: Arc<Database>,
    into_id: i64,
    series_id: i64,
) -> Result<WithId<SeriesSummary>, AppErrors> {
    if series_id == into_id {
        return Err(AppErrors::InvalidRequest);
    }
    db.transact(move |conn| {
        let merged = Database::get_entry_with_connection::<BookSeriesMetadata>(conn, series_id)?;
        let kept = Database::get_entry_with_connection::<BookSeriesMetadata>(conn, into_id)?;
        // The scan keeps each series to one kind, and finds an audio book's series among those.
        if db_books::book_kinds_in_series(conn, series_id, into_id)? > 1 {
            return Err(CatalogError::MixedSeries.into());
        }

        // Before the delete below, which `books.series` (`ON DELETE RESTRICT`) would refuse.
        for book_id in db_books::books_in_series(conn, series_id)? {
            Database::update_value_with_connection::<BookMetadata>(
                conn,
                BookDatabaseColumns::Series,
                &into_id,
                book_id,
            )?;
        }
        let libraries = db_books::libraries_per_series(conn)?
            .remove(&series_id)
            .unwrap_or_default();
        for library_id in libraries {
            if !db_books::library_holds_series(conn, library_id, into_id)? {
                Database::insert_with_connection(
                    conn,
                    &SeriesLibraryConnection {
                        series_id: into_id,
                        library_id,
                    },
                )?;
            }
        }
        db_reading_modes::carry_over(conn, series_id, into_id)?;
        db_plan_to_read::carry_over(conn, series_id, into_id)?;
        db_series_scores::carry_over(conn, series_id, into_id)?;
        fill_empty_fields(conn, into_id, &kept, &merged)?;
        take_over_keys(conn, series_id, into_id, &kept, &merged)?;
        Database::remove_entry_with_connection::<BookSeriesMetadata>(conn, series_id)?;
        series_summary(conn, into_id)
    })
    .await
}

/// Gives the kept series the merged one's description, cover and release years where it has none,
/// each still set by hand if it was.
fn fill_empty_fields(
    conn: &Connection,
    into_id: i64,
    kept: &BookSeriesMetadata,
    merged: &BookSeriesMetadata,
) -> Result<(), AppErrors> {
    let mut marks = kept.hand_edited.clone();
    let mut take_marks = |fields: &[HandField]| {
        for field in fields {
            marks.set(*field, merged.hand_edited.contains(*field));
        }
    };
    let mut columns = Vec::new();
    let mut values: Vec<&dyn ToSql> = Vec::new();
    if kept.description.is_none() && merged.description.is_some() {
        columns.push(SeriesDatabaseColumns::Description);
        values.push(&merged.description);
        take_marks(&[HandField::Description]);
    }
    if kept.cover_image.is_none() && merged.cover_image.is_some() {
        columns.push(SeriesDatabaseColumns::CoverImage);
        values.push(&merged.cover_image);
        take_marks(&[HandField::Cover]);
    }
    // As a pair: the kept series' first year with the merged one's last could be out of order.
    let kept_has_years = kept.start_release_year.is_some() || kept.end_release_year.is_some();
    let merged_has_years = merged.start_release_year.is_some() || merged.end_release_year.is_some();
    if !kept_has_years && merged_has_years {
        columns.push(SeriesDatabaseColumns::StartReleaseYear);
        values.push(&merged.start_release_year);
        columns.push(SeriesDatabaseColumns::EndReleaseYear);
        values.push(&merged.end_release_year);
        take_marks(&[HandField::StartReleaseYear, HandField::EndReleaseYear]);
    }
    let marks = marks.stored();
    if !columns.is_empty() {
        columns.push(SeriesDatabaseColumns::HandEdited);
        values.push(&marks);
        Database::update_multiple_values_with_connection::<BookSeriesMetadata>(
            conn, &columns, &values, into_id,
        )?;
    }
    Ok(())
}

/// Gives the kept series every key the merged one answers to that it doesn't answer to already.
fn take_over_keys(
    conn: &Connection,
    series_id: i64,
    into_id: i64,
    kept: &BookSeriesMetadata,
    merged: &BookSeriesMetadata,
) -> Result<(), AppErrors> {
    let mut known: BTreeSet<String> = db_books::extra_match_keys(conn, into_id)?
        .into_iter()
        .collect();
    known.insert(kept.match_key.clone());
    let mut keys = db_books::extra_match_keys(conn, series_id)?;
    keys.push(merged.match_key.clone());
    for match_key in keys {
        if known.insert(match_key.clone()) {
            Database::insert_with_connection(
                conn,
                &SeriesMatchKey {
                    series_id: into_id,
                    match_key,
                },
            )?;
        }
    }
    Ok(())
}

/// The series shows the cover of one of its books, a cover set by hand. A book of another series,
/// or one without a cover, is refused.
pub async fn choose_series_cover(
    db: Arc<Database>,
    series_id: i64,
    book_id: i64,
) -> Result<(), AppErrors> {
    db.transact(move |conn| {
        let series = Database::get_entry_with_connection::<BookSeriesMetadata>(conn, series_id)?;
        let cover = match Database::get_entry_with_connection::<BookMetadata>(conn, book_id) {
            Ok(book) if book.series == Some(series_id) => book.cover_image,
            Ok(_) | Err(DatabaseError::EntryNotFound) => None,
            Err(error) => return Err(error.into()),
        };
        let cover = cover.ok_or(AppErrors::InvalidRequest)?;
        store_series_cover(conn, series, series_id, Some(cover))
    })
    .await
}

/// The series shows its automatic cover again, and its cover is no longer set by hand.
pub async fn reset_series_cover(db: Arc<Database>, series_id: i64) -> Result<(), AppErrors> {
    db.transact(move |conn| {
        let series = Database::get_entry_with_connection::<BookSeriesMetadata>(conn, series_id)?;
        store_series_cover(conn, series, series_id, None)
    })
    .await
}

/// The library shows the cover one of its series shows now — its own, or the one it falls back
/// to — and keeps that picture when the series' cover changes later. A series the library
/// doesn't hold, or one without a cover, is refused.
pub async fn choose_library_cover(
    db: Arc<Database>,
    library_id: i64,
    series_id: i64,
) -> Result<(), AppErrors> {
    db.transact(move |conn| {
        Database::get_entry_with_connection::<LibraryMetadata>(conn, library_id)?;
        if !db_books::library_holds_series(conn, library_id, series_id)? {
            return Err(AppErrors::InvalidRequest);
        }
        let cover = covers::series_cover(conn, series_id)?.ok_or(AppErrors::InvalidRequest)?;
        store_library_cover(conn, library_id, Some(cover))
    })
    .await
}

/// The library shows its automatic cover again.
pub async fn reset_library_cover(db: Arc<Database>, library_id: i64) -> Result<(), AppErrors> {
    db.transact(move |conn| {
        Database::get_entry_with_connection::<LibraryMetadata>(conn, library_id)?;
        store_library_cover(conn, library_id, None)
    })
    .await
}

/// Stores the cover file a series shows, marked set by hand; `None` leaves it to the automatic one
/// and clears the mark.
fn store_series_cover(
    conn: &Connection,
    series: BookSeriesMetadata,
    series_id: i64,
    cover: Option<String>,
) -> Result<(), AppErrors> {
    let mut marks = series.hand_edited;
    marks.set(HandField::Cover, cover.is_some());
    Database::update_multiple_values_with_connection::<BookSeriesMetadata>(
        conn,
        &[
            SeriesDatabaseColumns::CoverImage,
            SeriesDatabaseColumns::HandEdited,
        ],
        &[&cover, &marks.stored()],
        series_id,
    )?;
    Ok(())
}

/// Stores the cover file a library shows; `None` leaves it to the automatic one.
fn store_library_cover(
    conn: &Connection,
    library_id: i64,
    cover: Option<String>,
) -> Result<(), AppErrors> {
    Database::update_multiple_values_with_connection::<BookLibraryMetadata>(
        conn,
        &[BookLibraryDatabaseColumns::CoverImage],
        &[&cover],
        library_id,
    )?;
    Ok(())
}

/// `DatabaseError::EntryNotFound` unless both the library and the series exist.
fn existing(conn: &Connection, library_id: i64, series_id: i64) -> Result<(), DatabaseError> {
    Database::get_entry_with_connection::<LibraryMetadata>(conn, library_id)?;
    Database::get_entry_with_connection::<BookSeriesMetadata>(conn, series_id)?;
    Ok(())
}

/// The series and its number of books, as an admin's change to it answers.
fn series_summary(conn: &Connection, series_id: i64) -> Result<WithId<SeriesSummary>, AppErrors> {
    let series = Database::get_entry_with_connection::<BookSeriesMetadata>(conn, series_id)?;
    let book_count = db_books::books_in_series(conn, series_id)?.len() as i64;
    Ok(WithId {
        id: series_id,
        data: SeriesSummary::new(series, book_count),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{metadata::MetadataProvider, test_support::books_modules};
    use bookserver_core::{
        data_models::library_model::{LibraryAnswer, NewLibrary},
        error_types::LibraryError,
        modules::Modules,
        routes::{
            directory_management,
            libraries::{self, MAX_DESCRIPTION_CHARS},
        },
        test_support::{json_object, module_error, TempDatabase},
    };

    /// A comics library named `name`, made through the core's model; its id.
    fn add_library(temp: &TempDatabase, name: &str) -> i64 {
        temp.db
            .insert(&LibraryMetadata {
                name: name.to_string(),
                library_type: LibraryType::Comics,
                description: None,
                is_sensitive: false,
            })
            .unwrap()
    }

    /// A library of `library_type` made through the core with books registered, as
    /// `POST /libraries` makes one; its answer.
    async fn created(temp: &TempDatabase, name: &str, library_type: LibraryType) -> LibraryAnswer {
        let new = NewLibrary {
            name: name.to_string(),
            library_type,
            description: Some("Picked by hand".to_string()),
        };
        libraries::create_library(
            temp.db.clone(),
            books_modules(),
            bookserver_core::modules::ModuleSwitches::default(),
            0,
            new,
        )
        .await
        .unwrap()
    }

    /// `body` sent as `PATCH /libraries/{id}` with books registered.
    async fn changed(
        temp: &TempDatabase,
        id: i64,
        body: serde_json::Value,
    ) -> Result<LibraryAnswer, AppErrors> {
        libraries::change_library(
            temp.db.clone(),
            books_modules(),
            bookserver_core::modules::ModuleSwitches::default(),
            0,
            id,
            json_object(body),
        )
        .await
    }

    fn id(answer: &LibraryAnswer) -> i64 {
        answer.0["id"].as_i64().unwrap()
    }

    fn stored_books(temp: &TempDatabase, id: i64) -> BookLibraryMetadata {
        temp.db.get_entry::<BookLibraryMetadata>(id).unwrap()
    }

    fn add_series_row(temp: &TempDatabase, name: &str) -> i64 {
        temp.db
            .setup_new_transaction(|conn| {
                conn.execute("INSERT INTO series (name) VALUES (?1)", [name])
                    .unwrap();
                Ok(conn.last_insert_rowid())
            })
            .unwrap()
    }

    /// The ids of a series' books, in reading order.
    fn books_in(temp: &TempDatabase, series_id: i64) -> Vec<i64> {
        temp.db
            .read_now(|conn| Ok(db_books::books_in_series(conn, series_id)?))
            .unwrap()
    }

    fn linked_libraries(temp: &TempDatabase, series_id: i64) -> Vec<i64> {
        temp.db
            .setup_new_transaction(|conn| {
                Ok(db_books::libraries_per_series(conn)?
                    .remove(&series_id)
                    .unwrap_or_default())
            })
            .unwrap()
    }

    #[tokio::test]
    async fn a_new_library_searches_no_adult_entries_until_a_change_turns_it_on() {
        let temp = TempDatabase::open();
        let created = created(&temp, "Manga", LibraryType::Comics).await;
        let id = id(&created);
        assert_eq!(created.0["adult_metadata"], false);
        assert_eq!(created.0["series_count"], 0, "it holds no series yet");
        let toggle = |on: bool| changed(&temp, id, serde_json::json!({ "adult_metadata": on }));

        let on = toggle(true).await.unwrap();
        assert_eq!(on.0["adult_metadata"], true);
        assert_eq!(on.0["name"], "Manga", "nothing else changes");
        assert_eq!(on.0["description"], "Picked by hand");
        assert!(stored_books(&temp, id).adult_metadata);
        let core = temp.db.get_entry::<LibraryMetadata>(id).unwrap();
        assert!(!core.is_sensitive, "a different switch");

        let off = toggle(false).await.unwrap();
        assert_eq!(off.0["adult_metadata"], false);
        assert!(!stored_books(&temp, id).adult_metadata);
    }

    #[tokio::test]
    async fn a_change_naming_none_of_books_fields_leaves_them_as_they_are() {
        let temp = TempDatabase::open();
        let id = id(&created(&temp, "Manga", LibraryType::Manga).await);
        changed(
            &temp,
            id,
            serde_json::json!({ "adult_metadata": true, "metadata_provider": "mangadex" }),
        )
        .await
        .unwrap();

        let marked = changed(
            &temp,
            id,
            serde_json::json!({ "is_sensitive": true, "name": "Mine" }),
        )
        .await
        .unwrap();

        assert_eq!(marked.0["is_sensitive"], true);
        assert_eq!(marked.0["adult_metadata"], true, "a different switch");
        assert_eq!(marked.0["metadata_provider"], "mangadex");
        assert_eq!(
            stored_books(&temp, id),
            BookLibraryMetadata {
                cover_image: None,
                adult_metadata: true,
                metadata_provider: Some(MetadataProvider::MangaDex),
            }
        );
    }

    #[tokio::test]
    async fn a_provider_is_chosen_from_the_types_own_and_null_goes_back_to_the_default() {
        let temp = TempDatabase::open();
        let created = created(&temp, "Manga", LibraryType::Manga).await;
        let id = id(&created);
        assert_eq!(
            created.0["metadata_provider"], "anilist",
            "its type's default"
        );
        assert_eq!(
            stored_books(&temp, id).metadata_provider,
            None,
            "none chosen"
        );
        let change = |provider: Option<&str>| {
            changed(
                &temp,
                id,
                serde_json::json!({ "metadata_provider": provider }),
            )
        };

        let chosen = change(Some("anilist")).await.unwrap();
        assert_eq!(chosen.0["metadata_provider"], "anilist");
        assert_eq!(chosen.0["name"], "Manga", "nothing else changes");
        assert_eq!(
            stored_books(&temp, id).metadata_provider,
            Some(MetadataProvider::AniList)
        );

        let refused = change(Some("openlibrary")).await;
        assert!(
            matches!(
                module_error::<MetadataError>(&refused),
                Some(MetadataError::InvalidProvider)
            ),
            "a manga library has no Open Library"
        );
        assert_eq!(
            stored_books(&temp, id).metadata_provider,
            Some(MetadataProvider::AniList),
            "a refused change stores nothing"
        );

        let reset = change(None).await.unwrap();
        assert_eq!(reset.0["metadata_provider"], "anilist");
        assert_eq!(stored_books(&temp, id).metadata_provider, None);
    }

    #[tokio::test]
    async fn a_type_change_drops_a_chosen_provider_the_new_type_lacks_and_checks_a_new_one() {
        let temp = TempDatabase::open();
        let id = id(&created(&temp, "Mixed", LibraryType::Manga).await);
        changed(
            &temp,
            id,
            serde_json::json!({ "metadata_provider": "anilist" }),
        )
        .await
        .unwrap();

        let retyped = changed(&temp, id, serde_json::json!({ "library_type": "books" }))
            .await
            .unwrap();
        assert_eq!(retyped.0["metadata_provider"], "openlibrary");
        assert_eq!(
            stored_books(&temp, id).metadata_provider,
            None,
            "AniList dropped"
        );

        let both = changed(
            &temp,
            id,
            serde_json::json!({ "library_type": "manga", "metadata_provider": "anilist" }),
        )
        .await
        .unwrap();
        assert_eq!(both.0["library_type"], "manga");
        assert_eq!(
            stored_books(&temp, id).metadata_provider,
            Some(MetadataProvider::AniList),
            "checked against the new type, not the old"
        );

        let refused = changed(
            &temp,
            id,
            serde_json::json!({ "library_type": "documents", "metadata_provider": "anilist" }),
        )
        .await;
        assert!(matches!(
            module_error::<MetadataError>(&refused),
            Some(MetadataError::InvalidProvider)
        ));
        let stored = temp.db.get_entry::<LibraryMetadata>(id).unwrap();
        assert_eq!(stored.library_type, LibraryType::Manga, "nothing stored");

        let documents = changed(
            &temp,
            id,
            serde_json::json!({ "library_type": "documents" }),
        )
        .await
        .unwrap();
        assert_eq!(
            documents.0["metadata_provider"],
            serde_json::Value::Null,
            "no provider covers it"
        );
        assert_eq!(stored_books(&temp, id).metadata_provider, None);
    }

    #[tokio::test]
    async fn adding_a_series_twice_links_it_once_and_removing_it_keeps_the_series() {
        let temp = TempDatabase::open();
        let library = add_library(&temp, "Favourites");
        let berserk = add_series_row(&temp, "berserk");

        add_series(temp.db.clone(), library, berserk).await.unwrap();
        add_series(temp.db.clone(), library, berserk).await.unwrap();
        assert_eq!(linked_libraries(&temp, berserk), [library]);

        remove_series(temp.db.clone(), library, berserk)
            .await
            .unwrap();
        assert_eq!(linked_libraries(&temp, berserk), Vec::<i64>::new());
        assert!(temp.db.get_entry::<BookSeriesMetadata>(berserk).is_ok());

        // Removing a series the library doesn't hold changes nothing and is no error.
        remove_series(temp.db.clone(), library, berserk)
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn adding_or_removing_with_an_unknown_library_or_series_answers_not_found() {
        let temp = TempDatabase::open();
        let library = add_library(&temp, "Favourites");
        let berserk = add_series_row(&temp, "berserk");

        for (library_id, series_id) in [(library + 1, berserk), (library, berserk + 1)] {
            let added = add_series(temp.db.clone(), library_id, series_id).await;
            let removed = remove_series(temp.db.clone(), library_id, series_id).await;
            for result in [added, removed] {
                assert!(
                    matches!(
                        result,
                        Err(AppErrors::Database(DatabaseError::EntryNotFound))
                    ),
                    "library {library_id}, series {series_id}"
                );
            }
        }
    }

    fn add_book_row(temp: &TempDatabase, series_id: i64, file_path: &str) {
        temp.db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "INSERT INTO books (title, author, format, language, tags, file_path, series) \
                     VALUES ('Berserk', 'Kentaro Miura', 'cbz', 'ja', '', ?1, ?2)",
                    rusqlite::params![file_path, series_id],
                )
                .unwrap();
                Ok(())
            })
            .unwrap();
    }

    fn series_changes(
        name: Option<&str>,
        description: Option<Option<&str>>,
        start_release_year: Option<Option<i64>>,
        end_release_year: Option<Option<i64>>,
    ) -> SeriesChanges {
        SeriesChanges {
            name: name.map(String::from),
            description: description.map(|text| text.map(String::from)),
            start_release_year,
            end_release_year,
            is_sensitive: None,
        }
    }

    #[tokio::test]
    async fn a_series_change_touches_only_its_fields_and_null_clears_them() {
        let temp = TempDatabase::open();
        let berserk = add_series_row(&temp, "berserk");
        add_book_row(&temp, berserk, "/books/Berserk v01.cbz");
        let change = |changes| change_series(temp.db.clone(), berserk, changes);

        let renamed = change(series_changes(Some(" Berserk "), None, None, None))
            .await
            .unwrap();
        assert_eq!(renamed.id, berserk);
        assert_eq!(renamed.data.name, "Berserk");
        assert_eq!(renamed.data.book_count, 1);

        let described = change(series_changes(
            None,
            Some(Some("Dark fantasy")),
            Some(Some(1989)),
            Some(Some(2021)),
        ))
        .await
        .unwrap();
        assert_eq!(described.data.name, "Berserk");
        assert_eq!(described.data.description.as_deref(), Some("Dark fantasy"));
        assert_eq!(described.data.start_release_year, Some(1989));
        assert_eq!(described.data.end_release_year, Some(2021));

        let cleared = change(series_changes(None, Some(None), Some(None), None))
            .await
            .unwrap();
        assert_eq!(cleared.data.description, None);
        assert_eq!(cleared.data.start_release_year, None);
        assert_eq!(
            cleared.data.end_release_year,
            Some(2021),
            "left out, so kept"
        );
    }

    fn series_marks(temp: &TempDatabase, series_id: i64) -> String {
        temp.db
            .setup_new_transaction(|conn| {
                Ok(Database::get_entry_with_connection::<BookSeriesMetadata>(
                    conn, series_id,
                )?)
            })
            .unwrap()
            .hand_edited
            .stored()
    }

    #[tokio::test]
    async fn a_description_or_year_sent_is_set_by_hand_until_null_or_a_blank_one_clears_it() {
        let temp = TempDatabase::open();
        let berserk = add_series_row(&temp, "berserk");
        let change = |changes| change_series(temp.db.clone(), berserk, changes);

        change(series_changes(
            Some("Berserk"),
            Some(Some("Dark fantasy")),
            Some(Some(1989)),
            Some(Some(2021)),
        ))
        .await
        .unwrap();
        assert_eq!(
            series_marks(&temp, berserk),
            "description,start_release_year,end_release_year",
            "no scan or match writes a name, so it carries no mark"
        );

        let cleared = change(series_changes(None, Some(Some(" \n ")), None, Some(None)))
            .await
            .unwrap();
        assert_eq!(
            cleared.data.description, None,
            "a blank description is cleared, not stored"
        );
        assert_eq!(cleared.data.start_release_year, Some(1989));
        assert_eq!(series_marks(&temp, berserk), "start_release_year");

        change(series_changes(None, None, Some(None), None))
            .await
            .unwrap();
        assert_eq!(series_marks(&temp, berserk), "");
    }

    /// Changes only the series' sensitive flag.
    fn sensitive_series(on: bool) -> SeriesChanges {
        SeriesChanges {
            is_sensitive: Some(on),
            ..series_changes(None, None, None, None)
        }
    }

    #[tokio::test]
    async fn a_series_is_marked_sensitive_and_unmarked_and_nothing_else_changes() {
        let temp = TempDatabase::open();
        let berserk = add_series_row(&temp, "berserk");
        let change = |changes| change_series(temp.db.clone(), berserk, changes);
        change(series_changes(
            Some("Berserk"),
            Some(Some("Dark fantasy")),
            Some(Some(1989)),
            None,
        ))
        .await
        .unwrap();
        let stored =
            |temp: &TempDatabase| temp.db.get_entry::<BookSeriesMetadata>(berserk).unwrap();
        assert!(!stored(&temp).is_sensitive, "a series starts open");

        let marked = change(sensitive_series(true)).await.unwrap();
        assert_eq!(marked.data.name, "Berserk", "nothing else changes");
        assert_eq!(marked.data.description.as_deref(), Some("Dark fantasy"));
        assert_eq!(marked.data.start_release_year, Some(1989));
        assert!(stored(&temp).is_sensitive);
        assert_eq!(
            series_marks(&temp, berserk),
            "description,start_release_year",
            "no scan or match writes the flag, so it carries no mark"
        );

        change(sensitive_series(false)).await.unwrap();
        assert!(!stored(&temp).is_sensitive);
    }

    #[tokio::test]
    async fn a_series_or_its_library_marked_sensitive_by_a_change_is_refused_a_lookup() {
        let temp = TempDatabase::open();
        // A comics library looks its series up through Wikidata, which needs no key.
        let library = add_library(&temp, "Comics");
        let saga = add_series_row(&temp, "saga");
        add_series(temp.db.clone(), library, saga).await.unwrap();
        let cleared = || {
            temp.db
                .clone()
                .read(move |conn| crate::metadata::clear(conn, saga).map(|_| ()))
        };
        let refused = |result: Result<(), AppErrors>| {
            matches!(
                module_error::<MetadataError>(&result),
                Some(MetadataError::SensitiveItem)
            )
        };
        let mark_library = |on: bool| {
            libraries::change_library(
                temp.db.clone(),
                Modules::default(),
                bookserver_core::modules::ModuleSwitches::default(),
                0,
                library,
                json_object(serde_json::json!({ "is_sensitive": on })),
            )
        };
        assert!(cleared().await.is_ok(), "open, so it may be looked up");

        change_series(temp.db.clone(), saga, sensitive_series(true))
            .await
            .unwrap();
        assert!(refused(cleared().await), "by its own flag");
        change_series(temp.db.clone(), saga, sensitive_series(false))
            .await
            .unwrap();
        assert!(cleared().await.is_ok(), "unmarked, it may be again");

        mark_library(true).await.unwrap();
        assert!(refused(cleared().await), "by its library's flag");
        mark_library(false).await.unwrap();
        assert!(cleared().await.is_ok());
    }

    #[tokio::test]
    async fn release_years_outside_1_to_9999_or_out_of_order_are_refused() {
        let temp = TempDatabase::open();
        let berserk = add_series_row(&temp, "berserk");
        let change = |start, end| {
            change_series(
                temp.db.clone(),
                berserk,
                series_changes(None, None, start, end),
            )
        };
        change(Some(Some(1989)), Some(Some(2021))).await.unwrap();

        for (start, end) in [
            (Some(Some(0)), None),
            (Some(Some(-5)), None),
            (None, Some(Some(10_000))),
            (Some(Some(2000)), Some(Some(1999))),
            // A year sent alone is compared with the other one as it is stored.
            (Some(Some(2022)), None),
            (None, Some(Some(1988))),
        ] {
            let result = change(start, end).await;
            assert!(
                matches!(
                    module_error::<CatalogError>(&result),
                    Some(CatalogError::InvalidReleaseYears)
                ),
                "{start:?} {end:?}"
            );
        }
        let stored = temp.db.get_entry::<BookSeriesMetadata>(berserk).unwrap();
        assert_eq!(
            (stored.start_release_year, stored.end_release_year),
            (Some(1989), Some(2021)),
            "a refused change changes nothing"
        );

        let same_year = change(Some(Some(1)), Some(Some(1))).await.unwrap();
        assert_eq!(same_year.data.start_release_year, Some(1));
        let last_year = change(None, Some(Some(9999))).await.unwrap();
        assert_eq!(last_year.data.end_release_year, Some(9999));
    }

    #[tokio::test]
    async fn a_series_change_without_fields_a_bad_name_or_an_unknown_series_is_refused() {
        let temp = TempDatabase::open();
        let berserk = add_series_row(&temp, "berserk");
        let change = |series_id, changes| change_series(temp.db.clone(), series_id, changes);

        let empty = change(berserk, series_changes(None, None, None, None)).await;
        assert!(matches!(empty, Err(AppErrors::InvalidRequest)));

        let blank = change(berserk, series_changes(Some("  "), None, None, None)).await;
        assert!(matches!(
            blank,
            Err(AppErrors::Library(LibraryError::InvalidName))
        ));

        let unknown = change(
            berserk + 1,
            series_changes(Some("Monster"), None, None, None),
        )
        .await;
        assert!(matches!(
            unknown,
            Err(AppErrors::Database(DatabaseError::EntryNotFound))
        ));
    }

    #[tokio::test]
    async fn only_a_series_without_books_is_deleted_with_its_links_and_reading_modes() {
        let temp = TempDatabase::open();
        let library = add_library(&temp, "Favourites");
        let berserk = add_series_row(&temp, "berserk");
        let monster = add_series_row(&temp, "monster");
        add_book_row(&temp, berserk, "/books/Berserk v01.cbz");
        for series_id in [berserk, monster] {
            add_series(temp.db.clone(), library, series_id)
                .await
                .unwrap();
        }
        temp.db
            .setup_new_transaction(|conn| {
                let alice = bookserver_core::test_support::insert_user(conn, "alice");
                conn.execute(
                    "INSERT INTO reading_modes (user_id, series_id, mode) VALUES (?1, ?2, 'rtl')",
                    [alice, monster],
                )
                .unwrap();
                Ok(())
            })
            .unwrap();

        let refused = delete_series(temp.db.clone(), berserk).await;
        assert!(matches!(
            module_error::<CatalogError>(&refused),
            Some(CatalogError::SeriesNotEmpty)
        ));
        assert!(temp.db.get_entry::<BookSeriesMetadata>(berserk).is_ok());
        assert_eq!(linked_libraries(&temp, berserk), [library]);

        delete_series(temp.db.clone(), monster).await.unwrap();
        assert!(temp.db.get_entry::<BookSeriesMetadata>(monster).is_err());
        assert_eq!(linked_libraries(&temp, monster), Vec::<i64>::new());
        let modes: i64 = temp
            .db
            .setup_new_transaction(|conn| {
                Ok(conn
                    .query_row("SELECT COUNT(*) FROM reading_modes", [], |row| row.get(0))
                    .unwrap())
            })
            .unwrap();
        assert_eq!(modes, 0, "the deleted series' reading mode goes with it");

        let again = delete_series(temp.db.clone(), monster).await;
        assert!(matches!(
            again,
            Err(AppErrors::Database(DatabaseError::EntryNotFound))
        ));
    }

    #[tokio::test]
    async fn removing_a_directory_removes_its_books_and_the_series_they_leave_empty() {
        let temp = TempDatabase::open();
        let only_here = add_series_row(&temp, "Berserk");
        let shared = add_series_row(&temp, "Saga");
        let elsewhere = add_series_row(&temp, "Monster");
        let empty = add_series_row(&temp, "Empty");
        let (manga, comics) = temp
            .db
            .setup_new_transaction(|conn| {
                let directory = |path: &str| {
                    conn.execute("INSERT INTO directories (path) VALUES (?1)", [path])
                        .unwrap();
                    conn.last_insert_rowid()
                };
                let (manga, comics) = (directory("/manga"), directory("/comics"));
                for (path, series, directory) in [
                    ("/manga/Berserk v01.cbz", only_here, manga),
                    ("/manga/Saga v01.cbz", shared, manga),
                    ("/comics/Saga v02.cbz", shared, comics),
                    ("/comics/Monster v01.cbz", elsewhere, comics),
                ] {
                    conn.execute(
                        "INSERT INTO books (title, author, format, language, tags, file_path, \
                         series, directory_id) \
                         VALUES ('Book', 'Unknown Author', 'cbz', 'ja', '', ?1, ?2, ?3)",
                        rusqlite::params![path, series, directory],
                    )
                    .unwrap();
                }
                let alice = bookserver_core::test_support::insert_user(conn, "alice");
                conn.execute(
                    "INSERT INTO reading_modes (user_id, series_id, mode) VALUES (?1, ?2, 'rtl')",
                    [alice, only_here],
                )
                .unwrap();
                Ok((manga, comics))
            })
            .unwrap();

        directory_management::remove_directory(temp.db.clone(), books_modules(), manga)
            .await
            .unwrap();

        fn column<T: rusqlite::types::FromSql>(temp: &TempDatabase, sql: &str) -> Vec<T> {
            temp.db
                .read_now(|conn| {
                    Ok(conn
                        .prepare(sql)
                        .unwrap()
                        .query_map([], |row| row.get(0))
                        .unwrap()
                        .collect::<Result<_, _>>()
                        .unwrap())
                })
                .unwrap()
        }
        assert_eq!(
            column::<String>(&temp, "SELECT file_path FROM books ORDER BY file_path"),
            ["/comics/Monster v01.cbz", "/comics/Saga v02.cbz"]
        );
        assert_eq!(
            column::<i64>(&temp, "SELECT id FROM series ORDER BY id"),
            [shared, elsewhere, empty],
            "only the series it emptied go"
        );
        assert!(
            column::<i64>(&temp, "SELECT series_id FROM reading_modes").is_empty(),
            "with their reading modes"
        );
        assert_eq!(column::<i64>(&temp, "SELECT id FROM directories"), [comics]);
    }

    /// A series row with these fields; answers its id.
    fn add_full_series(
        temp: &TempDatabase,
        description: Option<&str>,
        cover: Option<&str>,
        years: (Option<i64>, Option<i64>),
    ) -> i64 {
        temp.db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "INSERT INTO series (name, description, cover_image, start_release_year, \
                     end_release_year) VALUES ('Hellboy', ?1, ?2, ?3, ?4)",
                    rusqlite::params![description, cover, years.0, years.1],
                )
                .unwrap();
                Ok(conn.last_insert_rowid())
            })
            .unwrap()
    }

    /// A series row found by `key` and by each of `extra_keys`; answers its id.
    fn add_keyed_series(temp: &TempDatabase, key: &str, extra_keys: &[&str]) -> i64 {
        temp.db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "INSERT INTO series (name, match_key) VALUES (?1, ?1)",
                    [key],
                )
                .unwrap();
                let id = conn.last_insert_rowid();
                for extra in extra_keys {
                    conn.execute(
                        "INSERT INTO series_match_keys (series_id, match_key) VALUES (?1, ?2)",
                        rusqlite::params![id, extra],
                    )
                    .unwrap();
                }
                Ok(id)
            })
            .unwrap()
    }

    #[tokio::test]
    async fn a_merge_moves_books_libraries_and_reading_modes_and_deletes_the_merged_series() {
        let temp = TempDatabase::open();
        let manga = add_library(&temp, "Manga");
        let favourites = add_library(&temp, "Favourites");
        let merged = add_series_row(&temp, "hellboybprd");
        let kept = add_series_row(&temp, "Hellboy BPRD");
        add_book_row(&temp, merged, "/books/lower/v10.cbz");
        add_book_row(&temp, merged, "/books/lower/v11.cbz");
        add_book_row(&temp, kept, "/books/upper/v10.cbz");
        for (library, series_id) in [(manga, merged), (favourites, merged), (favourites, kept)] {
            add_series(temp.db.clone(), library, series_id)
                .await
                .unwrap();
        }
        let (alice, bob) = temp
            .db
            .setup_new_transaction(|conn| {
                let alice = bookserver_core::test_support::insert_user(conn, "alice");
                let bob = bookserver_core::test_support::insert_user(conn, "bob");
                for (user_id, series_id, mode) in [
                    (alice, merged, "rtl"),
                    (bob, merged, "rtl"),
                    (bob, kept, "ltr"),
                ] {
                    conn.execute(
                        "INSERT INTO reading_modes (user_id, series_id, mode) VALUES (?1, ?2, ?3)",
                        rusqlite::params![user_id, series_id, mode],
                    )
                    .unwrap();
                }
                Ok((alice, bob))
            })
            .unwrap();

        let answer = merge_series(temp.db.clone(), kept, merged).await.unwrap();

        assert_eq!(answer.id, kept);
        assert_eq!(answer.data.name, "Hellboy BPRD");
        assert_eq!(answer.data.book_count, 3);
        assert_eq!(books_in(&temp, kept).len(), 3);
        assert!(matches!(
            temp.db.get_entry::<BookSeriesMetadata>(merged),
            Err(DatabaseError::EntryNotFound)
        ));
        assert_eq!(linked_libraries(&temp, kept), [manga, favourites]);
        assert_eq!(linked_libraries(&temp, merged), Vec::<i64>::new());
        let modes: Vec<(i64, i64, String)> = temp
            .db
            .setup_new_transaction(|conn| {
                Ok(conn
                    .prepare(
                        "SELECT user_id, series_id, mode FROM reading_modes \
                         ORDER BY user_id, series_id",
                    )
                    .unwrap()
                    .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
                    .unwrap()
                    .collect::<Result<_, _>>()
                    .unwrap())
            })
            .unwrap();
        assert_eq!(
            modes,
            [
                (alice, kept, "rtl".to_string()),
                (bob, kept, "ltr".to_string()),
            ],
            "alice's mode moved over; bob's own choice for the kept series stayed"
        );
    }

    #[tokio::test]
    async fn a_merge_carries_plans_over_at_their_time_and_keeps_the_kept_series_own() {
        let temp = TempDatabase::open();
        let merged = add_series_row(&temp, "hellboybprd");
        let kept = add_series_row(&temp, "Hellboy BPRD");
        add_book_row(&temp, merged, "/books/lower/v10.cbz");
        let (alice, bob, carol) = temp
            .db
            .setup_new_transaction(|conn| {
                let alice = bookserver_core::test_support::insert_user(conn, "alice");
                let bob = bookserver_core::test_support::insert_user(conn, "bob");
                let carol = bookserver_core::test_support::insert_user(conn, "carol");
                for (user_id, series_id, added_at) in
                    [(alice, merged, 100), (bob, merged, 200), (bob, kept, 300)]
                {
                    conn.execute(
                        "INSERT INTO plan_to_read (user_id, series_id, added_at) \
                         VALUES (?1, ?2, ?3)",
                        rusqlite::params![user_id, series_id, added_at],
                    )
                    .unwrap();
                }
                Ok((alice, bob, carol))
            })
            .unwrap();

        merge_series(temp.db.clone(), kept, merged).await.unwrap();

        let plans: Vec<(i64, i64, i64)> = temp
            .db
            .read_now(|conn| {
                Ok(conn
                    .prepare(
                        "SELECT user_id, series_id, added_at FROM plan_to_read \
                         ORDER BY user_id, series_id",
                    )
                    .unwrap()
                    .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
                    .unwrap()
                    .collect::<Result<_, _>>()
                    .unwrap())
            })
            .unwrap();
        assert_eq!(
            plans,
            [(alice, kept, 100), (bob, kept, 300)],
            "alice's plan moved over at its time; bob's own for the kept series stayed; \
             the merged series' rows went with it"
        );
        assert!(!plans.iter().any(|(user_id, _, _)| *user_id == carol));
    }

    #[tokio::test]
    async fn a_merge_carries_scores_over_and_keeps_the_kept_series_own() {
        let temp = TempDatabase::open();
        let merged = add_series_row(&temp, "hellboybprd");
        let kept = add_series_row(&temp, "Hellboy BPRD");
        add_book_row(&temp, merged, "/books/lower/v10.cbz");
        let (alice, bob, carol) = temp
            .db
            .setup_new_transaction(|conn| {
                let alice = bookserver_core::test_support::insert_user(conn, "alice");
                let bob = bookserver_core::test_support::insert_user(conn, "bob");
                let carol = bookserver_core::test_support::insert_user(conn, "carol");
                for (user_id, series_id, score) in
                    [(alice, merged, 6), (bob, merged, 2), (bob, kept, 9)]
                {
                    conn.execute(
                        "INSERT INTO series_scores (user_id, series_id, score) \
                         VALUES (?1, ?2, ?3)",
                        rusqlite::params![user_id, series_id, score],
                    )
                    .unwrap();
                }
                Ok((alice, bob, carol))
            })
            .unwrap();

        merge_series(temp.db.clone(), kept, merged).await.unwrap();

        let scores: Vec<(i64, i64, i64)> = temp
            .db
            .read_now(|conn| {
                Ok(conn
                    .prepare(
                        "SELECT user_id, series_id, score FROM series_scores \
                         ORDER BY user_id, series_id",
                    )
                    .unwrap()
                    .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
                    .unwrap()
                    .collect::<Result<_, _>>()
                    .unwrap())
            })
            .unwrap();
        assert_eq!(
            scores,
            [(alice, kept, 6), (bob, kept, 9)],
            "alice's score moved over; bob's own for the kept series stayed; the merged series' \
             rows went with it"
        );
        assert!(!scores.iter().any(|(user_id, _, _)| *user_id == carol));
    }

    #[tokio::test]
    async fn a_merge_keeps_every_checkpoint_and_the_arc_each_falls_under() {
        let temp = TempDatabase::open();
        let merged = add_series_row(&temp, "Berserk Deluxe");
        let kept = add_series_row(&temp, "Berserk");
        add_book_row(&temp, merged, "/books/deluxe/v01.cbz");
        add_book_row(&temp, merged, "/books/deluxe/v02.cbz");
        let (arc, sub_arc) = temp
            .db
            .setup_new_transaction(|conn| {
                let add = |file_path: &str, parent_id: Option<i64>| {
                    conn.execute(
                        "INSERT INTO checkpoints (book_id, position, name, parent_id) \
                         VALUES ((SELECT id FROM books WHERE file_path = ?1), 0, 'Arc', ?2)",
                        rusqlite::params![file_path, parent_id],
                    )
                    .unwrap();
                    conn.last_insert_rowid()
                };
                let arc = add("/books/deluxe/v01.cbz", None);
                Ok((arc, add("/books/deluxe/v02.cbz", Some(arc))))
            })
            .unwrap();

        merge_series(temp.db.clone(), kept, merged).await.unwrap();

        let timeline = crate::routes::checkpoints::checkpoints_of_series(temp.db.clone(), 1, kept)
            .await
            .unwrap();
        assert_eq!(
            timeline
                .iter()
                .map(|checkpoint| (checkpoint.id, checkpoint.data.parent_id))
                .collect::<Vec<_>>(),
            [(arc, None), (sub_arc, Some(arc))]
        );
    }

    #[tokio::test]
    async fn a_merge_keeps_the_kept_series_fields_and_fills_only_its_empty_ones() {
        let temp = TempDatabase::open();
        let without_years = add_full_series(&temp, None, Some("kept.png"), (None, None));
        let started = add_full_series(&temp, Some("Kept text"), None, (Some(2000), None));
        for kept in [without_years, started] {
            let merged = add_full_series(
                &temp,
                Some("Dark fantasy"),
                Some("merged.png"),
                (Some(1989), Some(2021)),
            );
            temp.db
                .setup_new_transaction(|conn| {
                    conn.execute("UPDATE series SET name = 'hellboy' WHERE id = ?1", [merged])
                        .unwrap();
                    Ok(())
                })
                .unwrap();
            merge_series(temp.db.clone(), kept, merged).await.unwrap();
        }
        let stored = |id| {
            let series = temp.db.get_entry::<BookSeriesMetadata>(id).unwrap();
            (
                series.name,
                series.description,
                series.cover_image,
                series.start_release_year,
                series.end_release_year,
            )
        };

        assert_eq!(
            stored(without_years),
            (
                "Hellboy".to_string(),
                Some("Dark fantasy".to_string()),
                Some("kept.png".to_string()),
                Some(1989),
                Some(2021)
            )
        );
        assert_eq!(
            stored(started),
            (
                "Hellboy".to_string(),
                Some("Kept text".to_string()),
                Some("merged.png".to_string()),
                Some(2000),
                None
            ),
            "years move only as a pair"
        );
    }

    fn mark(temp: &TempDatabase, series_id: i64, fields: &str) {
        temp.db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "UPDATE series SET hand_edited = ?1 WHERE id = ?2",
                    rusqlite::params![fields, series_id],
                )
                .unwrap();
                Ok(())
            })
            .unwrap();
    }

    #[tokio::test]
    async fn a_merge_carries_the_marks_of_what_it_fills_and_the_kept_series_keeps_its_own() {
        let temp = TempDatabase::open();
        let empty = add_full_series(&temp, None, None, (None, None));
        let merged = add_full_series(
            &temp,
            Some("Typed by hand"),
            Some("found.png"),
            (Some(1989), Some(2021)),
        );
        mark(&temp, merged, "description,start_release_year");
        merge_series(temp.db.clone(), empty, merged).await.unwrap();

        let typed = add_full_series(
            &temp,
            Some("Typed for the kept one"),
            None,
            (Some(2000), None),
        );
        mark(&temp, typed, "description");
        let merged = add_full_series(
            &temp,
            Some("Found online"),
            Some("chosen.png"),
            (Some(1989), Some(2021)),
        );
        mark(&temp, merged, "cover,start_release_year,end_release_year");
        merge_series(temp.db.clone(), typed, merged).await.unwrap();

        let stored = |id| {
            let series = temp.db.get_entry::<BookSeriesMetadata>(id).unwrap();
            (series.description, series.hand_edited.stored())
        };
        assert_eq!(
            stored(empty),
            (
                Some("Typed by hand".to_string()),
                "description,start_release_year".to_string()
            ),
            "the cover and the end year it took were never set by hand"
        );
        assert_eq!(
            stored(typed),
            (
                Some("Typed for the kept one".to_string()),
                "description,cover".to_string()
            ),
            "the years it didn't take bring no marks"
        );
    }

    #[tokio::test]
    async fn a_series_description_past_10_000_characters_is_refused() {
        let temp = TempDatabase::open();
        let longest = "é".repeat(MAX_DESCRIPTION_CHARS);
        let too_long = "x".repeat(MAX_DESCRIPTION_CHARS + 1);
        let berserk = add_series_row(&temp, "berserk");

        let refused = change_series(
            temp.db.clone(),
            berserk,
            series_changes(None, Some(Some(&too_long)), None, None),
        )
        .await;
        assert!(matches!(
            refused,
            Err(AppErrors::Library(LibraryError::InvalidDescription))
        ));
        let series = change_series(
            temp.db.clone(),
            berserk,
            series_changes(None, Some(Some(&longest)), None, None),
        )
        .await
        .unwrap();

        assert_eq!(
            series.data.description.as_deref(),
            Some(longest.as_str()),
            "characters are counted, not bytes"
        );
    }

    #[tokio::test]
    async fn a_merge_gives_the_kept_series_each_key_of_the_merged_one_once() {
        let temp = TempDatabase::open();
        let kept = add_keyed_series(&temp, "hellboy bprd", &["hellboybprd"]);
        let merged = add_keyed_series(&temp, "hellboybprd", &["hellboy-bprd", "hellboy bprd"]);

        merge_series(temp.db.clone(), kept, merged).await.unwrap();

        let keys = |series_id| {
            temp.db
                .setup_new_transaction(|conn| Ok(db_books::extra_match_keys(conn, series_id)?))
                .unwrap()
        };
        assert_eq!(
            keys(kept),
            ["hellboy-bprd", "hellboybprd"],
            "neither its own key nor one it had twice"
        );
        assert_eq!(keys(merged), Vec::<String>::new());
        let stored = temp.db.get_entry::<BookSeriesMetadata>(kept).unwrap();
        assert_eq!(stored.match_key, "hellboy bprd");
    }

    fn add_book_of_format(temp: &TempDatabase, series_id: i64, file_path: &str, format: &str) {
        add_book_row(temp, series_id, file_path);
        temp.db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "UPDATE books SET format = ?1 WHERE file_path = ?2",
                    rusqlite::params![format, file_path],
                )
                .unwrap();
                Ok(())
            })
            .unwrap();
    }

    #[tokio::test]
    async fn a_merge_that_would_mix_audio_books_with_other_books_is_refused_both_ways() {
        let temp = TempDatabase::open();
        let ebooks = add_series_row(&temp, "Dune");
        let audio = add_series_row(&temp, "dune");
        let folders = add_series_row(&temp, "DUNE");
        add_book_of_format(&temp, ebooks, "/books/Dune v01.epub", "epub");
        add_book_of_format(&temp, ebooks, "/books/Dune v02.cbz", "cbz");
        add_book_of_format(&temp, audio, "/books/Dune v01.m4b", "audio");
        add_book_of_format(&temp, folders, "/books/Dune v02", "audio_folder");

        for (into_id, series_id) in [(ebooks, audio), (audio, ebooks), (ebooks, folders)] {
            let mixed = merge_series(temp.db.clone(), into_id, series_id).await;
            assert!(
                matches!(
                    module_error::<CatalogError>(&mixed),
                    Some(CatalogError::MixedSeries)
                ),
                "into {into_id}, merging {series_id}: {mixed:?}"
            );
        }
        for (series_id, count) in [(ebooks, 2), (audio, 1), (folders, 1)] {
            assert_eq!(
                books_in(&temp, series_id).len(),
                count,
                "a refused merge changes nothing"
            );
        }

        let audio_only = merge_series(temp.db.clone(), audio, folders).await.unwrap();
        assert_eq!(
            audio_only.data.book_count, 2,
            "an .m4b and a folder of tracks are both audio"
        );
    }

    #[tokio::test]
    async fn an_empty_series_merges_with_either_kind_and_either_kind_into_it() {
        let temp = TempDatabase::open();
        let audio = add_series_row(&temp, "Dune");
        let ebooks = add_series_row(&temp, "Hyperion");
        add_book_of_format(&temp, audio, "/books/Dune v01.m4b", "audio");
        add_book_of_format(&temp, ebooks, "/books/Hyperion v01.epub", "epub");

        for kept in [audio, ebooks] {
            let empty = add_series_row(&temp, "Empty");
            merge_series(temp.db.clone(), kept, empty).await.unwrap();
            let empty_kept = add_series_row(&temp, "Kept empty");
            let moved = add_series_row(&temp, "Moved");
            let path = format!("/books/{kept} moved.m4b");
            add_book_of_format(
                &temp,
                moved,
                &path,
                if kept == audio { "audio" } else { "pdf" },
            );
            merge_series(temp.db.clone(), empty_kept, moved)
                .await
                .unwrap();
            assert_eq!(books_in(&temp, empty_kept).len(), 1);
        }
        let pair = (add_series_row(&temp, "A"), add_series_row(&temp, "B"));
        merge_series(temp.db.clone(), pair.0, pair.1).await.unwrap();
    }

    #[tokio::test]
    async fn merging_a_series_into_itself_or_with_an_unknown_one_is_refused() {
        let temp = TempDatabase::open();
        let kept = add_series_row(&temp, "Berserk");
        let merged = add_series_row(&temp, "berserk");
        add_book_row(&temp, merged, "/books/Berserk v01.cbz");

        let itself = merge_series(temp.db.clone(), merged, merged).await;
        assert!(matches!(itself, Err(AppErrors::InvalidRequest)));
        for (into_id, series_id) in [(kept, merged + 100), (kept + 100, merged)] {
            let unknown = merge_series(temp.db.clone(), into_id, series_id).await;
            assert!(
                matches!(
                    unknown,
                    Err(AppErrors::Database(DatabaseError::EntryNotFound))
                ),
                "into {into_id}, merging {series_id}"
            );
        }

        assert_eq!(
            books_in(&temp, merged).len(),
            1,
            "a refused merge changes nothing"
        );
        assert!(temp.db.get_entry::<BookSeriesMetadata>(kept).is_ok());
    }

    #[tokio::test]
    async fn every_series_is_listed_by_name_with_its_books_and_libraries() {
        let temp = TempDatabase::open();
        let library = add_library(&temp, "Favourites");
        let monster = add_series_row(&temp, "Monster");
        let berserk = add_series_row(&temp, "berserk");
        add_series(temp.db.clone(), library, berserk).await.unwrap();
        temp.db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "INSERT INTO books (title, author, format, language, tags, file_path, series) \
                     VALUES ('Berserk', 'Kentaro Miura', 'cbz', 'ja', '', '/b/v01.cbz', ?1)",
                    [berserk],
                )
                .unwrap();
                Ok(())
            })
            .unwrap();

        let listed = all_series(temp.db.clone()).await.unwrap();

        let rows: Vec<(i64, &str, i64, &[i64])> = listed
            .iter()
            .map(|one| {
                (
                    one.id,
                    one.data.series.name.as_str(),
                    one.data.series.book_count,
                    one.data.library_ids.as_slice(),
                )
            })
            .collect();
        assert_eq!(
            rows,
            [
                (berserk, "berserk", 1, [library].as_slice()),
                (monster, "Monster", 0, [].as_slice()),
            ]
        );
    }

    #[tokio::test]
    async fn every_series_is_listed_as_browse_sorts_names_with_its_folded_name() {
        let temp = TempDatabase::open();
        let zelda = add_series_row(&temp, "Zelda");
        let uber = add_series_row(&temp, "Über Alles");
        let apple = add_series_row(&temp, "apple");
        let nine = add_series_row(&temp, "9 Lives");

        let listed = all_series(temp.db.clone()).await.unwrap();

        let rows: Vec<(i64, &str)> = listed
            .iter()
            .map(|one| (one.id, one.data.folded_name.as_str()))
            .collect();
        // SQLite's NOCASE folds A–Z only and would put "Über" last.
        assert_eq!(
            rows,
            [
                (nine, "9 lives"),
                (apple, "apple"),
                (uber, "uber alles"),
                (zelda, "zelda"),
            ]
        );
    }

    /// A book of the series with this volume and cover file; answers its id.
    fn add_book_with_cover(
        temp: &TempDatabase,
        series_id: i64,
        volume: i64,
        cover: Option<&str>,
    ) -> i64 {
        temp.db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "INSERT INTO books (title, author, format, language, tags, file_path, \
                     volume_number, series, cover_image) \
                     VALUES ('Berserk', 'Kentaro Miura', 'cbz', 'ja', '', ?1, ?2, ?3, ?4)",
                    rusqlite::params![
                        format!("/books/{series_id} v{volume}.cbz"),
                        volume,
                        series_id,
                        cover
                    ],
                )
                .unwrap();
                Ok(conn.last_insert_rowid())
            })
            .unwrap()
    }

    #[tokio::test]
    async fn a_series_shows_the_book_cover_chosen_for_it_until_the_choice_is_deleted() {
        let temp = TempDatabase::open();
        let berserk = add_series_row(&temp, "berserk");
        add_book_with_cover(&temp, berserk, 1, Some("first.png"));
        let second = add_book_with_cover(&temp, berserk, 2, Some("second.png"));
        let shown = || covers::cover_path(temp.db.clone(), covers::CoverKind::Series, berserk);

        choose_series_cover(temp.db.clone(), berserk, second)
            .await
            .unwrap();
        assert_eq!(shown().await.unwrap().as_deref(), Some("second.png"));

        reset_series_cover(temp.db.clone(), berserk).await.unwrap();
        assert_eq!(
            shown().await.unwrap().as_deref(),
            Some("first.png"),
            "the first book's again"
        );
        // Deleting a choice that isn't there changes nothing and is no error.
        reset_series_cover(temp.db.clone(), berserk).await.unwrap();
    }

    #[tokio::test]
    async fn a_chosen_series_cover_is_set_by_hand_until_the_choice_is_deleted() {
        let temp = TempDatabase::open();
        let berserk = add_series_row(&temp, "berserk");
        let chosen = add_book_with_cover(&temp, berserk, 1, Some("first.png"));
        let coverless = add_book_with_cover(&temp, berserk, 2, None);
        change_series(
            temp.db.clone(),
            berserk,
            series_changes(None, Some(Some("Dark fantasy")), None, None),
        )
        .await
        .unwrap();

        choose_series_cover(temp.db.clone(), berserk, chosen)
            .await
            .unwrap();
        assert_eq!(series_marks(&temp, berserk), "description,cover");

        reset_series_cover(temp.db.clone(), berserk).await.unwrap();
        assert_eq!(
            series_marks(&temp, berserk),
            "description",
            "the other marks stay"
        );

        assert!(choose_series_cover(temp.db.clone(), berserk, coverless)
            .await
            .is_err());
        assert_eq!(
            series_marks(&temp, berserk),
            "description",
            "a refused choice marks nothing"
        );
    }

    #[tokio::test]
    async fn a_series_cover_from_another_series_or_a_book_without_one_is_refused() {
        let temp = TempDatabase::open();
        let berserk = add_series_row(&temp, "berserk");
        let monster = add_series_row(&temp, "monster");
        let chosen = add_book_with_cover(&temp, berserk, 1, Some("first.png"));
        let coverless = add_book_with_cover(&temp, berserk, 2, None);
        let elsewhere = add_book_with_cover(&temp, monster, 1, Some("monster.png"));
        choose_series_cover(temp.db.clone(), berserk, chosen)
            .await
            .unwrap();

        for book in [coverless, elsewhere, elsewhere + 100] {
            let refused = choose_series_cover(temp.db.clone(), berserk, book).await;
            assert!(
                matches!(refused, Err(AppErrors::InvalidRequest)),
                "book {book}"
            );
        }
        for result in [
            choose_series_cover(temp.db.clone(), monster + 100, chosen).await,
            reset_series_cover(temp.db.clone(), monster + 100).await,
        ] {
            assert!(matches!(
                result,
                Err(AppErrors::Database(DatabaseError::EntryNotFound))
            ));
        }
        let stored = temp.db.get_entry::<BookSeriesMetadata>(berserk).unwrap();
        assert_eq!(
            stored.cover_image.as_deref(),
            Some("first.png"),
            "a refused choice changes nothing"
        );
    }

    #[tokio::test]
    async fn a_library_shows_the_cover_a_series_of_it_showed_until_the_choice_is_deleted() {
        let temp = TempDatabase::open();
        let library = add_library(&temp, "Favourites");
        let berserk = add_series_row(&temp, "berserk");
        let monster = add_series_row(&temp, "monster");
        add_book_with_cover(&temp, berserk, 1, Some("berserk.png"));
        add_book_with_cover(&temp, monster, 1, Some("monster.png"));
        let second = add_book_with_cover(&temp, monster, 2, Some("monster-two.png"));
        for series_id in [berserk, monster] {
            add_series(temp.db.clone(), library, series_id)
                .await
                .unwrap();
        }
        let shown = || covers::cover_path(temp.db.clone(), covers::CoverKind::Library, library);

        // Monster has no cover of its own, so the library takes the one it falls back to.
        choose_library_cover(temp.db.clone(), library, monster)
            .await
            .unwrap();
        assert_eq!(shown().await.unwrap().as_deref(), Some("monster.png"));

        choose_series_cover(temp.db.clone(), monster, second)
            .await
            .unwrap();
        assert_eq!(
            shown().await.unwrap().as_deref(),
            Some("monster.png"),
            "the library keeps the picture it was given"
        );
        choose_library_cover(temp.db.clone(), library, monster)
            .await
            .unwrap();
        assert_eq!(shown().await.unwrap().as_deref(), Some("monster-two.png"));

        reset_library_cover(temp.db.clone(), library).await.unwrap();
        assert_eq!(
            shown().await.unwrap().as_deref(),
            Some("berserk.png"),
            "its first series by name again"
        );
    }

    #[tokio::test]
    async fn a_library_cover_from_a_series_it_doesnt_hold_or_one_without_a_cover_is_refused() {
        let temp = TempDatabase::open();
        let library = add_library(&temp, "Favourites");
        let coverless = add_series_row(&temp, "empty");
        let elsewhere = add_series_row(&temp, "monster");
        add_book_with_cover(&temp, elsewhere, 1, Some("monster.png"));
        add_series(temp.db.clone(), library, coverless)
            .await
            .unwrap();

        for series_id in [coverless, elsewhere, elsewhere + 100] {
            let refused = choose_library_cover(temp.db.clone(), library, series_id).await;
            assert!(
                matches!(refused, Err(AppErrors::InvalidRequest)),
                "series {series_id}"
            );
        }
        for result in [
            choose_library_cover(temp.db.clone(), library + 1, elsewhere).await,
            reset_library_cover(temp.db.clone(), library + 1).await,
        ] {
            assert!(matches!(
                result,
                Err(AppErrors::Database(DatabaseError::EntryNotFound))
            ));
        }
        let stored = temp.db.get_entry::<BookLibraryMetadata>(library).unwrap();
        assert_eq!(stored.cover_image, None, "a refused choice changes nothing");
    }
}
