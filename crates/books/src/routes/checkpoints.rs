//! The checkpoints an admin marks in a series' volumes — where an arc, or a sub-arc of one, starts —
//! which every user reads as the series' timeline: listing a series', and adding, changing and
//! removing one.

use std::{collections::HashMap, sync::Arc};

use rusqlite::Connection;

use crate::{
    book_errors::CatalogError,
    book_models::{BookMetadata, BookSeriesMetadata, Checkpoint, CheckpointDatabaseColumns},
    data_models::books_model::{BookListQuery, CheckpointChanges, NewCheckpoint},
    database_related_scripts::db_checkpoints,
    routes::{
        book_chapters::{has_page, is_flowing},
        browse,
    },
};
use bookserver_core::{
    db::Database,
    error_types::{AppErrors, DatabaseError},
    models::{QuerySeparator, WithId},
    routes::libraries::checked_name,
};

/// A line or two about the arc: a summary, not a page of text.
const MAX_DESCRIPTION_CHARS: usize = 300;

/// `description` as a checkpoint keeps it: trimmed, none when that leaves nothing, and at most 300
/// characters.
fn checked_description(description: Option<String>) -> Result<Option<String>, CatalogError> {
    let Some(text) = description else {
        return Ok(None);
    };
    let text = text.trim();
    if text.chars().count() > MAX_DESCRIPTION_CHARS {
        return Err(CatalogError::InvalidCheckpointDescription);
    }
    Ok((!text.is_empty()).then(|| text.to_string()))
}

/// `position` as a checkpoint of `book` lies there, with the block count `total` it is out of: a
/// page the book has ([`has_page`]), without a count; or in a flowing EPUB, a block from 0 below
/// the count that comes with it.
fn checked_place(
    book: &BookMetadata,
    position: i64,
    total: Option<i64>,
) -> Result<(i64, Option<i64>), CatalogError> {
    let fits = if is_flowing(book) {
        total.is_some_and(|total| (0..total).contains(&position))
    } else {
        total.is_none() && has_page(book, position)
    };
    if fits {
        Ok((position, total))
    } else {
        Err(CatalogError::InvalidCheckpointPosition)
    }
}

/// Refuses `parent_id` as the arc of the checkpoint `id` — `None` while it is added — in `book`
/// unless it exists, lies in the book's series and is no sub-arc itself; and refuses any arc for a
/// checkpoint that has sub-arcs of its own, as a timeline has two levels.
fn check_parent(
    conn: &Connection,
    id: Option<i64>,
    book: &BookMetadata,
    parent_id: i64,
) -> Result<(), AppErrors> {
    let refused = || Err(CatalogError::InvalidCheckpointParent.into());
    if id == Some(parent_id) {
        return refused();
    }
    let parent = match Database::get_entry_with_connection::<Checkpoint>(conn, parent_id) {
        Ok(parent) => parent,
        Err(DatabaseError::EntryNotFound) => return refused(),
        Err(error) => return Err(error.into()),
    };
    let parent_book = Database::get_entry_with_connection::<BookMetadata>(conn, parent.book_id)?;
    if parent.parent_id.is_some() || book.series.is_none() || parent_book.series != book.series {
        return refused();
    }
    if let Some(id) = id {
        if !sub_arcs_of(conn, id)?.is_empty() {
            return refused();
        }
    }
    Ok(())
}

fn sub_arcs_of(conn: &Connection, id: i64) -> Result<Vec<WithId<Checkpoint>>, DatabaseError> {
    Database::search_for_multiple_rows_with_id_with_connection::<Checkpoint>(
        conn,
        &[CheckpointDatabaseColumns::ParentId],
        &[&id],
        QuerySeparator::And,
    )
}

/// Where in its book a checkpoint lies, comparable within the book: its page, or a flowing EPUB's
/// block as a share of the count it was set against, as that count changes when the app lays the
/// book out anew.
fn place_in_book(checkpoint: &Checkpoint) -> f64 {
    match checkpoint.total {
        Some(total) => checkpoint.position as f64 / total as f64,
        None => checkpoint.position as f64,
    }
}

/// The checkpoints in the series `series_id`'s books, in the order `GET /series/{id}/books` lists
/// the books to `user_id`, each book's by place, those of one place in the order they were added.
/// 404 for an unknown series.
pub async fn checkpoints_of_series(
    db: Arc<Database>,
    user_id: i64,
    series_id: i64,
) -> Result<Vec<WithId<Checkpoint>>, AppErrors> {
    let mut checkpoints = Arc::clone(&db)
        .read(move |conn| {
            Database::get_entry_with_connection::<BookSeriesMetadata>(conn, series_id)?;
            Ok(db_checkpoints::of_series(conn, series_id)?)
        })
        .await?;
    let books = browse::books_of_series(db, user_id, series_id, BookListQuery::default()).await?;
    let order: HashMap<i64, usize> = books
        .iter()
        .enumerate()
        .map(|(place, book)| (book.id, place))
        .collect();
    // A book stored between the two reads is listed last.
    let book_place = |checkpoint: &WithId<Checkpoint>| {
        order
            .get(&checkpoint.data.book_id)
            .copied()
            .unwrap_or(usize::MAX)
    };
    checkpoints.sort_by(|a, b| {
        book_place(a)
            .cmp(&book_place(b))
            .then(place_in_book(&a.data).total_cmp(&place_in_book(&b.data)))
            .then(a.id.cmp(&b.id))
    });
    Ok(checkpoints)
}

/// Adds `new` to the book `book_id` and answers it. 400 `invalid_name` for a name not 1 to 200
/// characters once trimmed, `invalid_checkpoint_description` for a description past 300,
/// `invalid_checkpoint_position` for a place the book doesn't have ([`checked_place`]),
/// `invalid_checkpoint_parent` for an arc [`check_parent`] refuses; 404 for an unknown book.
pub async fn add_checkpoint(
    db: Arc<Database>,
    book_id: i64,
    new: NewCheckpoint,
) -> Result<WithId<Checkpoint>, AppErrors> {
    let name = checked_name(&new.name)?;
    let description = checked_description(new.description)?;
    db.transact(move |conn| {
        let book = Database::get_entry_with_connection::<BookMetadata>(conn, book_id)?;
        let (position, total) = checked_place(&book, new.position, new.total)?;
        if let Some(parent_id) = new.parent_id {
            check_parent(conn, None, &book, parent_id)?;
        }
        let checkpoint = Checkpoint {
            book_id,
            position,
            total,
            name,
            description,
            parent_id: new.parent_id,
        };
        let id = Database::insert_with_connection(conn, &checkpoint)?;
        Ok(WithId {
            id,
            data: checkpoint,
        })
    })
    .await
}

/// Applies `changes` to the checkpoint `id`, which stays in its book, and answers it. 400
/// `invalid_request` for changes that name no field, or a `total` without its `position`; else as
/// [`add_checkpoint`] refuses them; 404 for an unknown checkpoint.
pub async fn change_checkpoint(
    db: Arc<Database>,
    id: i64,
    changes: CheckpointChanges,
) -> Result<WithId<Checkpoint>, AppErrors> {
    let CheckpointChanges {
        name,
        description,
        position,
        total,
        parent_id,
    } = changes;
    let nothing = name.is_none() && description.is_none() && position.is_none();
    if (nothing && parent_id.is_none()) || (total.is_some() && position.is_none()) {
        return Err(AppErrors::InvalidRequest);
    }
    let name = name.as_deref().map(checked_name).transpose()?;
    let description = description.map(checked_description).transpose()?;
    db.transact(move |conn| {
        let mut checkpoint = Database::get_entry_with_connection::<Checkpoint>(conn, id)?;
        let book = Database::get_entry_with_connection::<BookMetadata>(conn, checkpoint.book_id)?;
        if let Some(position) = position {
            (checkpoint.position, checkpoint.total) = checked_place(&book, position, total)?;
        }
        if let Some(parent_id) = parent_id {
            if let Some(parent_id) = parent_id {
                check_parent(conn, Some(id), &book, parent_id)?;
            }
            checkpoint.parent_id = parent_id;
        }
        if let Some(name) = name {
            checkpoint.name = name;
        }
        if let Some(description) = description {
            checkpoint.description = description;
        }
        Database::update_multiple_values_with_connection::<Checkpoint>(
            conn,
            &[
                CheckpointDatabaseColumns::Name,
                CheckpointDatabaseColumns::Description,
                CheckpointDatabaseColumns::Position,
                CheckpointDatabaseColumns::Total,
                CheckpointDatabaseColumns::ParentId,
            ],
            &[
                &checkpoint.name,
                &checkpoint.description,
                &checkpoint.position,
                &checkpoint.total,
                &checkpoint.parent_id,
            ],
            id,
        )?;
        Ok(WithId {
            id,
            data: checkpoint,
        })
    })
    .await
}

/// Removes the checkpoint `id`, and with an arc its sub-arcs, in whichever volumes they lie. 404 for
/// an unknown checkpoint.
pub async fn remove_checkpoint(db: Arc<Database>, id: i64) -> Result<(), AppErrors> {
    db.transact(move |conn| {
        Database::get_entry_with_connection::<Checkpoint>(conn, id)?;
        // First: the parent link's `ON DELETE SET NULL` would keep them as arcs.
        Database::remove_entry_with_connection_based_on_columns::<Checkpoint>(
            conn,
            &[CheckpointDatabaseColumns::ParentId],
            &[&id],
            QuerySeparator::And,
        )?;
        Database::remove_entry_with_connection::<Checkpoint>(conn, id)?;
        Ok(())
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use bookserver_core::{error_types::LibraryError, test_support::TempDatabase};

    /// A series named `name`, with plain SQL; answers its id.
    fn series(temp: &TempDatabase, name: &str) -> i64 {
        temp.db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "INSERT INTO series (name, match_key) VALUES (?1, lower(?1))",
                    [name],
                )
                .unwrap();
                Ok(conn.last_insert_rowid())
            })
            .unwrap()
    }

    /// A book of `format` with `page_count` pages, volume `volume` of `series`; answers its id.
    fn book(
        temp: &TempDatabase,
        format: &str,
        page_count: Option<i64>,
        series: Option<i64>,
        volume: Option<i64>,
    ) -> i64 {
        temp.db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "INSERT INTO books (title, author, format, language, tags, file_path, \
                     page_count, series, volume_number) VALUES ('Scan', 'Unknown Author', ?1, \
                     'Unknown', '', '/books/' || (SELECT COUNT(*) FROM books), ?2, ?3, ?4)",
                    rusqlite::params![format, page_count, series, volume],
                )
                .unwrap();
                Ok(conn.last_insert_rowid())
            })
            .unwrap()
    }

    fn stored(temp: &TempDatabase, book_id: i64) -> BookMetadata {
        temp.db.get_entry::<BookMetadata>(book_id).unwrap()
    }

    fn new(name: &str, position: i64, parent_id: Option<i64>) -> NewCheckpoint {
        NewCheckpoint {
            name: name.to_string(),
            description: None,
            position,
            total: None,
            parent_id,
        }
    }

    async fn add(temp: &TempDatabase, book_id: i64, new: NewCheckpoint) -> i64 {
        add_checkpoint(temp.db.clone(), book_id, new)
            .await
            .unwrap()
            .id
    }

    fn refused(
        result: Result<impl std::fmt::Debug, AppErrors>,
        error: impl Into<AppErrors>,
    ) -> bool {
        let error: AppErrors = error.into();
        matches!(result, Err(refusal) if refusal.to_string() == error.to_string())
    }

    fn not_found(result: Result<impl std::fmt::Debug, AppErrors>) -> bool {
        matches!(
            result,
            Err(AppErrors::Database(DatabaseError::EntryNotFound))
        )
    }

    /// The names of `series`' checkpoints as a user lists them.
    async fn timeline(temp: &TempDatabase, series: i64) -> Vec<String> {
        checkpoints_of_series(temp.db.clone(), 1, series)
            .await
            .unwrap()
            .into_iter()
            .map(|checkpoint| checkpoint.data.name)
            .collect()
    }

    #[test]
    fn a_place_is_a_page_the_book_has_or_a_flowing_epubs_block_below_its_count() {
        let temp = TempDatabase::open();
        let pdf = stored(&temp, book(&temp, "pdf", Some(10), None, None));
        let unmeasured_pdf = stored(&temp, book(&temp, "pdf", None, None, None));
        let fixed_layout = stored(&temp, book(&temp, "epub", Some(3), None, None));
        let flowing = stored(&temp, book(&temp, "epub", None, None, None));
        let comic = stored(&temp, book(&temp, "cbz", Some(1), None, None));
        let m4b = stored(&temp, book(&temp, "audio", None, None, None));
        let tracks = stored(&temp, book(&temp, "audio_folder", None, None, None));

        for (book, position, total, fits) in [
            (&pdf, 0, None, true),
            (&pdf, 9, None, true),
            (&pdf, 10, None, false),
            (&pdf, -1, None, false),
            (&pdf, 3, Some(10), false),
            (&unmeasured_pdf, 10_000, None, true),
            (&fixed_layout, 2, None, true),
            (&fixed_layout, 3, None, false),
            (&flowing, 0, None, false),
            (&flowing, 0, Some(500), true),
            (&flowing, 499, Some(500), true),
            (&flowing, 500, Some(500), false),
            (&flowing, -1, Some(500), false),
            (&flowing, 0, Some(0), false),
            (&comic, 0, None, true),
            (&comic, 1, None, false),
            (&m4b, 0, None, false),
            (&m4b, 0, Some(60_000), false),
            (&tracks, 0, None, false),
            (&tracks, 1_000, Some(60_000), false),
        ] {
            assert_eq!(
                checked_place(book, position, total).is_ok(),
                fits,
                "{:?} of {:?} at {position} of {total:?}",
                book.format,
                book.page_count
            );
        }
    }

    #[test]
    fn a_description_is_trimmed_none_when_empty_and_at_most_300_characters() {
        let text = |text: &str| checked_description(Some(text.to_string()));

        assert_eq!(
            text("  Griffith rises \n").unwrap().as_deref(),
            Some("Griffith rises")
        );
        assert_eq!(text("   ").unwrap(), None);
        assert_eq!(checked_description(None).unwrap(), None);
        assert!(text(&"é".repeat(300)).is_ok(), "characters, not bytes");
        assert!(matches!(
            text(&"a".repeat(301)),
            Err(CatalogError::InvalidCheckpointDescription)
        ));
    }

    #[tokio::test]
    async fn a_checkpoint_is_added_trimmed_and_answered_with_its_id() {
        let temp = TempDatabase::open();
        let saga = series(&temp, "Berserk");
        let volume = book(&temp, "cbz", Some(200), Some(saga), Some(1));

        let added = add_checkpoint(
            temp.db.clone(),
            volume,
            NewCheckpoint {
                description: Some("  The Band of the Hawk \n".to_string()),
                ..new("  Golden Age ", 12, None)
            },
        )
        .await
        .unwrap();

        let expected = Checkpoint {
            book_id: volume,
            position: 12,
            total: None,
            name: "Golden Age".to_string(),
            description: Some("The Band of the Hawk".to_string()),
            parent_id: None,
        };
        assert_eq!(added.data, expected);
        assert_eq!(temp.db.get_entry::<Checkpoint>(added.id).unwrap(), expected);
        assert!(refused(
            add_checkpoint(temp.db.clone(), volume, new(" ", 0, None)).await,
            LibraryError::InvalidName
        ));
        assert!(refused(
            add_checkpoint(temp.db.clone(), volume, new("Eclipse", 200, None)).await,
            CatalogError::InvalidCheckpointPosition
        ));
        let audio = book(&temp, "audio", None, None, None);
        assert!(refused(
            add_checkpoint(temp.db.clone(), audio, new("Heard", 0, None)).await,
            CatalogError::InvalidCheckpointPosition
        ));
        assert!(not_found(
            add_checkpoint(temp.db.clone(), volume + 99, new("Eclipse", 0, None)).await
        ));
    }

    #[tokio::test]
    async fn a_sub_arc_falls_under_an_arc_of_its_own_series_and_may_start_before_it() {
        let temp = TempDatabase::open();
        let berserk = series(&temp, "Berserk");
        let pluto = series(&temp, "Pluto");
        let first = book(&temp, "cbz", Some(200), Some(berserk), Some(1));
        let second = book(&temp, "cbz", Some(200), Some(berserk), Some(2));
        let elsewhere = book(&temp, "cbz", Some(200), Some(pluto), Some(1));
        let in_no_series = book(&temp, "cbz", Some(200), None, None);
        let arc = add(&temp, second, new("Golden Age", 5, None)).await;
        let sub_arc = add(&temp, second, new("Band of the Hawk", 8, Some(arc))).await;
        let foreign_arc = add(&temp, elsewhere, new("Gesicht", 0, None)).await;

        let before = add(&temp, first, new("Prologue", 0, Some(arc))).await;

        assert_eq!(
            temp.db.get_entry::<Checkpoint>(before).unwrap().parent_id,
            Some(arc)
        );
        for (book_id, parent_id) in [
            (first, foreign_arc),
            (first, sub_arc),
            (first, arc + 99),
            (in_no_series, arc),
        ] {
            assert!(
                refused(
                    add_checkpoint(temp.db.clone(), book_id, new("Eclipse", 0, Some(parent_id)))
                        .await,
                    CatalogError::InvalidCheckpointParent
                ),
                "under {parent_id} in {book_id}"
            );
        }
    }

    #[tokio::test]
    async fn a_change_sets_what_it_names_clears_what_it_sends_as_null_and_keeps_the_rest() {
        let temp = TempDatabase::open();
        let saga = series(&temp, "Berserk");
        let volume = book(&temp, "cbz", Some(200), Some(saga), Some(1));
        let arc = add(&temp, volume, new("Golden Age", 5, None)).await;
        let checkpoint = add(
            &temp,
            volume,
            NewCheckpoint {
                description: Some("Before".to_string()),
                ..new("Eclipse", 9, None)
            },
        )
        .await;

        let changed = change_checkpoint(
            temp.db.clone(),
            checkpoint,
            CheckpointChanges {
                name: Some(" The Eclipse ".to_string()),
                position: Some(150),
                parent_id: Some(Some(arc)),
                ..CheckpointChanges::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(
            changed.data,
            Checkpoint {
                book_id: volume,
                position: 150,
                total: None,
                name: "The Eclipse".to_string(),
                description: Some("Before".to_string()),
                parent_id: Some(arc),
            }
        );

        let cleared = change_checkpoint(
            temp.db.clone(),
            checkpoint,
            CheckpointChanges {
                description: Some(None),
                parent_id: Some(None),
                ..CheckpointChanges::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(
            (
                cleared.data.description,
                cleared.data.parent_id,
                cleared.data.position
            ),
            (None, None, 150)
        );
        assert_eq!(temp.db.get_entry::<Checkpoint>(checkpoint).unwrap(), {
            let mut expected = changed.data;
            expected.description = None;
            expected.parent_id = None;
            expected
        });
    }

    #[tokio::test]
    async fn a_change_is_refused_as_an_addition_is_and_for_an_arc_with_sub_arcs() {
        let temp = TempDatabase::open();
        let saga = series(&temp, "Berserk");
        let volume = book(&temp, "cbz", Some(200), Some(saga), Some(1));
        let arc = add(&temp, volume, new("Golden Age", 5, None)).await;
        let other_arc = add(&temp, volume, new("Conviction", 90, None)).await;
        add(&temp, volume, new("Band of the Hawk", 8, Some(arc))).await;
        let change = |changes: CheckpointChanges| change_checkpoint(temp.db.clone(), arc, changes);

        assert!(refused(
            change(CheckpointChanges {
                parent_id: Some(Some(other_arc)),
                ..CheckpointChanges::default()
            })
            .await,
            CatalogError::InvalidCheckpointParent
        ));
        assert!(refused(
            change_checkpoint(
                temp.db.clone(),
                other_arc,
                CheckpointChanges {
                    parent_id: Some(Some(other_arc)),
                    ..CheckpointChanges::default()
                }
            )
            .await,
            CatalogError::InvalidCheckpointParent
        ));
        assert!(refused(
            change(CheckpointChanges {
                position: Some(200),
                ..CheckpointChanges::default()
            })
            .await,
            CatalogError::InvalidCheckpointPosition
        ));
        assert!(refused(
            change(CheckpointChanges {
                description: Some(Some("a".repeat(301))),
                ..CheckpointChanges::default()
            })
            .await,
            CatalogError::InvalidCheckpointDescription
        ));
        for changes in [
            CheckpointChanges::default(),
            CheckpointChanges {
                total: Some(500),
                ..CheckpointChanges::default()
            },
        ] {
            assert!(matches!(
                change(changes).await,
                Err(AppErrors::InvalidRequest)
            ));
        }
        assert!(not_found(
            change_checkpoint(
                temp.db.clone(),
                arc + 99,
                CheckpointChanges {
                    name: Some("Gone".to_string()),
                    ..CheckpointChanges::default()
                }
            )
            .await
        ));
        assert_eq!(temp.db.get_entry::<Checkpoint>(arc).unwrap().position, 5);
    }

    #[tokio::test]
    async fn removing_an_arc_removes_its_sub_arcs_in_every_volume_and_nothing_else() {
        let temp = TempDatabase::open();
        let saga = series(&temp, "Berserk");
        let first = book(&temp, "cbz", Some(200), Some(saga), Some(1));
        let second = book(&temp, "cbz", Some(200), Some(saga), Some(2));
        let arc = add(&temp, first, new("Golden Age", 5, None)).await;
        add(&temp, first, new("Band of the Hawk", 8, Some(arc))).await;
        add(&temp, second, new("Eclipse", 100, Some(arc))).await;
        let other_arc = add(&temp, second, new("Conviction", 150, None)).await;
        add(&temp, second, new("Lost Children", 160, Some(other_arc))).await;

        remove_checkpoint(temp.db.clone(), arc).await.unwrap();

        assert_eq!(timeline(&temp, saga).await, ["Conviction", "Lost Children"]);
        assert!(not_found(remove_checkpoint(temp.db.clone(), arc).await));
    }

    #[tokio::test]
    async fn a_series_checkpoints_come_in_its_volumes_order_then_by_place() {
        let temp = TempDatabase::open();
        let saga = series(&temp, "Saga");
        let other = series(&temp, "Pluto");
        // Stored out of reading order, as a scan may find them.
        let third = book(&temp, "epub", None, Some(saga), Some(3));
        let first = book(&temp, "cbz", Some(200), Some(saga), Some(1));
        let elsewhere = book(&temp, "cbz", Some(200), Some(other), Some(1));
        add(&temp, first, new("Page 40", 40, None)).await;
        add(&temp, first, new("Page 7", 7, None)).await;
        add(&temp, first, new("Page 7, later", 7, None)).await;
        for (name, position, total) in [("Half", 50, 100), ("Third", 400, 1200), ("Last", 99, 100)]
        {
            add(
                &temp,
                third,
                NewCheckpoint {
                    total: Some(total),
                    ..new(name, position, None)
                },
            )
            .await;
        }
        add(&temp, elsewhere, new("Not this series'", 0, None)).await;

        assert_eq!(
            timeline(&temp, saga).await,
            [
                "Page 7",
                "Page 7, later",
                "Page 40",
                "Third",
                "Half",
                "Last"
            ],
            "a flowing EPUB's by their share of the count each was set against"
        );
        assert!(timeline(&temp, series(&temp, "Empty")).await.is_empty());
        assert!(not_found(
            checkpoints_of_series(temp.db.clone(), 1, saga + 99).await
        ));
    }
}
