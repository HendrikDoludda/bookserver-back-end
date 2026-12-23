//! The file on disk a photo's request reads, once its real location — every symlink resolved — is
//! known to lie where the server serves from: the thumbnail folder, or the photo's directory.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use crate::{
    photo_models::{Photo, PhotoFormat},
    scanner::thumbnails::Thumbnails,
};
use bookserver_core::{
    db::Database,
    error_types::{AppErrors, DatabaseError},
    models::Directory,
    stream_reader::inside,
};

/// The thumbnail of the photo `photo_id`; `not_found` for an unknown photo and one without a
/// thumbnail.
pub async fn thumbnail_file(db: Arc<Database>, photo_id: i64) -> Result<PathBuf, AppErrors> {
    let thumbnails = Thumbnails::of(&db);
    let photo = db
        .read(move |conn| {
            Ok(Database::get_entry_with_connection::<Photo>(
                conn, photo_id,
            )?)
        })
        .await?;
    let path = thumbnails.path_of(&photo.file_hash);
    Ok(inside(&path, thumbnails.folder())
        .await
        .ok_or(DatabaseError::EntryNotFound)?)
}

/// The original of the photo `photo_id` and its format, once it lies inside the photo's directory.
/// An unknown photo, and one whose file lies elsewhere or is gone, answer `not_found`.
pub async fn original_file(
    db: Arc<Database>,
    photo_id: i64,
) -> Result<(PathBuf, PhotoFormat), AppErrors> {
    let (photo, directory) = db
        .read(move |conn| {
            let photo = Database::get_entry_with_connection::<Photo>(conn, photo_id)?;
            let directory =
                Database::get_entry_with_connection::<Directory>(conn, photo.directory_id)?;
            Ok((photo, directory))
        })
        .await?;
    let path = inside(Path::new(&photo.file_path), Path::new(&directory.path))
        .await
        .ok_or(DatabaseError::EntryNotFound)?;
    Ok((path, photo.format))
}

#[cfg(test)]
mod tests {
    use std::fs;

    use axum::{
        body::Body,
        http::{header, HeaderMap, Request, StatusCode},
        Router,
    };

    use crate::{
        scanner::thumbnails::Thumbnails,
        test_support::{
            add_photo_directory, column, jpeg, photos_app, photos_database, root, scan_all,
            TURNED_HEIC,
        },
    };
    use bookserver_core::test_support::{authorized, call, logged_in, TempDatabase, TempDir};

    /// A scanned photo library of one photo, its file named `name` and holding `contents`.
    struct Library {
        temp: TempDatabase,
        dir: TempDir,
        app: Router,
        token: String,
        photo: i64,
    }

    impl Library {
        fn new(name: &str, contents: &[u8]) -> Self {
            let (temp, dir) = (photos_database(), TempDir::new());
            add_photo_directory(&temp.db, &root(&dir));
            dir.write(name, contents);
            scan_all(&temp.db);
            Library {
                app: photos_app(&temp),
                token: logged_in(&temp, "alice", "member"),
                photo: column(&temp.db, "SELECT id FROM photos_items")[0],
                temp,
                dir,
            }
        }

        fn request(&self, part: &str) -> Request<Body> {
            let uri = format!("/api/v1/photos/items/{}/{part}", self.photo);
            authorized("GET", &uri, &self.token, None)
        }

        async fn get(&self, part: &str) -> (StatusCode, HeaderMap, Vec<u8>) {
            call(&self.app, self.request(part)).await
        }

        async fn is_not_found(&self, part: &str) {
            let (status, _, body) = self.get(part).await;
            assert_eq!(status, StatusCode::NOT_FOUND);
            assert_eq!(body, br#"{"error":"not_found"}"#);
        }
    }

    #[tokio::test]
    async fn the_original_is_served_unchanged_as_what_it_holds() {
        // Named as a JPEG: its contents decide.
        let library = Library::new("Trips/1.jpg", TURNED_HEIC);

        let (status, headers, body) = library.get("file").await;

        assert_eq!(status, StatusCode::OK);
        assert_eq!(headers[header::CONTENT_TYPE], "image/heic");
        assert_eq!(body, TURNED_HEIC);
    }

    #[tokio::test]
    async fn a_part_of_the_original_can_be_asked_for() {
        let library = Library::new("1.heic", TURNED_HEIC);
        let mut request = library.request("file");
        let range = "bytes=10-19".parse().unwrap();
        request.headers_mut().insert(header::RANGE, range);

        let (status, headers, body) = call(&library.app, request).await;

        assert_eq!(status, StatusCode::PARTIAL_CONTENT);
        assert_eq!(headers[header::CONTENT_TYPE], "image/heic");
        assert_eq!(body, TURNED_HEIC[10..20]);
    }

    #[tokio::test]
    async fn the_thumbnail_is_served_as_a_jpeg_and_missing_answers_404() {
        let library = Library::new("1.heic", TURNED_HEIC);
        let hash: Vec<String> = column(&library.temp.db, "SELECT file_hash FROM photos_items");
        let file = Thumbnails::of(&library.temp.db).path_of(&hash[0]);

        let (status, headers, body) = library.get("thumbnail").await;

        assert_eq!(status, StatusCode::OK);
        assert_eq!(headers[header::CONTENT_TYPE], "image/jpeg");
        assert_eq!(body, fs::read(&file).unwrap());

        fs::remove_file(&file).unwrap();
        library.is_not_found("thumbnail").await;
    }

    #[tokio::test]
    async fn an_original_that_is_gone_answers_404_and_its_thumbnail_stays() {
        let library = Library::new("1.jpg", &jpeg(6, 4));
        fs::remove_file(library.dir.path().join("1.jpg")).unwrap();

        library.is_not_found("file").await;
        assert_eq!(library.get("thumbnail").await.0, StatusCode::OK);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_symlink_put_in_a_files_place_leads_nowhere() {
        use std::os::unix::fs::symlink;
        let library = Library::new("1.jpg", &jpeg(6, 4));
        let outside = TempDir::new();
        let private = outside.write("private.jpg", b"private");
        let hash: Vec<String> = column(&library.temp.db, "SELECT file_hash FROM photos_items");
        let thumbnail = Thumbnails::of(&library.temp.db).path_of(&hash[0]);
        for file in [library.dir.path().join("1.jpg"), thumbnail] {
            fs::remove_file(&file).unwrap();
            symlink(&private, &file).unwrap();
        }

        library.is_not_found("file").await;
        library.is_not_found("thumbnail").await;
    }
}
