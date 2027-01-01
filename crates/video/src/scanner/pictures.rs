//! The pictures beside the videos — posters, backdrops, stills, named as Plex, Jellyfin and Kodi
//! name them — copied into the cover folder for the rows they belong to.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    ffi::OsStr,
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
};

use rusqlite::Connection;
use tracing::warn;

use crate::{
    database_related_scripts::db_video::{self, EpisodePlace, MoviePlace},
    scanner::names::has_extension,
    video_models::{
        Episode, EpisodeColumns, Movie, Season, SeasonColumns, Show, Work, WorkColumns,
    },
};
use bookserver_core::{
    db::Database,
    error_types::{AppErrors, DatabaseError},
    scanner::{
        cover_image_retriever::{Covers, Picture},
        found_files::file_fingerprint,
        heartbeat::Heartbeat,
        scan::{self, ScanTarget},
    },
};

const PICTURES: [&str; 4] = ["jpg", "jpeg", "png", "webp"];

const POSTERS: [&str; 3] = ["poster", "folder", "cover"];
const BACKDROPS: [&str; 3] = ["fanart", "backdrop", "background"];

/// Above any poster; a larger file is something else.
const MOST_BYTES: u64 = 16 * 1024 * 1024;

/// How many rows are read at once: SQLite takes only so many ids in one query.
const ROWS_AT_ONCE: usize = 500;

pub fn is_picture(path: &Path) -> bool {
    has_extension(path, &PICTURES)
}

/// What the walk of a target found for its pictures.
pub struct Beside<'a> {
    pub pictures: &'a [PathBuf],
    /// The folders it couldn't read: what lies in them keeps its pictures.
    pub unread: &'a [PathBuf],
}

/// Brings the pictures of every movie, show, season and episode in `target` up to date with the
/// files beside them. A picture that can't be read is logged and left out.
pub fn refresh(
    db: &Database,
    covers: &Covers,
    target: &ScanTarget,
    beside: &Beside,
    heartbeat: &Heartbeat,
) -> Result<(), AppErrors> {
    let (mut movies, mut episodes) = db.read_now(|conn| {
        Ok((
            db_video::movie_places(conn, target.directory_id)?,
            db_video::episode_places(conn, target.directory_id)?,
        ))
    })?;
    movies.retain(|place| Path::new(&place.file_path).starts_with(&target.folder));
    episodes.retain(|place| Path::new(&place.file_path).starts_with(&target.folder));
    let finder = Finder::of(&target.root, beside);
    let storing = Storing {
        db,
        covers,
        heartbeat,
    };
    storing.store::<Movie>(finder.of_movies(&movies))?;
    let wanted = finder.of_shows(&episodes);
    storing.store::<Show>(wanted.shows)?;
    storing.store::<Season>(wanted.seasons)?;
    storing.store::<Episode>(wanted.episodes)
}

// === Finding them ============================================================

/// A row's poster or still, and its backdrop.
pub(crate) type Wanted<'a> = [Option<&'a Path>; 2];

/// The pictures of rows, by their ids.
pub(crate) type ById<'a> = BTreeMap<i64, Wanted<'a>>;

pub(crate) struct Finder<'a> {
    root: &'a Path,
    /// The pictures by folder and lowercase name without its ending.
    pictures: HashMap<(&'a Path, String), &'a Path>,
    unread: &'a [PathBuf],
}

#[derive(Default)]
pub(crate) struct OfShows<'a> {
    pub shows: ById<'a>,
    pub seasons: ById<'a>,
    pub episodes: ById<'a>,
}

impl<'a> Finder<'a> {
    pub(crate) fn of(root: &'a Path, beside: &Beside<'a>) -> Self {
        let mut pictures = HashMap::new();
        for path in beside.pictures {
            if let Some(folder) = path.parent() {
                // The first by name of `poster.jpg` and `poster.png`.
                pictures
                    .entry((folder, lowercase(path.file_stem())))
                    .or_insert(path.as_path());
            }
        }
        Finder {
            root,
            pictures,
            unread: beside.unread,
        }
    }

    /// The first of `names` in `folder`.
    fn first<'n>(
        &self,
        folder: &Path,
        names: impl IntoIterator<Item = &'n str>,
    ) -> Option<&'a Path> {
        names
            .into_iter()
            .find_map(|name| self.pictures.get(&(folder, name.to_lowercase())).copied())
    }

    fn is_unread(&self, folder: &Path) -> bool {
        self.unread.iter().any(|unread| folder.starts_with(unread))
    }

    /// The folders above `path` up to the directory, without it: the nearest first.
    fn folders(&self, path: &'a Path) -> impl Iterator<Item = &'a Path> + use<'a> {
        let root = self.root.to_path_buf();
        path.ancestors()
            .skip(1)
            .take_while(move |folder| *folder != root && folder.starts_with(&root))
    }

    /// For each folder, which of the things `of` names have files in it or below.
    fn held_below<P>(
        &self,
        places: &'a [P],
        of: impl Fn(&'a P) -> (i64, &'a str),
    ) -> HashMap<&'a Path, HashSet<i64>> {
        let mut below: HashMap<&Path, HashSet<i64>> = HashMap::new();
        for place in places {
            let (id, path) = of(place);
            for folder in self.folders(Path::new(path)) {
                below.entry(folder).or_default().insert(id);
            }
        }
        below
    }

    pub(crate) fn of_movies(&self, places: &'a [MoviePlace]) -> ById<'a> {
        let below = self.held_below(places, |place| (place.movie_id, &place.file_path));
        let mut wanted = ById::new();
        for place in places {
            let path = Path::new(&place.file_path);
            let (Some(folder), stem) = (path.parent(), lowercase(path.file_stem())) else {
                continue;
            };
            if self.is_unread(folder) {
                continue;
            }
            let own = |endings: &[&str]| {
                let names: Vec<String> = endings.iter().map(|end| format!("{stem}{end}")).collect();
                self.first(folder, names.iter().map(String::as_str))
            };
            // A folder several movies share has a picture of none of them.
            let alone = || {
                self.folders(path)
                    .take_while(|folder| below[folder].len() == 1)
            };
            let [poster, backdrop] = wanted.entry(place.movie_id).or_default();
            *poster = poster.or_else(|| own(&["-poster", ""])).or_else(|| {
                alone().find_map(|folder| self.first(folder, POSTERS.into_iter().chain(["movie"])))
            });
            *backdrop = backdrop
                .or_else(|| own(&["-fanart", "-backdrop"]))
                .or_else(|| alone().find_map(|folder| self.first(folder, BACKDROPS)));
        }
        wanted
    }

    pub(crate) fn of_shows(&self, places: &'a [EpisodePlace]) -> OfShows<'a> {
        let below = self.held_below(places, |place| (place.season_id, &place.file_path));
        let mut wanted = OfShows::default();
        for place in places {
            let path = Path::new(&place.file_path);
            let Some(folder) = path.parent() else {
                continue;
            };
            let show_folder = self.folders(path).last();
            if let Some(show_folder) = show_folder.filter(|folder| !self.is_unread(folder)) {
                let [poster, backdrop] = wanted.shows.entry(place.show_id).or_default();
                *poster =
                    poster.or_else(|| self.first(show_folder, POSTERS.into_iter().chain(["show"])));
                *backdrop = backdrop.or_else(|| self.first(show_folder, BACKDROPS));
            }
            if self.is_unread(folder) {
                continue;
            }

            let [poster, _] = wanted.seasons.entry(place.season_id).or_default();
            *poster = poster
                .or_else(|| {
                    let names = season_names(place.season);
                    self.first(show_folder?, names.iter().map(String::as_str))
                })
                .or_else(|| {
                    self.folders(path)
                        .filter(|folder| Some(*folder) != show_folder)
                        .take_while(|folder| below[folder].len() == 1)
                        .find_map(|folder| self.first(folder, POSTERS))
                });

            let stem = lowercase(path.file_stem());
            let [still, _] = wanted.episodes.entry(place.episode_id).or_default();
            *still = still.or_else(|| {
                let thumb = format!("{stem}-thumb");
                self.first(folder, [thumb.as_str(), stem.as_str()])
            });
        }
        wanted
    }
}

/// What the poster of the season `number` is called in the show's folder.
fn season_names(number: i64) -> Vec<String> {
    let mut names = vec![
        format!("season{number:02}-poster"),
        format!("season{number}-poster"),
        format!("season{number:02}"),
    ];
    if number == 0 {
        names.push("season-specials-poster".to_string());
    }
    names
}

fn lowercase(name: Option<&OsStr>) -> String {
    name.unwrap_or_default().to_string_lossy().to_lowercase()
}

// === Storing them ============================================================

/// A row with pictures: its poster or still, and its backdrop.
trait Pictured: bookserver_core::database_related_scripts::extract::Extract + serde::Serialize {
    fn pictures(&self) -> [Option<&str>; 2];
    fn fingerprint(&self) -> Option<&str>;
    fn write(
        conn: &Connection,
        id: i64,
        pictures: &[Option<String>; 2],
        fingerprint: &Option<String>,
    ) -> Result<(), DatabaseError>;
}

fn pictures_of(work: &Work) -> [Option<&str>; 2] {
    [work.poster_image.as_deref(), work.backdrop_image.as_deref()]
}

impl Pictured for Movie {
    fn pictures(&self) -> [Option<&str>; 2] {
        pictures_of(&self.0)
    }

    fn fingerprint(&self) -> Option<&str> {
        self.0.pictures_fingerprint.as_deref()
    }

    fn write(
        conn: &Connection,
        id: i64,
        [poster, backdrop]: &[Option<String>; 2],
        fingerprint: &Option<String>,
    ) -> Result<(), DatabaseError> {
        Database::update_multiple_values_with_connection::<Movie>(
            conn,
            &[
                WorkColumns::PosterImage,
                WorkColumns::BackdropImage,
                WorkColumns::PicturesFingerprint,
            ],
            &[poster, backdrop, fingerprint],
            id,
        )
        .map(drop)
    }
}

impl Pictured for Show {
    fn pictures(&self) -> [Option<&str>; 2] {
        pictures_of(&self.0)
    }

    fn fingerprint(&self) -> Option<&str> {
        self.0.pictures_fingerprint.as_deref()
    }

    fn write(
        conn: &Connection,
        id: i64,
        [poster, backdrop]: &[Option<String>; 2],
        fingerprint: &Option<String>,
    ) -> Result<(), DatabaseError> {
        Database::update_multiple_values_with_connection::<Show>(
            conn,
            &[
                WorkColumns::PosterImage,
                WorkColumns::BackdropImage,
                WorkColumns::PicturesFingerprint,
            ],
            &[poster, backdrop, fingerprint],
            id,
        )
        .map(drop)
    }
}

impl Pictured for Season {
    fn pictures(&self) -> [Option<&str>; 2] {
        [self.poster_image.as_deref(), None]
    }

    fn fingerprint(&self) -> Option<&str> {
        self.pictures_fingerprint.as_deref()
    }

    fn write(
        conn: &Connection,
        id: i64,
        [poster, _]: &[Option<String>; 2],
        fingerprint: &Option<String>,
    ) -> Result<(), DatabaseError> {
        Database::update_multiple_values_with_connection::<Season>(
            conn,
            &[
                SeasonColumns::PosterImage,
                SeasonColumns::PicturesFingerprint,
            ],
            &[poster, fingerprint],
            id,
        )
        .map(drop)
    }
}

impl Pictured for Episode {
    fn pictures(&self) -> [Option<&str>; 2] {
        [self.still_image.as_deref(), None]
    }

    fn fingerprint(&self) -> Option<&str> {
        self.pictures_fingerprint.as_deref()
    }

    fn write(
        conn: &Connection,
        id: i64,
        [still, _]: &[Option<String>; 2],
        fingerprint: &Option<String>,
    ) -> Result<(), DatabaseError> {
        Database::update_multiple_values_with_connection::<Episode>(
            conn,
            &[
                EpisodeColumns::StillImage,
                EpisodeColumns::PicturesFingerprint,
            ],
            &[still, fingerprint],
            id,
        )
        .map(drop)
    }
}

struct Storing<'a> {
    db: &'a Database,
    covers: &'a Covers,
    heartbeat: &'a Heartbeat,
}

impl Storing<'_> {
    /// Gives each row of `T` in `wanted` its pictures. One whose pictures are those it was given
    /// last is left alone, and no picture of it is read.
    fn store<T: Pictured>(&self, wanted: ById) -> Result<(), AppErrors> {
        let ids: Vec<i64> = wanted.keys().copied().collect();
        for ids in ids.chunks(ROWS_AT_ONCE) {
            for row in self.db.get_entries_batch::<T>(ids)? {
                self.heartbeat.beat();
                let paths = &wanted[&row.id];
                let fingerprint = fingerprint(paths);
                let is_kept = |name: &str| self.covers.path_of(name).is_file();
                if row.data.fingerprint() == fingerprint.as_deref()
                    && row.data.pictures().into_iter().flatten().all(is_kept)
                {
                    continue;
                }
                let pictures = paths.map(|path| self.copied(path?));
                scan::transaction(self.db, self.heartbeat, |conn| {
                    Ok(T::write(conn, row.id, &pictures, &fingerprint)?)
                })?;
            }
        }
        Ok(())
    }

    /// The cover file the picture at `path` is copied to.
    fn copied(&self, path: &Path) -> Option<String> {
        self.heartbeat.at(path);
        let picture = read(path)?;
        let hash = blake3::hash(&picture.bytes).to_hex();
        self.covers
            .existing(&hash)
            .or_else(|| self.covers.write_picture(&hash, &picture))
    }
}

/// What tells whether the files at `paths` are still those a row was given: their paths, sizes and
/// times. `None` without any.
fn fingerprint(paths: &Wanted) -> Option<String> {
    let mut hasher = blake3::Hasher::new();
    for (place, path) in paths.iter().enumerate() {
        let Some(path) = path else {
            continue;
        };
        let file = fs::metadata(path)
            .ok()
            .and_then(|metadata| file_fingerprint(&metadata));
        let file = file.as_deref().unwrap_or("?");
        hasher.update(format!("{place}|{}|{file}\n", path.to_string_lossy()).as_bytes());
    }
    (hasher.count() > 0).then(|| hasher.finalize().to_hex().to_string())
}

fn read(path: &Path) -> Option<Picture> {
    let mut bytes = Vec::new();
    File::open(path)
        .and_then(|file| file.take(MOST_BYTES + 1).read_to_end(&mut bytes))
        .inspect_err(|error| warn!("{path:?} can't be read: {error}"))
        .ok()?;
    if bytes.len() as u64 > MOST_BYTES {
        warn!("{path:?} is larger than {MOST_BYTES} bytes, so it is no poster");
        return None;
    }
    let picture = Picture::read(bytes);
    if picture.is_none() {
        warn!("{path:?} is no JPEG, PNG or WebP, so it is no poster");
    }
    picture
}

#[cfg(test)]
mod tests {
    use bookserver_core::{
        models::LibraryType::{Movies, Shows},
        test_support::encoded_image,
    };
    use image::ImageFormat;

    use super::*;
    use crate::test_support::ScannedFolder;

    /// A picture told from others by its `width`.
    fn picture(width: u32) -> Vec<u8> {
        encoded_image(ImageFormat::Png, width, 1)
    }

    /// The cover file a picture of `width` is stored as.
    fn stored(width: u32) -> String {
        format!("{}.png", blake3::hash(&picture(width)).to_hex())
    }

    fn movies(folder: &ScannedFolder) -> Vec<String> {
        folder.rows("SELECT poster_image, backdrop_image FROM video_movies ORDER BY title")
    }

    #[test]
    fn a_movie_has_the_pictures_of_its_folder_while_they_are_there() {
        let folder = ScannedFolder::of(Movies);
        folder.write("Heat (1995)/Heat.mkv", "1");
        folder.write("Heat (1995)/Poster.PNG", picture(1));
        folder.write("Heat (1995)/fanart.jpg", picture(2));
        folder.scan();
        assert_eq!(movies(&folder), [format!("{}|{}", stored(1), stored(2))]);
        assert_eq!(
            fs::read(folder.covers.path_of(&stored(1))).unwrap(),
            picture(1)
        );

        folder.write("Heat (1995)/Poster.PNG", picture(30));
        folder.remove("Heat (1995)/fanart.jpg");
        let report = folder.scan();

        assert_eq!(report.unchanged, 1, "the film itself wasn't read again");
        assert_eq!(movies(&folder), [format!("{}|-", stored(30))]);
    }

    #[test]
    fn movies_that_share_a_folder_have_pictures_of_their_own_names_only() {
        let folder = ScannedFolder::of(Movies);
        folder.write("Mann/Heat (1995).mkv", "1");
        folder.write("Mann/Ronin (1998).mkv", "2");
        folder.write("Mann/poster.png", picture(1));
        folder.write("Mann/Heat (1995)-poster.png", picture(2));
        folder.write("Solaris (1972).mkv", "3");
        folder.write("poster.png", picture(3));

        folder.scan();

        assert_eq!(
            movies(&folder),
            [format!("{}|-", stored(2)), "-|-".into(), "-|-".into()]
        );
    }

    #[test]
    fn a_show_its_seasons_and_its_episodes_each_have_their_own() {
        let folder = ScannedFolder::of(Shows);
        folder.write("Lost/Season 1/S01E01.mkv", "1");
        folder.write("Lost/Season 1/S01E01-thumb.png", picture(1));
        folder.write("Lost/Season 1/S01E02.mkv", "2");
        folder.write("Lost/Season 2/S02E01.mkv", "3");
        folder.write("Lost/Season 2/poster.png", picture(2));
        folder.write("Lost/Specials/S00E01.mkv", "4");
        folder.write("Lost/season-specials-poster.png", picture(3));
        folder.write("Lost/Season01-poster.png", picture(4));
        folder.write("Lost/poster.png", picture(5));
        folder.write("Lost/backdrop.png", picture(6));

        folder.scan();

        assert_eq!(
            folder.rows("SELECT poster_image, backdrop_image FROM video_shows"),
            [format!("{}|{}", stored(5), stored(6))]
        );
        assert_eq!(
            folder.rows("SELECT poster_image FROM video_seasons ORDER BY number"),
            [stored(3), stored(4), stored(2)]
        );
        assert_eq!(
            folder.rows("SELECT still_image FROM video_episodes ORDER BY id"),
            [stored(1), "-".into(), "-".into(), "-".into()]
        );
    }

    #[test]
    fn a_file_that_is_no_picture_is_left_out_and_not_read_at_every_scan() {
        let folder = ScannedFolder::of(Movies);
        folder.write("Heat (1995)/Heat.mkv", "1");
        folder.write("Heat (1995)/poster.jpg", "no picture");
        folder.scan();

        assert_eq!(movies(&folder), ["-|-"]);
        let logs = bookserver_core::test_support::capture_logs(|| drop(folder.scan()));
        assert!(!logs.contains("is no poster"), "{logs}");
    }

    #[test]
    fn a_picture_too_large_to_be_a_poster_is_left_out() {
        let folder = ScannedFolder::of(Movies);
        let mut large = picture(1);
        large.resize(MOST_BYTES as usize + 1, 0);
        folder.write("Heat (1995)/Heat.mkv", "1");
        folder.write("Heat (1995)/poster.png", large);

        folder.scan();

        assert_eq!(movies(&folder), ["-|-"]);
    }

    #[test]
    fn a_cover_file_that_went_missing_is_copied_again() {
        let folder = ScannedFolder::of(Movies);
        folder.write("Heat (1995)/Heat.mkv", "1");
        folder.write("Heat (1995)/poster.png", picture(1));
        folder.scan();
        fs::remove_file(folder.covers.path_of(&stored(1))).unwrap();

        folder.scan();

        assert!(folder.covers.path_of(&stored(1)).is_file());
    }

    // Root may read every folder, whatever its rights.
    #[cfg(unix)]
    #[test]
    fn pictures_in_a_folder_that_cannot_be_read_stay() {
        use std::os::unix::fs::PermissionsExt;
        let folder = ScannedFolder::of(Shows);
        folder.write("Lost/Season 1/S01E01.mkv", "1");
        folder.write("Lost/Season 1/S01E01-thumb.png", picture(1));
        folder.write("News/S01E01.mkv", "2");
        folder.scan();
        let locked = folder.root.join("Lost/Season 1");
        let set = |mode| fs::set_permissions(&locked, fs::Permissions::from_mode(mode)).unwrap();
        set(0o000);
        let is_root = fs::read_dir(&locked).is_ok();

        folder.scan();

        set(0o755);
        if !is_root {
            assert_eq!(
                folder.rows("SELECT still_image FROM video_episodes WHERE still_image IS NOT NULL"),
                [stored(1)]
            );
        }
    }
}
