//! The metadata handlers: looking a series up online, and the bulk pass that looks up many.

use std::{sync::Arc, time::SystemTime};

use axum::{extract::State, http::StatusCode, Json};

use crate::{
    data_models::metadata_model::{
        BulkPassMode, BulkPassScope, BulkPassStatus, CandidatesQuery, MetadataCandidates,
        MetadataContact, MetadataContactChange, MetadataSourceChoice, ProviderKeyChange,
        ProviderSummary,
    },
    metadata::{
        bulk_pass, metadata_jobs::MetadataJobs, provider_keys::ProviderKeyCipher, MetadataProviders,
    },
    routes::{library_management, metadata_lookup, metadata_providers},
};
use bookserver_core::{
    db::Database, error_types::AppErrors, scanner::cover_image_retriever::Covers,
};

use bookserver_core::routes::api_caller::extractors::{
    AdminSession, JsonBody, PathParams, QueryParams,
};

/// `GET /api/v1/metadata/providers`: every provider, the most specialised first, with the library
/// types whose series it may describe — the choices of a library's provider picker — whether it
/// answers only with the admin's own key, and whether one is set; never the key.
pub async fn list_metadata_providers(
    _admin: AdminSession,
    State(db): State<Arc<Database>>,
) -> Result<Json<Vec<ProviderSummary>>, AppErrors> {
    Ok(Json(metadata_providers::summaries(db).await?))
}

/// `GET /api/v1/metadata/contact`: the contact Open Library's and Wikimedia's requests name, and
/// where it comes from — `app` or `server`, the start-up setting — both `null` without one.
pub async fn get_metadata_contact(
    _admin: AdminSession,
    State(providers): State<MetadataProviders>,
) -> Json<MetadataContact> {
    Json(metadata_providers::contact(&providers))
}

/// `PUT /api/v1/metadata/contact` with `{"contact"}`: the contact the admin sets in the app, in
/// place of any before and over the start-up setting's; the next request names it. 204; 400
/// `invalid_metadata_contact` for one that isn't 1 to 200 printable ASCII characters once trimmed.
pub async fn set_metadata_contact(
    _admin: AdminSession,
    State(db): State<Arc<Database>>,
    State(providers): State<MetadataProviders>,
    JsonBody(change): JsonBody<MetadataContactChange>,
) -> Result<StatusCode, AppErrors> {
    metadata_providers::set_contact(db, &providers, &change.contact, SystemTime::now()).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `DELETE /api/v1/metadata/contact`: the contact set in the app is removed, and the start-up
/// setting's — if there is one — counts again. 204, also when none was set.
pub async fn remove_metadata_contact(
    _admin: AdminSession,
    State(db): State<Arc<Database>>,
    State(providers): State<MetadataProviders>,
) -> Result<StatusCode, AppErrors> {
    metadata_providers::remove_contact(db, &providers).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `PUT /api/v1/metadata/providers/{name}/key` with `{"key"}`: the key the provider answers the
/// admin with, in place of any key before; it is never answered again. 204; 400
/// `invalid_provider_key` for one that isn't 1 to 200 printable ASCII characters once trimmed, 404
/// `not_found` for a provider that takes no key.
pub async fn set_provider_key(
    _admin: AdminSession,
    State(db): State<Arc<Database>>,
    State(cipher): State<ProviderKeyCipher>,
    PathParams(name): PathParams<String>,
    JsonBody(change): JsonBody<ProviderKeyChange>,
) -> Result<StatusCode, AppErrors> {
    metadata_providers::set_key(db, &cipher, &name, &change.key, SystemTime::now()).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `DELETE /api/v1/metadata/providers/{name}/key`: the provider's key is removed. 204, also when it
/// had none; 404 `not_found` for a provider that takes no key.
pub async fn remove_provider_key(
    _admin: AdminSession,
    State(db): State<Arc<Database>>,
    PathParams(name): PathParams<String>,
) -> Result<StatusCode, AppErrors> {
    metadata_providers::remove_key(db, &name).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /api/v1/series/{id}/metadata/candidates?query=&provider=`: the candidates `provider` — by
/// default the series' own — finds for `query` — by default the series' name — each marked
/// `exact_match` when one of its titles is the query, exactly or but for spaces and punctuation,
/// its `cover_url` null unless it lies on the provider's image host; with the providers the series
/// may be looked up through, its own first. 409 `sensitive_item` or `no_metadata_provider`, 400
/// `invalid_query` or `invalid_metadata_provider`, 503 `provider_rate_limited` with
/// `Retry-After`, 502 `provider_unavailable`.
pub async fn get_metadata_candidates(
    _admin: AdminSession,
    State(db): State<Arc<Database>>,
    State(providers): State<MetadataProviders>,
    PathParams(series_id): PathParams<i64>,
    QueryParams(query): QueryParams<CandidatesQuery>,
) -> Result<Json<MetadataCandidates>, AppErrors> {
    Ok(Json(
        metadata_lookup::candidates(
            db,
            &providers,
            series_id,
            query.query,
            query.provider,
            SystemTime::now(),
        )
        .await?,
    ))
}

/// `PUT /api/v1/series/{id}/metadata_source` with `{"external_id", "provider"?}`: the series is
/// that entry of `provider` — by default its own — which is fetched and merged: every field it has
/// replaces the series' and its books', and its cover becomes the series' own. 204, also when the
/// cover can't be fetched; 409 `sensitive_item` or `no_metadata_provider`, 400
/// `invalid_external_id` or `invalid_metadata_provider`, 404 `candidate_not_found`, 503
/// `provider_rate_limited` with `Retry-After`, 502 `provider_unavailable`.
pub async fn choose_metadata_source(
    _admin: AdminSession,
    State(db): State<Arc<Database>>,
    State(providers): State<MetadataProviders>,
    State(covers): State<Covers>,
    PathParams(series_id): PathParams<i64>,
    JsonBody(choice): JsonBody<MetadataSourceChoice>,
) -> Result<StatusCode, AppErrors> {
    // Its volumes are described in the background: the answer doesn't wait for them.
    let _volumes = metadata_lookup::confirm(
        db,
        &providers,
        &covers,
        series_id,
        choice.external_id,
        choice.provider,
        SystemTime::now(),
    )
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /api/v1/metadata/scan`: the bulk pass, in the background, over the series of every
/// library that were never matched — each gets the one candidate whose title is exactly its name,
/// filling only what it lacks. 202 and the status that shows the pass running; 409
/// `metadata_scan_in_progress` while one runs.
pub async fn scan_all_metadata(
    _admin: AdminSession,
    State(db): State<Arc<Database>>,
    State(providers): State<MetadataProviders>,
    State(covers): State<Covers>,
    State(jobs): State<MetadataJobs>,
) -> Result<(StatusCode, Json<BulkPassStatus>), AppErrors> {
    let status = bulk_pass::start(
        &jobs,
        db,
        providers,
        covers,
        BulkPassScope::All,
        BulkPassMode::FillGaps,
    )?;
    Ok((StatusCode::ACCEPTED, Json(status)))
}

/// `POST /api/v1/libraries/{id}/metadata/scan`: as `POST /api/v1/metadata/scan`, over one library's
/// series. 404 for a library that doesn't exist; 409 `sensitive_item` for a sensitive one, and
/// `no_metadata_provider` for one of a type no provider covers.
pub async fn scan_library_metadata(
    _admin: AdminSession,
    State(db): State<Arc<Database>>,
    State(providers): State<MetadataProviders>,
    State(covers): State<Covers>,
    State(jobs): State<MetadataJobs>,
    PathParams(library_id): PathParams<i64>,
) -> Result<(StatusCode, Json<BulkPassStatus>), AppErrors> {
    library_management::books_library(Arc::clone(&db), library_id).await?;
    let scope = Arc::clone(&db)
        .read(move |conn| bulk_pass::library_scope(conn, library_id))
        .await?;
    let status = bulk_pass::start(&jobs, db, providers, covers, scope, BulkPassMode::FillGaps)?;
    Ok((StatusCode::ACCEPTED, Json(status)))
}

/// `POST /api/v1/libraries/{id}/metadata/rematch`: a pass over the library's series no admin
/// matched, asking the providers afresh and replacing the details of each single match — not its
/// cover; a series without one keeps the match it had. Answers and refuses as
/// `POST /api/v1/libraries/{id}/metadata/scan` does.
pub async fn rematch_library_metadata(
    _admin: AdminSession,
    State(db): State<Arc<Database>>,
    State(providers): State<MetadataProviders>,
    State(covers): State<Covers>,
    State(jobs): State<MetadataJobs>,
    PathParams(library_id): PathParams<i64>,
) -> Result<(StatusCode, Json<BulkPassStatus>), AppErrors> {
    library_management::books_library(Arc::clone(&db), library_id).await?;
    let scope = Arc::clone(&db)
        .read(move |conn| bulk_pass::library_scope(conn, library_id))
        .await?;
    let status = bulk_pass::start(&jobs, db, providers, covers, scope, BulkPassMode::Rematch)?;
    Ok((StatusCode::ACCEPTED, Json(status)))
}

/// `GET /api/v1/metadata/scan/status`: the bulk pass that runs and how far it got, and how the last
/// one ended.
pub async fn metadata_scan_status(
    _admin: AdminSession,
    State(jobs): State<MetadataJobs>,
) -> Json<BulkPassStatus> {
    Json(jobs.status())
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;

    use std::time::Duration;

    use axum::Router;

    use rusqlite::OptionalExtension;

    use crate::{
        book_module::BooksState,
        database_related_scripts::db_metadata,
        metadata::{contact::ContactSource, MetadataProvider, MetadataProviders},
        test_support::{test_provider_keys, BooksDatabase, ProviderStub},
    };
    use bookserver_core::{
        routes::email_helper::Mailer,
        test_support::{
            authorized, call, capture_logs_of, encoded_image, json, unused_port, TempDatabase,
        },
    };

    use crate::test_support::books_app;
    use bookserver_core::test_support::logged_in;

    /// Shaped like AniList's answer to a search for Berserk, trimmed to two entries.
    const ANILIST_SEARCH: &str = r#"{"data":{"Page":{"media":[
      {"id":30002,"title":{"romaji":"Berserk","english":"Berserk","native":"ベルセルク"},
       "startDate":{"year":1989},"endDate":{"year":null},
       "description":"His name is Guts.<br>\n<br>\n(Source: Dark Horse)",
       "coverImage":{"extraLarge":"https://s4.anilist.co/file/anilistcdn/media/manga/cover/large/bx30002.jpg"},
       "genres":["Action"],"tags":[],
       "staff":{"edges":[{"role":"Story & Art","node":{"name":{"full":"Kentarou Miura"}}}]}},
      {"id":36408,"title":{"romaji":"BERSERK THE PROTOTYPE","english":"Berserk: The Prototype"},
       "startDate":{"year":1988},"endDate":{"year":1988}}
    ]}}}"#;

    /// Router state on `temp` whose metadata providers are `stub`.
    fn asking(temp: &TempDatabase, stub: &ProviderStub) -> BooksState {
        BooksState {
            metadata: MetadataProviders::at(&stub.url, Duration::from_secs(5)),
            ..temp.state(Mailer::Disabled)
        }
    }

    /// A series named `name` in a new library of `library_type`, flagged sensitive or not.
    fn series_in_library(
        temp: &TempDatabase,
        name: &str,
        library_type: &str,
        sensitive: bool,
    ) -> i64 {
        temp.db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "INSERT INTO library (library_name, library_type) VALUES (?1, ?1)",
                    [library_type],
                )
                .unwrap();
                let library = conn.last_insert_rowid();
                conn.execute(
                    "INSERT INTO series (name, match_key, is_sensitive) VALUES (?1, lower(?1), ?2)",
                    rusqlite::params![name, sensitive],
                )
                .unwrap();
                let series = conn.last_insert_rowid();
                conn.execute(
                    "INSERT INTO library_elements (library_id, series_id) VALUES (?1, ?2)",
                    [library, series],
                )
                .unwrap();
                Ok(series)
            })
            .unwrap()
    }

    #[tokio::test]
    async fn a_series_marked_sensitive_by_itself_or_its_library_says_which_and_is_never_looked_up()
    {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let member = logged_in(&temp, "bob", "member");
        let berserk = series_in_library(&temp, "Berserk", "manga", false);
        let library: i64 = temp
            .db
            .setup_new_transaction(|conn| {
                Ok(conn
                    .query_row(
                        "SELECT library_id FROM library_elements WHERE series_id = ?1",
                        [berserk],
                        |row| row.get(0),
                    )
                    .unwrap())
            })
            .unwrap();
        let stub = ProviderStub::answering(StatusCode::OK, &[], ANILIST_SEARCH).await;
        let app = books_app(asking(&temp, &stub));
        let series_uri = format!("/api/v1/series/{berserk}");
        let library_uri = format!("/api/v1/libraries/{library}");
        let candidates = format!("/api/v1/series/{berserk}/metadata/candidates");
        let mark = |uri: &str, on: bool| {
            authorized(
                "PATCH",
                uri,
                &admin,
                Some(serde_json::json!({ "is_sensitive": on })),
            )
        };
        let shown = || authorized("GET", &series_uri, &member, None);
        let flags = |body: &[u8]| {
            let body = json(body);
            (
                body["is_sensitive"].clone(),
                body["library_sensitive"].clone(),
            )
        };

        let (status, _, changed) = call(&app, mark(&library_uri, true)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json(&changed)["is_sensitive"], true);
        assert_eq!(
            json(&changed)["adult_metadata"],
            false,
            "a different switch"
        );
        let (_, _, body) = call(&app, shown()).await;
        assert_eq!(
            flags(&body),
            (false.into(), true.into()),
            "sensitive through its library alone"
        );
        let (status, _, refusal) = call(&app, authorized("GET", &candidates, &admin, None)).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(
            json(&refusal),
            serde_json::json!({ "error": "sensitive_item" })
        );

        let (status, _, _) = call(&app, mark(&series_uri, true)).await;
        assert_eq!(status, StatusCode::OK);
        let (status, _, _) = call(&app, mark(&library_uri, false)).await;
        assert_eq!(status, StatusCode::OK);
        let (_, _, body) = call(&app, shown()).await;
        assert_eq!(flags(&body), (true.into(), false.into()), "by its own flag");
        let (status, _, _) = call(&app, authorized("GET", &candidates, &admin, None)).await;
        assert_eq!(status, StatusCode::CONFLICT);

        let (status, _, _) = call(&app, mark(&series_uri, false)).await;
        assert_eq!(status, StatusCode::OK);
        let (_, _, body) = call(&app, shown()).await;
        assert_eq!(flags(&body), (false.into(), false.into()));
        let (status, _, _) = call(&app, authorized("GET", &candidates, &admin, None)).await;
        assert_eq!(status, StatusCode::OK, "open again, so it is looked up");
        assert_eq!(
            stub.seen().len(),
            1,
            "only the open series' lookup reached the provider"
        );

        for (uri, body) in [
            (&series_uri, serde_json::json!({ "is_sensitive": "yes" })),
            (&library_uri, serde_json::json!({ "is_sensitive": 1 })),
        ] {
            let (status, _, answer) =
                call(&app, authorized("PATCH", uri, &admin, Some(body.clone()))).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
            assert_eq!(
                json(&answer),
                serde_json::json!({ "error": "invalid_request" })
            );
        }
    }

    #[tokio::test]
    async fn an_admin_gets_the_candidates_for_a_series_name_or_their_own_query() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let berserk = series_in_library(&temp, "Berserk", "manga", false);
        let stub = ProviderStub::answering(StatusCode::OK, &[], ANILIST_SEARCH).await;
        let app = books_app(on_anilists_image_host(&temp, &stub));
        let uri = format!("/api/v1/series/{berserk}/metadata/candidates");

        let (status, _, body) = call(&app, authorized("GET", &uri, &admin, None)).await;

        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            json(&body),
            serde_json::json!({
                "provider": "anilist",
                "providers": ["anilist", "mangadex", "mangaupdates", "comicvine", "wikidata"],
                "query": "Berserk",
                "candidates": [
                    {
                        "external_id": "30002",
                        "title": "Berserk",
                        "alternative_titles": ["ベルセルク"],
                        "start_year": 1989,
                        "end_year": null,
                        "description": "His name is Guts.\n\n(Source: Dark Horse)",
                        "cover_url": "https://s4.anilist.co/file/anilistcdn/media/manga/cover/large/bx30002.jpg",
                        "authors": ["Kentarou Miura"],
                        "tags": ["Action"],
                        "score": null,
                        "exact_match": true,
                    },
                    {
                        "external_id": "36408",
                        "title": "Berserk: The Prototype",
                        "alternative_titles": ["BERSERK THE PROTOTYPE"],
                        "start_year": 1988,
                        "end_year": 1988,
                        "description": null,
                        "cover_url": null,
                        "authors": [],
                        "tags": [],
                        "score": null,
                        "exact_match": false,
                    },
                ],
            })
        );
        assert_eq!(stub.requests()[0]["variables"]["search"], "Berserk");

        let (status, _, again) = call(&app, authorized("GET", &uri, &admin, None)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(again, body);
        assert_eq!(stub.requests().len(), 1, "the second came from the cache");

        let own = format!("{uri}?query=%20berserk%20THE%20prototype%20");
        let (status, _, body) = call(&app, authorized("GET", &own, &admin, None)).await;
        assert_eq!(status, StatusCode::OK);
        let body = json(&body);
        assert_eq!(body["query"], "berserk THE prototype", "trimmed");
        let exact: Vec<bool> = body["candidates"]
            .as_array()
            .unwrap()
            .iter()
            .map(|candidate| candidate["exact_match"].as_bool().unwrap())
            .collect();
        assert_eq!(exact, [false, true], "by an alternative title");
        assert_eq!(
            stub.requests()[1]["variables"]["search"],
            "berserk THE prototype"
        );

        let loose = format!("{uri}?query=Berserk%20-%20The%20Prototype");
        let (status, _, body) = call(&app, authorized("GET", &loose, &admin, None)).await;
        assert_eq!(status, StatusCode::OK);
        let exact: Vec<bool> = json(&body)["candidates"]
            .as_array()
            .unwrap()
            .iter()
            .map(|candidate| candidate["exact_match"].as_bool().unwrap())
            .collect();
        assert_eq!(exact, [false, true], "but for its punctuation");
        assert_eq!(
            stub.requests()[2]["variables"]["search"],
            "Berserk - The Prototype",
            "sent as typed"
        );
    }

    /// Router state on `temp` whose metadata providers are `stub`, with AniList's own image host:
    /// only for lookups, which never fetch a cover, so the real host is never asked.
    fn on_anilists_image_host(temp: &TempDatabase, stub: &ProviderStub) -> BooksState {
        BooksState {
            metadata: MetadataProviders::at_with_covers(
                &stub.url,
                "https://s4.anilist.co",
                Duration::from_secs(5),
            ),
            ..temp.state(Mailer::Disabled)
        }
    }

    #[tokio::test]
    async fn a_library_switched_to_mangadex_is_looked_up_there_and_its_covers_never_reach_the_app()
    {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let berserk = series_in_library(&temp, "Berserk", "manga", false);
        let manga = library_holding(&temp, berserk);
        let stub = ProviderStub::answering(
            StatusCode::OK,
            &[],
            r#"{"data":[{"id":"801513ba-a712-498c-8f57-cae55b38cc92","type":"manga",
              "attributes":{"title":{"ja-ro":"Berserk"},"contentRating":"erotica"},
              "relationships":[{"type":"cover_art","attributes":{"fileName":"cover.jpg"}}]}]}"#,
        )
        .await;
        // MangaDex's own image host: the cover would be fetched from there, were it confirmed.
        let app = books_app(BooksState {
            metadata: MetadataProviders::at_with_covers(
                &stub.url,
                "https://uploads.mangadex.org",
                Duration::from_secs(5),
            ),
            ..temp.state(Mailer::Disabled)
        });

        let body = serde_json::json!({ "metadata_provider": "mangadex" });
        let uri = format!("/api/v1/libraries/{manga}");
        let (status, _, changed) = call(&app, authorized("PATCH", &uri, &admin, Some(body))).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json(&changed)["metadata_provider"], "mangadex");

        let uri = format!("/api/v1/series/{berserk}/metadata/candidates");
        let (status, _, body) = call(&app, authorized("GET", &uri, &admin, None)).await;

        assert_eq!(status, StatusCode::OK);
        let found = json(&body);
        assert_eq!(found["provider"], "mangadex");
        assert_eq!(
            found["providers"],
            serde_json::json!([
                "mangadex",
                "anilist",
                "mangaupdates",
                "comicvine",
                "wikidata"
            ])
        );
        assert_eq!(found["candidates"][0]["title"], "Berserk");
        assert_eq!(found["candidates"][0]["exact_match"], true);
        assert_eq!(
            found["candidates"][0]["cover_url"],
            serde_json::Value::Null,
            "on its image host, but the app may not load it"
        );
        assert!(stub.seen()[0].uri.starts_with("/manga?title=Berserk"));
    }

    #[tokio::test]
    async fn a_candidate_is_sent_with_its_cover_address_only_when_it_lies_on_the_image_host() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let berserk = series_in_library(&temp, "Berserk", "manga", false);
        let entry = |id: u32, cover_url: &str| {
            format!(
                r#"{{"id":{id},"title":{{"romaji":"Berserk"}},"coverImage":{{"extraLarge":"{cover_url}"}}}}"#
            )
        };
        let answer = format!(
            r#"{{"data":{{"Page":{{"media":[{},{},{},{}]}}}}}}"#,
            entry(1, "https://s4.anilist.co/file/cover/bx1.jpg"),
            entry(2, "https://tracker.example/pixel.jpg"),
            entry(3, "http://s4.anilist.co/file/cover/bx3.jpg"),
            entry(4, "http://192.168.1.1/admin"),
        );
        let stub = ProviderStub::answering(StatusCode::OK, &[], &answer).await;
        let app = books_app(on_anilists_image_host(&temp, &stub));

        let (status, _, body) = call(
            &app,
            authorized(
                "GET",
                &format!("/api/v1/series/{berserk}/metadata/candidates"),
                &admin,
                None,
            ),
        )
        .await;

        assert_eq!(status, StatusCode::OK);
        let covers: Vec<serde_json::Value> = json(&body)["candidates"]
            .as_array()
            .unwrap()
            .iter()
            .map(|candidate| candidate["cover_url"].clone())
            .collect();
        assert_eq!(
            covers,
            [
                serde_json::json!("https://s4.anilist.co/file/cover/bx1.jpg"),
                serde_json::Value::Null,
                serde_json::Value::Null,
                serde_json::Value::Null,
            ]
        );
    }

    #[tokio::test]
    async fn only_an_admin_looks_up_a_series_that_may_go_online_with_a_query_that_fits() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let member = logged_in(&temp, "bob", "member");
        let berserk = series_in_library(&temp, "Berserk", "manga", false);
        let private = series_in_library(&temp, "Tax forms", "manga", true);
        let novel = series_in_library(&temp, "Dune", "documents", false);
        let stub = ProviderStub::answering(StatusCode::OK, &[], ANILIST_SEARCH).await;
        let app = books_app(asking(&temp, &stub));
        let candidates = |series: i64, query: &str| {
            format!("/api/v1/series/{series}/metadata/candidates{query}")
        };
        let too_long = format!("?query={}", "x".repeat(201));

        for (token, uri, expected_status, expected_key) in [
            (
                &member,
                candidates(berserk, ""),
                StatusCode::FORBIDDEN,
                "forbidden",
            ),
            (
                &admin,
                candidates(novel + 1, ""),
                StatusCode::NOT_FOUND,
                "not_found",
            ),
            (
                &admin,
                candidates(private, ""),
                StatusCode::CONFLICT,
                "sensitive_item",
            ),
            (
                &admin,
                candidates(private, "?query=Berserk"),
                StatusCode::CONFLICT,
                "sensitive_item",
            ),
            (
                &admin,
                candidates(novel, ""),
                StatusCode::CONFLICT,
                "no_metadata_provider",
            ),
            (
                &admin,
                candidates(berserk, "?query="),
                StatusCode::BAD_REQUEST,
                "invalid_query",
            ),
            (
                &admin,
                candidates(berserk, "?query=%20%20"),
                StatusCode::BAD_REQUEST,
                "invalid_query",
            ),
            (
                &admin,
                candidates(berserk, &too_long),
                StatusCode::BAD_REQUEST,
                "invalid_query",
            ),
        ] {
            let (status, _, body) = call(&app, authorized("GET", &uri, token, None)).await;
            assert_eq!(status, expected_status, "{uri}");
            assert_eq!(
                json(&body),
                serde_json::json!({ "error": expected_key }),
                "{uri}"
            );
        }
        assert!(
            stub.requests().is_empty(),
            "none of them reached the provider"
        );
    }

    #[tokio::test]
    async fn a_busy_provider_answers_503_with_retry_after_and_a_failing_one_502() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let berserk = series_in_library(&temp, "Berserk", "manga", false);
        let uri = format!("/api/v1/series/{berserk}/metadata/candidates");

        let busy = ProviderStub::answering(
            StatusCode::TOO_MANY_REQUESTS,
            &[("retry-after", "30")],
            r#"{"data":null}"#,
        )
        .await;
        let app = books_app(asking(&temp, &busy));
        let (status, headers, body) = call(&app, authorized("GET", &uri, &admin, None)).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(headers["retry-after"], "30");
        assert_eq!(
            json(&body),
            serde_json::json!({ "error": "provider_rate_limited" })
        );

        let failing = ProviderStub::answering(StatusCode::INTERNAL_SERVER_ERROR, &[], "{}").await;
        let app = books_app(asking(&temp, &failing));
        let (status, headers, body) = call(&app, authorized("GET", &uri, &admin, None)).await;
        assert_eq!(status, StatusCode::BAD_GATEWAY);
        assert!(!headers.contains_key("retry-after"));
        assert_eq!(
            json(&body),
            serde_json::json!({ "error": "provider_unavailable" })
        );
    }

    /// Shaped like AniList's answer for the entry 30002, trimmed.
    const ANILIST_ENTRY: &str = r#"{"data":{"Media":
      {"id":30002,"title":{"romaji":"Berserk","english":"Berserk"},
       "startDate":{"year":1989},"endDate":{"year":null},
       "description":"His name is Guts.<br>\n(Source: Dark Horse)",
       "genres":["Action","Drama"],
       "tags":[{"name":"Seinen","rank":95,"isMediaSpoiler":false,"isGeneralSpoiler":false,"isAdult":false}],
       "staff":{"edges":[{"role":"Story & Art","node":{"name":{"full":"Kentarou Miura"}}}]}}}}"#;

    fn add_book(temp: &TempDatabase, series: i64, title: &str) -> i64 {
        temp.db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "INSERT INTO books (title, author, format, language, tags, file_path, series) \
                     VALUES (?1, 'Unknown Author', 'cbz', 'Unknown', '', ?2, ?3)",
                    rusqlite::params![title, format!("/manga/{title}.cbz"), series],
                )
                .unwrap();
                Ok(conn.last_insert_rowid())
            })
            .unwrap()
    }

    /// Every recorded match: series, provider, external id, and who matched it.
    fn metadata_sources(temp: &TempDatabase) -> Vec<(i64, String, String, String)> {
        temp.db
            .read_now(|conn| {
                Ok(conn
                    .prepare(
                        "SELECT series_id, provider, external_id, matched_by \
                         FROM series_metadata_sources ORDER BY series_id",
                    )
                    .unwrap()
                    .query_map([], |row| {
                        Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
                    })
                    .unwrap()
                    .collect::<Result<_, _>>()
                    .unwrap())
            })
            .unwrap()
    }

    #[tokio::test]
    async fn an_admin_confirms_an_entry_and_the_series_and_its_books_take_its_details() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let berserk = series_in_library(&temp, "My Berserk", "manga", false);
        let volume = add_book(&temp, berserk, "Vol 1");
        let stub = ProviderStub::answering(StatusCode::OK, &[], ANILIST_ENTRY).await;
        let app = books_app(asking(&temp, &stub));
        let uri = format!("/api/v1/series/{berserk}/metadata_source");
        let body = serde_json::json!({ "external_id": "30002" });

        let (status, _, answer) = call(&app, authorized("PUT", &uri, &admin, Some(body))).await;

        assert_eq!(status, StatusCode::NO_CONTENT);
        assert!(answer.is_empty());
        assert_eq!(
            stub.requests()[0]["variables"],
            serde_json::json!({ "id": 30002, "isAdult": false })
        );
        let (_, _, listed) = call(&app, authorized("GET", "/api/v1/series", &admin, None)).await;
        let listed = &json(&listed)[0];
        assert_eq!(listed["name"], "My Berserk", "the admin's name stays");
        assert_eq!(
            listed["description"],
            "His name is Guts.\n(Source: Dark Horse)"
        );
        assert_eq!(listed["start_release_year"], 1989);
        assert_eq!(listed["end_release_year"], serde_json::Value::Null);
        let (author, tags): (String, String) = temp
            .db
            .read_now(|conn| {
                Ok(conn
                    .query_row(
                        "SELECT author, tags FROM books WHERE id = ?1",
                        [volume],
                        |row| Ok((row.get(0)?, row.get(1)?)),
                    )
                    .unwrap())
            })
            .unwrap();
        assert_eq!(author, "Kentarou Miura");
        assert_eq!(tags, "Action,Drama,Seinen");
        assert_eq!(
            metadata_sources(&temp),
            [(
                berserk,
                "anilist".to_string(),
                "30002".to_string(),
                "admin".to_string()
            )]
        );
    }

    /// `ANILIST_ENTRY` with a cover at `cover_url`.
    fn entry_with_cover(cover_url: &str) -> String {
        ANILIST_ENTRY.replacen(
            r#""genres""#,
            &format!(r#""coverImage":{{"extraLarge":"{cover_url}"}},"genres""#),
            1,
        )
    }

    #[tokio::test]
    async fn a_confirmed_entry_brings_its_cover_from_the_image_host_and_the_series_shows_it() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let berserk = series_in_library(&temp, "My Berserk", "manga", false);
        let png = encoded_image(image::ImageFormat::Png, 2, 3);
        let images = ProviderStub::answering(StatusCode::OK, &[], &png).await;
        let entry = entry_with_cover(&format!("{}/bx30002.png", images.url));
        let api = ProviderStub::answering(StatusCode::OK, &[], &entry).await;
        let app = books_app(BooksState {
            metadata: MetadataProviders::at_with_covers(
                &api.url,
                &images.url,
                Duration::from_secs(5),
            ),
            ..temp.state(Mailer::Disabled)
        });
        let body = serde_json::json!({ "external_id": "30002" });

        let (status, _, _) = call(
            &app,
            authorized(
                "PUT",
                &format!("/api/v1/series/{berserk}/metadata_source"),
                &admin,
                Some(body),
            ),
        )
        .await;

        assert_eq!(status, StatusCode::NO_CONTENT);
        assert_eq!(images.requests().len(), 1);
        let cover = format!("/api/v1/covers/series/{berserk}");
        let (status, _, shown) = call(&app, authorized("GET", &cover, &admin, None)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(shown, png);
    }

    #[tokio::test]
    async fn a_confirm_fetches_no_cover_for_a_series_whose_cover_is_set_by_hand() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let berserk = series_in_library(&temp, "My Berserk", "manga", false);
        let volume: i64 = temp
            .db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "INSERT INTO books (title, author, format, language, tags, file_path, \
                     series, cover_image) VALUES ('My Berserk', 'Unknown Author', 'cbz', 'ja', \
                     '', '/manga/My Berserk v01.cbz', ?1, 'volume.png')",
                    [berserk],
                )
                .unwrap();
                Ok(conn.last_insert_rowid())
            })
            .unwrap();
        let png = encoded_image(image::ImageFormat::Png, 2, 3);
        let images = ProviderStub::answering(StatusCode::OK, &[], &png).await;
        let entry = entry_with_cover(&format!("{}/bx30002.png", images.url));
        let api = ProviderStub::answering(StatusCode::OK, &[], &entry).await;
        let app = books_app(BooksState {
            metadata: MetadataProviders::at_with_covers(
                &api.url,
                &images.url,
                Duration::from_secs(5),
            ),
            ..temp.state(Mailer::Disabled)
        });
        let cover = format!("/api/v1/series/{berserk}/cover");
        let body = serde_json::json!({ "book_id": volume });
        let (status, _, _) = call(&app, authorized("PUT", &cover, &admin, Some(body))).await;
        assert_eq!(status, StatusCode::NO_CONTENT);

        let body = serde_json::json!({ "external_id": "30002" });
        let source = format!("/api/v1/series/{berserk}/metadata_source");
        let (status, _, _) = call(&app, authorized("PUT", &source, &admin, Some(body))).await;

        assert_eq!(status, StatusCode::NO_CONTENT);
        assert!(images.requests().is_empty(), "no cover was fetched");
        let (_, _, series) = call(
            &app,
            authorized("GET", &format!("/api/v1/series/{berserk}"), &admin, None),
        )
        .await;
        assert_eq!(json(&series)["hand_edited"], serde_json::json!(["cover"]));
        assert_eq!(
            json(&series)["description"],
            "His name is Guts.\n(Source: Dark Horse)",
            "the rest of the entry is merged"
        );
        let stored: Option<String> = temp
            .db
            .setup_new_transaction(|conn| {
                Ok(conn
                    .query_row(
                        "SELECT cover_image FROM series WHERE id = ?1",
                        [berserk],
                        |row| row.get(0),
                    )
                    .unwrap())
            })
            .unwrap();
        assert_eq!(stored.as_deref(), Some("volume.png"));
    }

    #[tokio::test]
    async fn an_entry_whose_cover_lies_off_the_image_host_is_merged_without_it() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let berserk = series_in_library(&temp, "My Berserk", "manga", false);
        // AniList's real host: off the stand-in's, so it is never asked.
        let entry = entry_with_cover("https://s4.anilist.co/file/anilistcdn/bx30002.png");
        let api = ProviderStub::answering(StatusCode::OK, &[], &entry).await;
        let app = books_app(asking(&temp, &api));
        let body = serde_json::json!({ "external_id": "30002" });

        let (status, _, _) = call(
            &app,
            authorized(
                "PUT",
                &format!("/api/v1/series/{berserk}/metadata_source"),
                &admin,
                Some(body),
            ),
        )
        .await;

        assert_eq!(status, StatusCode::NO_CONTENT);
        assert_eq!(api.requests().len(), 1, "only the entry was asked for");
        let (_, _, listed) = call(&app, authorized("GET", "/api/v1/series", &admin, None)).await;
        assert_eq!(
            json(&listed)[0]["description"],
            "His name is Guts.\n(Source: Dark Horse)"
        );
        let cover = format!("/api/v1/covers/series/{berserk}");
        let (status, _, _) = call(&app, authorized("GET", &cover, &admin, None)).await;
        assert_eq!(
            status,
            StatusCode::NOT_FOUND,
            "the series still shows no cover"
        );
    }

    #[tokio::test]
    async fn a_confirm_that_cannot_be_made_changes_nothing() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let member = logged_in(&temp, "bob", "member");
        let berserk = series_in_library(&temp, "Berserk", "manga", false);
        let private = series_in_library(&temp, "Tax forms", "manga", true);
        let stub = ProviderStub::answering(StatusCode::OK, &[], ANILIST_ENTRY).await;
        let app = books_app(asking(&temp, &stub));
        let source = |series: i64| format!("/api/v1/series/{series}/metadata_source");
        let entry = serde_json::json!({ "external_id": "30002" });

        for (token, uri, body, expected_status, expected_key) in [
            (
                &member,
                source(berserk),
                entry.clone(),
                StatusCode::FORBIDDEN,
                "forbidden",
            ),
            (
                &admin,
                source(private + 1),
                entry.clone(),
                StatusCode::NOT_FOUND,
                "not_found",
            ),
            (
                &admin,
                source(private),
                entry.clone(),
                StatusCode::CONFLICT,
                "sensitive_item",
            ),
            (
                &admin,
                source(berserk),
                serde_json::json!({}),
                StatusCode::BAD_REQUEST,
                "invalid_request",
            ),
            (
                &admin,
                source(berserk),
                serde_json::json!({ "external_id": "abc" }),
                StatusCode::BAD_REQUEST,
                "invalid_external_id",
            ),
        ] {
            let (status, _, answer) =
                call(&app, authorized("PUT", &uri, token, Some(body.clone()))).await;
            assert_eq!(status, expected_status, "{uri} {body}");
            assert_eq!(
                json(&answer),
                serde_json::json!({ "error": expected_key }),
                "{uri} {body}"
            );
        }
        assert!(
            stub.requests().is_empty(),
            "none of them reached the provider"
        );

        let missing = ProviderStub::answering(
            StatusCode::NOT_FOUND,
            &[],
            r#"{"errors":[{"message":"Not Found.","status":404}],"data":{"Media":null}}"#,
        )
        .await;
        let app = books_app(asking(&temp, &missing));
        let (status, _, answer) = call(
            &app,
            authorized("PUT", &source(berserk), &admin, Some(entry)),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(
            json(&answer),
            serde_json::json!({ "error": "candidate_not_found" })
        );

        assert!(metadata_sources(&temp).is_empty());
        let (_, _, listed) = call(&app, authorized("GET", "/api/v1/series", &admin, None)).await;
        for series in json(&listed).as_array().unwrap() {
            assert_eq!(series["description"], serde_json::Value::Null, "{series}");
        }
    }

    /// The library `series` is in.
    fn library_holding(temp: &TempDatabase, series: i64) -> i64 {
        temp.db
            .read_now(move |conn| {
                Ok(conn
                    .query_row(
                        "SELECT library_id FROM library_elements WHERE series_id = ?1",
                        [series],
                        |row| row.get(0),
                    )
                    .unwrap())
            })
            .unwrap()
    }

    #[tokio::test]
    async fn an_admins_library_pass_runs_in_the_background_and_the_status_shows_how_it_ended() {
        let temp = TempDatabase::open();
        let berserk = series_in_library(&temp, "Berserk", "manga", false);
        let manga = library_holding(&temp, berserk);
        let stub = ProviderStub::answering(StatusCode::OK, &[], ANILIST_SEARCH).await;
        let admin = logged_in(&temp, "alice", "admin");
        let state = asking(&temp, &stub);
        let jobs = state.metadata_jobs.clone();
        let app = books_app(state);
        let status_uri = "/api/v1/metadata/scan/status";

        let (status, _, body) = call(
            &app,
            authorized(
                "POST",
                &format!("/api/v1/libraries/{manga}/metadata/scan"),
                &admin,
                None,
            ),
        )
        .await;

        assert_eq!(status, StatusCode::ACCEPTED);
        let shown = json(&body);
        assert_eq!(
            shown["current"]["scope"],
            serde_json::json!({ "library": manga })
        );
        assert_eq!(shown["current"]["mode"], "fill_gaps");
        assert_eq!(shown["last"], serde_json::Value::Null);
        jobs.idle().await;
        let (status, _, body) = call(&app, authorized("GET", status_uri, &admin, None)).await;
        assert_eq!(status, StatusCode::OK);
        let answer = json(&body);
        assert_eq!(answer["current"], serde_json::Value::Null);
        let mut last = answer["last"].clone();
        let times = last.as_object_mut().unwrap();
        let started = times.remove("started_at").unwrap().as_i64().unwrap();
        let finished = times.remove("finished_at").unwrap().as_i64().unwrap();
        assert!(finished >= started);
        assert_eq!(
            last,
            serde_json::json!({
                "scope": { "library": manga },
                "mode": "fill_gaps",
                "outcome": "completed",
                "series": 1,
                "matched": 1,
                "unmatched": 0,
                "sensitive": 0,
                "no_provider": 0,
                "key_missing": 0,
                "failed": 0,
            })
        );
        assert_eq!(
            metadata_sources(&temp),
            [(
                berserk,
                "anilist".to_string(),
                "30002".to_string(),
                "auto".to_string()
            )]
        );
    }

    #[tokio::test]
    async fn an_admins_library_rematch_replaces_an_automatic_match_and_the_status_names_its_mode() {
        let temp = TempDatabase::open();
        let berserk = series_in_library(&temp, "Berserk", "manga", false);
        let manga = library_holding(&temp, berserk);
        temp.db
            .setup_new_transaction(move |conn| {
                conn.execute(
                    "INSERT INTO series_metadata_sources \
                     (series_id, provider, external_id, matched_by, matched_at) \
                     VALUES (?1, 'anilist', '36408', 'auto', 1)",
                    [berserk],
                )
                .unwrap();
                Ok(())
            })
            .unwrap();
        let stub = ProviderStub::answering(StatusCode::OK, &[], ANILIST_SEARCH).await;
        let admin = logged_in(&temp, "alice", "admin");
        let state = asking(&temp, &stub);
        let jobs = state.metadata_jobs.clone();
        let app = books_app(state);

        let (status, _, body) = call(
            &app,
            authorized(
                "POST",
                &format!("/api/v1/libraries/{manga}/metadata/rematch"),
                &admin,
                None,
            ),
        )
        .await;

        assert_eq!(status, StatusCode::ACCEPTED);
        let shown = json(&body);
        assert_eq!(
            shown["current"]["scope"],
            serde_json::json!({ "library": manga })
        );
        assert_eq!(shown["current"]["mode"], "rematch");
        jobs.idle().await;
        let (_, _, body) = call(
            &app,
            authorized("GET", "/api/v1/metadata/scan/status", &admin, None),
        )
        .await;
        let last = json(&body)["last"].clone();
        assert_eq!(last["mode"], "rematch");
        assert_eq!(
            (&last["series"], &last["matched"]),
            (&serde_json::json!(1), &serde_json::json!(1))
        );
        assert_eq!(
            metadata_sources(&temp),
            [(
                berserk,
                "anilist".to_string(),
                "30002".to_string(),
                "auto".to_string()
            )],
            "the single exact match replaced the one it had"
        );
    }

    #[tokio::test]
    async fn a_bulk_pass_is_refused_while_one_runs() {
        let temp = TempDatabase::open();
        let berserk = series_in_library(&temp, "Berserk", "manga", false);
        let manga = library_holding(&temp, berserk);
        let silent = ProviderStub::silent().await;
        let admin = logged_in(&temp, "alice", "admin");
        // The pass waits on the silent provider for longer than the test runs.
        let app = books_app(BooksState {
            metadata: MetadataProviders::at(&silent.url, Duration::from_secs(60)),
            ..temp.state(Mailer::Disabled)
        });
        let post = |uri: &str| authorized("POST", uri, &admin, None);

        let (status, _, body) = call(&app, post("/api/v1/metadata/scan")).await;

        assert_eq!(status, StatusCode::ACCEPTED);
        assert_eq!(json(&body)["current"]["scope"], "all");
        for uri in [
            "/api/v1/metadata/scan".to_string(),
            format!("/api/v1/libraries/{manga}/metadata/scan"),
            format!("/api/v1/libraries/{manga}/metadata/rematch"),
        ] {
            let (status, _, body) = call(&app, post(&uri)).await;
            assert_eq!(status, StatusCode::CONFLICT, "{uri}");
            assert_eq!(
                json(&body),
                serde_json::json!({ "error": "metadata_scan_in_progress" }),
                "{uri}"
            );
        }
        let (_, _, body) = call(
            &app,
            authorized("GET", "/api/v1/metadata/scan/status", &admin, None),
        )
        .await;
        assert_eq!(json(&body)["current"]["scope"], "all");
    }

    #[tokio::test]
    async fn an_admin_lists_every_provider_with_the_library_types_it_describes() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let member = logged_in(&temp, "bob", "member");
        let app = books_app(temp.state(Mailer::Disabled));
        let uri = "/api/v1/metadata/providers";

        let (status, _, body) = call(&app, authorized("GET", uri, &member, None)).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(json(&body), serde_json::json!({ "error": "forbidden" }));

        let (status, _, body) = call(&app, authorized("GET", uri, &admin, None)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            json(&body),
            serde_json::json!([
                { "name": "anilist", "library_types": ["manga"], "needs_key": false, "key_set": false },
                { "name": "mangadex", "library_types": ["manga"], "needs_key": false, "key_set": false },
                { "name": "mangaupdates", "library_types": ["manga"], "needs_key": false, "key_set": false },
                { "name": "metron", "library_types": ["comics"], "needs_key": true, "key_set": false },
                { "name": "comicvine", "library_types": ["comics", "manga"], "needs_key": true, "key_set": false },
                { "name": "openlibrary", "library_types": ["books", "audiobooks"], "needs_key": false, "key_set": false },
                {
                    "name": "wikidata",
                    "library_types": ["books", "audiobooks", "comics", "manga"],
                    "needs_key": false,
                    "key_set": false
                },
            ])
        );
    }

    /// The sealed key stored for `provider`, if any.
    fn sealed_key(temp: &TempDatabase, provider: &'static str) -> Option<String> {
        temp.db
            .read_now(move |conn| {
                Ok(conn
                    .query_row(
                        "SELECT sealed_key FROM metadata_provider_keys WHERE provider = ?1",
                        [provider],
                        |row| row.get(0),
                    )
                    .optional()
                    .unwrap())
            })
            .unwrap()
    }

    /// Whether the providers list says `provider`'s key is set.
    async fn key_set(app: &Router, admin: &str, provider: &str) -> bool {
        let (_, _, body) = call(
            app,
            authorized("GET", "/api/v1/metadata/providers", admin, None),
        )
        .await;
        json(&body)
            .as_array()
            .unwrap()
            .iter()
            .find(|summary| summary["name"] == provider)
            .unwrap()["key_set"]
            .as_bool()
            .unwrap()
    }

    #[tokio::test]
    async fn an_admin_sets_replaces_and_removes_a_providers_key_which_is_stored_sealed_and_never_shown(
    ) {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let member = logged_in(&temp, "bob", "member");
        let app = books_app(temp.state(Mailer::Disabled));
        let uri = "/api/v1/metadata/providers/metron/key";
        let body = |key: &str| Some(serde_json::json!({ "key": key }));

        let (status, _, _) = call(&app, authorized("PUT", uri, &member, body("m-token"))).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(sealed_key(&temp, "metron"), None);

        let ((status, _, answer), logs) = capture_logs_of(call(
            &app,
            authorized("PUT", uri, &admin, body("  m-token  ")),
        ))
        .await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert!(answer.is_empty());
        assert!(logs.contains("metron has a new key"), "{logs}");
        assert!(!logs.contains("m-token"), "{logs}");
        let sealed = sealed_key(&temp, "metron").unwrap();
        assert!(!sealed.contains("m-token"));
        let opened = test_provider_keys()
            .open(MetadataProvider::Metron, &sealed)
            .unwrap();
        assert_eq!(opened.as_str(), "m-token", "trimmed");
        assert!(key_set(&app, &admin, "metron").await);
        assert!(!key_set(&app, &admin, "comicvine").await);

        let (status, _, _) = call(&app, authorized("PUT", uri, &admin, body("second"))).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        let opened = test_provider_keys()
            .open(
                MetadataProvider::Metron,
                &sealed_key(&temp, "metron").unwrap(),
            )
            .unwrap();
        assert_eq!(opened.as_str(), "second");

        let (status, _, _) = call(&app, authorized("DELETE", uri, &member, None)).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        for _ in 0..2 {
            let (status, _, _) = call(&app, authorized("DELETE", uri, &admin, None)).await;
            assert_eq!(status, StatusCode::NO_CONTENT, "also with no key left");
        }
        assert_eq!(sealed_key(&temp, "metron"), None);
        assert!(!key_set(&app, &admin, "metron").await);
    }

    #[tokio::test]
    async fn a_key_is_refused_for_a_provider_that_takes_none_and_when_it_cannot_be_one() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let app = books_app(temp.state(Mailer::Disabled));
        let key = |provider: &str| format!("/api/v1/metadata/providers/{provider}/key");
        let body = |key: &str| Some(serde_json::json!({ "key": key }));

        for provider in ["anilist", "wikidata", "goodreads", "Metron"] {
            for (method, sent) in [("PUT", body("a-key")), ("DELETE", None)] {
                let (status, _, answer) =
                    call(&app, authorized(method, &key(provider), &admin, sent)).await;
                assert_eq!(status, StatusCode::NOT_FOUND, "{method} {provider}");
                assert_eq!(json(&answer), serde_json::json!({ "error": "not_found" }));
            }
        }
        let too_long = "k".repeat(201);
        for refused in ["", "   ", too_long.as_str(), "schlüssel"] {
            let (status, _, answer) = call(
                &app,
                authorized("PUT", &key("comicvine"), &admin, body(refused)),
            )
            .await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{refused:?}");
            assert_eq!(
                json(&answer),
                serde_json::json!({ "error": "invalid_provider_key" })
            );
        }
        let (status, _, _) = call(
            &app,
            authorized(
                "PUT",
                &key("comicvine"),
                &admin,
                Some(serde_json::json!({ "token": "a-key" })),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(sealed_key(&temp, "comicvine"), None);
    }

    /// The contact the app set, as the database keeps it.
    fn stored_contact(temp: &TempDatabase) -> Option<String> {
        temp.db
            .read_now(|conn| Ok(db_metadata::stored_contact(conn)?))
            .unwrap()
    }

    /// What `GET /api/v1/metadata/contact` answers.
    async fn contact_shown(app: &Router, admin: &str) -> serde_json::Value {
        let (status, _, body) = call(
            app,
            authorized("GET", "/api/v1/metadata/contact", admin, None),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        json(&body)
    }

    #[tokio::test]
    async fn an_admin_sets_and_removes_the_metadata_contact_which_reaches_the_providers_at_once_and_is_never_logged(
    ) {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let member = logged_in(&temp, "bob", "member");
        let state = temp.state(Mailer::Disabled);
        let providers = state.metadata.clone();
        let app = books_app(state);
        let uri = "/api/v1/metadata/contact";
        let body = |contact: &str| Some(serde_json::json!({ "contact": contact }));

        for (method, sent) in [
            ("GET", None),
            ("PUT", body("bob@example.org")),
            ("DELETE", None),
        ] {
            let (status, _, _) = call(&app, authorized(method, uri, &member, sent)).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{method}");
        }
        assert_eq!(stored_contact(&temp), None);
        assert_eq!(
            contact_shown(&app, &admin).await,
            serde_json::json!({ "contact": null, "from": null })
        );

        let ((status, _, answer), logs) = capture_logs_of(call(
            &app,
            authorized("PUT", uri, &admin, body("  alice@example.org  ")),
        ))
        .await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert!(answer.is_empty());
        assert!(
            logs.contains("The metadata contact was set in the app"),
            "{logs}"
        );
        assert!(!logs.contains("alice@example.org"), "{logs}");
        assert_eq!(stored_contact(&temp).as_deref(), Some("alice@example.org"));
        assert_eq!(
            providers.contact().current(),
            Some(("alice@example.org".to_string(), ContactSource::App)),
            "the providers name it from the next request on"
        );
        assert_eq!(
            contact_shown(&app, &admin).await,
            serde_json::json!({ "contact": "alice@example.org", "from": "app" })
        );

        let (status, _, _) = call(
            &app,
            authorized("PUT", uri, &admin, body("https://example.org/alice")),
        )
        .await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert_eq!(
            stored_contact(&temp).as_deref(),
            Some("https://example.org/alice")
        );

        for _ in 0..2 {
            let (status, _, _) = call(&app, authorized("DELETE", uri, &admin, None)).await;
            assert_eq!(status, StatusCode::NO_CONTENT, "also with none left");
        }
        assert_eq!(stored_contact(&temp), None);
        assert_eq!(providers.contact().current(), None);
        assert_eq!(
            contact_shown(&app, &admin).await,
            serde_json::json!({ "contact": null, "from": null })
        );
    }

    #[tokio::test]
    async fn the_start_up_settings_contact_counts_while_the_app_has_none() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let nowhere = format!("http://127.0.0.1:{}", unused_port());
        let app = books_app(BooksState {
            metadata: MetadataProviders::at_with(
                &nowhere,
                &nowhere,
                Some("server@example.org"),
                Duration::from_secs(5),
            ),
            ..temp.state(Mailer::Disabled)
        });
        let uri = "/api/v1/metadata/contact";
        let server = serde_json::json!({ "contact": "server@example.org", "from": "server" });

        assert_eq!(contact_shown(&app, &admin).await, server);

        let (status, _, _) = call(
            &app,
            authorized(
                "PUT",
                uri,
                &admin,
                Some(serde_json::json!({ "contact": "app@example.org" })),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert_eq!(
            contact_shown(&app, &admin).await,
            serde_json::json!({ "contact": "app@example.org", "from": "app" }),
            "the app's wins"
        );

        let (status, _, _) = call(&app, authorized("DELETE", uri, &admin, None)).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert_eq!(contact_shown(&app, &admin).await, server);
    }

    #[tokio::test]
    async fn a_contact_that_cannot_be_one_is_refused_and_nothing_is_kept() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let app = books_app(temp.state(Mailer::Disabled));
        let uri = "/api/v1/metadata/contact";

        let too_long = format!("{}@example.org", "a".repeat(190));
        for refused in [
            "",
            "   ",
            too_long.as_str(),
            "jörg@example.org",
            "alice@example.org\r\nX-Injected: 1",
            "tab\tinside@example.org",
        ] {
            let (status, _, answer) = call(
                &app,
                authorized(
                    "PUT",
                    uri,
                    &admin,
                    Some(serde_json::json!({ "contact": refused })),
                ),
            )
            .await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{refused:?}");
            assert_eq!(
                json(&answer),
                serde_json::json!({ "error": "invalid_metadata_contact" }),
                "{refused:?}"
            );
        }
        let (status, _, _) = call(
            &app,
            authorized(
                "PUT",
                uri,
                &admin,
                Some(serde_json::json!({ "email": "alice@example.org" })),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(stored_contact(&temp), None);
        assert_eq!(
            contact_shown(&app, &admin).await,
            serde_json::json!({ "contact": null, "from": null })
        );
    }

    #[tokio::test]
    async fn a_bulk_pass_is_only_for_admins_and_a_library_pass_only_for_a_library_a_provider_may_look_up(
    ) {
        let temp = TempDatabase::open();
        let manga = library_holding(&temp, series_in_library(&temp, "Berserk", "manga", false));
        let private = library_holding(&temp, series_in_library(&temp, "Diary", "manga", false));
        temp.db
            .setup_new_transaction(move |conn| {
                conn.execute(
                    "UPDATE library SET is_sensitive = 1 WHERE id = ?1",
                    [private],
                )
                .unwrap();
                Ok(())
            })
            .unwrap();
        let documents =
            library_holding(&temp, series_in_library(&temp, "Novel", "documents", false));
        let stub = ProviderStub::answering(StatusCode::OK, &[], ANILIST_SEARCH).await;
        let admin = logged_in(&temp, "alice", "admin");
        let member = logged_in(&temp, "bob", "member");
        let app = books_app(asking(&temp, &stub));
        let library_pass = |library: i64| format!("/api/v1/libraries/{library}/metadata/scan");
        let library_rematch =
            |library: i64| format!("/api/v1/libraries/{library}/metadata/rematch");

        for (method, uri) in [
            ("POST", "/api/v1/metadata/scan".to_string()),
            ("POST", library_pass(manga)),
            ("POST", library_rematch(manga)),
            ("GET", "/api/v1/metadata/scan/status".to_string()),
        ] {
            let (status, _, body) = call(&app, authorized(method, &uri, &member, None)).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{method} {uri}");
            assert_eq!(
                json(&body),
                serde_json::json!({ "error": "forbidden" }),
                "{method} {uri}"
            );
        }
        for (library, expected, key) in [
            (999, StatusCode::NOT_FOUND, "not_found"),
            (private, StatusCode::CONFLICT, "sensitive_item"),
            (documents, StatusCode::CONFLICT, "no_metadata_provider"),
        ] {
            for uri in [library_pass(library), library_rematch(library)] {
                let (status, _, body) = call(&app, authorized("POST", &uri, &admin, None)).await;
                assert_eq!(status, expected, "{uri}");
                assert_eq!(json(&body), serde_json::json!({ "error": key }), "{uri}");
            }
        }

        let (_, _, body) = call(
            &app,
            authorized("GET", "/api/v1/metadata/scan/status", &admin, None),
        )
        .await;
        assert_eq!(
            json(&body),
            serde_json::json!({ "current": null, "last": null }),
            "no pass started"
        );
        assert!(stub.requests().is_empty());
    }

    /// Trimmed from Open Library's answers about The Great Gatsby on 2026-11-29: a search, which a
    /// search by key answers alike, and the work's page.
    const OPEN_LIBRARY_SEARCH: &str = r#"{"docs":[{"key":"/works/OL468431W",
      "title":"The Great Gatsby","author_name":["F. Scott Fitzgerald"],
      "first_publish_year":1925,"cover_i":10590366,"subject":["Fiction"]}]}"#;
    const OPEN_LIBRARY_WORK: &str = r#"{"key":"/works/OL468431W","title":"The Great Gatsby",
      "description":{"type":"/type/text","value":"A novel of the Jazz Age.\r\n\r\n----------\r\nAlso contained in:\r\n- [The Fitzgerald Reader](https://openlibrary.org/works/OL468551W)"},
      "subjects":["Fiction","Jazz Age","Long Island (N.Y.)"]}"#;

    #[tokio::test]
    async fn a_lookup_through_a_provider_without_its_key_is_refused_and_says_so() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let saga = series_in_library(&temp, "Saga", "comics", false);
        let stub = ProviderStub::answering(StatusCode::OK, &[], "{}").await;
        let app = books_app(on_anilists_image_host(&temp, &stub));
        let candidates = format!("/api/v1/series/{saga}/metadata/candidates?provider=metron");
        let choose = format!("/api/v1/series/{saga}/metadata_source");
        let choice = serde_json::json!({ "external_id": "2020", "provider": "metron" });

        let (status, _, body) = call(&app, authorized("GET", &candidates, &admin, None)).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(
            json(&body),
            serde_json::json!({ "error": "provider_key_missing" })
        );

        let (status, _, body) = call(&app, authorized("PUT", &choose, &admin, Some(choice))).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(
            json(&body),
            serde_json::json!({ "error": "provider_key_missing" })
        );
        assert!(stub.seen().is_empty());
    }

    #[tokio::test]
    async fn an_admin_asks_another_provider_of_the_series_types_and_the_series_credits_it() {
        use axum::response::IntoResponse;

        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let mixed = series_in_library(&temp, "The Great Gatsby", "manga", false);
        let unrelated = series_in_library(&temp, "Unrelated", "books", false);
        temp.db
            .setup_new_transaction(move |conn| {
                conn.execute(
                    "INSERT INTO library_elements (library_id, series_id) \
                     SELECT library_id, ?1 FROM library_elements WHERE series_id = ?2",
                    [mixed, unrelated],
                )
                .unwrap();
                Ok(())
            })
            .unwrap();
        let gatsby = series_in_library(&temp, "Gatsby alone", "books", false);
        let stub = ProviderStub::routing(|uri| {
            let body = if uri.starts_with("/works/") {
                OPEN_LIBRARY_WORK
            } else {
                OPEN_LIBRARY_SEARCH
            };
            (StatusCode::OK, body).into_response()
        })
        .await;
        let app = books_app(asking(&temp, &stub));
        let candidates = |series: i64, provider: &str| {
            format!("/api/v1/series/{series}/metadata/candidates?provider={provider}")
        };

        let (status, _, body) = call(
            &app,
            authorized("GET", &candidates(mixed, "openlibrary"), &admin, None),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let found = json(&body);
        assert_eq!(found["provider"], "openlibrary");
        assert_eq!(
            found["providers"],
            serde_json::json!([
                "anilist",
                "mangadex",
                "mangaupdates",
                "comicvine",
                "openlibrary",
                "wikidata"
            ]),
            "its own first"
        );
        assert_eq!(found["candidates"][0]["external_id"], "OL468431W");
        assert!(
            stub.seen()[0].uri.starts_with("/search.json"),
            "Open Library was asked, not AniList"
        );

        for (uri, key) in [
            (candidates(gatsby, "anilist"), "invalid_metadata_provider"),
            (candidates(gatsby, "goodreads"), "invalid_request"),
        ] {
            let (status, _, body) = call(&app, authorized("GET", &uri, &admin, None)).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{uri}");
            assert_eq!(json(&body), serde_json::json!({ "error": key }), "{uri}");
        }
        let refused = call(
            &app,
            authorized(
                "PUT",
                &format!("/api/v1/series/{gatsby}/metadata_source"),
                &admin,
                Some(serde_json::json!({ "external_id": "30002", "provider": "anilist" })),
            ),
        )
        .await;
        assert_eq!(refused.0, StatusCode::BAD_REQUEST);
        assert_eq!(
            json(&refused.2),
            serde_json::json!({ "error": "invalid_metadata_provider" })
        );

        let series = format!("/api/v1/series/{mixed}");
        let (_, _, before) = call(&app, authorized("GET", &series, &admin, None)).await;
        assert_eq!(json(&before)["metadata_provider"], serde_json::Value::Null);
        let (status, _, _) = call(
            &app,
            authorized(
                "PUT",
                &format!("/api/v1/series/{mixed}/metadata_source"),
                &admin,
                Some(serde_json::json!({ "external_id": "OL468431W", "provider": "openlibrary" })),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert_eq!(
            metadata_sources(&temp)[0].1,
            "openlibrary",
            "the match records the provider asked"
        );
        let (_, _, after) = call(&app, authorized("GET", &series, &admin, None)).await;
        assert_eq!(json(&after)["metadata_provider"], "openlibrary");
        assert_eq!(json(&after)["description"], "A novel of the Jazz Age.");
    }

    #[tokio::test]
    async fn a_books_series_is_looked_up_on_open_library_and_takes_its_details_but_no_cover() {
        use axum::response::IntoResponse;

        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let gatsby = series_in_library(&temp, "The Great Gatsby", "books", false);
        let volume = add_book(&temp, gatsby, "The Great Gatsby");
        let stub = ProviderStub::routing(|uri| {
            let body = if uri.starts_with("/works/") {
                OPEN_LIBRARY_WORK
            } else {
                OPEN_LIBRARY_SEARCH
            };
            (StatusCode::OK, body).into_response()
        })
        .await;
        // Open Library's own image host: candidates keep their addresses, and nothing fetches one.
        let app = books_app(BooksState {
            metadata: MetadataProviders::at_with_covers(
                &stub.url,
                "https://covers.openlibrary.org",
                Duration::from_secs(5),
            ),
            ..temp.state(Mailer::Disabled)
        });

        let (status, _, body) = call(
            &app,
            authorized(
                "GET",
                &format!("/api/v1/series/{gatsby}/metadata/candidates"),
                &admin,
                None,
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let found = json(&body);
        assert_eq!(found["provider"], "openlibrary");
        assert_eq!(
            found["candidates"][0],
            serde_json::json!({
                "external_id": "OL468431W",
                "title": "The Great Gatsby",
                "alternative_titles": [],
                "start_year": 1925,
                "end_year": null,
                "description": null,
                "cover_url": "https://covers.openlibrary.org/b/id/10590366-L.jpg",
                "authors": ["F. Scott Fitzgerald"],
                "tags": ["Fiction"],
                "score": null,
                "exact_match": true,
            })
        );

        let (status, _, _) = call(
            &app,
            authorized(
                "PUT",
                &format!("/api/v1/series/{gatsby}/metadata_source"),
                &admin,
                Some(serde_json::json!({ "external_id": "OL468431W" })),
            ),
        )
        .await;

        assert_eq!(status, StatusCode::NO_CONTENT);
        let (description, year, cover, author, tags) = temp
            .db
            .read_now(move |conn| {
                Ok(conn
                    .query_row(
                        "SELECT series.description, series.start_release_year, \
                         series.cover_image, books.author, books.tags \
                         FROM series JOIN books ON books.series = series.id WHERE books.id = ?1",
                        [volume],
                        |row| {
                            Ok((
                                row.get::<_, Option<String>>(0)?,
                                row.get::<_, Option<i64>>(1)?,
                                row.get::<_, Option<String>>(2)?,
                                row.get::<_, String>(3)?,
                                row.get::<_, String>(4)?,
                            ))
                        },
                    )
                    .unwrap())
            })
            .unwrap();
        assert_eq!(description.as_deref(), Some("A novel of the Jazz Age."));
        assert_eq!(year, Some(1925));
        assert_eq!(cover, None, "Open Library's covers are never fetched");
        assert_eq!(author, "F. Scott Fitzgerald");
        assert_eq!(tags, "Fiction,Jazz Age");
        assert_eq!(
            metadata_sources(&temp),
            [(
                gatsby,
                "openlibrary".to_string(),
                "OL468431W".to_string(),
                "admin".to_string()
            )]
        );
        assert_eq!(
            stub.seen().len(),
            3,
            "a search, then a search by key and the work's page"
        );
    }

    #[tokio::test]
    async fn the_library_s_series_list_sends_each_match_s_score() {
        let temp = TempDatabase::open();
        let member = logged_in(&temp, "bob", "member");
        let vinland = series_in_library(&temp, "Vinland Saga", "manga", false);
        let manga = library_holding(&temp, vinland);
        let unscored = series_in_library(&temp, "Monster", "manga", false);
        let unmatched = series_in_library(&temp, "Pluto", "manga", false);
        temp.db
            .setup_new_transaction(move |conn| {
                for series in [unscored, unmatched] {
                    conn.execute(
                        "INSERT INTO library_elements (library_id, series_id) VALUES (?1, ?2)",
                        [manga, series],
                    )
                    .unwrap();
                }
                conn.execute(
                    "INSERT INTO series_metadata_sources \
                     (series_id, provider, external_id, matched_by, matched_at, score) \
                     VALUES (?1, 'anilist', '30642', 'admin', 1, 87), \
                     (?2, 'anilist', '30001', 'auto', 1, NULL)",
                    [vinland, unscored],
                )
                .unwrap();
                Ok(())
            })
            .unwrap();
        let app = books_app(temp.state(Mailer::Disabled));

        let (status, _, body) = call(
            &app,
            authorized(
                "GET",
                &format!("/api/v1/libraries/{manga}/series"),
                &member,
                None,
            ),
        )
        .await;

        assert_eq!(status, StatusCode::OK);
        let scores: Vec<(String, serde_json::Value)> = json(&body)
            .as_array()
            .unwrap()
            .iter()
            .map(|series| {
                (
                    series["name"].as_str().unwrap().to_string(),
                    series["score"].clone(),
                )
            })
            .collect();
        assert_eq!(
            scores,
            [
                ("Monster".to_string(), serde_json::Value::Null),
                ("Pluto".to_string(), serde_json::Value::Null),
                ("Vinland Saga".to_string(), serde_json::json!(87)),
            ]
        );
    }
}
