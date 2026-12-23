//! Photos' lists: a library's photos, months and top albums, an album with its albums and photos,
//! and one photo's details.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
};

use rusqlite::Connection;

use crate::{
    api_models::{AlbumDetails, AlbumEntry, PhotoEntry, PhotoItem, PhotoListQuery, PhotoMonths},
    database_related_scripts::db_photos::{self, AlbumRow, Within},
    photo_models::{Photo, PhotoAlbum},
};
use bookserver_core::{
    db::Database,
    error_types::{AppErrors, DatabaseError},
    listing::{name_order, Page, MAX_PAGE},
    models::{LibraryMetadata, LibraryType, WithId},
};

/// `not_found` for a library that is unknown or holds no photos.
fn check_library(conn: &Connection, library_id: i64) -> Result<(), DatabaseError> {
    let library = Database::get_entry_with_connection::<LibraryMetadata>(conn, library_id)?;
    match library.library_type {
        LibraryType::Photos => Ok(()),
        _ => Err(DatabaseError::EntryNotFound),
    }
}

/// How many photos the library `library_id` holds, and how many of them each month; without HEIC
/// unless `heic`.
pub async fn months_of_library(
    db: Arc<Database>,
    library_id: i64,
    heic: bool,
) -> Result<PhotoMonths, AppErrors> {
    db.read(move |conn| {
        check_library(conn, library_id)?;
        Ok(db_photos::months(conn, Within::Library(library_id), heic)?)
    })
    .await
}

/// The page of the library `library_id`'s photos `query` asks for, the newest first; 400
/// `invalid_request` for a limit of 0 or over `MAX_PAGE`.
pub async fn photos_of_library(
    db: Arc<Database>,
    library_id: i64,
    query: PhotoListQuery,
) -> Result<Vec<WithId<PhotoEntry>>, AppErrors> {
    check_page(&query)?;
    db.read(move |conn| {
        check_library(conn, library_id)?;
        photos(conn, Within::Library(library_id), &query)
    })
    .await
}

/// The page of the photos directly in the album `album_id` that `query` asks for, as they were
/// taken; 400 `invalid_request` for a limit of 0 or over `MAX_PAGE`.
pub async fn photos_of_album(
    db: Arc<Database>,
    album_id: i64,
    query: PhotoListQuery,
) -> Result<Vec<WithId<PhotoEntry>>, AppErrors> {
    check_page(&query)?;
    db.read(move |conn| {
        Database::get_entry_with_connection::<PhotoAlbum>(conn, album_id)?;
        photos(conn, Within::Album(album_id), &query)
    })
    .await
}

fn check_page(query: &PhotoListQuery) -> Result<(), AppErrors> {
    Page::new(query.limit, query.offset).map(|_| ())
}

fn photos(
    conn: &Connection,
    within: Within,
    query: &PhotoListQuery,
) -> Result<Vec<WithId<PhotoEntry>>, AppErrors> {
    Ok(db_photos::photos(
        conn,
        within,
        query.heic.unwrap_or(true),
        query.limit.unwrap_or(MAX_PAGE),
        query.offset.unwrap_or(0),
    )?)
}

/// The library `library_id`'s top albums, by name.
pub async fn albums_of_library(
    db: Arc<Database>,
    library_id: i64,
) -> Result<Vec<WithId<AlbumEntry>>, AppErrors> {
    db.read(move |conn| {
        check_library(conn, library_id)?;
        let albums = db_photos::albums(conn, Within::Library(library_id))?;
        Ok(album_entries(albums, None))
    })
    .await
}

/// The album `album_id` with the albums in it, its photos counted without HEIC unless `heic`.
pub async fn album(
    db: Arc<Database>,
    album_id: i64,
    heic: bool,
) -> Result<WithId<AlbumDetails>, AppErrors> {
    db.read(move |conn| {
        let album = Database::get_entry_with_connection::<PhotoAlbum>(conn, album_id)?;
        let counted = db_photos::months(conn, Within::Album(album_id), heic)?;
        let below = db_photos::albums(conn, Within::Album(album_id))?;
        Ok(WithId {
            id: album_id,
            data: AlbumDetails {
                name: name_of(&album.path),
                parent_id: album.parent_id,
                photo_count: counted.photo_count,
                listed_count: counted.listed_count,
                albums: album_entries(below, Some(album_id)),
            },
        })
    })
    .await
}

/// The photo `photo_id`'s details.
pub async fn photo(db: Arc<Database>, photo_id: i64) -> Result<WithId<PhotoItem>, AppErrors> {
    db.read(move |conn| {
        let photo = Database::get_entry_with_connection::<Photo>(conn, photo_id)?;
        let album = Database::get_entry_with_connection::<PhotoAlbum>(conn, photo.album_id)?;
        Ok(WithId {
            id: photo_id,
            data: PhotoItem {
                entry: PhotoEntry {
                    taken_at: photo.taken_at,
                    width: photo.width,
                    height: photo.height,
                    format: photo.format,
                },
                file_name: name_of(&photo.file_path),
                album_id: photo.album_id,
                album_name: name_of(&album.path),
                camera: photo.camera,
                has_location: photo.has_location,
            },
        })
    })
    .await
}

/// What lies in an album and below it, as far as it is added up.
#[derive(Default)]
struct Sum {
    photo_count: i64,
    /// The earliest photo below the album: when it was taken, and its id.
    first_below: Option<(String, i64)>,
}

/// Those of `albums` directly in `parent`, by name, each with what lies in it and below it;
/// `albums` holds every album below them too.
fn album_entries(albums: Vec<AlbumRow>, parent: Option<i64>) -> Vec<WithId<AlbumEntry>> {
    let mut albums: Vec<(PathBuf, AlbumRow)> = albums
        .into_iter()
        .map(|album| (PathBuf::from(&album.path), album))
        .collect();
    // The deepest first, so an album's sum is whole before it is added to the one above.
    albums.sort_by_cached_key(|(path, _)| std::cmp::Reverse(path.components().count()));
    let mut sums: HashMap<i64, Sum> = HashMap::new();
    let mut entries = Vec::new();
    for (_, album) in albums {
        let below = sums.remove(&album.id).unwrap_or_default();
        let total_photo_count = below.photo_count + album.photo_count;
        let earliest = [&album.first_photo, &below.first_below]
            .into_iter()
            .flatten()
            .min()
            .cloned();
        if album.parent_id == parent {
            let cover = album.first_photo.or(below.first_below);
            entries.push(WithId {
                id: album.id,
                data: AlbumEntry {
                    name: name_of(&album.path),
                    total_photo_count,
                    cover_photo_id: cover.map(|(_, id)| id),
                },
            });
        } else if let Some(above) = album.parent_id {
            let above = sums.entry(above).or_default();
            above.photo_count += total_photo_count;
            above.first_below = [above.first_below.take(), earliest]
                .into_iter()
                .flatten()
                .min();
        }
    }
    entries.sort_by_cached_key(|one| name_order(&one.data.name, one.id));
    entries
}

/// The last part of a stored path: where a file lies on the server is never answered.
fn name_of(path: &str) -> String {
    Path::new(path)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use axum::{http::StatusCode, Router};
    use serde_json::{json, Value};

    use super::*;
    use crate::test_support::{
        get, insert_album, insert_directory, insert_library, insert_photo, photos_app,
        photos_database,
    };
    use bookserver_core::test_support::{logged_in, TempDatabase};

    struct Shelf {
        temp: TempDatabase,
        app: Router,
        token: String,
        library: i64,
        directory: i64,
    }

    impl Shelf {
        fn new() -> Self {
            let temp = photos_database();
            let library = insert_library(&temp, "Photos", "photos");
            Shelf {
                app: photos_app(&temp),
                token: logged_in(&temp, "alice", "member"),
                library,
                directory: insert_directory(&temp, "/secret/photos", Some(library)),
                temp,
            }
        }

        fn album(&self, path: &str, parent: Option<i64>) -> i64 {
            let path = format!("/secret/photos/{path}");
            insert_album(&self.temp, self.directory, &path, parent)
        }

        /// A photo of `album` taken at `taken_at`, its file's name `name`.
        fn photo(&self, album: i64, name: &str, taken_at: &str) -> i64 {
            let format = if name.ends_with("heic") {
                "heic"
            } else {
                "jpeg"
            };
            let path = format!("/secret/photos/{album}/{name}");
            insert_photo(&self.temp, album, &path, format, taken_at)
        }

        async fn get(&self, uri: &str) -> Value {
            let (status, answer) = get(&self.app, &self.token, uri).await;
            assert_eq!(status, StatusCode::OK, "{uri}: {answer}");
            assert!(!answer.to_string().contains("secret"), "{uri}: {answer}");
            answer
        }

        async fn top_albums(&self) -> Value {
            self.get(&format!("/libraries/{}/albums", self.library))
                .await
        }

        /// The ids `GET /libraries/{id}/items<query>` lists.
        async fn listed(&self, query: &str) -> Vec<i64> {
            let uri = format!("/libraries/{}/items{query}", self.library);
            ids(&self.get(&uri).await)
        }
    }

    fn ids(list: &Value) -> Vec<i64> {
        let list = list.as_array().unwrap();
        list.iter().map(|one| one["id"].as_i64().unwrap()).collect()
    }

    #[tokio::test]
    async fn a_librarys_photos_come_newest_first_and_an_albums_oldest_first() {
        let shelf = Shelf::new();
        let trips = shelf.album("Trips", None);
        let other = insert_directory(&shelf.temp, "/secret/more", Some(shelf.library));
        let more = insert_album(&shelf.temp, other, "/secret/more/Home", None);
        let middle = shelf.photo(trips, "1.jpg", "2024-05-01T10:00:00");
        let newest = shelf.photo(more, "2.jpg", "2025-01-01T00:00:00");
        let same_second = shelf.photo(trips, "3.jpg", "2024-05-01T10:00:00");
        let oldest = shelf.photo(trips, "4.heic", "1999-12-31T23:59:59");

        assert_eq!(
            shelf.listed("").await,
            [newest, same_second, middle, oldest]
        );
        let album = shelf.get(&format!("/albums/{trips}/items")).await;
        assert_eq!(ids(&album), [oldest, middle, same_second]);
        assert_eq!(
            album[0],
            json!({
                "id": oldest,
                "taken_at": "1999-12-31T23:59:59",
                "width": 40,
                "height": 30,
                "format": "heic",
            })
        );
    }

    #[tokio::test]
    async fn pages_follow_each_other_without_gap_or_repeat() {
        let shelf = Shelf::new();
        let album = shelf.album("Trips", None);
        for photo in 0..7 {
            shelf.photo(album, &format!("{photo}.jpg"), "2024-05-01T10:00:00");
        }
        let all = shelf.listed("").await;
        assert_eq!(all.len(), 7);

        let mut paged = Vec::new();
        for offset in [0, 3, 6, 9] {
            let page = shelf.listed(&format!("?limit=3&offset={offset}")).await;
            paged.extend(page);
        }
        assert_eq!(paged, all);

        let album = format!("/albums/{album}/items");
        let library = format!("/libraries/{}/items", shelf.library);
        for uri in [album, library] {
            for wrong in ["limit=0", "limit=501", "offset=-1", "heic=maybe"] {
                let answer = get(&shelf.app, &shelf.token, &format!("{uri}?{wrong}")).await;
                let expected = (
                    StatusCode::BAD_REQUEST,
                    json!({ "error": "invalid_request" }),
                );
                assert_eq!(answer, expected, "{uri}?{wrong}");
            }
        }
    }

    #[tokio::test]
    async fn a_request_without_a_limit_is_answered_500_photos() {
        let shelf = Shelf::new();
        let album = shelf.album("Trips", None);
        for photo in 0..501 {
            shelf.photo(album, &format!("{photo}.jpg"), "2024-05-01T10:00:00");
        }
        let query = || PhotoListQuery {
            heic: None,
            limit: None,
            offset: None,
        };

        let db = || Arc::clone(&shelf.temp.db);
        let library = photos_of_library(db(), shelf.library, query()).await;
        let album = photos_of_album(db(), album, query()).await;

        assert_eq!(library.unwrap().len(), 500);
        assert_eq!(album.unwrap().len(), 500);
    }

    #[tokio::test]
    async fn months_are_counted_newest_first_and_sum_up_to_their_offsets() {
        let shelf = Shelf::new();
        let album = shelf.album("Trips", None);
        shelf.photo(album, "1.jpg", "2024-01-31T23:59:59");
        let january = shelf.photo(album, "2.jpg", "2025-01-01T00:00:00");
        shelf.photo(album, "3.heic", "2025-02-01T00:00:00");
        shelf.photo(album, "4.jpg", "2025-02-28T00:00:00");
        shelf.photo(album, "5.heic", "2023-02-28T00:00:00");
        let uri = format!("/libraries/{}/months", shelf.library);
        let month = |month: &str, count: i64| json!({ "month": month, "count": count });

        assert_eq!(
            shelf.get(&uri).await,
            json!({
                "photo_count": 5,
                "listed_count": 5,
                "months": [
                    month("2025-02", 2),
                    month("2025-01", 1),
                    month("2024-01", 1),
                    month("2023-02", 1),
                ],
            })
        );
        assert_eq!(shelf.listed("?limit=1&offset=2").await, [january]);

        assert_eq!(
            shelf.get(&format!("{uri}?heic=false")).await,
            json!({
                "photo_count": 5,
                "listed_count": 3,
                "months": [month("2025-02", 1), month("2025-01", 1), month("2024-01", 1)],
            })
        );
        let listed = shelf.listed("?heic=false&limit=1&offset=1").await;
        assert_eq!(listed, [january]);
        assert_eq!(shelf.listed("?heic=true").await.len(), 5);
    }

    #[tokio::test]
    async fn an_empty_library_answers_empty_lists() {
        let shelf = Shelf::new();
        let library = format!("/libraries/{}", shelf.library);

        assert_eq!(
            shelf.get(&format!("{library}/months")).await,
            json!({ "photo_count": 0, "listed_count": 0, "months": [] })
        );
        assert_eq!(shelf.get(&format!("{library}/items")).await, json!([]));
        assert_eq!(shelf.get(&format!("{library}/albums")).await, json!([]));
    }

    #[tokio::test]
    async fn an_album_counts_what_lies_below_it_and_shows_its_earliest_photo() {
        let shelf = Shelf::new();
        let trips = shelf.album("Trips", None);
        let italy = shelf.album("Trips/Italy", Some(trips));
        let rome = shelf.album("Trips/Italy/Rome", Some(italy));
        let oslo = shelf.album("Trips/Oslo", Some(trips));
        let home = shelf.album("Home", None);
        let in_rome = shelf.photo(rome, "1.jpg", "2020-01-01T00:00:00");
        shelf.photo(rome, "2.jpg", "2021-01-01T00:00:00");
        let in_oslo = shelf.photo(oslo, "3.heic", "2019-01-01T00:00:00");
        shelf.photo(home, "4.jpg", "2022-01-01T00:00:00");
        let at_home = shelf.photo(home, "5.heic", "2021-06-01T00:00:00");
        let entry = |id: i64, name: &str, count: i64, cover: i64| {
            json!({
                "id": id,
                "name": name,
                "total_photo_count": count,
                "cover_photo_id": cover,
            })
        };

        assert_eq!(
            shelf.top_albums().await,
            json!([
                entry(home, "Home", 2, at_home),
                entry(trips, "Trips", 3, in_oslo)
            ])
        );
        assert_eq!(
            shelf.get(&format!("/albums/{trips}")).await,
            json!({
                "id": trips,
                "name": "Trips",
                "parent_id": null,
                "photo_count": 0,
                "listed_count": 0,
                "albums": [entry(italy, "Italy", 2, in_rome), entry(oslo, "Oslo", 1, in_oslo)],
            })
        );
        assert_eq!(
            shelf.get(&format!("/albums/{oslo}?heic=false")).await,
            json!({
                "id": oslo,
                "name": "Oslo",
                "parent_id": trips,
                "photo_count": 1,
                "listed_count": 0,
                "albums": [],
            })
        );
    }

    #[tokio::test]
    async fn an_albums_own_photo_stands_for_it_before_an_earlier_one_below() {
        let shelf = Shelf::new();
        let trips = shelf.album("Trips", None);
        let rome = shelf.album("Trips/Rome", Some(trips));
        shelf.photo(rome, "1.jpg", "2001-01-01T00:00:00");
        let own = shelf.photo(trips, "2.jpg", "2020-01-01T00:00:00");
        shelf.photo(trips, "3.jpg", "2020-01-01T00:00:00");

        let top = shelf.top_albums().await;
        assert_eq!(top[0]["cover_photo_id"], own, "the first of one second");
        assert_eq!(top[0]["total_photo_count"], 3);
    }

    #[tokio::test]
    async fn albums_sort_by_name_with_accents_folded() {
        let shelf = Shelf::new();
        for name in ["zoo", "Über uns", "2024", "Trips", "ulm"] {
            shelf.album(name, None);
        }

        let top = shelf.top_albums().await;
        let names: Vec<&str> = top
            .as_array()
            .unwrap()
            .iter()
            .map(|album| album["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, ["2024", "Trips", "Über uns", "ulm", "zoo"]);
    }

    #[tokio::test]
    async fn a_photos_details_name_its_file_and_album_and_no_place() {
        let shelf = Shelf::new();
        let album = shelf.album("Trips", None);
        let photo = shelf.photo(album, "IMG_1.heic", "2024-05-01T10:00:00");

        assert_eq!(
            shelf.get(&format!("/items/{photo}")).await,
            json!({
                "id": photo,
                "taken_at": "2024-05-01T10:00:00",
                "width": 40,
                "height": 30,
                "format": "heic",
                "file_name": "IMG_1.heic",
                "album_id": album,
                "album_name": "Trips",
                "camera": "Testmaker",
                "has_location": true,
            })
        );
    }
}
