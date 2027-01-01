//! What the files uploaded into a folder of movies or shows are to their scan. Names are read with
//! the scan's own functions, so a preview says what the scan then does.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

use rusqlite::Connection;
use serde::Serialize;
use serde_json::{Map, Value};

use crate::{
    database_related_scripts::{
        db_video::{self, EpisodePlace, MoviePlace},
        video_rows::WorkRow,
    },
    scanner::{
        names::{self, EpisodeName, Episodes, MovieName, WorkName},
        pictures::{self, Beside, Finder},
        subtitles,
        video_scanner::{self, Kind},
    },
    video_errors::VideoUploadError,
    video_models::{Movie, Show, VideoFile, VideoFileColumns},
};
use bookserver_core::{
    db::Database,
    error_types::{AppErrors, DatabaseError, UploadError},
    models::QuerySeparator,
    modules::fields_of,
    routes::uploads::{FolderRules, Target, Uploads},
    scanner::{file_scan::walk, heartbeat::Heartbeat},
};

/// What the scan will make of an uploaded file, beside its name in a preview.
#[derive(Debug, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum VideoPreview {
    Movie {
        title: String,
        year: Option<i64>,
        version: Option<String>,
        /// Whether the library has the movie not yet; else this is one more file of it.
        is_new: bool,
    },
    Episode {
        show: String,
        year: Option<i64>,
        #[serde(flatten)]
        place: Place,
        title: Option<String>,
        version: Option<String>,
        is_new_show: bool,
        /// Whether the library has one of these episodes not yet.
        is_new: bool,
    },
    Subtitle {
        /// The name of the video file it belongs to; `None` while there is none.
        video: Option<String>,
        language: Option<String>,
    },
    Picture {
        /// The movie or show it is for, or whose season or episode; `None` while there is none.
        title: Option<String>,
        #[serde(flatten)]
        place: Place,
    },
}

/// A season of a show and episodes of it, as far as they are meant.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
struct Place {
    season: Option<i64>,
    episodes: Vec<i64>,
    /// The day of an episode known by it alone, `YYYY-MM-DD`.
    aired_on: Option<String>,
}

impl Place {
    fn of(name: &EpisodeName) -> Place {
        let (episodes, aired_on) = match &name.episodes {
            Episodes::Numbers(numbers) => (numbers.clone(), None),
            Episodes::Aired(day) => (Vec::new(), Some(day.clone())),
        };
        Place {
            season: Some(name.season),
            episodes,
            aired_on,
        }
    }
}

/// Video's part of uploads.
pub struct VideoUploads;

impl Uploads for VideoUploads {
    fn holds_any(&self, conn: &Connection, directory_id: i64) -> Result<bool, AppErrors> {
        let file = Database::search_for_single_row_with_connection::<VideoFile>(
            conn,
            &[VideoFileColumns::DirectoryId],
            &[&directory_id],
            QuerySeparator::And,
        )?;
        Ok(file.is_some())
    }

    fn rules(&self, into: &Target) -> Box<dyn FolderRules> {
        Box::new(VideoFolder {
            kind: Kind::of_library(into.library_type),
            folder: into.folder.names().iter().collect(),
            latest_year: names::latest_year(),
        })
    }

    /// The whole folder of the movie or show, as a scan reads it: a subtitle in `Subs` belongs to a
    /// video above it, a poster to the episodes below. A video needs none of it.
    fn around(&self, into: &Target, names: &[String]) -> Vec<PathBuf> {
        let root = into.folder.root();
        let Some(first) = into.folder.names().first() else {
            return Vec::new();
        };
        let folder = root.join(first);
        let is_beside = |name: &String| !names::is_video(Path::new(name));
        if !folder.is_dir() || !names.iter().any(is_beside) {
            return Vec::new();
        }
        let is_read = |path: &Path| video_scanner::is_read(root, path);
        walk(root, &folder, is_read, &Heartbeat::default()).files
    }

    fn previews(
        &self,
        conn: &Connection,
        into: &Target,
        around: &[PathBuf],
        names: &[String],
    ) -> Result<Vec<Map<String, Value>>, AppErrors> {
        let root = into.folder.root();
        let folder = into.folder.path();
        let own = into.contents.files().iter().chain(names);
        let mut paths: Vec<PathBuf> = own
            .map(|name| folder.join(name))
            .filter(|path| video_scanner::is_read(root, path))
            .chain(around.iter().cloned())
            .collect();
        // The order the scan's walk finds the files of a folder in: it decides between two alike.
        paths.sort_by(|a, b| a.as_os_str().cmp(b.as_os_str()));
        paths.dedup();
        let reading = Reading {
            conn,
            directory_id: into.directory_id,
            root,
            kind: Kind::of_library(into.library_type),
            latest_year: names::latest_year(),
        };
        let beside = reading.beside(&paths)?;
        names
            .iter()
            .map(|name| {
                let path = folder.join(name);
                let preview = if names::is_video(&path) {
                    reading.video(&path)?
                } else if subtitles::is_subtitle(&path) {
                    beside.subtitle(&path)
                } else {
                    beside.picture(&path)
                };
                Ok(fields_of(&preview))
            })
            .collect()
    }
}

/// Which files a folder of movies or shows takes: those a scan reads.
struct VideoFolder {
    kind: Kind,
    /// Its path below the directory.
    folder: PathBuf,
    latest_year: i64,
}

impl FolderRules for VideoFolder {
    fn check(&self, name: &str) -> Result<(), AppErrors> {
        let path = self.folder.join(name);
        let is_video = names::is_video(&path);
        if !is_video && !subtitles::is_subtitle(&path) && !pictures::is_picture(&path) {
            return Err(UploadError::UnsupportedFileType.into());
        }
        if names::is_left_out(&path) {
            return Err(VideoUploadError::LeftOutOfScan.into());
        }
        if is_video && self.kind == Kind::Shows && names::episode(&path, self.latest_year).is_none()
        {
            return Err(VideoUploadError::EpisodeNotRecognised.into());
        }
        Ok(())
    }
}

/// Reads paths below the directory `directory_id` at `root` as its scan does.
struct Reading<'a> {
    conn: &'a Connection,
    directory_id: i64,
    root: &'a Path,
    kind: Kind,
    latest_year: i64,
}

impl Reading<'_> {
    fn movie(&self, path: &Path) -> MovieName {
        names::movie(self.relative(path), self.latest_year)
    }

    fn episode(&self, path: &Path) -> Option<EpisodeName> {
        names::episode(self.relative(path), self.latest_year)
    }

    fn relative<'p>(&self, path: &'p Path) -> &'p Path {
        path.strip_prefix(self.root).unwrap_or(path)
    }

    /// The id of the movie or show `name`, if it is stored, and the title it is shown by.
    fn work<W: WorkRow>(&self, name: &WorkName) -> Result<(Option<i64>, String), DatabaseError> {
        let stored = db_video::named::<W>(self.conn, self.directory_id, &name.match_key())?;
        Ok(match stored {
            Some((id, title)) => (Some(id), title),
            None => (None, name.title.clone()),
        })
    }

    fn video(&self, path: &Path) -> Result<VideoPreview, AppErrors> {
        if self.kind == Kind::Movies {
            let name = self.movie(path);
            let (id, title) = self.work::<Movie>(&name.movie)?;
            return Ok(VideoPreview::Movie {
                title,
                year: name.movie.year,
                version: name.version,
                is_new: id.is_none(),
            });
        }
        let name = self
            .episode(path)
            .ok_or(VideoUploadError::EpisodeNotRecognised)?;
        let (id, show) = self.work::<Show>(&name.show)?;
        Ok(VideoPreview::Episode {
            show,
            year: name.show.year,
            place: Place::of(&name),
            is_new_show: id.is_none(),
            is_new: match id {
                Some(id) => !self.has_all(id, &name)?,
                None => true,
            },
            title: name.title,
            version: name.version,
        })
    }

    fn has_all(&self, show_id: i64, name: &EpisodeName) -> Result<bool, DatabaseError> {
        let has = |number, aired_on| {
            db_video::has_episode(self.conn, show_id, name.season, number, aired_on)
        };
        match &name.episodes {
            Episodes::Aired(day) => has(None, Some(day)),
            Episodes::Numbers(numbers) => {
                for number in numbers {
                    if !has(Some(*number), None)? {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
        }
    }

    /// What each subtitle and picture of `paths`, all the files that matter to them, belongs to.
    fn beside(&self, paths: &[PathBuf]) -> Result<BesideVideos, AppErrors> {
        let of = |is: fn(&Path) -> bool| -> Vec<PathBuf> {
            paths.iter().filter(|path| is(path)).cloned().collect()
        };
        let (videos, subtitles) = (of(names::is_video), of(subtitles::is_subtitle));
        let mut beside = BesideVideos::default();
        for (video, found) in subtitles::by_video(self.root, &videos, &subtitles) {
            let video = video.file_name().unwrap_or_default();
            for subtitle in found {
                let of = (
                    video.to_string_lossy().into_owned(),
                    subtitle.track.language,
                );
                for file in subtitle.files {
                    beside.subtitles.insert(file, of.clone());
                }
            }
        }

        let pictures = of(pictures::is_picture);
        if pictures.is_empty() {
            return Ok(beside);
        }
        let found = Beside {
            pictures: &pictures,
            unread: &[],
        };
        let finder = Finder::of(self.root, &found);
        match self.kind {
            Kind::Movies => self.of_movies(&finder, &videos, &mut beside)?,
            Kind::Shows => self.of_shows(&finder, &videos, &mut beside)?,
        }
        Ok(beside)
    }

    fn of_movies(
        &self,
        finder: &Finder,
        videos: &[PathBuf],
        beside: &mut BesideVideos,
    ) -> Result<(), AppErrors> {
        let mut movies = Numbered::default();
        let places: Vec<MoviePlace> = videos
            .iter()
            .map(|path| {
                let movie = self.movie(path).movie;
                MoviePlace {
                    movie_id: movies.id_of(movie.match_key(), movie),
                    file_path: path.to_string_lossy().into_owned(),
                }
            })
            .collect();
        for (id, pictures) in finder.of_movies(&places) {
            self.shown::<Movie>(movies.of(id), &Place::default(), pictures, beside)?;
        }
        Ok(())
    }

    fn of_shows(
        &self,
        finder: &Finder,
        videos: &[PathBuf],
        beside: &mut BesideVideos,
    ) -> Result<(), AppErrors> {
        let mut shows = Numbered::default();
        let mut seasons = Numbered::default();
        // A file of several episodes is one place here: its picture is that of all of them.
        let mut files = Numbered::default();
        let mut places = Vec::new();
        for path in videos {
            let Some(name) = self.episode(path) else {
                continue;
            };
            let (show, place) = (name.show.match_key(), Place::of(&name));
            let season = Place {
                season: place.season,
                ..Place::default()
            };
            let file_path = path.to_string_lossy().into_owned();
            places.push(EpisodePlace {
                show_id: shows.id_of(show.clone(), name.show.clone()),
                season_id: seasons.id_of((show, name.season), (name.show.clone(), season)),
                season: name.season,
                episode_id: files.id_of(file_path.clone(), (name.show, place)),
                file_path,
            });
        }
        let found = finder.of_shows(&places);
        for (id, pictures) in found.shows {
            self.shown::<Show>(shows.of(id), &Place::default(), pictures, beside)?;
        }
        for (id, pictures) in found.seasons {
            let (show, place) = seasons.of(id);
            self.shown::<Show>(show, place, pictures, beside)?;
        }
        for (id, pictures) in found.episodes {
            let (show, place) = files.of(id);
            self.shown::<Show>(show, place, pictures, beside)?;
        }
        Ok(())
    }

    /// Notes `pictures` as those of `place` in the movie or show `work`.
    fn shown<W: WorkRow>(
        &self,
        work: &WorkName,
        place: &Place,
        pictures: pictures::Wanted,
        beside: &mut BesideVideos,
    ) -> Result<(), AppErrors> {
        for picture in pictures.into_iter().flatten() {
            if !beside.pictures.contains_key(picture) {
                let (_, title) = self.work::<W>(work)?;
                let of = (title, place.clone());
                beside.pictures.insert(picture.to_path_buf(), of);
            }
        }
        Ok(())
    }
}

/// What the files beside the videos belong to, by their paths.
#[derive(Default)]
struct BesideVideos {
    /// Each subtitle file's video, and its language.
    subtitles: HashMap<PathBuf, (String, Option<String>)>,
    /// Each picture's movie or show, and where in it.
    pictures: HashMap<PathBuf, (String, Place)>,
}

impl BesideVideos {
    fn subtitle(&self, path: &Path) -> VideoPreview {
        let (video, language) = match self.subtitles.get(path) {
            Some((video, language)) => (Some(video.clone()), language.clone()),
            None => (None, None),
        };
        VideoPreview::Subtitle { video, language }
    }

    fn picture(&self, path: &Path) -> VideoPreview {
        let (title, place) = match self.pictures.get(path) {
            Some((title, place)) => (Some(title.clone()), place.clone()),
            None => (None, Place::default()),
        };
        VideoPreview::Picture { title, place }
    }
}

/// Things by ids given here: what isn't scanned yet has no row's id to find its pictures by.
struct Numbered<K, T> {
    ids: HashMap<K, i64>,
    things: Vec<T>,
}

impl<K, T> Default for Numbered<K, T> {
    fn default() -> Self {
        Numbered {
            ids: HashMap::new(),
            things: Vec::new(),
        }
    }
}

impl<K: std::hash::Hash + Eq, T> Numbered<K, T> {
    /// The id of the thing known by `key`: `thing`, unless one is known by it already.
    fn id_of(&mut self, key: K, thing: T) -> i64 {
        let things = &mut self.things;
        *self.ids.entry(key).or_insert_with(|| {
            things.push(thing);
            things.len() as i64 - 1
        })
    }

    fn of(&self, id: i64) -> &T {
        &self.things[id as usize]
    }
}

#[cfg(test)]
mod tests {
    use std::{fs, io, sync::Arc};

    use axum::{body::Bytes, http::StatusCode};
    use bookserver_core::{
        app_state::CoreState,
        data_models::upload_model::{FilePreview, UploadPreviewRequest},
        models::LibraryType::{self, Movies, Shows},
        routes::{
            api_routes::app,
            email_helper::Mailer,
            uploads::{self, Readers, Upload},
        },
        scanner::{folder_watch::FolderWatch, scan_jobs::ScanJobs},
        test_support::{authorized, call, encoded_image, json, logged_in, TempDatabase, TempDir},
    };
    use serde_json::json;

    use super::*;
    use crate::test_support::{add_directory, video_modules, ScannedFolder};

    fn readers(folder: &ScannedFolder) -> Readers {
        Readers {
            modules: folder.modules.clone(),
            ..Readers::default()
        }
    }

    /// What a preview answers for each of `names` going into `into`: its fields but the name, or
    /// its problem's key.
    async fn preview(folder: &ScannedFolder, into: &str, names: &[&str]) -> Vec<Value> {
        let request = UploadPreviewRequest {
            folder: into.to_string(),
            names: names.iter().map(|name| name.to_string()).collect(),
        };
        let db = Arc::clone(&folder.temp.db);
        let shown = uploads::preview(db, readers(folder), folder.directory, request)
            .await
            .unwrap();
        let answers = shown.files.into_iter().map(|file| match file {
            FilePreview::Accepted { fields, .. } => Value::Object(fields),
            FilePreview::Refused { problem, .. } => Value::from(problem),
        });
        answers.collect()
    }

    async fn upload(folder: &ScannedFolder, path: &str, bytes: &'static [u8]) -> String {
        uploads::store(
            Arc::clone(&folder.temp.db),
            readers(folder),
            FolderWatch::off(),
            ScanJobs::without_worker(),
            Upload {
                admin_id: 1,
                directory_id: folder.directory,
                path: path.to_string(),
                length: bytes.len() as u64,
            },
            futures::stream::iter([Ok::<_, io::Error>(Bytes::from_static(bytes))]),
        )
        .await
        .unwrap()
    }

    fn movie(title: &str, year: Option<i64>, version: Option<&str>, is_new: bool) -> Value {
        json!({ "kind": "movie", "title": title, "year": year, "version": version, "is_new": is_new })
    }

    fn subtitle(video: Option<&str>, language: Option<&str>) -> Value {
        json!({ "kind": "subtitle", "video": video, "language": language })
    }

    fn picture(title: Option<&str>, season: Option<i64>, episodes: &[i64]) -> Value {
        json!({
            "kind": "picture",
            "title": title,
            "season": season,
            "episodes": episodes,
            "aired_on": null,
        })
    }

    /// An episode of a show without a year.
    fn episode(
        show: &str,
        season: i64,
        episodes: &[i64],
        title: Option<&str>,
        (is_new_show, is_new): (bool, bool),
    ) -> Value {
        json!({
            "kind": "episode",
            "show": show,
            "year": null,
            "season": season,
            "episodes": episodes,
            "aired_on": null,
            "title": title,
            "version": null,
            "is_new_show": is_new_show,
            "is_new": is_new,
        })
    }

    #[tokio::test]
    async fn a_video_among_movies_is_a_new_movie_or_one_more_file_of_one() {
        let folder = ScannedFolder::of(Movies);
        folder.write("Heat (1995)/Heat (1995).mkv", "1");
        folder.write("Ärger/Ärger (2001).mkv", "2");
        folder.scan();

        assert_eq!(
            preview(
                &folder,
                "heat (1995)",
                &["Heat (1995) 2160p.MKV", "HEAT (1995).mkv", "heat.mp4"]
            )
            .await,
            [
                movie("Heat", Some(1995), Some("2160p"), false),
                json!("file_taken"),
                movie("Heat", Some(1995), None, false),
            ]
        );
        assert_eq!(
            preview(
                &folder,
                "",
                &["Solaris (1972).mkv", "a\u{308}rger (2001).mkv"]
            )
            .await,
            [
                movie("Solaris", Some(1972), None, true),
                movie("Ärger", Some(2001), None, false),
            ],
            "right in the added folder; an accent typed apart, in any case"
        );
        assert_eq!(
            preview(&folder, "Ronin (1998)", &["Ronin.mkv", "film.avi"]).await,
            [
                movie("Ronin", Some(1998), None, true),
                movie("Ronin", Some(1998), None, true),
            ],
            "a new folder names its movie"
        );
    }

    #[tokio::test]
    async fn a_stored_movie_is_shown_by_the_title_the_lists_show() {
        let folder = ScannedFolder::of(Movies);
        folder.write("Solaris (1972).mkv", "1");
        folder.scan();
        folder
            .temp
            .db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "INSERT INTO video_metadata (movie_id, entry_id, matched_by, matched_at, \
                     matched_name, title) VALUES (1, 593, 'admin', 1, 'Solaris', 'Solyaris')",
                    [],
                )
                .unwrap();
                Ok(())
            })
            .unwrap();

        assert_eq!(
            preview(
                &folder,
                "",
                &["Solaris (1972) 4K.mkv", "Solaris (1972) 4K.jpg"]
            )
            .await,
            [
                movie("Solyaris", Some(1972), Some("4K"), false),
                picture(Some("Solyaris"), None, &[]),
            ]
        );
    }

    #[tokio::test]
    async fn a_file_no_scan_reads_is_refused() {
        let folder = ScannedFolder::of(Movies);

        assert_eq!(
            preview(
                &folder,
                "Heat (1995)",
                &[
                    "Heat-trailer.mkv",
                    "sample.mkv",
                    "Heat.nfo",
                    "Heat.cbz",
                    "Heat.mkv.part",
                    "Heat:1995.mkv",
                ]
            )
            .await,
            [
                "left_out_of_scan",
                "left_out_of_scan",
                "unsupported_file_type",
                "unsupported_file_type",
                "unsupported_file_type",
                "invalid_file_name",
            ]
        );
        for extra in ["Heat (1995)/Extras", "Heat (1995)/BDMV/STREAM"] {
            assert_eq!(
                preview(&folder, extra, &["00001.m2ts", "00001.srt", "00001.jpg"]).await,
                ["left_out_of_scan"; 3],
                "{extra}"
            );
        }
        assert!(
            preview(&folder, "Shorts", &["Paperman (2012).mkv"]).await[0].is_object(),
            "a folder right in the added one is no extra's"
        );
    }

    #[tokio::test]
    async fn a_video_among_shows_is_the_episodes_its_name_gives() {
        let folder = ScannedFolder::of(Shows);
        folder.write("Lost/Season 1/Lost S01E01.mkv", "1");
        folder.scan();

        assert_eq!(
            preview(
                &folder,
                "lost/season 1",
                &[
                    "Lost S01E01 - Pilot.mp4",
                    "Lost S01E01E02.mkv",
                    "03 - Tabula Rasa.mkv",
                    "Making of.mkv",
                    "Lost S01E04-trailer.mkv",
                ]
            )
            .await,
            [
                episode("Lost", 1, &[1], Some("Pilot"), (false, false)),
                episode("Lost", 1, &[1, 2], None, (false, true)),
                episode("Lost", 1, &[3], Some("Tabula Rasa"), (false, true)),
                json!("episode_not_recognised"),
                json!("left_out_of_scan"),
            ]
        );
        let shown = preview(
            &folder,
            "",
            &["Dark S01E01.mkv", "News 2019-05-01.mkv", "Dark.mkv"],
        );
        let shown = shown.await;
        assert_eq!(shown[0], episode("Dark", 1, &[1], None, (true, true)));
        assert_eq!(
            (
                &shown[1]["show"],
                &shown[1]["season"],
                &shown[1]["aired_on"]
            ),
            (&json!("News"), &json!(2019), &json!("2019-05-01"))
        );
        assert_eq!(shown[1]["episodes"], json!([]));
        assert_eq!(shown[2], "episode_not_recognised");
    }

    #[tokio::test]
    async fn a_subtitle_belongs_to_a_video_on_disk_or_sent_with_it_or_to_none_yet() {
        let folder = ScannedFolder::of(Movies);
        // Not scanned: it was uploaded a moment ago.
        folder.write("Heat (1995)/Heat.mkv", "1");

        assert_eq!(
            preview(
                &folder,
                "Heat (1995)",
                &["Heat.de.srt", "Heat.forced.en.ass"]
            )
            .await,
            [
                subtitle(Some("Heat.mkv"), Some("de")),
                subtitle(Some("Heat.mkv"), Some("en")),
            ]
        );
        assert_eq!(
            preview(
                &folder,
                "Heat (1995)/Subs",
                &["2_English.srt", "a.idx", "a.sub", "b.idx"]
            )
            .await,
            [
                subtitle(Some("Heat.mkv"), Some("en")),
                subtitle(Some("Heat.mkv"), None),
                subtitle(Some("Heat.mkv"), None),
                subtitle(None, None),
            ],
            "both files of one made of pictures; its list alone is none yet"
        );
        assert_eq!(
            preview(&folder, "Ronin (1998)", &["Ronin.de.srt", "Ronin.mkv"]).await[0],
            subtitle(Some("Ronin.mkv"), Some("de")),
            "sent with its video, in any order"
        );
        assert_eq!(
            preview(&folder, "Ronin (1998)", &["Ronin.de.srt"]).await,
            [subtitle(None, None)],
            "accepted before its video is there"
        );
        folder.write("Solaris (1972).mkv", "2");
        assert_eq!(
            preview(&folder, "", &["Solaris (1972).de.srt", "Other.srt"]).await,
            [
                subtitle(Some("Solaris (1972).mkv"), Some("de")),
                subtitle(None, None),
            ],
            "right in the added folder, by its name alone"
        );
    }

    #[tokio::test]
    async fn a_picture_is_for_the_movie_show_season_or_episode_the_scan_gives_it_to() {
        let movies = ScannedFolder::of(Movies);
        movies.write("Heat (1995)/Heat.mkv", "1");
        movies.write("Mann/Ali (2001).mkv", "2");
        movies.write("Mann/Ronin (1998).mkv", "3");
        assert_eq!(
            preview(
                &movies,
                "Heat (1995)",
                &["fanart.jpg", "poster.PNG", "still.jpg"]
            )
            .await,
            [
                picture(Some("Heat"), None, &[]),
                picture(Some("Heat"), None, &[]),
                picture(None, None, &[]),
            ]
        );
        assert_eq!(
            preview(&movies, "Mann", &["poster.jpg", "Ali (2001)-poster.jpg"]).await,
            [picture(None, None, &[]), picture(Some("Ali"), None, &[])],
            "a folder's poster is of none of several movies in it"
        );

        let shows = ScannedFolder::of(Shows);
        shows.write("Lost/Season 1/Lost S01E01E02.mkv", "1");
        shows.write("Lost/Season 2/Lost S02E01.mkv", "2");
        assert_eq!(
            preview(
                &shows,
                "Lost",
                &["poster.jpg", "season02-poster.jpg", "season03.jpg"]
            )
            .await,
            [
                picture(Some("Lost"), None, &[]),
                picture(Some("Lost"), Some(2), &[]),
                picture(None, None, &[]),
            ]
        );
        assert_eq!(
            preview(
                &shows,
                "Lost/Season 1",
                &["cover.jpg", "Lost S01E01E02-thumb.jpg"]
            )
            .await,
            [
                picture(Some("Lost"), Some(1), &[]),
                picture(Some("Lost"), Some(1), &[1, 2]),
            ]
        );
    }

    /// Everything a scan stored of `library_type`, and the uploaded files it used beside videos.
    fn stored(folder: &ScannedFolder, library_type: LibraryType) -> Vec<String> {
        folder.rows(match library_type {
            Movies => {
                "SELECT title, year, version, poster_image IS NOT NULL, \
                 (SELECT language FROM video_tracks WHERE file_id = files.id AND kind = 'subtitle') \
                 FROM video_files AS files JOIN video_movies AS movies ON movies.id = movie_id \
                 ORDER BY file_path"
            }
            _ => {
                "SELECT shows.title, seasons.number, episodes.number, episodes.title \
                 FROM video_episodes AS episodes \
                 JOIN video_seasons AS seasons ON seasons.id = season_id \
                 JOIN video_shows AS shows ON shows.id = show_id ORDER BY episodes.number"
            }
        })
    }

    #[tokio::test]
    async fn uploaded_files_are_scanned_as_they_were_previewed() {
        let movies = ScannedFolder::of(Movies);
        movies.write("Other (2001)/Other.mkv", "0");
        let names = ["Heat.1080p.mkv", "Heat.1080p.de.srt", "poster.png"];
        assert_eq!(
            preview(&movies, "Heat (1995)", &names).await,
            [
                movie("Heat", Some(1995), Some("1080p"), true),
                subtitle(Some("Heat.1080p.mkv"), Some("de")),
                picture(Some("Heat"), None, &[]),
            ]
        );
        assert_eq!(
            upload(&movies, "Heat (1995)/Heat.1080p.mkv", b"1").await,
            "Heat (1995)/Heat.1080p.mkv"
        );
        upload(&movies, "heat (1995)/Heat.1080p.de.srt", b"1").await;
        let png = encoded_image(image::ImageFormat::Png, 2, 3);
        upload(&movies, "heat (1995)/poster.png", png.leak()).await;
        movies.scan();
        assert_eq!(
            stored(&movies, Movies),
            ["Heat|1995|1080p|1|de", "Other|2001|-|0|-"]
        );
        assert_eq!(
            preview(&movies, "Heat (1995)", &["Heat.2160p.mkv"]).await,
            [movie("Heat", Some(1995), Some("2160p"), false)]
        );

        let shows = ScannedFolder::of(Shows);
        shows.write("Other/S01E01.mkv", "0");
        shows.remove("Other/S01E01.mkv");
        let name = "Breaking Bad S01E02E03 - Two in One.mkv";
        assert_eq!(
            preview(&shows, "Breaking Bad/Season 1", &[name]).await,
            [episode(
                "Breaking Bad",
                1,
                &[2, 3],
                Some("Two in One"),
                (true, true)
            )]
        );
        upload(&shows, &format!("Breaking Bad/Season 1/{name}"), b"1").await;
        shows.scan();
        assert_eq!(
            stored(&shows, Shows),
            ["Breaking Bad|1|2|Two in One", "Breaking Bad|1|3|Two in One"]
        );
        assert_eq!(
            preview(&shows, "Breaking Bad", &["S01E02.mkv", "S01E04.mkv"]).await,
            [
                episode("Breaking Bad", 1, &[2], None, (false, false)),
                episode("Breaking Bad", 1, &[4], None, (false, true)),
            ]
        );
    }

    #[tokio::test]
    async fn a_folder_emptied_while_its_movies_are_stored_takes_nothing() {
        let folder = ScannedFolder::of(Movies);
        folder.write("Heat (1995).mkv", "1");
        folder.scan();
        folder.remove("Heat (1995).mkv");

        let db = Arc::clone(&folder.temp.db);
        let refused = uploads::folders_at(db, readers(&folder), folder.directory, "").await;

        assert_eq!(refused.unwrap_err().key(), "directory_unavailable");
    }

    #[tokio::test]
    async fn only_an_admin_uploads_and_no_answer_names_a_path_on_the_server() {
        let temp = TempDatabase::open_with(&video_modules());
        let admin = logged_in(&temp, "alice", "admin");
        let member = logged_in(&temp, "bob", "member");
        let files = TempDir::new();
        files.write("Heat (1995)/Heat.mkv", b"1");
        let root = fs::canonicalize(files.path()).unwrap();
        let id = add_directory(&temp.db, &root, Movies);
        let app = app(CoreState {
            modules: video_modules(),
            ..temp.core_state(Mailer::Disabled)
        });
        let base = format!("/api/v1/directories/{id}");
        let names = json!({
            "folder": "Heat (1995)",
            "names": ["Heat 4K.mkv", "Heat.de.srt", "poster.jpg", "Heat.nfo"],
        });

        for (method, uri, body) in [
            ("GET", format!("{base}/folders"), None),
            ("POST", format!("{base}/upload_previews"), Some(names)),
            (
                "PUT",
                format!("{base}/files/Heat%20(1995)/poster.jpg"),
                None,
            ),
        ] {
            let (status, _, _) = call(&app, authorized(method, &uri, &member, body.clone())).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{method} {uri}");
            let (_, _, answer) = call(&app, authorized(method, &uri, &admin, body)).await;
            let answer = json(&answer).to_string();
            assert!(!answer.contains(root.to_str().unwrap()), "{answer}");
        }
        assert!(!root.join("Heat (1995)/poster.jpg").exists());
    }
}
