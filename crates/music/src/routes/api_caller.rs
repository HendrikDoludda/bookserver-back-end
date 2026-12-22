//! Music's HTTP handlers, served under `/api/v1/music`.

use std::{sync::Arc, time::SystemTime};

use axum::{
    body::Body,
    extract::State,
    http::{Request, Response, StatusCode},
    Json,
};

use crate::{
    api_models::{
        AlbumEntry, AlbumListQuery, AlbumPassStatus, ArtistAlbumsQuery, ArtistEntry,
        ArtistListQuery, CandidatesQuery, ListeningSessions, MusicStatistics, MusicStatisticsQuery,
        PlaylistEntry, PlaylistName, PlaylistTracks, ReleaseCandidates, ReleaseChoice, SearchQuery,
        SearchResults, TrackEntry,
    },
    metadata::MusicMetadata,
    routes::{
        browse, listening, metadata, playlists,
        readers::{AlbumReader, TrackReader},
        search, served_files,
    },
};
use bookserver_core::{
    db::{convert_system_time_to_unix_time, Database},
    error_types::AppErrors,
    models::WithId,
    routes::api_caller::extractors::{
        AdminSession, AuthSession, JsonBody, LibraryReader, PathParams, QueryParams,
    },
    scanner::cover_image_retriever::Covers,
    stream_reader::serve_file,
};

/// `GET /api/v1/music/libraries/{id}/artists?sort=&direction=&limit=&offset=`: the main artists
/// of the library's albums, each with how many of them they are a main artist of and their
/// initial — by name unless `sort` is `albums`, `direction` `asc` or `desc`, every one unless
/// `limit` asks for a page; 404 `not_found` for a library that holds no music.
pub async fn get_library_artists(
    LibraryReader { id: library_id, .. }: LibraryReader,
    State(db): State<Arc<Database>>,
    QueryParams(query): QueryParams<ArtistListQuery>,
) -> Result<Json<Vec<WithId<ArtistEntry>>>, AppErrors> {
    browse::music_library(Arc::clone(&db), library_id).await?;
    Ok(Json(
        browse::artists_of_library(db, library_id, query).await?,
    ))
}

/// `GET /api/v1/music/libraries/{id}/albums?sort=&direction=&limit=&offset=`: the library's
/// albums — by title unless `sort` is `artist`, `year` or `added`, `direction` `asc` or `desc`,
/// every one unless `limit` asks for a page; 404 `not_found` for a library that holds no music.
pub async fn get_library_albums(
    LibraryReader {
        user_id,
        id: library_id,
    }: LibraryReader,
    State(db): State<Arc<Database>>,
    QueryParams(query): QueryParams<AlbumListQuery>,
) -> Result<Json<Vec<WithId<AlbumEntry>>>, AppErrors> {
    browse::music_library(Arc::clone(&db), library_id).await?;
    Ok(Json(
        browse::albums_of_library(db, user_id, library_id, query).await?,
    ))
}

/// `GET /api/v1/music/artists/{id}/albums?library=`: the albums the artist is a main artist of,
/// of the library `library` alone when given, the oldest first; 404 `not_found` for an unknown
/// artist, one with no album the caller may see, or a library that holds no music or is hidden
/// from them.
pub async fn get_artist_albums(
    session: AuthSession,
    State(db): State<Arc<Database>>,
    PathParams(artist_id): PathParams<i64>,
    QueryParams(query): QueryParams<ArtistAlbumsQuery>,
) -> Result<Json<Vec<WithId<AlbumEntry>>>, AppErrors> {
    Ok(Json(
        browse::albums_of_artist(db, session.0.user_id, artist_id, query.library).await?,
    ))
}

/// `GET /api/v1/music/albums/{id}/tracks`: the album's tracks by disc, number, then title; 404
/// `not_found` for an unknown album.
pub async fn get_album_tracks(
    AlbumReader { id: album_id }: AlbumReader,
    State(db): State<Arc<Database>>,
) -> Result<Json<Vec<WithId<TrackEntry>>>, AppErrors> {
    Ok(Json(browse::tracks_of_album(db, album_id).await?))
}

/// `GET /api/v1/music/albums/{id}/cover`: the album's cover — its files', else MusicBrainz's —
/// with HTTP range support; 404 `not_found` for an album without one.
pub async fn get_album_cover(
    AlbumReader { id: album_id }: AlbumReader,
    State(db): State<Arc<Database>>,
    State(covers): State<Covers>,
    request: Request<Body>,
) -> Result<Response<Body>, AppErrors> {
    let path = served_files::cover_file(db, &covers, album_id).await?;
    Ok(serve_file(&path, None, request).await)
}

/// `GET /api/v1/music/tracks/{id}/file`: the track's file as its audio media type, with HTTP
/// range support.
pub async fn get_track_file(
    TrackReader { id: track_id }: TrackReader,
    State(db): State<Arc<Database>>,
    request: Request<Body>,
) -> Result<Response<Body>, AppErrors> {
    let path = served_files::track_file(db, track_id).await?;
    Ok(serve_file(&path, bookserver_audio::media_type(&path), request).await)
}

/// `GET /api/v1/music/search?query=`: the main artists, albums and tracks the words of `query`
/// find, at most 50 each, best first; 400 `invalid_request` for a query of no or more than 200
/// characters once trimmed.
pub async fn search_music(
    session: AuthSession,
    State(db): State<Arc<Database>>,
    QueryParams(query): QueryParams<SearchQuery>,
) -> Result<Json<SearchResults>, AppErrors> {
    Ok(Json(
        search::search(db, session.0.user_id, &query.query).await?,
    ))
}

/// `POST /api/v1/music/listening_sessions` with `{"sessions": [{"id", "track_id", "started_at",
/// "seconds", "utc_offset"}]}`, at most 500: keeps the time the caller listened to music.
pub async fn add_listening_sessions(
    session: AuthSession,
    State(db): State<Arc<Database>>,
    JsonBody(sent): JsonBody<ListeningSessions>,
) -> Result<StatusCode, AppErrors> {
    let now = convert_system_time_to_unix_time(SystemTime::now());
    listening::keep_sessions(db, session.0.user_id, sent.sessions, now).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /api/v1/music/statistics?year=`: the caller's year in music.
pub async fn get_music_statistics(
    session: AuthSession,
    State(db): State<Arc<Database>>,
    QueryParams(query): QueryParams<MusicStatisticsQuery>,
) -> Result<Json<MusicStatistics>, AppErrors> {
    Ok(Json(
        listening::statistics(db, session.0.user_id, query.year).await?,
    ))
}

/// `GET /api/v1/music/playlists`: the caller's playlists by name, each with its track count and
/// length.
pub async fn get_playlists(
    session: AuthSession,
    State(db): State<Arc<Database>>,
) -> Result<Json<Vec<WithId<PlaylistEntry>>>, AppErrors> {
    Ok(Json(playlists::playlists_of(db, session.0.user_id).await?))
}

/// `POST /api/v1/music/playlists` with `{"name"}`: 201 with the caller's new, empty playlist; 400
/// `invalid_name` for a name of no or more than 200 characters once trimmed.
pub async fn create_playlist(
    session: AuthSession,
    State(db): State<Arc<Database>>,
    JsonBody(body): JsonBody<PlaylistName>,
) -> Result<(StatusCode, Json<WithId<PlaylistEntry>>), AppErrors> {
    let created = playlists::create(db, session.0.user_id, &body.name).await?;
    Ok((StatusCode::CREATED, Json(created)))
}

/// `PATCH /api/v1/music/playlists/{id}` with `{"name"}`: the renamed playlist; 400 `invalid_name`
/// as on creation, 404 `not_found` for a playlist that isn't the caller's.
pub async fn rename_playlist(
    session: AuthSession,
    State(db): State<Arc<Database>>,
    PathParams(id): PathParams<i64>,
    JsonBody(body): JsonBody<PlaylistName>,
) -> Result<Json<WithId<PlaylistEntry>>, AppErrors> {
    Ok(Json(
        playlists::rename(db, session.0.user_id, id, &body.name).await?,
    ))
}

/// `DELETE /api/v1/music/playlists/{id}`: 204; 404 `not_found` for a playlist that isn't the
/// caller's.
pub async fn delete_playlist(
    session: AuthSession,
    State(db): State<Arc<Database>>,
    PathParams(id): PathParams<i64>,
) -> Result<StatusCode, AppErrors> {
    playlists::delete(db, session.0.user_id, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /api/v1/music/playlists/{id}/tracks`: the playlist's tracks in its order, a track as often
/// as it is there, without those hidden from the caller; 404 `not_found` for a playlist that isn't
/// the caller's.
pub async fn get_playlist_tracks(
    session: AuthSession,
    State(db): State<Arc<Database>>,
    PathParams(id): PathParams<i64>,
) -> Result<Json<Vec<WithId<TrackEntry>>>, AppErrors> {
    Ok(Json(playlists::tracks_of(db, session.0.user_id, id).await?))
}

/// `PUT /api/v1/music/playlists/{id}/tracks` with `{"tracks": [id, …]}`: the playlist's whole new
/// order, answered as the GET, tracks hidden from the caller staying at its end; 404 `not_found` for a playlist that isn't the caller's, 400
/// `invalid_request` for more than 10 000 tracks or an unknown one.
pub async fn set_playlist_tracks(
    session: AuthSession,
    State(db): State<Arc<Database>>,
    PathParams(id): PathParams<i64>,
    JsonBody(body): JsonBody<PlaylistTracks>,
) -> Result<Json<Vec<WithId<TrackEntry>>>, AppErrors> {
    Ok(Json(
        playlists::set_tracks(db, session.0.user_id, id, body.tracks).await?,
    ))
}

/// `GET /api/v1/music/albums/{id}/metadata/candidates?query=` (admin): up to 10 MusicBrainz
/// releases for the words of `query`, else for the album's title and artist, best first; 409
/// `metadata_contact_missing` without a contact, 404 `not_found` for an unknown album, 409
/// `sensitive_library` for one in a sensitive library, 400 `invalid_query` for a query of no or
/// more than 200 characters once trimmed.
pub async fn get_album_candidates(
    _admin: AdminSession,
    State(db): State<Arc<Database>>,
    State(music): State<MusicMetadata>,
    PathParams(album_id): PathParams<i64>,
    QueryParams(query): QueryParams<CandidatesQuery>,
) -> Result<Json<ReleaseCandidates>, AppErrors> {
    let found = metadata::candidates(db, &music, album_id, query.query, SystemTime::now()).await?;
    Ok(Json(found))
}

/// `PUT /api/v1/music/albums/{id}/metadata_source` with `{"release_id"}` (admin): the album
/// matched to that release, answered as an admin's list shows it; 400 `invalid_external_id` for
/// an id not in MusicBrainz's form, 404 `candidate_not_found` for one MusicBrainz doesn't know,
/// otherwise as the candidates refuse.
pub async fn choose_album_release(
    _admin: AdminSession,
    State(db): State<Arc<Database>>,
    State(covers): State<Covers>,
    State(music): State<MusicMetadata>,
    PathParams(album_id): PathParams<i64>,
    JsonBody(choice): JsonBody<ReleaseChoice>,
) -> Result<Json<WithId<AlbumEntry>>, AppErrors> {
    let now = SystemTime::now();
    let entry = metadata::choose(db, &music, &covers, album_id, &choice.release_id, now).await?;
    Ok(Json(entry))
}

/// `DELETE /api/v1/music/albums/{id}/metadata_source` (admin): the album's MusicBrainz match
/// forgotten, the album answered as an admin's list shows it now; 404 `not_found` for an unknown
/// album.
pub async fn forget_album_release(
    _admin: AdminSession,
    State(db): State<Arc<Database>>,
    PathParams(album_id): PathParams<i64>,
) -> Result<Json<WithId<AlbumEntry>>, AppErrors> {
    Ok(Json(metadata::forget(db, album_id).await?))
}

/// `POST /api/v1/music/metadata/scan` (admin): 202 with the status of the bulk pass started over
/// every library; 409 `metadata_contact_missing` without a contact, `metadata_scan_in_progress`
/// while a pass runs.
pub async fn scan_all_albums(
    _admin: AdminSession,
    State(db): State<Arc<Database>>,
    State(covers): State<Covers>,
    State(music): State<MusicMetadata>,
) -> Result<(StatusCode, Json<AlbumPassStatus>), AppErrors> {
    let status = metadata::scan(db, &music, covers, None).await?;
    Ok((StatusCode::ACCEPTED, Json(status)))
}

/// `POST /api/v1/music/libraries/{id}/metadata/scan` (admin): as the pass over every library, over
/// this one; 404 `not_found` for a library that holds no music, 409 `sensitive_library` for a
/// sensitive one.
pub async fn scan_library_albums(
    _admin: AdminSession,
    State(db): State<Arc<Database>>,
    State(covers): State<Covers>,
    State(music): State<MusicMetadata>,
    PathParams(library_id): PathParams<i64>,
) -> Result<(StatusCode, Json<AlbumPassStatus>), AppErrors> {
    let status = metadata::scan(db, &music, covers, Some(library_id)).await?;
    Ok((StatusCode::ACCEPTED, Json(status)))
}

/// `GET /api/v1/music/metadata/scan/status` (admin): the bulk pass that runs, with how far it got,
/// and the last one that ended.
pub async fn album_scan_status(
    _admin: AdminSession,
    State(music): State<MusicMetadata>,
) -> Json<AlbumPassStatus> {
    Json(music.jobs.status())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use axum::{
        http::{header, StatusCode},
        Router,
    };
    use serde_json::{json, Value};
    use tower::ServiceExt;

    use crate::test_support::{
        album, artist, library_with_directory, music_app, music_database, signed_in, track,
        AlbumRow, TrackRow,
    };
    use bookserver_core::test_support::{authorized, call, TempDatabase, TempDir};

    /// What the GET of `uri` answers alice: its status and its JSON, `Null` for no JSON.
    async fn get(app: &Router, uri: &str) -> (StatusCode, Value) {
        let (status, _, body) = call(app, authorized("GET", uri, "alice", None)).await;
        (status, serde_json::from_slice(&body).unwrap_or(Value::Null))
    }

    /// The `field` of each entry of `list`.
    fn field(list: &Value, field: &str) -> Vec<Value> {
        list.as_array()
            .unwrap()
            .iter()
            .map(|entry| entry[field].clone())
            .collect()
    }

    /// The ids of a music library, its directory, artists, albums and tracks.
    #[derive(Debug)]
    struct Catalog {
        library: i64,
        directory: i64,
        bjork: i64,
        mark_bell: i64,
        alpha: i64,
        beta: i64,
        homogenic: i64,
        mix: i64,
        solo: i64,
        noise: i64,
        hunter: i64,
        joga: i64,
    }

    /// A music library holding four albums:
    /// - Homogenic (1997), Björk's: Hunter by Björk and Mark Bell, Jóga by Björk; a cover.
    /// - Mix (2001), no album artist: a track by Alpha, one by Beta and Björk.
    /// - Solo, no album artist: a track by Alpha, one by Alpha and Beta.
    /// - Untitled noise (1990), no album artist: a track of no artist or length.
    fn catalog(temp: &TempDatabase) -> Catalog {
        temp.db
            .setup_new_transaction(|conn| {
                let (library, directory) = library_with_directory(conn, "Music", "music", "/m");
                let [bjork, mark_bell, alpha, beta] =
                    ["Björk", "Mark Bell", "Alpha", "Beta"].map(|name| artist(conn, name));
                let album_row = |title, album_artist, year, cover| AlbumRow {
                    directory,
                    title,
                    album_artist,
                    year,
                    cover,
                };
                let homogenic = album(
                    conn,
                    album_row("Homogenic", Some(bjork), Some(1997), Some("h.png")),
                );
                let mix = album(conn, album_row("Mix", None, Some(2001), None));
                let solo = album(conn, album_row("Solo", None, None, None));
                let noise = album(conn, album_row("Untitled noise", None, Some(1990), None));
                let track_row =
                    |album, file_path: &str, title: &str, number, duration_ms, artists: &[i64]| {
                        track(
                            conn,
                            TrackRow {
                                album,
                                directory,
                                file_path,
                                title,
                                disc: None,
                                number,
                                duration_ms,
                                artists,
                            },
                        )
                    };
                let hunter = track_row(
                    homogenic,
                    "/m/h/3.flac",
                    "Hunter",
                    Some(3),
                    Some(1000),
                    &[bjork, mark_bell],
                );
                let joga = track_row(
                    homogenic,
                    "/m/h/1.flac",
                    "Jóga",
                    Some(1),
                    Some(2000),
                    &[bjork],
                );
                track_row(mix, "/m/x/1.flac", "One", Some(1), Some(10), &[alpha]);
                track_row(mix, "/m/x/2.flac", "Two", Some(2), Some(20), &[beta, bjork]);
                track_row(solo, "/m/s/1.flac", "A", Some(1), Some(5), &[alpha]);
                track_row(solo, "/m/s/2.flac", "B", Some(2), Some(5), &[alpha, beta]);
                track_row(noise, "/m/n/1.flac", "Hiss", None, None, &[]);
                Ok(Catalog {
                    library,
                    directory,
                    bjork,
                    mark_bell,
                    alpha,
                    beta,
                    homogenic,
                    mix,
                    solo,
                    noise,
                    hunter,
                    joga,
                })
            })
            .unwrap()
    }

    /// A database with `catalog`, alice signed in, and music's routes on it.
    fn served() -> (TempDatabase, Catalog, Router) {
        let temp = music_database();
        let catalog = catalog(&temp);
        signed_in(&temp, "alice");
        let app = music_app(&temp);
        (temp, catalog, app)
    }

    #[tokio::test]
    async fn an_album_answers_its_one_main_artist_or_the_mark_of_several_and_its_tallies() {
        let (_temp, c, app) = served();

        let (status, albums) = get(
            &app,
            &format!("/api/v1/music/libraries/{}/albums", c.library),
        )
        .await;

        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            albums,
            json!([
                {
                    "id": c.homogenic, "title": "Homogenic", "initial": "H",
                    "artist": {"id": c.bjork, "name": "Björk"}, "various_artists": false,
                    "year": 1997, "genres": null, "release_type": null, "track_count": 2,
                    "duration_ms": 3000, "has_cover": true
                },
                {
                    "id": c.mix, "title": "Mix", "initial": "M", "artist": null,
                    "various_artists": true, "year": 2001, "genres": null, "release_type": null,
                    "track_count": 2, "duration_ms": 30, "has_cover": false
                },
                {
                    "id": c.solo, "title": "Solo", "initial": "S",
                    "artist": {"id": c.alpha, "name": "Alpha"}, "various_artists": false,
                    "year": null, "genres": null, "release_type": null, "track_count": 2,
                    "duration_ms": 10, "has_cover": false
                },
                {
                    "id": c.noise, "title": "Untitled noise", "initial": "U", "artist": null,
                    "various_artists": false, "year": 1990, "genres": null, "release_type": null,
                    "track_count": 1, "duration_ms": 0, "has_cover": false
                },
            ])
        );
    }

    #[tokio::test]
    async fn a_librarys_albums_sort_by_title_artist_year_or_added_either_way_and_page() {
        let (_temp, c, app) = served();
        let ids = |sort: &str| format!("/api/v1/music/libraries/{}/albums?{sort}", c.library);
        let cases = [
            (
                "sort=title&direction=desc",
                vec![c.noise, c.solo, c.mix, c.homogenic],
            ),
            ("sort=artist", vec![c.solo, c.homogenic, c.mix, c.noise]),
            (
                "sort=artist&direction=desc",
                vec![c.homogenic, c.solo, c.mix, c.noise],
            ),
            ("sort=year", vec![c.mix, c.homogenic, c.noise, c.solo]),
            (
                "sort=year&direction=asc",
                vec![c.noise, c.homogenic, c.mix, c.solo],
            ),
            ("sort=added", vec![c.noise, c.solo, c.mix, c.homogenic]),
            (
                "sort=added&direction=asc",
                vec![c.homogenic, c.mix, c.solo, c.noise],
            ),
            ("limit=2&offset=1", vec![c.mix, c.solo]),
            ("offset=9", vec![]),
        ];
        for (query, expected) in cases {
            let (status, albums) = get(&app, &ids(query)).await;
            assert_eq!(status, StatusCode::OK, "{query}");
            assert_eq!(
                field(&albums, "id"),
                expected.into_iter().map(Value::from).collect::<Vec<_>>(),
                "{query}"
            );
        }
        for query in ["limit=0", "limit=501", "sort=length", "direction=up"] {
            let (status, answer) = get(&app, &ids(query)).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{query}");
            assert_eq!(answer["error"], "invalid_request", "{query}");
        }
    }

    #[tokio::test]
    async fn a_librarys_artists_are_its_main_artists_with_their_album_counts() {
        let (_temp, c, app) = served();
        let uri = |query: &str| format!("/api/v1/music/libraries/{}/artists?{query}", c.library);

        let (status, artists) = get(&app, &uri("")).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            artists,
            json!([
                {"id": c.alpha, "name": "Alpha", "initial": "A", "album_count": 2},
                {"id": c.beta, "name": "Beta", "initial": "B", "album_count": 1},
                {"id": c.bjork, "name": "Björk", "initial": "B", "album_count": 1},
            ]),
            "Mark Bell is only ever a second artist"
        );
        let ids = |list: &Value| field(list, "id");
        let (_, by_albums) = get(&app, &uri("sort=albums")).await;
        assert_eq!(
            ids(&by_albums),
            [json!(c.alpha), json!(c.beta), json!(c.bjork)]
        );
        let (_, fewest) = get(&app, &uri("sort=albums&direction=asc")).await;
        assert_eq!(
            ids(&fewest),
            [json!(c.beta), json!(c.bjork), json!(c.alpha)]
        );
        let (_, page) = get(&app, &uri("direction=desc&limit=1&offset=1")).await;
        assert_eq!(ids(&page), [json!(c.beta)]);
        let (status, _) = get(&app, &uri("limit=501")).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn an_artists_albums_are_those_they_lead_oldest_first_in_one_library_if_asked() {
        let (temp, c, app) = served();
        let (other, live) = temp
            .db
            .setup_new_transaction(|conn| {
                let (other, directory) = library_with_directory(conn, "Live", "music", "/live");
                let live = album(
                    conn,
                    AlbumRow {
                        directory,
                        title: "Live",
                        album_artist: Some(c.alpha),
                        year: Some(1980),
                        cover: None,
                    },
                );
                Ok((other, live))
            })
            .unwrap();
        let uri =
            |artist: i64, query: &str| format!("/api/v1/music/artists/{artist}/albums{query}");

        let (status, albums) = get(&app, &uri(c.alpha, "")).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            field(&albums, "id"),
            [json!(live), json!(c.mix), json!(c.solo)]
        );
        let (_, in_one) = get(&app, &uri(c.alpha, &format!("?library={}", c.library))).await;
        assert_eq!(field(&in_one, "id"), [json!(c.mix), json!(c.solo)]);
        let (_, in_other) = get(&app, &uri(c.alpha, &format!("?library={other}"))).await;
        assert_eq!(field(&in_other, "id"), [json!(live)]);
        let (_, bjork) = get(&app, &uri(c.bjork, "")).await;
        assert_eq!(
            field(&bjork, "id"),
            [json!(c.homogenic)],
            "not Mix, where they come second"
        );
        let (status, featured) = get(&app, &uri(c.mark_bell, "")).await;
        assert_eq!((status, featured), (StatusCode::OK, json!([])));
        let (status, answer) = get(&app, &uri(9999, "")).await;
        assert_eq!(
            (status, &answer["error"]),
            (StatusCode::NOT_FOUND, &json!("not_found"))
        );
    }

    #[tokio::test]
    async fn an_albums_tracks_come_by_disc_then_number_then_title_with_their_artists() {
        let (temp, c, app) = served();
        let (first, second, loose) = temp
            .db
            .setup_new_transaction(|conn| {
                let row = |file_path, title, disc, number| TrackRow {
                    album: c.mix,
                    directory: c.directory,
                    file_path,
                    title,
                    disc,
                    number,
                    duration_ms: None,
                    artists: &[],
                };
                let second = track(conn, row("/m/x/d2.flac", "Second disc", Some(2), Some(1)));
                let first = track(conn, row("/m/x/d1.flac", "First disc", Some(1), Some(9)));
                let loose = track(conn, row("/m/x/zz.flac", "Aaa", None, None));
                Ok((first, second, loose))
            })
            .unwrap();

        let (status, tracks) = get(&app, &format!("/api/v1/music/albums/{}/tracks", c.mix)).await;

        assert_eq!(status, StatusCode::OK);
        let titles: Vec<Value> = field(&tracks, "title");
        assert_eq!(
            titles,
            [
                json!("First disc"),
                json!("Second disc"),
                json!("One"),
                json!("Two"),
                json!("Aaa")
            ]
        );
        assert_eq!(field(&tracks, "id")[..2], [json!(first), json!(second)]);
        assert_eq!(field(&tracks, "id")[4], json!(loose));
        assert_eq!(
            tracks[3],
            json!({
                "id": tracks[3]["id"], "title": "Two", "album_id": c.mix, "disc_number": null,
                "track_number": 2, "duration_ms": 20,
                "artists": [{"id": c.beta, "name": "Beta"}, {"id": c.bjork, "name": "Björk"}]
            })
        );
        let (_, homogenic) = get(
            &app,
            &format!("/api/v1/music/albums/{}/tracks", c.homogenic),
        )
        .await;
        assert_eq!(field(&homogenic, "id")[1], json!(c.hunter));
        let (status, _) = get(&app, "/api/v1/music/albums/9999/tracks").await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn no_answer_holds_a_path_a_hash_or_a_key() {
        let (_temp, c, app) = served();
        for uri in [
            format!("/api/v1/music/libraries/{}/albums", c.library),
            format!("/api/v1/music/libraries/{}/artists", c.library),
            format!("/api/v1/music/artists/{}/albums", c.alpha),
            format!("/api/v1/music/albums/{}/tracks", c.homogenic),
        ] {
            let (status, answer) = get(&app, &uri).await;
            assert_eq!(status, StatusCode::OK, "{uri}");
            let text = answer.to_string();
            for secret in [
                "/m/",
                "h.png",
                "hash",
                "match_key",
                "directory",
                "file",
                "fingerprint",
            ] {
                assert!(!text.contains(secret), "{uri} holds {secret}: {text}");
            }
        }
    }

    #[tokio::test]
    async fn a_library_of_another_type_is_not_found_and_an_unknown_one_is_empty() {
        let (temp, c, app) = served();
        let books = temp
            .db
            .setup_new_transaction(|conn| {
                Ok(library_with_directory(conn, "Manga", "manga", "/manga").0)
            })
            .unwrap();
        for uri in [
            format!("/api/v1/music/libraries/{books}/albums"),
            format!("/api/v1/music/libraries/{books}/artists"),
            format!("/api/v1/music/artists/{}/albums?library={books}", c.alpha),
        ] {
            let (status, answer) = get(&app, &uri).await;
            assert_eq!(
                (status, &answer["error"]),
                (StatusCode::NOT_FOUND, &json!("not_found")),
                "{uri}"
            );
        }
        for uri in [
            "/api/v1/music/libraries/9999/albums",
            "/api/v1/music/libraries/9999/artists",
        ] {
            assert_eq!(get(&app, uri).await, (StatusCode::OK, json!([])), "{uri}");
        }
    }

    #[tokio::test]
    async fn every_route_wants_a_session() {
        let (_temp, c, app) = served();
        for uri in [
            format!("/api/v1/music/libraries/{}/albums", c.library),
            format!("/api/v1/music/libraries/{}/artists", c.library),
            format!("/api/v1/music/artists/{}/albums", c.alpha),
            format!("/api/v1/music/albums/{}/tracks", c.homogenic),
            format!("/api/v1/music/albums/{}/cover", c.homogenic),
            format!("/api/v1/music/tracks/{}/file", c.hunter),
            "/api/v1/music/search?query=bjork".to_string(),
            "/api/v1/music/playlists".to_string(),
            "/api/v1/music/playlists/1/tracks".to_string(),
        ] {
            let (status, _, _) = call(&app, authorized("GET", &uri, "nobody", None)).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "{uri}");
        }
        for (method, uri, body) in [
            ("POST", "/api/v1/music/playlists", json!({"name": "Mix"})),
            ("PATCH", "/api/v1/music/playlists/1", json!({"name": "Mix"})),
            ("DELETE", "/api/v1/music/playlists/1", Value::Null),
            (
                "PUT",
                "/api/v1/music/playlists/1/tracks",
                json!({"tracks": []}),
            ),
        ] {
            let request = authorized(method, uri, "nobody", Some(body));
            let (status, _, _) = call(&app, request).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "{method} {uri}");
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn an_albums_cover_is_served_from_inside_the_cover_folder_alone() {
        use std::os::unix::fs::symlink;

        let (temp, c, app) = served();
        let outside = TempDir::new();
        fs::write(temp.covers.path().join("h.png"), b"a png").unwrap();
        let secret = outside.write("secret.png", b"secret");
        symlink(&secret, temp.covers.path().join("out.png")).unwrap();
        temp.db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "UPDATE music_albums SET cover_image = 'out.png' WHERE id = ?1",
                    [c.solo],
                )
                .unwrap();
                conn.execute(
                    "UPDATE music_albums SET cover_image = 'gone.png' WHERE id = ?1",
                    [c.noise],
                )
                .unwrap();
                Ok(())
            })
            .unwrap();
        let cover = |album: i64| format!("/api/v1/music/albums/{album}/cover");

        let (status, headers, body) =
            call(&app, authorized("GET", &cover(c.homogenic), "alice", None)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(headers[header::CONTENT_TYPE], "image/png");
        assert_eq!(body, b"a png");
        for album in [c.mix, c.solo, c.noise, 9999] {
            let (status, answer) = get(&app, &cover(album)).await;
            assert_eq!(
                (status, &answer["error"]),
                (StatusCode::NOT_FOUND, &json!("not_found")),
                "{album}"
            );
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_tracks_file_is_streamed_by_range_as_audio_from_inside_its_directory_alone() {
        use std::os::unix::fs::symlink;

        let temp = music_database();
        signed_in(&temp, "alice");
        let app = music_app(&temp);
        let music = TempDir::new();
        let outside = TempDir::new();
        let file = music.write("Album/1.flac", b"fLaC and more");
        let root = fs::canonicalize(music.path()).unwrap();
        let secret = outside.write("secret.flac", b"fLaC secret");
        symlink(&secret, root.join("Album/2.flac")).unwrap();
        let [inside, linked, gone] = temp
            .db
            .setup_new_transaction(|conn| {
                let (_, directory) =
                    library_with_directory(conn, "Music", "music", &root.to_string_lossy());
                let album = album(
                    conn,
                    AlbumRow {
                        directory,
                        title: "Album",
                        album_artist: None,
                        year: None,
                        cover: None,
                    },
                );
                let row = |path: String| {
                    track(
                        conn,
                        TrackRow {
                            album,
                            directory,
                            file_path: &path,
                            title: "T",
                            disc: None,
                            number: None,
                            duration_ms: None,
                            artists: &[],
                        },
                    )
                };
                Ok([
                    row(file.to_string_lossy().into_owned()),
                    row(root.join("Album/2.flac").to_string_lossy().into_owned()),
                    row(root.join("Album/3.flac").to_string_lossy().into_owned()),
                ])
            })
            .unwrap();
        let uri = |id: i64| format!("/api/v1/music/tracks/{id}/file");

        let (status, headers, body) =
            call(&app, authorized("GET", &uri(inside), "alice", None)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(headers[header::CONTENT_TYPE], "audio/flac");
        assert_eq!(body, b"fLaC and more");
        let ranged = axum::http::Request::get(uri(inside))
            .header("authorization", "Bearer alice")
            .header("range", "bytes=0-3")
            .body(axum::body::Body::empty())
            .unwrap();
        let (status, headers, body) = call(&app, ranged).await;
        assert_eq!(status, StatusCode::PARTIAL_CONTENT);
        assert_eq!(headers[header::CONTENT_TYPE], "audio/flac");
        assert_eq!(body, b"fLaC");
        for id in [linked, gone, 9999] {
            let (status, answer) = get(&app, &uri(id)).await;
            assert_eq!(
                (status, &answer["error"]),
                (StatusCode::NOT_FOUND, &json!("not_found")),
                "{id}"
            );
        }
    }

    /// What `method` on `uri` with `body` answers `token`: its status and its JSON, `Null` for no
    /// JSON.
    async fn send(
        app: &Router,
        token: &str,
        method: &str,
        uri: &str,
        body: Value,
    ) -> (StatusCode, Value) {
        let body = (!body.is_null()).then_some(body);
        let (status, _, answer) = call(app, authorized(method, uri, token, body)).await;
        (
            status,
            serde_json::from_slice(&answer).unwrap_or(Value::Null),
        )
    }

    #[tokio::test]
    async fn a_search_answers_artists_albums_and_tracks_and_refuses_no_query() {
        let (_temp, c, app) = served();

        let (status, found) = get(&app, "/api/v1/music/search?query=homo").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(found["artists"], json!([]));
        assert_eq!(field(&found["albums"], "id"), [json!(c.homogenic)]);
        assert_eq!(
            found["albums"][0]["artist"],
            json!({"id": c.bjork, "name": "Björk"})
        );
        assert_eq!(found["tracks"], json!([]));
        let (_, found) = get(&app, "/api/v1/music/search?query=Bj%C3%B6rk").await;
        assert_eq!(field(&found["artists"], "id"), [json!(c.bjork)]);
        assert_eq!(found["artists"][0]["album_count"], 1);
        for uri in ["/api/v1/music/search?query=", "/api/v1/music/search"] {
            let (status, answer) = get(&app, uri).await;
            assert_eq!(
                (status, &answer["error"]),
                (StatusCode::BAD_REQUEST, &json!("invalid_request")),
                "{uri}"
            );
        }
    }

    #[tokio::test]
    async fn a_playlist_is_made_listed_by_name_renamed_and_deleted() {
        let (_temp, _c, app) = served();
        let list = "/api/v1/music/playlists";

        let (status, made) =
            send(&app, "alice", "POST", list, json!({"name": "  Road trip "})).await;
        assert_eq!(status, StatusCode::CREATED);
        let id = made["id"].as_i64().unwrap();
        assert_eq!(
            made,
            json!({"id": id, "name": "Road trip", "track_count": 0, "duration_ms": 0})
        );
        for name in ["beta", "Älter"] {
            send(&app, "alice", "POST", list, json!({ "name": name })).await;
        }
        let (status, mine) = get(&app, list).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            field(&mine, "name"),
            [json!("Älter"), json!("beta"), json!("Road trip")]
        );

        let one = format!("{list}/{id}");
        let (status, renamed) =
            send(&app, "alice", "PATCH", &one, json!({"name": "Autobahn"})).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(renamed["name"], "Autobahn");
        assert_eq!(
            field(&get(&app, list).await.1, "name")[1],
            json!("Autobahn")
        );

        let (status, _) = send(&app, "alice", "DELETE", &one, Value::Null).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert_eq!(
            field(&get(&app, list).await.1, "name"),
            [json!("Älter"), json!("beta")]
        );
        let (status, _) = get(&app, &format!("{one}/tracks")).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn a_playlists_order_is_set_whole_a_track_repeating_and_a_lost_track_leaves_it() {
        let (temp, c, app) = served();
        let list = "/api/v1/music/playlists";
        let (_, made) = send(&app, "alice", "POST", list, json!({"name": "Mix"})).await;
        let tracks = format!("{list}/{}/tracks", made["id"]);

        let order = json!({"tracks": [c.hunter, c.joga, c.hunter]});
        let (status, set) = send(&app, "alice", "PUT", &tracks, order).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            field(&set, "id"),
            [json!(c.hunter), json!(c.joga), json!(c.hunter)]
        );
        assert_eq!(
            set[0]["artists"],
            json!([{"id": c.bjork, "name": "Björk"}, {"id": c.mark_bell, "name": "Mark Bell"}])
        );
        assert_eq!(get(&app, &tracks).await, (StatusCode::OK, set));
        let (_, mine) = get(&app, list).await;
        assert_eq!(
            (&mine[0]["track_count"], &mine[0]["duration_ms"]),
            (&json!(3), &json!(4000))
        );

        temp.db
            .setup_new_transaction(|conn| {
                conn.execute("DELETE FROM music_tracks WHERE id = ?1", [c.joga])
                    .unwrap();
                Ok(())
            })
            .unwrap();
        assert_eq!(
            field(&get(&app, &tracks).await.1, "id"),
            [json!(c.hunter), json!(c.hunter)]
        );

        let (status, emptied) = send(&app, "alice", "PUT", &tracks, json!({"tracks": []})).await;
        assert_eq!((status, emptied), (StatusCode::OK, json!([])));
    }

    #[tokio::test]
    async fn a_bad_name_an_unknown_track_or_too_many_are_refused_and_change_nothing() {
        let (_temp, c, app) = served();
        let list = "/api/v1/music/playlists";
        let (_, made) = send(&app, "alice", "POST", list, json!({"name": "Mix"})).await;
        let one = format!("{list}/{}", made["id"]);
        let tracks = format!("{one}/tracks");

        for name in [String::new(), "   ".to_string(), "x".repeat(201)] {
            for (method, uri) in [("POST", list), ("PATCH", one.as_str())] {
                let (status, answer) =
                    send(&app, "alice", method, uri, json!({ "name": name })).await;
                assert_eq!(
                    (status, &answer["error"]),
                    (StatusCode::BAD_REQUEST, &json!("invalid_name")),
                    "{method} {name:?}"
                );
            }
        }
        let at_most = json!({"tracks": vec![c.joga; 10_000]});
        // Its answer is longer than `call` reads.
        let response = app
            .clone()
            .oneshot(authorized("PUT", &tracks, "alice", Some(at_most)))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK, "10 000 is allowed");
        send(&app, "alice", "PUT", &tracks, json!({"tracks": [c.hunter]})).await;
        for body in [
            json!({"tracks": [c.joga, 9999]}),
            json!({"tracks": vec![c.joga; 10_001]}),
            json!({"tracks": "all"}),
            json!({}),
        ] {
            let (status, answer) = send(&app, "alice", "PUT", &tracks, body).await;
            assert_eq!(
                (status, &answer["error"]),
                (StatusCode::BAD_REQUEST, &json!("invalid_request"))
            );
        }
        assert_eq!(field(&get(&app, &tracks).await.1, "id"), [json!(c.hunter)]);
        assert_eq!(field(&get(&app, list).await.1, "name"), [json!("Mix")]);
    }

    #[tokio::test]
    async fn another_users_playlist_is_not_found_on_every_route_and_stays_as_it_was() {
        let (temp, c, app) = served();
        signed_in(&temp, "bob");
        let list = "/api/v1/music/playlists";
        let (_, theirs) = send(&app, "bob", "POST", list, json!({"name": "Bob's"})).await;
        let one = format!("{list}/{}", theirs["id"]);
        let tracks = format!("{one}/tracks");
        send(&app, "bob", "PUT", &tracks, json!({"tracks": [c.hunter]})).await;

        for (method, uri, body) in [
            ("GET", tracks.as_str(), Value::Null),
            ("PUT", tracks.as_str(), json!({"tracks": [c.joga]})),
            ("PATCH", one.as_str(), json!({"name": "Mine now"})),
            ("DELETE", one.as_str(), Value::Null),
        ] {
            let (status, answer) = send(&app, "alice", method, uri, body).await;
            assert_eq!(
                (status, &answer["error"]),
                (StatusCode::NOT_FOUND, &json!("not_found")),
                "{method} {uri}"
            );
        }
        assert_eq!(get(&app, list).await, (StatusCode::OK, json!([])));
        let (_, bobs) = send(&app, "bob", "GET", list, Value::Null).await;
        assert_eq!(field(&bobs, "name"), [json!("Bob's")]);
        let (_, kept) = send(&app, "bob", "GET", &tracks, Value::Null).await;
        assert_eq!(field(&kept, "id"), [json!(c.hunter)]);
    }
}
