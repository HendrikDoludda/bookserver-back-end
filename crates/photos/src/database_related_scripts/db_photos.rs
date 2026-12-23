//! Photos' reads beyond single rows. A library holds too many photos to read whole for every page,
//! so its lists are filtered, ordered and cut here.

use rusqlite::{named_params, Connection, Row};

use crate::{
    api_models::{MonthCount, PhotoEntry, PhotoMonths},
    photo_models::PhotoFormat,
};
use bookserver_core::{
    database_related_scripts::db::logged, error_types::DatabaseError, models::WithId,
};

/// The photos or albums a read is about, by the id of what holds them.
#[derive(Debug, Clone, Copy)]
pub enum Within {
    Library(i64),
    /// The photos directly in the album; the albums at any depth below it.
    Album(i64),
}

impl Within {
    fn id(self) -> i64 {
        match self {
            Within::Library(id) | Within::Album(id) => id,
        }
    }

    /// The condition its photos meet.
    fn photos(self) -> &'static str {
        match self {
            Within::Library(_) => {
                "directory_id IN (SELECT id FROM directories WHERE library_id = :within)"
            }
            Within::Album(_) => "album_id = :within",
        }
    }

    /// The order its photos are listed in: a library's newest first, an album's as they were taken.
    fn order(self) -> &'static str {
        match self {
            Within::Library(_) => "taken_at DESC, id DESC",
            Within::Album(_) => "taken_at, id",
        }
    }

    /// The condition its albums meet.
    fn albums(self) -> &'static str {
        match self {
            Within::Library(_) => {
                "album.directory_id IN (SELECT id FROM directories WHERE library_id = :within)"
            }
            Within::Album(_) => {
                "album.id IN (WITH RECURSIVE below (id) AS ( \
                     SELECT id FROM photos_albums WHERE parent_id = :within \
                     UNION SELECT child.id FROM photos_albums AS child \
                     JOIN below ON child.parent_id = below.id) \
                 SELECT id FROM below)"
            }
        }
    }
}

/// The photos `within` lists, from `offset` on, at most `limit`; without HEIC unless `heic`.
pub fn photos(
    conn: &Connection,
    within: Within,
    heic: bool,
    limit: u32,
    offset: u32,
) -> Result<Vec<WithId<PhotoEntry>>, DatabaseError> {
    let statement = format!(
        "SELECT id, taken_at, width, height, format FROM photos_items \
         WHERE {} AND (:heic OR format <> :left_out) ORDER BY {} LIMIT :limit OFFSET :offset",
        within.photos(),
        within.order()
    );
    let values = named_params! {
        ":within": within.id(),
        ":heic": heic,
        ":left_out": PhotoFormat::Heic,
        ":limit": limit,
        ":offset": offset,
    };
    rows(conn, &statement, values, |row| {
        Ok(WithId {
            id: row.get("id")?,
            data: PhotoEntry {
                taken_at: row.get("taken_at")?,
                width: row.get("width")?,
                height: row.get("height")?,
                format: row.get("format")?,
            },
        })
    })
}

/// How many photos `within` holds, and how many of them are listed, month by month; without HEIC
/// unless `heic`.
pub fn months(conn: &Connection, within: Within, heic: bool) -> Result<PhotoMonths, DatabaseError> {
    let statement = format!(
        "SELECT substr(taken_at, 1, 7) AS month, COUNT(*) AS photos, \
         COUNT(*) FILTER (WHERE :heic OR format <> :left_out) AS listed \
         FROM photos_items WHERE {} GROUP BY month ORDER BY month DESC",
        within.photos()
    );
    let values = named_params! {
        ":within": within.id(),
        ":heic": heic,
        ":left_out": PhotoFormat::Heic,
    };
    let counted: Vec<(String, i64, i64)> = rows(conn, &statement, values, |row| {
        Ok((row.get("month")?, row.get("photos")?, row.get("listed")?))
    })?;
    Ok(PhotoMonths {
        photo_count: counted.iter().map(|(_, photos, _)| photos).sum(),
        listed_count: counted.iter().map(|(_, _, listed)| listed).sum(),
        months: counted
            .into_iter()
            .filter(|(_, _, listed)| *listed > 0)
            .map(|(month, _, count)| MonthCount { month, count })
            .collect(),
    })
}

/// An album with what lies directly in it.
#[derive(Debug)]
pub struct AlbumRow {
    pub id: i64,
    pub path: String,
    pub parent_id: Option<i64>,
    pub photo_count: i64,
    /// Its earliest photo: when it was taken, and its id.
    pub first_photo: Option<(String, i64)>,
}

/// Every album of `within`, in no order.
pub fn albums(conn: &Connection, within: Within) -> Result<Vec<AlbumRow>, DatabaseError> {
    let statement = format!(
        "SELECT album.id, album.path, album.parent_id, first.id AS first_id, first.taken_at, \
         (SELECT COUNT(*) FROM photos_items WHERE album_id = album.id) AS photo_count \
         FROM photos_albums AS album LEFT JOIN photos_items AS first ON first.id = \
         (SELECT id FROM photos_items WHERE album_id = album.id ORDER BY taken_at, id LIMIT 1) \
         WHERE {}",
        within.albums()
    );
    rows(
        conn,
        &statement,
        named_params! { ":within": within.id() },
        |row| {
            let taken_at: Option<String> = row.get("taken_at")?;
            let first_id: Option<i64> = row.get("first_id")?;
            Ok(AlbumRow {
                id: row.get("id")?,
                path: row.get("path")?,
                parent_id: row.get("parent_id")?,
                photo_count: row.get("photo_count")?,
                first_photo: taken_at.zip(first_id),
            })
        },
    )
}

/// Every row `statement` reads with `values`, each as `read` makes it.
fn rows<T>(
    conn: &Connection,
    statement: &str,
    values: impl rusqlite::Params,
    read: impl FnMut(&Row) -> rusqlite::Result<T>,
) -> Result<Vec<T>, DatabaseError> {
    let mut prepared = conn.prepare(statement).map_err(logged(
        "reading",
        "photos' lists",
        DatabaseError::TaskPreparationFailure,
    ))?;
    let found = prepared
        .query_map(values, read)
        .and_then(|rows| rows.collect())
        .map_err(logged(
            "reading",
            "photos' lists",
            DatabaseError::QueryFailure,
        ))?;
    Ok(found)
}
