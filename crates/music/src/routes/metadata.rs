//! What an admin looks up on MusicBrainz about an album: the releases a search finds, the one they
//! confirm, forgetting a match; and starting the bulk pass.

use std::{sync::Arc, time::SystemTime};

use rusqlite::Connection;

use crate::{
    api_models::{
        AlbumEntry, AlbumPassScope, AlbumPassStatus, ReleaseCandidate, ReleaseCandidates,
    },
    metadata::{
        bulk_pass,
        merge::{self, ClearedAlbum},
        musicbrainz::{Release, Search},
        MusicMetadata, ReleaseId,
    },
    music_errors::MusicMetadataError,
    music_models::{MatchedBy, MusicAlbum},
    routes::browse,
};
use bookserver_core::{
    db::{convert_system_time_to_unix_time, Database},
    error_types::{AppErrors, DatabaseError},
    models::WithId,
    providers::{cache::Kept, http::Caller},
    scanner::cover_image_retriever::Covers,
};

/// The most characters an admin's search holds.
const MAX_QUERY_CHARS: usize = 200;

/// The releases MusicBrainz finds for the album `album_id` — for the words of `query`, else for its
/// title and artist — best first, each with whether it holds as many tracks as the album. 409
/// `metadata_contact_missing` without a contact, 404 `not_found` for an unknown album, 409
/// `sensitive_library` for one in a sensitive library, 400 `invalid_query` for a query of no or
/// more than 200 characters once trimmed.
pub async fn candidates(
    db: Arc<Database>,
    metadata: &MusicMetadata,
    album_id: i64,
    query: Option<String>,
    now: SystemTime,
) -> Result<ReleaseCandidates, AppErrors> {
    let musicbrainz = &metadata.musicbrainz;
    musicbrainz.check_contact()?;
    let album = Arc::clone(&db)
        .read(move |conn| merge::clear(conn, album_id))
        .await?;
    let words = match query.as_deref().map(str::trim) {
        Some(words) if words.is_empty() || words.chars().count() > MAX_QUERY_CHARS => {
            return Err(MusicMetadataError::InvalidQuery.into());
        }
        Some(words) => Some(words.to_string()),
        None => None,
    };
    let (search, shown) = match &words {
        Some(words) => (Search::Words(words), words.clone()),
        None => (album.search(), searched_for(&album)),
    };
    let found = musicbrainz
        .search(&db, search, Caller::Admin, Kept::Use, now)
        .await?;
    Ok(ReleaseCandidates {
        query: shown,
        candidates: found
            .into_iter()
            .map(|release| candidate(metadata, release, album.track_count))
            .collect(),
    })
}

/// What an album's own search is shown as: its title, then its credited artist.
fn searched_for(album: &ClearedAlbum) -> String {
    match album.credited_artist() {
        Some(artist) => format!("{} {artist}", album.title),
        None => album.title.clone(),
    }
}

fn candidate(metadata: &MusicMetadata, release: Release, track_count: i64) -> ReleaseCandidate {
    ReleaseCandidate {
        cover_url: metadata.musicbrainz.thumbnail(&release.release_id),
        release_id: release.release_id.to_string(),
        same_track_count: release.track_count == Some(track_count),
        title: release.title,
        artist: release.artist,
        year: release.year,
        country: release.country,
        format: release.format,
        track_count: release.track_count,
        release_type: release.release_type,
        score: release.score,
    }
}

/// Matches the album `album_id` to MusicBrainz's release `release_id` as an admin, in place of
/// any match before: looks the release up afresh, fetches its front cover for an album without one
/// of its own, and answers the album as an admin's list shows it. 400 `invalid_external_id` for an
/// id not in MusicBrainz's form, 404 `candidate_not_found` for one MusicBrainz doesn't know, and
/// otherwise as [`candidates`] refuses.
pub async fn choose(
    db: Arc<Database>,
    metadata: &MusicMetadata,
    covers: &Covers,
    album_id: i64,
    release_id: &str,
    now: SystemTime,
) -> Result<WithId<AlbumEntry>, AppErrors> {
    let musicbrainz = &metadata.musicbrainz;
    musicbrainz.check_contact()?;
    let id = ReleaseId::parse(release_id).ok_or(MusicMetadataError::InvalidReleaseId)?;
    let album = Arc::clone(&db)
        .read(move |conn| merge::clear(conn, album_id))
        .await?;
    let release = musicbrainz
        .lookup(&db, &id, Caller::Admin, Kept::Refresh, now)
        .await?;
    let fetched = match album.has_own_cover {
        true => None,
        false => musicbrainz.front_cover(&release.release_id).await,
    };
    let naming = covers.hold_naming().await;
    let cover = match fetched {
        Some(fetched) => fetched.write(covers, &naming).await,
        None => None,
    };
    let stored_id = release.release_id.clone();
    let matched_at = convert_system_time_to_unix_time(now);
    let entry = db
        .transact(move |conn| {
            Database::get_entry_with_connection::<MusicAlbum>(conn, album_id)?;
            merge::store(
                conn,
                album_id,
                &release,
                cover.as_deref(),
                MatchedBy::Admin,
                100,
                matched_at,
            )?;
            Ok(admin_entry(conn, album_id)?)
        })
        .await;
    // Released only after the commit: until then, a scan would take the new cover for an orphan.
    drop(naming);
    let entry = entry?;
    tracing::info!("Album {album_id} was matched by an admin to MusicBrainz release {stored_id}");
    Ok(entry)
}

/// Forgets the album `album_id`'s MusicBrainz match, if it has one, and answers the album as an
/// admin's list shows it now; 404 `not_found` for an unknown album.
pub async fn forget(db: Arc<Database>, album_id: i64) -> Result<WithId<AlbumEntry>, AppErrors> {
    db.transact(move |conn| {
        merge::forget(conn, album_id)?;
        Ok(admin_entry(conn, album_id)?)
    })
    .await
}

/// The album `album_id` as an admin's list shows it.
fn admin_entry(conn: &Connection, album_id: i64) -> Result<WithId<AlbumEntry>, DatabaseError> {
    let album = Database::get_entry_with_connection::<MusicAlbum>(conn, album_id)?;
    let entries = browse::album_entries(
        conn,
        vec![WithId {
            id: album_id,
            data: album,
        }],
        true,
    )?;
    entries
        .into_iter()
        .next()
        .ok_or(DatabaseError::EntryNotFound)
}

/// Starts a bulk pass over the library `library`, or every library when `None`, and answers the
/// status that shows it running. 409 `metadata_contact_missing` without a contact,
/// `metadata_scan_in_progress` while a pass runs; for a library, 404 `not_found` when it holds no
/// music and 409 `sensitive_library` when it is sensitive.
pub async fn scan(
    db: Arc<Database>,
    metadata: &MusicMetadata,
    covers: Covers,
    library: Option<i64>,
) -> Result<AlbumPassStatus, AppErrors> {
    metadata.musicbrainz.check_contact()?;
    let scope = match library {
        None => AlbumPassScope::All,
        Some(library_id) => {
            Arc::clone(&db)
                .read(move |conn| bulk_pass::library_scope(conn, library_id))
                .await?
        }
    };
    Ok(bulk_pass::start(
        &metadata.jobs,
        db,
        metadata.musicbrainz.clone(),
        covers,
        scope,
    )?)
}

#[cfg(test)]
mod tests {
    use axum::{
        http::{header, StatusCode},
        response::IntoResponse,
        Router,
    };
    use rusqlite::{params, Connection};
    use serde_json::{json, Value};

    use crate::{
        metadata::{
            metadata_jobs::AlbumPassJobs,
            musicbrainz::{
                tests::{
                    contact, covered_at, found, json_answer, looked_up, musicbrainz_at, parameter,
                    HOMOGENIC, POST,
                },
                MusicBrainz,
            },
            MusicMetadata,
        },
        test_support::{
            album, artist, library_with_directory, music_app_with, music_database, track, AlbumRow,
            TrackRow,
        },
    };
    use bookserver_core::{
        providers::contact::Contact,
        test_support::{authorized, call, encoded_image, logged_in, ProviderStub, TempDatabase},
    };

    /// A release MusicBrainz doesn't know.
    const UNKNOWN: &str = "99999999-9999-4999-8999-999999999999";

    /// A music library and a sensitive one, an admin and a member:
    /// - Homogenic, Björk's: 10 tracks, no year, no cover.
    /// - Post, Björk's: 11 tracks, 1995, its own cover `own.png`.
    /// - Hidden, in the sensitive library.
    struct Shelf {
        library: i64,
        secret_library: i64,
        books_library: i64,
        homogenic: i64,
        post: i64,
        hidden: i64,
        admin: String,
        member: String,
    }

    fn shelf(temp: &TempDatabase) -> Shelf {
        let (library, secret_library, books_library, homogenic, post, hidden) = temp
            .db
            .setup_new_transaction(|conn| {
                let (library, directory) = library_with_directory(conn, "Music", "music", "/m");
                let (secret_library, secret) =
                    library_with_directory(conn, "Secret", "music", "/s");
                conn.execute(
                    "UPDATE library SET is_sensitive = 1 WHERE id = ?1",
                    [secret_library],
                )
                .unwrap();
                let (books_library, _) = library_with_directory(conn, "Books", "books", "/b");
                let bjork = artist(conn, "Björk");
                let homogenic = album_of(conn, directory, "Homogenic", bjork, 10, None, None);
                let post = album_of(
                    conn,
                    directory,
                    "Post",
                    bjork,
                    11,
                    Some(1995),
                    Some("own.png"),
                );
                let hidden = album_of(conn, secret, "Hidden", bjork, 1, None, None);
                Ok((
                    library,
                    secret_library,
                    books_library,
                    homogenic,
                    post,
                    hidden,
                ))
            })
            .unwrap();
        Shelf {
            library,
            secret_library,
            books_library,
            homogenic,
            post,
            hidden,
            admin: logged_in(temp, "root", "admin"),
            member: logged_in(temp, "alice", "member"),
        }
    }

    /// An album `title` of `artist_id` in `directory` holding `tracks` tracks.
    fn album_of(
        conn: &Connection,
        directory: i64,
        title: &str,
        artist_id: i64,
        tracks: i64,
        year: Option<i64>,
        cover: Option<&str>,
    ) -> i64 {
        let id = album(
            conn,
            AlbumRow {
                directory,
                title,
                album_artist: Some(artist_id),
                year,
                cover,
            },
        );
        for number in 1..=tracks {
            track(
                conn,
                TrackRow {
                    album: id,
                    directory,
                    file_path: &format!("/m/{title}/{number}.flac"),
                    title: "t",
                    disc: None,
                    number: Some(number),
                    duration_ms: None,
                    artists: &[artist_id],
                },
            );
        }
        id
    }

    fn app_at(temp: &TempDatabase, musicbrainz: MusicBrainz) -> (Router, MusicMetadata) {
        let metadata = MusicMetadata {
            musicbrainz,
            jobs: AlbumPassJobs::new(),
        };
        (music_app_with(temp, metadata.clone()), metadata)
    }

    /// MusicBrainz's stand-in: a search finds Homogenic and its remixes, a lookup answers the
    /// release it names, but 404 for `UNKNOWN`.
    async fn musicbrainz_stub() -> ProviderStub {
        ProviderStub::routing(|uri| {
            if uri.starts_with("/release?") {
                return json_answer(json!({ "releases": [
                    found(HOMOGENIC, "Homogenic", "Björk", 10, 100),
                    found(POST, "Homogenic Remixes", "Björk", 3, 64),
                ]}));
            }
            match uri.contains(UNKNOWN) {
                true => (StatusCode::NOT_FOUND, "{}").into_response(),
                false => json_answer(looked_up(&uri[9..45], "Homogenic")),
            }
        })
        .await
    }

    /// What `method` on `uri` answers the session `token`: its status and its JSON, `Null` for
    /// none.
    async fn send(
        app: &Router,
        method: &str,
        uri: &str,
        token: &str,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let (status, _, answer) = call(app, authorized(method, uri, token, body)).await;
        (
            status,
            serde_json::from_slice(&answer).unwrap_or(Value::Null),
        )
    }

    fn candidates_of(album_id: i64) -> String {
        format!("/api/v1/music/albums/{album_id}/metadata/candidates")
    }

    fn source_of(album_id: i64) -> String {
        format!("/api/v1/music/albums/{album_id}/metadata_source")
    }

    fn scan_of(library_id: i64) -> String {
        format!("/api/v1/music/libraries/{library_id}/metadata/scan")
    }

    const SCAN: &str = "/api/v1/music/metadata/scan";
    const STATUS: &str = "/api/v1/music/metadata/scan/status";

    fn queries(stub: &ProviderStub) -> Vec<String> {
        stub.seen()
            .iter()
            .filter_map(|request| parameter(&request.uri, "query"))
            .collect()
    }

    #[tokio::test]
    async fn an_admin_is_shown_the_releases_for_the_albums_title_and_artist_else_for_their_words() {
        let temp = music_database();
        let shelf = shelf(&temp);
        let stub = musicbrainz_stub().await;
        let (app, _) = app_at(
            &temp,
            covered_at(&stub, "https://covers.example", contact()),
        );
        let uri = candidates_of(shelf.homogenic);

        let (status, own) = send(&app, "GET", &uri, &shelf.admin, None).await;
        let worded_uri = format!("{uri}?query=%20bjork%20%20debut%20");
        let (worded_status, worded) = send(&app, "GET", &worded_uri, &shelf.admin, None).await;

        assert_eq!((status, worded_status), (StatusCode::OK, StatusCode::OK));
        assert_eq!(own["query"], "Homogenic Björk");
        assert_eq!(
            own["candidates"][0],
            json!({
                "release_id": HOMOGENIC,
                "title": "Homogenic",
                "artist": "Björk",
                "year": 1997,
                "country": "GB",
                "format": "CD",
                "track_count": 10,
                "release_type": "Album",
                "score": 100,
                "same_track_count": true,
                "cover_url": format!("https://covers.example/release/{HOMOGENIC}/front-250"),
            })
        );
        assert_eq!(own["candidates"][1]["release_id"], POST);
        assert_eq!(own["candidates"][1]["same_track_count"], false);
        assert_eq!(worded["query"], "bjork  debut");
        assert_eq!(worded["candidates"], own["candidates"]);
        assert_eq!(
            queries(&stub),
            [
                r#"release:"Homogenic" AND artist:"Björk""#,
                r#"(release:"bjork" OR artist:"bjork") AND (release:"debut" OR artist:"debut")"#,
            ]
        );
    }

    #[tokio::test]
    async fn an_admins_choice_is_shown_beside_the_files_facts_to_everyone_its_match_to_admins_alone(
    ) {
        let temp = music_database();
        let shelf = shelf(&temp);
        let picture = encoded_image(image::ImageFormat::Png, 4, 4);
        let served = picture.clone();
        let archive =
            ProviderStub::routing(move |_| (StatusCode::OK, served.clone()).into_response()).await;
        let stub = musicbrainz_stub().await;
        let (app, _) = app_at(&temp, covered_at(&stub, &archive.url, contact()));
        std::fs::write(temp.covers.path().join("own.png"), b"own").unwrap();
        let choose = |release: &str| Some(json!({ "release_id": release }));

        let (status, homogenic) = send(
            &app,
            "PUT",
            &source_of(shelf.homogenic),
            &shelf.admin,
            choose(&format!(" {} ", HOMOGENIC.to_uppercase())),
        )
        .await;
        let (post_status, post) = send(
            &app,
            "PUT",
            &source_of(shelf.post),
            &shelf.admin,
            choose(POST),
        )
        .await;

        assert_eq!((status, post_status), (StatusCode::OK, StatusCode::OK));
        assert_eq!(
            (
                &homogenic["id"],
                &homogenic["year"],
                &homogenic["genres"],
                &homogenic["release_type"],
                &homogenic["has_cover"],
                &homogenic["matched"],
                &homogenic["score"],
            ),
            (
                &json!(shelf.homogenic),
                &json!(1997),
                &json!("electronic, trip hop"),
                &json!("Album"),
                &json!(true),
                &json!("admin"),
                &json!(100),
            )
        );
        assert_eq!(post["year"], 1995, "the files' year wins");
        assert_eq!(
            archive.seen().len(),
            1,
            "Post's own cover leaves the archive unasked"
        );

        let list = format!("/api/v1/music/libraries/{}/albums?sort=year", shelf.library);
        let (_, as_member) = send(&app, "GET", &list, &shelf.member, None).await;
        let (_, as_admin) = send(&app, "GET", &list, &shelf.admin, None).await;
        assert_eq!(
            as_member
                .as_array()
                .unwrap()
                .iter()
                .map(|entry| (entry["title"].clone(), entry["year"].clone()))
                .collect::<Vec<_>>(),
            [
                (json!("Homogenic"), json!(1997)),
                (json!("Post"), json!(1995))
            ],
            "MusicBrainz's year is sorted by too"
        );
        assert!(as_member[0].get("matched").is_none() && as_member[0].get("score").is_none());
        assert_eq!(as_member[0]["genres"], "electronic, trip hop");
        assert_eq!(
            (&as_admin[0]["matched"], &as_admin[0]["score"]),
            (&json!("admin"), &json!(100))
        );

        let cover = |album_id: i64| format!("/api/v1/music/albums/{album_id}/cover");
        let (_, headers, body) = call(
            &app,
            authorized("GET", &cover(shelf.homogenic), &shelf.member, None),
        )
        .await;
        assert_eq!(
            (headers[header::CONTENT_TYPE].to_str().unwrap(), body),
            ("image/png", picture)
        );
        let (_, _, own) = call(
            &app,
            authorized("GET", &cover(shelf.post), &shelf.member, None),
        )
        .await;
        assert_eq!(own, b"own");
    }

    #[tokio::test]
    async fn forgetting_a_match_leaves_the_album_as_its_files_state_it() {
        let temp = music_database();
        let shelf = shelf(&temp);
        let stub = musicbrainz_stub().await;
        let (app, _) = app_at(&temp, musicbrainz_at(&stub, contact()));
        let chosen = Some(json!({ "release_id": HOMOGENIC }));
        send(
            &app,
            "PUT",
            &source_of(shelf.homogenic),
            &shelf.admin,
            chosen,
        )
        .await;

        let (status, answered) = send(
            &app,
            "DELETE",
            &source_of(shelf.homogenic),
            &shelf.admin,
            None,
        )
        .await;
        let (again, _) = send(
            &app,
            "DELETE",
            &source_of(shelf.homogenic),
            &shelf.admin,
            None,
        )
        .await;

        assert_eq!((status, again), (StatusCode::OK, StatusCode::OK));
        let list = format!("/api/v1/music/libraries/{}/albums", shelf.library);
        let (_, albums) = send(&app, "GET", &list, &shelf.admin, None).await;
        let homogenic = &albums[0];
        assert_eq!(&answered, homogenic, "answered as the list shows it");
        assert_eq!(homogenic["title"], "Homogenic");
        assert_eq!(
            (
                &homogenic["year"],
                &homogenic["genres"],
                &homogenic["release_type"],
                &homogenic["has_cover"]
            ),
            (&Value::Null, &Value::Null, &Value::Null, &json!(false))
        );
        assert!(homogenic.get("matched").is_none());
    }

    #[tokio::test]
    async fn a_lookup_or_pass_is_refused_with_its_own_status_and_key() {
        let temp = music_database();
        let shelf = shelf(&temp);
        let stub = musicbrainz_stub().await;
        let (app, _) = app_at(&temp, musicbrainz_at(&stub, contact()));
        let chosen = |release: &str| Some(json!({ "release_id": release }));
        let long = "a".repeat(201);

        for (method, uri, body, status, key) in [
            ("GET", candidates_of(9999), None, 404, "not_found"),
            ("PUT", source_of(9999), chosen(HOMOGENIC), 404, "not_found"),
            ("DELETE", source_of(9999), None, 404, "not_found"),
            (
                "GET",
                candidates_of(shelf.hidden),
                None,
                409,
                "sensitive_library",
            ),
            (
                "PUT",
                source_of(shelf.hidden),
                chosen(HOMOGENIC),
                409,
                "sensitive_library",
            ),
            (
                "POST",
                scan_of(shelf.secret_library),
                None,
                409,
                "sensitive_library",
            ),
            ("POST", scan_of(shelf.books_library), None, 404, "not_found"),
            ("POST", scan_of(9999), None, 404, "not_found"),
            (
                "PUT",
                source_of(shelf.homogenic),
                chosen("not-a-release"),
                400,
                "invalid_external_id",
            ),
            (
                "PUT",
                source_of(shelf.homogenic),
                chosen(UNKNOWN),
                404,
                "candidate_not_found",
            ),
            (
                "GET",
                format!("{}?query=%20%20", candidates_of(shelf.homogenic)),
                None,
                400,
                "invalid_query",
            ),
            (
                "GET",
                format!("{}?query={long}", candidates_of(shelf.homogenic)),
                None,
                400,
                "invalid_query",
            ),
        ] {
            let answer = send(&app, method, &uri, &shelf.admin, body).await;
            assert_eq!(
                answer,
                (
                    StatusCode::from_u16(status).unwrap(),
                    json!({ "error": key })
                ),
                "{method} {uri}"
            );
        }
        assert_eq!(
            stub.seen().len(),
            1,
            "only the unknown release reached MusicBrainz"
        );
    }

    #[tokio::test]
    async fn without_a_contact_nothing_is_asked_of_musicbrainz() {
        let temp = music_database();
        let shelf = shelf(&temp);
        let stub = musicbrainz_stub().await;
        let (app, _) = app_at(&temp, musicbrainz_at(&stub, Contact::default()));

        for (method, uri, body) in [
            ("GET", candidates_of(shelf.homogenic), None),
            (
                "PUT",
                source_of(shelf.homogenic),
                Some(json!({ "release_id": HOMOGENIC })),
            ),
            ("POST", SCAN.to_string(), None),
            ("POST", scan_of(shelf.library), None),
        ] {
            let answer = send(&app, method, &uri, &shelf.admin, body).await;
            assert_eq!(
                answer,
                (
                    StatusCode::CONFLICT,
                    json!({ "error": "metadata_contact_missing" })
                ),
                "{method} {uri}"
            );
        }
        assert!(stub.seen().is_empty());
    }

    #[tokio::test]
    async fn only_an_admin_looks_up_matches_forgets_or_starts_a_pass() {
        let temp = music_database();
        let shelf = shelf(&temp);
        let stub = musicbrainz_stub().await;
        let (app, _) = app_at(&temp, musicbrainz_at(&stub, contact()));
        let chosen = Some(json!({ "release_id": HOMOGENIC }));

        for (method, uri, body) in [
            ("GET", candidates_of(shelf.homogenic), None),
            ("PUT", source_of(shelf.homogenic), chosen.clone()),
            ("DELETE", source_of(shelf.homogenic), None),
            ("POST", SCAN.to_string(), None),
            ("POST", scan_of(shelf.library), None),
            ("GET", STATUS.to_string(), None),
        ] {
            let (status, _) = send(&app, method, &uri, &shelf.member, body.clone()).await;
            let (signed_out, _) = send(&app, method, &uri, "nobody", body).await;
            assert_eq!(
                (status, signed_out),
                (StatusCode::FORBIDDEN, StatusCode::UNAUTHORIZED),
                "{method} {uri}"
            );
        }
        assert!(stub.seen().is_empty());
    }

    #[tokio::test]
    async fn one_pass_runs_at_a_time_and_its_status_shows_it_running() {
        let temp = music_database();
        let shelf = shelf(&temp);
        let stub = ProviderStub::silent().await;
        let (app, _) = app_at(&temp, musicbrainz_at(&stub, contact()));

        let (status, started) = send(&app, "POST", SCAN, &shelf.admin, None).await;
        let second = send(&app, "POST", SCAN, &shelf.admin, None).await;
        let of_library = send(&app, "POST", &scan_of(shelf.library), &shelf.admin, None).await;
        let (_, running) = send(&app, "GET", STATUS, &shelf.admin, None).await;

        assert_eq!(status, StatusCode::ACCEPTED);
        assert_eq!(
            (&started["current"]["scope"], &started["last"]),
            (&json!("all"), &Value::Null)
        );
        let busy = (
            StatusCode::CONFLICT,
            json!({ "error": "metadata_scan_in_progress" }),
        );
        assert_eq!((second, of_library), (busy.clone(), busy));
        assert_eq!(running["current"]["scope"], "all");
    }

    #[tokio::test]
    async fn a_libraries_pass_ends_with_how_it_went_in_the_status() {
        let temp = music_database();
        let shelf = shelf(&temp);
        let stub = musicbrainz_stub().await;
        let (app, metadata) = app_at(&temp, musicbrainz_at(&stub, contact()));
        temp.db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "UPDATE music_albums SET tagged_release_id = ?1 WHERE id = ?2",
                    params![POST, shelf.post],
                )
                .unwrap();
                Ok(())
            })
            .unwrap();

        let (status, started) =
            send(&app, "POST", &scan_of(shelf.library), &shelf.admin, None).await;
        metadata.jobs.idle().await;
        let (_, ended) = send(&app, "GET", STATUS, &shelf.admin, None).await;

        assert_eq!(status, StatusCode::ACCEPTED);
        assert_eq!(
            started["current"]["scope"],
            json!({ "library": shelf.library })
        );
        assert_eq!(ended["current"], Value::Null);
        let last = &ended["last"];
        assert_eq!(
            (
                &last["scope"],
                &last["outcome"],
                &last["albums"],
                &last["matched"],
                &last["unmatched"],
                &last["failed"],
            ),
            (
                &json!({ "library": shelf.library }),
                &json!("completed"),
                &json!(2),
                &json!(2),
                &json!(0),
                &json!(0),
            )
        );
    }
}
