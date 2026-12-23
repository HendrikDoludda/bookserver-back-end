//! The albums a photo lies in, one for each folder above it.

use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

use rusqlite::{Connection, OptionalExtension};

use crate::photo_models::{PhotoAlbum, PhotoAlbumColumns};
use bookserver_core::{
    data_models::models::QuerySeparator, database_related_scripts::db::logged, db::Database,
    error_types::DatabaseError,
};

/// The album of the photo at `path` in the directory at `root`, made with the ones above it where
/// they are missing.
pub fn album_for(
    conn: &Connection,
    directory_id: i64,
    root: &Path,
    path: &Path,
) -> Result<i64, DatabaseError> {
    let mut folder = root.to_path_buf();
    let mut album = None;
    for below in folders_below(root, path) {
        folder = below;
        album = Some(find_or_add(conn, directory_id, &folder, album)?);
    }
    match album {
        Some(album) => Ok(album),
        None => find_or_add(conn, directory_id, &folder, None),
    }
}

/// The folders between `root` and the photo at `path`, outermost first.
// `root` is left out: as everything's parent it would be a library's one top album.
fn folders_below(root: &Path, path: &Path) -> Vec<PathBuf> {
    let mut folders: Vec<PathBuf> = path
        .ancestors()
        .skip(1)
        .take_while(|folder| *folder != root && folder.starts_with(root))
        .map(Path::to_path_buf)
        .collect();
    folders.reverse();
    folders
}

fn find_or_add(
    conn: &Connection,
    directory_id: i64,
    folder: &Path,
    parent_id: Option<i64>,
) -> Result<i64, DatabaseError> {
    let path = folder.to_string_lossy().into_owned();
    let stored = Database::search_for_single_row_with_id_with_connection::<PhotoAlbum>(
        conn,
        &[PhotoAlbumColumns::Path],
        &[&path],
        QuerySeparator::And,
    )?;
    match stored {
        Some(album) => Ok(album.id),
        None => Database::insert_with_connection(
            conn,
            &PhotoAlbum {
                directory_id,
                path,
                parent_id,
            },
        ),
    }
}

/// Deletes each of `albums` that holds neither a photo nor an album any more, then the albums
/// above it that this empties.
pub fn remove_emptied(conn: &Connection, albums: &BTreeSet<i64>) -> Result<(), DatabaseError> {
    for &album in albums {
        let mut next = Some(album);
        while let Some(id) = next {
            let removed: Option<Option<i64>> = conn
                .query_row(
                    "DELETE FROM photos_albums WHERE id = ?1 \
                     AND NOT EXISTS (SELECT 1 FROM photos_items WHERE album_id = ?1) \
                     AND NOT EXISTS (SELECT 1 FROM photos_albums WHERE parent_id = ?1) \
                     RETURNING parent_id",
                    [id],
                    |row| row.get(0),
                )
                .optional()
                .map_err(logged(
                    "deleting from",
                    "photos_albums",
                    DatabaseError::QueryFailure,
                ))?;
            next = removed.flatten();
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use bookserver_core::test_support::TempDir;

    use crate::test_support::{add_photo_directory, column, jpeg, photos_database, root, scan_all};
    use bookserver_core::db::Database;

    /// Every album as its path below `root` and its parent's, by path.
    fn albums(db: &Database, root: &std::path::Path) -> Vec<String> {
        let paths: Vec<String> = column(
            db,
            "SELECT album.path || ' < ' || COALESCE(parent.path, '-') FROM photos_albums AS album \
             LEFT JOIN photos_albums AS parent ON parent.id = album.parent_id ORDER BY album.path",
        );
        let root = root.to_string_lossy();
        paths.iter().map(|path| path.replace(&*root, "")).collect()
    }

    #[test]
    fn every_folder_above_a_photo_is_an_album_in_the_one_above_it() {
        let dir = TempDir::new();
        let root = root(&dir);
        let temp = photos_database();
        add_photo_directory(&temp.db, &root);
        dir.write("Trips/Italy/Rome/1.jpg", &jpeg(6, 4));
        dir.write("Trips/Italy/Milan/2.jpg", &jpeg(7, 4));
        dir.write("Home/3.jpg", &jpeg(8, 4));
        dir.write("Notes/readme.txt", b"no photo");

        scan_all(&temp.db);

        assert_eq!(
            albums(&temp.db, &root),
            [
                "/Home < -",
                "/Trips < -",
                "/Trips/Italy < /Trips",
                "/Trips/Italy/Milan < /Trips/Italy",
                "/Trips/Italy/Rome < /Trips/Italy",
            ]
        );
    }

    #[test]
    fn the_added_folder_is_an_album_only_for_its_own_photos_and_never_holds_the_others() {
        let dir = TempDir::new();
        let root = root(&dir);
        let temp = photos_database();
        add_photo_directory(&temp.db, &root);
        dir.write("Trips/1.jpg", &jpeg(6, 4));
        dir.write("2.jpg", &jpeg(7, 4));

        scan_all(&temp.db);
        assert_eq!(albums(&temp.db, &root), [" < -", "/Trips < -"]);

        fs::remove_file(root.join("2.jpg")).unwrap();
        scan_all(&temp.db);
        assert_eq!(albums(&temp.db, &root), ["/Trips < -"]);
    }

    #[test]
    fn an_emptied_album_goes_with_the_ones_above_it_that_it_leaves_empty() {
        let dir = TempDir::new();
        let root = root(&dir);
        let temp = photos_database();
        add_photo_directory(&temp.db, &root);
        dir.write("Trips/Italy/Rome/1.jpg", &jpeg(6, 4));
        dir.write("Trips/Italy/Milan/2.jpg", &jpeg(7, 4));
        dir.write("Home/3.jpg", &jpeg(8, 4));
        scan_all(&temp.db);

        fs::remove_file(root.join("Trips/Italy/Rome/1.jpg")).unwrap();
        scan_all(&temp.db);
        assert_eq!(
            albums(&temp.db, &root),
            [
                "/Home < -",
                "/Trips < -",
                "/Trips/Italy < /Trips",
                "/Trips/Italy/Milan < /Trips/Italy",
            ]
        );

        fs::remove_file(root.join("Trips/Italy/Milan/2.jpg")).unwrap();
        scan_all(&temp.db);
        assert_eq!(albums(&temp.db, &root), ["/Home < -"]);
    }
}
