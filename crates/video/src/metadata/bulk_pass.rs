//! Video's bulk pass: looks up each movie and show something is missing of, in no sensitive
//! library, and stores a match only where it is certain.

use std::{sync::Arc, time::SystemTime};

use super::{
    look_up::{LookUp, Outcome},
    pass_jobs::ProgressReporter,
    pictures, VideoMetadata,
};
use crate::{
    data_models::metadata_model::{PassOutcome, PassProgress, PassStatus},
    database_related_scripts::db_video_metadata,
    video_errors::VideoMetadataError,
};
use bookserver_core::{
    db::{convert_system_time_to_unix_time, Database},
    error_types::AppErrors,
    modules::Modules,
    providers::{cache, http::Caller},
    scanner::cover_image_retriever::Covers,
};

/// A source failing this many titles in a row is taken to be down: the pass stops rather than wait
/// out a timeout for each title left.
const FAILURES_IN_A_ROW: usize = 5;

/// What a pass works with: the lookup, and the modules whose rows may name a picture.
#[derive(Clone)]
struct Pass {
    look_up: LookUp,
    modules: Modules,
}

impl Pass {
    fn of(
        metadata: &VideoMetadata,
        db: &Arc<Database>,
        covers: &Covers,
        modules: &Modules,
    ) -> Pass {
        Pass {
            look_up: LookUp {
                db: Arc::clone(db),
                covers: covers.clone(),
                tmdb: metadata.tmdb.clone(),
                tvmaze: metadata.tvmaze.clone(),
                caller: Caller::BulkPass,
            },
            modules: modules.clone(),
        }
    }
}

/// Starts a pass in the background for an admin, and answers the status that shows it running; 409
/// `provider_key_missing` while no source may be asked, `metadata_scan_in_progress` while a pass runs.
pub async fn start(
    metadata: &VideoMetadata,
    db: &Arc<Database>,
    covers: &Covers,
    modules: &Modules,
) -> Result<PassStatus, AppErrors> {
    if !may_ask(db).await? {
        return Err(VideoMetadataError::KeyMissing.into());
    }
    let pass = Pass::of(metadata, db, covers, modules);
    Ok(metadata
        .jobs
        .request(move |reporter| run(pass.clone(), reporter))?)
}

/// Starts a pass in the background for the server itself — after the one that runs, when one does;
/// nothing while no source may be asked.
pub async fn queue(
    metadata: &VideoMetadata,
    db: &Arc<Database>,
    covers: &Covers,
    modules: &Modules,
) {
    // An error is logged where it became a `DatabaseError`.
    if may_ask(db).await.unwrap_or(false) {
        let pass = Pass::of(metadata, db, covers, modules);
        metadata
            .jobs
            .queue(move |reporter| run(pass.clone(), reporter));
    }
}

async fn may_ask(db: &Arc<Database>) -> Result<bool, AppErrors> {
    Arc::clone(db)
        .read(|conn| Ok(!db_video_metadata::askable(conn)?.is_empty()))
        .await
}

/// Looks up each title that is due, one after another at its source's pace, and reports after each; then
/// fetches the portraits, and deletes the pictures and the kept answers nobody needs any more.
/// A source failing `FAILURES_IN_A_ROW` titles in a row stops it: the titles left count as failed.
async fn run(pass: Pass, reporter: ProgressReporter) -> PassOutcome {
    let Pass { look_up, modules } = pass;
    let db = Arc::clone(&look_up.db);
    let started = SystemTime::now();
    // Here and below, an error is logged where it became a `DatabaseError`.
    if cache::delete_expired(&db, started).await.is_err() {
        return PassOutcome::Failed;
    }
    let at = convert_system_time_to_unix_time(started);
    let listed = Arc::clone(&db)
        .read(move |conn| {
            let language = db_video_metadata::language(conn)?;
            let askable = db_video_metadata::askable(conn)?;
            Ok(db_video_metadata::due(conn, &language, &askable, at)?)
        })
        .await;
    let Ok(due) = listed else {
        return PassOutcome::Failed;
    };

    let mut progress = PassProgress {
        titles: due.len(),
        ..PassProgress::default()
    };
    reporter.report(progress);
    let mut failures_in_a_row = 0;
    for (done, &work) in due.iter().enumerate() {
        let now = SystemTime::now();
        let refreshed = async {
            let outcome = look_up.refresh(work, now).await?;
            if outcome == Outcome::Matched {
                look_up.fetch_missing(work, now).await?;
            }
            Ok::<_, AppErrors>(outcome)
        };
        let outcome = refreshed.await.unwrap_or_else(Outcome::from);
        match outcome {
            Outcome::Matched => progress.matched += 1,
            Outcome::Unmatched => progress.unmatched += 1,
            Outcome::Skipped => {}
            Outcome::ProviderFailed | Outcome::Failed => progress.failed += 1,
        }
        match outcome {
            Outcome::Matched | Outcome::Unmatched => failures_in_a_row = 0,
            Outcome::ProviderFailed => failures_in_a_row += 1,
            Outcome::Skipped | Outcome::Failed => {}
        }
        if failures_in_a_row == FAILURES_IN_A_ROW {
            progress.failed += due.len() - done - 1;
            reporter.report(progress);
            tracing::warn!(
                "Video's bulk pass stopped: {FAILURES_IN_A_ROW} titles in a row couldn't be looked up"
            );
            return PassOutcome::ProviderUnavailable;
        }
        reporter.report(progress);
    }

    let portraits = look_up.fetch_missing_portraits(SystemTime::now()).await;
    let unused = pictures::remove_unused(&db, &look_up.covers, &modules).await;
    match portraits.and(unused) {
        Ok(()) => PassOutcome::Completed,
        Err(_) => PassOutcome::Failed,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use axum::http::StatusCode;
    use rusqlite::{params, Connection};
    use serde_json::json;

    use super::*;
    use crate::{
        metadata::{
            clear::clear,
            described::EntryId,
            look_up::LookUp,
            tmdb::Language,
            upkeep::expire,
            WorkId::{self, Movie, Show},
        },
        test_support::{
            episode, found, library_with_directory, movie, movie_answer, movie_hit, season,
            season_answer, set_tmdb_key, show, show_answer, tvmaze_found, tvmaze_hit, tvmaze_show,
            video_modules, SourceStub,
        },
    };
    use bookserver_core::test_support::{capture_logs_of, TempDatabase};

    const DAY: u64 = 24 * 60 * 60;

    /// A server with a library of films and one of shows, TMDB and TVmaze being stand-ins; TVmaze is
    /// off.
    struct Bench {
        temp: TempDatabase,
        tmdb: SourceStub,
        tvmaze: SourceStub,
        metadata: VideoMetadata,
        covers: Covers,
        modules: Modules,
        films: i64,
        shows: i64,
    }

    impl Bench {
        async fn new() -> Bench {
            let modules = video_modules();
            let temp = TempDatabase::open_with(&modules);
            set_tmdb_key(&temp, "a-long-token-of-tmdbs");
            let tmdb = SourceStub::start().await;
            let tvmaze = SourceStub::start().await;
            let (films, shows) = temp
                .db
                .setup_new_transaction(|conn| {
                    Ok((
                        library_with_directory(conn, "Films", "movies", "/films").1,
                        library_with_directory(conn, "Shows", "shows", "/shows").1,
                    ))
                })
                .unwrap();
            Bench {
                metadata: tmdb.metadata().with_tvmaze_at(&tvmaze.stub.url),
                covers: Covers::unmade(temp.db.folder().join("covers")),
                temp,
                tmdb,
                tvmaze,
                modules,
                films,
                shows,
            }
        }

        fn write<T>(&self, operation: impl FnOnce(&Connection) -> T) -> T {
            self.temp
                .db
                .setup_new_transaction(|conn| Ok(operation(conn)))
                .unwrap()
        }

        fn film(&self, title: &str, year: Option<i64>) -> WorkId {
            Movie(self.write(|conn| movie(conn, self.films, title, year)))
        }

        fn sql(&self, statement: &str) {
            self.write(|conn| conn.execute_batch(statement).unwrap());
        }

        /// Runs a pass to its end: how it ended, and its titles, matched, unmatched and failed.
        async fn pass(&self) -> (PassOutcome, [usize; 4]) {
            start(&self.metadata, &self.temp.db, &self.covers, &self.modules)
                .await
                .unwrap();
            self.metadata.jobs.idle().await;
            let last = self.metadata.jobs.status().last.unwrap();
            let PassProgress {
                titles,
                matched,
                unmatched,
                failed,
            } = last.progress;
            (last.outcome, [titles, matched, unmatched, failed])
        }

        /// With TVmaze on, and TMDB without a key unless `has_key`.
        async fn with_tvmaze(has_key: bool) -> Bench {
            let bench = Bench::new().await;
            bench.write(|conn| db_video_metadata::set_asks_tvmaze(conn, true).unwrap());
            if !has_key {
                bench.sql("DELETE FROM metadata_provider_keys");
            }
            bench
        }

        /// A show in a directory of its own: one holds a title once.
        fn series(&self, title: &str, year: Option<i64>) -> WorkId {
            Show(self.write(|conn| {
                conn.execute(
                    "INSERT INTO directories (path, library_id) \
                     SELECT path || '/' || (SELECT COUNT(*) FROM directories), library_id \
                     FROM directories WHERE id = ?1",
                    [self.shows],
                )
                .unwrap();
                show(conn, conn.last_insert_rowid(), title, year)
            }))
        }

        /// The entry `work` is matched to.
        fn entry(&self, work: WorkId) -> Option<EntryId> {
            self.write(|conn| db_video_metadata::match_of(conn, work).unwrap())
                .and_then(|matched| matched.entry)
        }

        /// The number of the entry `work` is matched to.
        fn matched(&self, work: WorkId) -> Option<i64> {
            self.entry(work).map(|entry| entry.id)
        }

        fn text(&self, query: &str) -> Option<String> {
            self.write(|conn| conn.query_row(query, [], |row| row.get(0)).unwrap())
        }

        fn number(&self, query: &str) -> i64 {
            self.write(|conn| conn.query_row(query, [], |row| row.get(0)).unwrap())
        }

        fn files(&self) -> usize {
            std::fs::read_dir(self.temp.db.folder().join("covers")).map_or(0, |files| files.count())
        }

        fn look_up(&self) -> LookUp {
            LookUp {
                db: Arc::clone(&self.temp.db),
                covers: self.covers.clone(),
                tmdb: self.metadata.tmdb.clone(),
                tvmaze: self.metadata.tvmaze.clone(),
                caller: Caller::Admin,
            }
        }

        async fn choose(&self, work: WorkId, tmdb_id: i64) -> Result<(), AppErrors> {
            let cleared = self.write(|conn| clear(conn, work).unwrap());
            self.look_up()
                .choose(&cleared, EntryId::tmdb(tmdb_id), SystemTime::now())
                .await
        }

        fn speak(&self, language: &str) {
            let language = Language::parse(language).unwrap();
            self.write(|conn| db_video_metadata::set_language(conn, &language).unwrap());
        }
    }

    fn later(days: u64) -> SystemTime {
        SystemTime::now() + std::time::Duration::from_secs(days * DAY)
    }

    #[tokio::test]
    async fn a_movie_is_matched_by_title_and_year_and_described_with_its_pictures() {
        let bench = Bench::new().await;
        let heat = bench.film("Heat", Some(1995));
        bench.tmdb.says(
            "/search/movie",
            found(&[
                movie_hit(949, "HEAT!", "Heat", "1995-12-15"),
                movie_hit(1, "Heat", "Heat", "1986-03-01"),
                movie_hit(2, "Heat and Dust", "Heat and Dust", "1995-01-01"),
            ]),
        );
        bench.tmdb.says("/movie/949", movie_answer(949, "Heat"));

        assert_eq!(bench.pass().await, (PassOutcome::Completed, [1, 1, 0, 0]));

        assert_eq!(bench.matched(heat), Some(949));
        assert_eq!(
            bench.text("SELECT overview FROM video_metadata").as_deref(),
            Some("About Heat.")
        );
        assert_eq!(
            bench.number(
                "SELECT COUNT(*) FROM video_metadata \
                 WHERE poster_image IS NOT NULL AND backdrop_image IS NOT NULL"
            ),
            1
        );
        assert_eq!(
            bench.number("SELECT COUNT(*) FROM video_people WHERE portrait_image IS NOT NULL"),
            2,
            "the two people TMDB has a picture of"
        );
        assert_eq!(bench.files(), 1, "the same bytes are one file");

        bench.tmdb.asked();
        assert_eq!(bench.pass().await, (PassOutcome::Completed, [0, 0, 0, 0]));
        assert!(bench.tmdb.asked().is_empty(), "all of it is here");
    }

    #[tokio::test]
    async fn only_a_certain_hit_is_taken() {
        let bench = Bench::new().await;
        let heat = bench.film("Heat", Some(1995));
        for (why, answer) in [
            ("nothing", found(&[])),
            (
                "another year",
                found(&[movie_hit(1, "Heat", "Heat", "1996-01-01")]),
            ),
            (
                "another title",
                found(&[movie_hit(1, "Heatwave", "Heatwave", "1995-01-01")]),
            ),
            (
                "two of one title and year",
                found(&[
                    movie_hit(1, "Heat", "Heat", "1995-01-01"),
                    movie_hit(2, "Heat", "Heat", "1995-05-05"),
                ]),
            ),
        ] {
            bench.tmdb.says("/search/movie", answer);
            bench.sql("DELETE FROM metadata_cache");
            assert_eq!(
                bench.pass().await,
                (PassOutcome::Completed, [1, 0, 1, 0]),
                "{why}"
            );
            assert_eq!(bench.matched(heat), None, "{why}");
        }
    }

    #[tokio::test]
    async fn a_title_without_a_year_is_matched_only_when_tmdb_has_it_once() {
        let bench = Bench::new().await;
        let heat = bench.film("Heat", None);
        bench.tmdb.says("/movie/949", movie_answer(949, "Heat"));
        let mut hits = found(&[
            movie_hit(949, "Heat", "Heat", "1995-12-15"),
            movie_hit(1, "Heat 2", "Heat 2", "2030-01-01"),
        ]);
        hits["total_pages"] = json!(2);
        bench.tmdb.says("/search/movie", hits.clone());
        bench.pass().await;
        assert_eq!(
            bench.matched(heat),
            None,
            "the second page may have another"
        );

        hits["total_pages"] = json!(1);
        bench.tmdb.says("/search/movie", hits);
        bench.sql("DELETE FROM metadata_cache");
        bench.pass().await;
        assert_eq!(bench.matched(heat), Some(949));
    }

    #[tokio::test]
    async fn an_english_name_is_found_on_a_server_that_speaks_german() {
        let bench = Bench::new().await;
        bench.speak("de");
        let film = bench.film("The Lives of Others", Some(2006));
        bench.tmdb.says(
            "/search/movie?de",
            found(&[movie_hit(
                582,
                "Das Leben der Anderen",
                "Das Leben der Anderen",
                "2006-03-15",
            )]),
        );
        bench.tmdb.says(
            "/search/movie?en",
            found(&[movie_hit(
                582,
                "The Lives of Others",
                "Das Leben der Anderen",
                "2006-03-15",
            )]),
        );
        bench
            .tmdb
            .says("/movie/582?de", movie_answer(582, "Das Leben der Anderen"));

        bench.pass().await;
        assert_eq!(bench.matched(film), Some(582));
        assert_eq!(
            bench.text("SELECT title FROM video_metadata").as_deref(),
            Some("Das Leben der Anderen"),
            "described in German"
        );
    }

    #[tokio::test]
    async fn an_id_in_the_name_is_taken_before_any_search_and_a_dead_one_isnt_the_end() {
        let bench = Bench::new().await;
        let by_tmdb = bench.film("One", Some(2001));
        let by_imdb = bench.film("Two", Some(2002));
        let dead = bench.film("Three", Some(2003));
        bench.sql(&format!(
            "UPDATE video_movies SET tmdb_id = 11 WHERE id = {}; \
             UPDATE video_movies SET imdb_id = 'tt0000022' WHERE id = {}; \
             UPDATE video_movies SET tmdb_id = 404 WHERE id = {};",
            by_tmdb.row(),
            by_imdb.row(),
            dead.row()
        ));
        bench
            .tmdb
            .says("/movie/11", movie_answer(11, "Eleven"))
            .says(
                "/find/tt0000022",
                json!({ "movie_results": [{ "id": 22 }], "tv_results": [] }),
            )
            .says("/movie/22", movie_answer(22, "Twenty-two"))
            .says(
                "/search/movie",
                found(&[movie_hit(33, "Three", "Three", "2003-01-01")]),
            )
            .says("/movie/33", movie_answer(33, "Three"));

        assert_eq!(bench.pass().await, (PassOutcome::Completed, [3, 3, 0, 0]));
        assert_eq!(bench.matched(by_tmdb), Some(11));
        assert_eq!(bench.matched(by_imdb), Some(22));
        assert_eq!(bench.matched(dead), Some(33));
        let searches = bench.tmdb.asked();
        let searches = searches.iter().filter(|path| *path == "/search/movie");
        assert_eq!(searches.count(), 1, "the other two weren't searched for");
    }

    #[tokio::test]
    async fn a_renamed_title_is_matched_anew_unless_an_admin_chose_its_entry() {
        let bench = Bench::new().await;
        let auto = bench.film("One", Some(2001));
        let chosen = bench.film("Two", Some(2002));
        bench
            .tmdb
            .says(
                "/search/movie",
                found(&[
                    movie_hit(11, "One", "One", "2001-01-01"),
                    movie_hit(22, "Two", "Two", "2002-01-01"),
                ]),
            )
            .says("/movie/11", movie_answer(11, "One"))
            .says("/movie/22", movie_answer(22, "Two"))
            .says("/movie/77", movie_answer(77, "Seven"));
        bench.pass().await;
        bench.choose(chosen, 77).await.unwrap();
        bench.pass().await;
        assert_eq!(bench.matched(chosen), Some(77), "a pass leaves it alone");

        bench.sql(
            "UPDATE video_movies SET title = title || ' more', match_key = match_key || ' more'",
        );
        assert_eq!(bench.pass().await, (PassOutcome::Completed, [1, 0, 1, 0]));
        assert_eq!(bench.matched(auto), None, "its match went with its name");
        assert_eq!(bench.matched(chosen), Some(77));
    }

    #[tokio::test]
    async fn a_forgotten_match_stays_forgotten() {
        let bench = Bench::new().await;
        let heat = bench.film("Heat", Some(1995));
        bench
            .tmdb
            .says(
                "/search/movie",
                found(&[movie_hit(949, "Heat", "Heat", "1995-12-15")]),
            )
            .says("/movie/949", movie_answer(949, "Heat"));
        bench.pass().await;
        assert_eq!(bench.files(), 1);

        bench.write(|conn| db_video_metadata::keep_unmatched(conn, heat, "heat", 5).unwrap());
        assert_eq!(bench.pass().await, (PassOutcome::Completed, [0, 0, 0, 0]));

        assert_eq!(bench.matched(heat), None);
        assert_eq!(bench.files(), 0, "its pictures are deleted");
        let listed = bench.write(|conn| db_video_metadata::unmatched(conn).unwrap());
        assert_eq!(listed.len(), 1);
        assert!(listed[0].left_alone);
    }

    #[tokio::test]
    async fn nothing_of_a_sensitive_library_goes_online() {
        let bench = Bench::new().await;
        let film = bench.film("Private", Some(2001));
        let series = Show(bench.write(|conn| show(conn, bench.shows, "Diary", None)));
        bench.sql(
            "UPDATE video_movies SET tmdb_id = 5, imdb_id = 'tt0000005'; \
             UPDATE library SET is_sensitive = 1;",
        );

        assert_eq!(bench.pass().await, (PassOutcome::Completed, [0, 0, 0, 0]));
        for work in [film, series] {
            let refused = bench
                .look_up()
                .refresh(work, SystemTime::now())
                .await
                .unwrap_err();
            assert!(matches!(
                refused.module(),
                Some(VideoMetadataError::SensitiveLibrary)
            ));
        }
        let listed = bench.write(|conn| db_video_metadata::unmatched(conn).unwrap());
        assert!(
            listed.is_empty(),
            "nor is it offered to an admin to look up"
        );
        assert!(bench.tmdb.asked().is_empty());
    }

    #[tokio::test]
    async fn the_people_of_a_library_made_sensitive_are_not_fetched() {
        let bench = Bench::new().await;
        let film = bench.film("Heat", Some(1995));
        bench.tmdb.says("/movie/949", movie_answer(949, "Heat"));
        bench.choose(film, 949).await.unwrap();
        bench.sql("UPDATE library SET is_sensitive = 1");

        bench.tmdb.asked();
        bench.pass().await;
        assert!(bench.tmdb.asked().is_empty());
    }

    #[tokio::test]
    async fn a_shows_seasons_and_episodes_are_described_and_a_gap_is_asked_for_once_a_day() {
        let bench = Bench::new().await;
        let (series, first, second) = bench.write(|conn| {
            let series = show(conn, bench.shows, "Breaking Bad", Some(2008));
            let one = season(conn, series, 1);
            let nine = season(conn, series, 9);
            let first = episode(conn, one, 1, Some("from the file"));
            let second = episode(conn, one, 2, None);
            episode(conn, nine, 1, None);
            (Show(series), first, second)
        });
        bench
            .tmdb
            .says(
                "/search/tv",
                found(&[json!({
                    "id": 1396, "name": "Breaking Bad", "first_air_date": "2008-01-20"
                })]),
            )
            .says(
                "/tv/1396",
                show_answer(1396, "Breaking Bad", &[(1, "2008-01-20")]),
            )
            .says(
                "/tv/1396/season/1",
                season_answer(1, &[(1, "Pilot", "He cooks.", "2008-01-20")]),
            );

        assert_eq!(bench.pass().await, (PassOutcome::Completed, [1, 1, 0, 0]));
        assert_eq!(bench.matched(series), Some(1396));
        let title = |id: i64| {
            bench.write(|conn| {
                conn.query_row(
                    "SELECT title FROM video_episode_metadata WHERE episode_id = ?1",
                    [id],
                    |row| row.get::<_, Option<String>>(0),
                )
                .ok()
                .flatten()
            })
        };
        assert_eq!(title(first).as_deref(), Some("Pilot"));
        assert_eq!(title(second), None, "TMDB doesn't list it yet");
        assert_eq!(
            bench.number(
                "SELECT COUNT(*) FROM video_season_metadata WHERE poster_image IS NOT NULL"
            ),
            1
        );

        bench.tmdb.says(
            "/tv/1396/season/1",
            season_answer(
                1,
                &[
                    (1, "Pilot, renamed", "He cooks.", "2008-01-20"),
                    (2, "Cat's in the Bag", "A bath.", "2008-01-27"),
                ],
            ),
        );
        bench.tmdb.asked();
        bench.pass().await;
        assert!(bench.tmdb.asked().is_empty(), "asked less than a day ago");

        bench.sql("UPDATE video_season_metadata SET asked_at = asked_at - 90000");
        assert_eq!(bench.pass().await, (PassOutcome::Completed, [1, 1, 0, 0]));
        assert_eq!(title(second).as_deref(), Some("Cat's in the Bag"));
        assert_eq!(
            title(first).as_deref(),
            Some("Pilot"),
            "only what was missing is stored"
        );
        assert!(!bench.tmdb.asked().contains(&"/tv/1396".to_string()));
    }

    #[tokio::test]
    async fn an_episode_that_goes_by_date_is_found_by_the_day_it_was_aired() {
        let bench = Bench::new().await;
        let (alone, twice) = bench.write(|conn| {
            let series = show(conn, bench.shows, "The Daily Show", None);
            let year = season(conn, series, 2024);
            let dated = |day: &str| {
                conn.execute(
                    "INSERT INTO video_episodes (season_id, aired_on) VALUES (?1, ?2)",
                    params![year, day],
                )
                .unwrap();
                conn.last_insert_rowid()
            };
            (dated("2024-02-12"), dated("2024-11-05"))
        });
        bench
            .tmdb
            .says(
                "/search/tv",
                found(&[json!({ "id": 2224, "name": "The Daily Show" })]),
            )
            .says(
                "/tv/2224",
                show_answer(
                    2224,
                    "The Daily Show",
                    &[(0, "1996-01-01"), (30, "2024-10-01"), (29, "2024-01-15")],
                ),
            )
            .says(
                "/tv/2224/season/29",
                season_answer(29, &[(14, "February 12", "Jon is back.", "2024-02-12")]),
            )
            .says(
                "/tv/2224/season/30",
                season_answer(
                    30,
                    &[
                        (20, "Election I", "Part one.", "2024-11-05"),
                        (21, "Election II", "Part two.", "2024-11-05"),
                    ],
                ),
            );

        assert_eq!(bench.pass().await, (PassOutcome::Completed, [1, 1, 0, 0]));
        let described: HashSet<i64> = bench.write(|conn| {
            conn.prepare("SELECT episode_id FROM video_episode_metadata")
                .unwrap()
                .query_map([], |row| row.get(0))
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap()
        });
        assert_eq!(
            described,
            HashSet::from([alone]),
            "{twice} was aired on a day with two episodes"
        );
        assert!(!bench
            .tmdb
            .asked()
            .contains(&"/tv/2224/season/2024".to_string()));
    }

    #[tokio::test]
    async fn a_new_language_fetches_all_again() {
        let bench = Bench::new().await;
        let film = bench.film("Heat", Some(1995));
        bench
            .tmdb
            .says("/movie/949?en", movie_answer(949, "Heat"))
            .says("/movie/949?de", movie_answer(949, "Hitze"));
        bench.choose(film, 949).await.unwrap();
        bench.pass().await;

        bench.speak("de");
        assert_eq!(bench.pass().await, (PassOutcome::Completed, [1, 1, 0, 0]));
        assert_eq!(
            bench.text("SELECT title FROM video_metadata").as_deref(),
            Some("Hitze")
        );
        assert_eq!(
            bench
                .text("SELECT matched_by FROM video_metadata")
                .as_deref(),
            Some("admin"),
            "still the admin's match"
        );
    }

    #[tokio::test]
    async fn own_pictures_stand_before_tmdbs() {
        let bench = Bench::new().await;
        let film = bench.film("Heat", Some(1995));
        bench.tmdb.says("/movie/949", movie_answer(949, "Heat"));
        bench.sql("UPDATE video_movies SET poster_image = 'mine.jpg'");
        bench.choose(film, 949).await.unwrap();
        bench.tmdb.asked();
        bench.pass().await;

        let asked = bench.tmdb.asked();
        assert!(asked.contains(&"/t/p/w1280/backdrop949.jpg".to_string()));
        assert!(
            !asked.iter().any(|path| path.contains("poster")),
            "{asked:?}"
        );
    }

    #[tokio::test]
    async fn tmdb_being_down_stops_the_pass_and_loses_nothing() {
        let bench = Bench::new().await;
        let first = bench.film("Heat", Some(1995));
        bench.tmdb.says("/movie/949", movie_answer(949, "Heat"));
        bench.choose(first, 949).await.unwrap();
        for number in 1..=7 {
            bench.film(&format!("Film {number}"), Some(2000));
        }
        bench.sql("UPDATE video_metadata SET fetched_at = fetched_at - 160 * 86400");
        bench.tmdb.refuse(Some(StatusCode::BAD_GATEWAY));

        assert_eq!(
            bench.pass().await,
            (PassOutcome::ProviderUnavailable, [8, 0, 0, 8])
        );
        assert_eq!(bench.matched(first), Some(949));
        assert_eq!(
            bench.text("SELECT title FROM video_metadata").as_deref(),
            Some("Heat"),
            "old, but better than nothing"
        );
    }

    #[tokio::test]
    async fn without_a_key_an_admin_is_told_and_the_server_does_nothing() {
        let bench = Bench::new().await;
        bench.film("Heat", Some(1995));
        bench.sql("DELETE FROM metadata_provider_keys");

        let refused = start(
            &bench.metadata,
            &bench.temp.db,
            &bench.covers,
            &bench.modules,
        )
        .await
        .unwrap_err();
        assert!(matches!(
            refused.module(),
            Some(VideoMetadataError::KeyMissing)
        ));
        queue(
            &bench.metadata,
            &bench.temp.db,
            &bench.covers,
            &bench.modules,
        )
        .await;
        assert_eq!(bench.metadata.jobs.status(), PassStatus::default());
        assert!(bench.tmdb.asked().is_empty());
    }

    #[tokio::test]
    async fn after_five_months_all_is_fetched_again_and_after_six_it_is_gone() {
        let bench = Bench::new().await;
        let auto = bench.film("One", Some(2001));
        let chosen = bench.film("Two", Some(2002));
        let series = bench.write(|conn| {
            let series = show(conn, bench.shows, "Breaking Bad", None);
            let one = season(conn, series, 1);
            episode(conn, one, 1, None);
            Show(series)
        });
        bench
            .tmdb
            .says(
                "/search/movie",
                found(&[movie_hit(11, "One", "One", "2001-01-01")]),
            )
            .says("/movie/11", movie_answer(11, "One"))
            .says("/movie/77", movie_answer(77, "Seven"))
            .says("/tv/1396", show_answer(1396, "Breaking Bad", &[]))
            .says(
                "/tv/1396/season/1",
                season_answer(1, &[(1, "Pilot", "He cooks.", "2008-01-20")]),
            );
        bench.choose(chosen, 77).await.unwrap();
        bench.choose(series, 1396).await.unwrap();
        bench.pass().await;
        let due_in = |days| {
            let at = convert_system_time_to_unix_time(later(days));
            bench.write(|conn| {
                let askable = db_video_metadata::askable(conn).unwrap();
                db_video_metadata::due(conn, &Language::english(), &askable, at).unwrap()
            })
        };
        assert!(due_in(149).is_empty());
        assert_eq!(due_in(151), [auto, chosen, series]);

        let expire_in = |days| expire(&bench.temp.db, &bench.covers, &bench.modules, later(days));
        expire_in(170).await.unwrap();
        assert_eq!(bench.matched(auto), Some(11), "not yet");

        // The key being gone keeps nothing alive.
        bench.sql("DELETE FROM metadata_provider_keys");
        expire_in(176).await.unwrap();
        assert_eq!(bench.matched(auto), None);
        assert_eq!(
            bench.matched(chosen),
            Some(77),
            "what the admin chose stays"
        );
        assert_eq!(bench.matched(series), Some(1396));
        for (table, left) in [
            ("video_season_metadata", 0),
            ("video_episode_metadata", 0),
            ("video_people", 0),
            ("video_genres", 0),
            ("video_credits", 0),
            (
                "video_metadata WHERE COALESCE(title, overview, poster_path, fetched_at) NOT NULL",
                0,
            ),
            ("video_metadata", 2),
        ] {
            assert_eq!(
                bench.number(&format!("SELECT COUNT(*) FROM {table}")),
                left,
                "{table}"
            );
        }
        assert_eq!(bench.files(), 0);
    }

    #[tokio::test]
    async fn a_picture_of_the_persons_own_that_is_also_tmdbs_is_kept() {
        let bench = Bench::new().await;
        let film = bench.film("Heat", Some(1995));
        bench.tmdb.says("/movie/949", movie_answer(949, "Heat"));
        bench.choose(film, 949).await.unwrap();
        bench.pass().await;
        bench.sql(
            "UPDATE video_movies SET poster_image = (SELECT poster_image FROM video_metadata)",
        );

        bench.write(|conn| db_video_metadata::forget(conn, film).unwrap());
        pictures::remove_unused(&bench.temp.db, &bench.covers, &bench.modules)
            .await
            .unwrap();
        assert_eq!(bench.files(), 1);
    }

    #[tokio::test]
    async fn no_log_of_a_pass_holds_the_key() {
        let bench = Bench::new().await;
        bench.film("Heat", Some(1995));
        bench.tmdb.refuse(Some(StatusCode::UNAUTHORIZED));
        let (_, logs) = capture_logs_of(bench.pass()).await;
        assert!(!logs.contains("a-long-token-of-tmdbs"), "{logs}");
    }

    /// TVmaze knows Breaking Bad.
    fn tvmaze_knows_it(bench: &Bench) {
        bench
            .tvmaze
            .says(
                "/search/shows",
                tvmaze_found(&[tvmaze_hit(169, "Breaking Bad", "2008-01-20")]),
            )
            .says("/shows/169", tvmaze_show(169, "Breaking Bad", &[]));
    }

    fn tmdb_knows_it(bench: &Bench) {
        let hit = json!({ "id": 1396, "name": "Breaking Bad", "first_air_date": "2008-01-20" });
        bench
            .tmdb
            .says("/search/tv", found(&[hit]))
            .says("/tv/1396", show_answer(1396, "Breaking Bad", &[]));
    }

    #[tokio::test]
    async fn a_show_is_described_by_tvmaze_without_a_key_with_its_episodes_and_pictures() {
        let bench = Bench::with_tvmaze(false).await;
        let film = bench.film("Heat", Some(1995));
        let series = bench.series("Breaking Bad", Some(2008));
        bench.write(|conn| {
            let one = season(conn, series.row(), 1);
            episode(conn, one, 1, None);
            let specials = season(conn, series.row(), 0);
            episode(conn, specials, 1, None);
        });
        tvmaze_knows_it(&bench);
        bench.tvmaze.says(
            "/shows/169",
            tvmaze_show(
                169,
                "Breaking Bad",
                &[
                    (1, Some(1), "Pilot", "2008-01-20"),
                    (1, None, "Extra", "2008-02-01"),
                ],
            ),
        );

        assert_eq!(bench.pass().await, (PassOutcome::Completed, [1, 1, 0, 0]));

        assert_eq!(bench.entry(series), Some(EntryId::tvmaze(169)));
        assert_eq!(bench.entry(film), None, "it knows no movies");
        let titles = "SELECT group_concat(title) FROM video_episode_metadata";
        assert_eq!(bench.text(titles).as_deref(), Some("Pilot"));
        for with_picture in [
            "video_metadata WHERE poster_image IS NOT NULL AND backdrop_image IS NOT NULL",
            "video_season_metadata WHERE poster_image IS NOT NULL",
            "video_episode_metadata WHERE still_image IS NOT NULL",
            "video_people WHERE portrait_image IS NOT NULL",
        ] {
            let query = format!("SELECT COUNT(*) FROM {with_picture}");
            assert_eq!(bench.number(&query), 1, "{with_picture}");
        }
        let asked = bench.tvmaze.asked();
        let calls = asked.iter().filter(|path| !path.starts_with("/uploads/"));
        assert_eq!(calls.count(), 3, "{asked:?}");
        assert!(bench.tmdb.asked().is_empty());

        bench.sql("UPDATE video_season_metadata SET asked_at = asked_at - 90000");
        bench.pass().await;
        bench.speak("de");
        bench.sql("UPDATE video_season_metadata SET asked_at = asked_at + 90000");
        bench.tvmaze.asked();
        assert_eq!(bench.pass().await, (PassOutcome::Completed, [0, 0, 0, 0]));
        assert!(
            bench.tvmaze.asked().is_empty(),
            "it has no other language to ask for"
        );
    }

    #[tokio::test]
    async fn only_a_certain_show_of_tvmazes_is_taken() {
        let old = tvmaze_hit(1, "Battlestar Galactica", "1978-09-17");
        let new = tvmaze_hit(2, "Battlestar Galactica", "2003-12-08");
        let twin = tvmaze_hit(3, "Battlestar: Galactica!", "2003-01-01");
        let other = tvmaze_hit(4, "Battlestar Galactica: Razor", "2003-10-05");
        let many: Vec<_> = (5..14)
            .map(|id| tvmaze_hit(id, "Else", "2003-01-01"))
            .chain([new.clone()])
            .collect();
        for (why, year, hits, expected) in [
            ("its year", Some(2003), vec![&old, &new, &other], Some(2)),
            ("another year", Some(2010), vec![&old, &new], None),
            ("two of one year", Some(2003), vec![&new, &twin], None),
            ("two without a year", None, vec![&old, &new], None),
            (
                "the only one without a year",
                None,
                vec![&new, &other],
                Some(2),
            ),
            (
                "maybe more without a year",
                None,
                many.iter().collect(),
                None,
            ),
            ("nothing", Some(2003), vec![], None),
        ] {
            let bench = Bench::with_tvmaze(false).await;
            let series = bench.series("Battlestar Galactica", year);
            let hits: Vec<_> = hits.into_iter().cloned().collect();
            bench
                .tvmaze
                .says("/search/shows", tvmaze_found(&hits))
                .says("/shows/2", tvmaze_show(2, "Battlestar Galactica", &[]));
            assert_eq!(bench.pass().await.0, PassOutcome::Completed);
            let entry = expected.map(EntryId::tvmaze);
            assert_eq!(bench.entry(series), entry, "{why}");
        }
    }

    #[tokio::test]
    async fn an_id_in_the_name_leads_to_tvmazes_show_before_any_search() {
        let bench = Bench::with_tvmaze(false).await;
        let (by_tvdb, by_imdb) = (bench.series("One", None), bench.series("Two", None));
        bench.sql(&format!(
            "UPDATE video_shows SET tvdb_id = 11 WHERE id = {}; \
             UPDATE video_shows SET imdb_id = 'tt0000022' WHERE id = {};",
            by_tvdb.row(),
            by_imdb.row()
        ));
        bench
            .tvmaze
            .says(
                "/lookup/shows?thetvdb=11",
                json!("https://api.tvmaze.com/shows/1"),
            )
            .says(
                "/lookup/shows?imdb=tt0000022",
                json!("https://api.tvmaze.com/shows/2"),
            )
            .says("/shows/1", tvmaze_show(1, "Eleven", &[]))
            .says("/shows/2", tvmaze_show(2, "Twenty-two", &[]));
        bench.pass().await;
        assert_eq!(bench.entry(by_tvdb), Some(EntryId::tvmaze(1)));
        assert_eq!(bench.entry(by_imdb), Some(EntryId::tvmaze(2)));
        let asked = bench.tvmaze.asked();
        assert!(!asked.contains(&"/search/shows".to_string()), "{asked:?}");
    }

    #[tokio::test]
    async fn a_german_name_is_found_among_the_titles_of_a_show_of_its_year() {
        let bench = Bench::with_tvmaze(false).await;
        let series = bench.series("Haus des Geldes", Some(2017));
        let undated = bench.series("Haus des Geldes", None);
        let papel = tvmaze_hit(27436, "La Casa de Papel", "2017-05-02");
        let of_year = |id| tvmaze_hit(id, "Something", "2017-01-01");
        let hits = [
            tvmaze_hit(1, "Older", "2001-01-01"),
            papel,
            of_year(2),
            of_year(3),
            of_year(4),
        ];
        bench
            .tvmaze
            .says("/search/shows", tvmaze_found(&hits))
            .says(
                "/shows/27436/akas",
                json!([
                    { "name": "Money Heist", "country": null },
                    { "name": "Haus des Geldes", "country": { "code": "DE" } }
                ]),
            )
            .says("/shows/27436", tvmaze_show(27436, "La Casa de Papel", &[]));
        bench.pass().await;
        assert_eq!(bench.entry(series), Some(EntryId::tvmaze(27436)));
        assert_eq!(bench.entry(undated), None, "a title alone isn't certain");
        let mut asked = bench.tvmaze.asked();
        asked.retain(|path| path.ends_with("/akas"));
        assert_eq!(
            asked,
            ["/shows/27436/akas", "/shows/2/akas", "/shows/3/akas"],
            "three at most, of its year"
        );
        bench.pass().await;
        let again = bench.tvmaze.asked();
        assert!(again.is_empty(), "its answers are kept: {again:?}");
    }

    #[tokio::test]
    async fn tvmaze_gets_only_what_tmdb_has_no_certain_entry_for() {
        let bench = Bench::with_tvmaze(true).await;
        let series = bench.series("Breaking Bad", Some(2008));
        tvmaze_knows_it(&bench);

        // It is down: the show waits.
        bench.tmdb.refuse(Some(StatusCode::BAD_GATEWAY));
        assert_eq!(bench.pass().await, (PassOutcome::Completed, [1, 0, 0, 1]));
        assert!(bench.tvmaze.asked().is_empty());

        bench.tmdb.refuse(None);
        tmdb_knows_it(&bench);
        bench.pass().await;
        assert_eq!(bench.entry(series), Some(EntryId::tmdb(1396)));
        assert!(bench.tvmaze.asked().is_empty());

        let other = bench.series("Breaking Bad", Some(2008));
        bench.tmdb.says("/search/tv", found(&[]));
        bench.sql("DELETE FROM metadata_cache");
        bench.pass().await;
        assert_eq!(bench.entry(other), Some(EntryId::tvmaze(169)));
        assert_eq!(bench.entry(series), Some(EntryId::tmdb(1396)));
    }

    #[tokio::test]
    async fn a_show_goes_back_to_tmdb_once_it_has_it_unless_an_admin_chose() {
        let bench = Bench::with_tvmaze(false).await;
        let auto = bench.series("Breaking Bad", Some(2008));
        let chosen = bench.series("Breaking Bad", Some(2008));
        tvmaze_knows_it(&bench);
        let cleared = bench.write(|conn| clear(conn, chosen).unwrap());
        let entry = EntryId::tvmaze(169);
        let look_up = bench.look_up();
        look_up
            .choose(&cleared, entry, SystemTime::now())
            .await
            .unwrap();
        bench.pass().await;
        assert_eq!(
            (bench.entry(auto), bench.entry(chosen)),
            (Some(entry), Some(entry))
        );

        // A key is entered: TMDB is asked at once, then once in 30 days.
        set_tmdb_key(&bench.temp, "a-long-token-of-tmdbs");
        bench.tmdb.says("/search/tv", found(&[]));
        assert_eq!(bench.pass().await, (PassOutcome::Completed, [1, 1, 0, 0]));
        assert_eq!(bench.entry(auto), Some(entry), "TMDB has none");
        bench.tmdb.asked();
        assert_eq!(bench.pass().await, (PassOutcome::Completed, [0, 0, 0, 0]));
        assert!(bench.tmdb.asked().is_empty());

        bench.sql(
            "UPDATE video_metadata SET tmdb_asked_at = tmdb_asked_at - 31 * 86400; \
             DELETE FROM metadata_cache;",
        );
        tmdb_knows_it(&bench);
        assert_eq!(bench.pass().await, (PassOutcome::Completed, [1, 1, 0, 0]));
        assert_eq!(bench.entry(auto), Some(EntryId::tmdb(1396)));
        assert_eq!(bench.entry(chosen), Some(entry));
        assert_eq!(
            bench.text("SELECT title FROM video_metadata WHERE source = 'tmdb'"),
            Some("Breaking Bad".to_string())
        );
        bench.sql("UPDATE video_metadata SET tmdb_asked_at = NULL");
        assert_eq!(bench.pass().await.1, [0, 0, 0, 0]);
    }

    #[tokio::test]
    async fn switched_off_again_tvmaze_is_asked_nothing_and_its_details_stay() {
        let bench = Bench::with_tvmaze(true).await;
        let series = bench.series("Breaking Bad", Some(2008));
        bench.tmdb.says("/search/tv", found(&[]));
        tvmaze_knows_it(&bench);
        bench.pass().await;
        bench.sql(
            "UPDATE video_metadata_settings SET tvmaze = 0; \
             UPDATE video_metadata SET fetched_at = 1, poster_image = NULL, tmdb_asked_at = 1; \
             UPDATE video_people SET portrait_image = NULL, portrait_fetched_at = NULL;",
        );
        bench.tvmaze.asked();

        assert_eq!(bench.pass().await, (PassOutcome::Completed, [1, 0, 0, 0]));
        assert!(!bench.tmdb.asked().is_empty(), "TMDB still is");
        assert!(bench.tvmaze.asked().is_empty());
        assert_eq!(bench.entry(series), Some(EntryId::tvmaze(169)));
        assert_eq!(
            bench.text("SELECT overview FROM video_metadata").as_deref(),
            Some("About Breaking Bad & more.")
        );
        assert_eq!(bench.pass().await.1, [0, 0, 0, 0]);
    }

    #[tokio::test]
    async fn nothing_of_a_sensitive_library_goes_to_tvmaze() {
        let bench = Bench::with_tvmaze(false).await;
        let series = bench.series("Diary", None);
        bench.sql("UPDATE video_shows SET tvdb_id = 5; UPDATE library SET is_sensitive = 1;");
        assert_eq!(bench.pass().await.1, [0, 0, 0, 0]);
        let refused = bench.look_up().refresh(series, SystemTime::now()).await;
        assert!(matches!(
            refused.unwrap_err().module(),
            Some(VideoMetadataError::SensitiveLibrary)
        ));
        assert!(bench.tvmaze.asked().is_empty());
    }

    #[tokio::test]
    async fn what_tvmaze_said_is_fetched_again_after_five_months_and_never_deleted() {
        let bench = Bench::with_tvmaze(true).await;
        let (at_tmdb, at_tvmaze) = (
            bench.series("Breaking Bad", Some(2008)),
            bench.series("Lost", Some(2004)),
        );
        bench.write(|conn| {
            for work in [at_tmdb, at_tvmaze] {
                let one = season(conn, work.row(), 1);
                episode(conn, one, 1, None);
            }
        });
        tmdb_knows_it(&bench);
        let pilot = season_answer(1, &[(1, "Pilot", "He cooks.", "2008-01-20")]);
        bench.tmdb.says("/tv/1396/season/1", pilot);
        bench
            .tvmaze
            .says(
                "/search/shows",
                tvmaze_found(&[tvmaze_hit(123, "Lost", "2004-09-22")]),
            )
            .says(
                "/shows/123",
                tvmaze_show(123, "Lost", &[(1, Some(1), "Crash", "2004-09-22")]),
            );
        bench.pass().await;
        assert_eq!(bench.entry(at_tvmaze), Some(EntryId::tvmaze(123)));

        let at = convert_system_time_to_unix_time(later(151));
        let due = bench.write(|conn| {
            let askable = db_video_metadata::askable(conn).unwrap();
            db_video_metadata::due(conn, &Language::english(), &askable, at).unwrap()
        });
        assert_eq!(due, [at_tmdb, at_tvmaze]);

        expire(&bench.temp.db, &bench.covers, &bench.modules, later(400))
            .await
            .unwrap();
        assert_eq!(bench.entry(at_tmdb), None);
        assert_eq!(bench.entry(at_tvmaze), Some(EntryId::tvmaze(123)));
        for (query, left) in [
            (
                "SELECT group_concat(title) FROM video_episode_metadata",
                "Crash",
            ),
            ("SELECT group_concat(title) FROM video_metadata", "Lost"),
            (
                "SELECT group_concat(DISTINCT source) FROM video_people \
                 WHERE portrait_image IS NOT NULL",
                "tvmaze",
            ),
        ] {
            assert_eq!(bench.text(query).as_deref(), Some(left), "{query}");
        }
        assert_eq!(
            bench.number("SELECT COUNT(*) FROM video_season_metadata"),
            1
        );
    }

    #[tokio::test]
    async fn an_episode_that_goes_by_date_is_found_at_tvmaze_too() {
        let bench = Bench::with_tvmaze(false).await;
        let series = bench.series("The Daily Show", None);
        bench.write(|conn| {
            let year = season(conn, series.row(), 2024);
            for day in ["2024-02-12", "2024-11-05"] {
                conn.execute(
                    "INSERT INTO video_episodes (season_id, aired_on) VALUES (?1, ?2)",
                    params![year, day],
                )
                .unwrap();
            }
        });
        bench
            .tvmaze
            .says(
                "/search/shows",
                tvmaze_found(&[tvmaze_hit(249, "The Daily Show", "1996-07-22")]),
            )
            .says(
                "/shows/249",
                tvmaze_show(
                    249,
                    "The Daily Show",
                    &[
                        (28, Some(1), "Last year", "2023-01-17"),
                        (29, Some(14), "Jon is back", "2024-02-12"),
                        (29, Some(90), "Election I", "2024-11-05"),
                        (29, Some(91), "Election II", "2024-11-05"),
                    ],
                ),
            );
        bench.pass().await;
        let titles = "SELECT group_concat(title) FROM video_episode_metadata";
        assert_eq!(bench.text(titles).as_deref(), Some("Jon is back"));
    }
}
