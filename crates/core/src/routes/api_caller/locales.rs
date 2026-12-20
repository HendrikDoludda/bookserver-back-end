//! The translation catalog's handlers. Its reads take no session: the login screen needs its
//! texts before anyone has signed in. Its changes are the admins'.

use std::sync::Arc;

use axum::{
    body::Body,
    extract::State,
    http::{
        header::{CACHE_CONTROL, CONTENT_TYPE, ETAG, IF_NONE_MATCH},
        HeaderMap, Response, StatusCode,
    },
    response::IntoResponse,
    Json,
};

use crate::{
    data_models::translations_model::{
        EditorText, Locale, LocaleChanges, ManagedLocale, NewLocale, TextChange, TranslationsQuery,
    },
    db::Database,
    error_types::{internal_error_response, AppErrors},
    routes::{translation_editing, translations},
};

use super::extractors::{AdminSession, JsonBody, PathParams, QueryParams};

/// `GET /api/v1/locales`: the languages the server offers, in their order.
pub async fn list_locales(State(db): State<Arc<Database>>) -> Result<Json<Vec<Locale>>, AppErrors> {
    Ok(Json(translations::locales(db).await?))
}

/// `GET /api/v1/locales/{code}/translations`: the language's texts for the apps, with an ETag;
/// an `If-None-Match` naming it answers 304 without them.
pub async fn get_translations(
    State(db): State<Arc<Database>>,
    PathParams(code): PathParams<String>,
    QueryParams(query): QueryParams<TranslationsQuery>,
    headers: HeaderMap,
) -> Result<Response<Body>, AppErrors> {
    let translations = translations::translations(db, code, query.sections).await?;
    let body = match serde_json::to_vec(&translations) {
        Ok(body) => body,
        Err(err) => {
            tracing::error!("serializing a translation catalog failed: {err}");
            return Ok(internal_error_response());
        }
    };
    Ok(revalidated_json(&headers, body))
}

/// `GET /api/v1/locales/managed`: every language, offered or not, in its order, with how much of
/// the English source it has a text of its own for.
pub async fn list_managed_locales(
    _admin: AdminSession,
    State(db): State<Arc<Database>>,
) -> Result<Json<Vec<ManagedLocale>>, AppErrors> {
    Ok(Json(translation_editing::managed_locales(db).await?))
}

/// `POST /api/v1/locales` with `{"code", "display_name", "icon"?}`: answers 201 with the new
/// language, last in the order and not offered yet.
pub async fn add_locale(
    _admin: AdminSession,
    State(db): State<Arc<Database>>,
    JsonBody(new): JsonBody<NewLocale>,
) -> Result<(StatusCode, Json<ManagedLocale>), AppErrors> {
    let locale = translation_editing::add_locale(db, new).await?;
    Ok((StatusCode::CREATED, Json(locale)))
}

/// `PATCH /api/v1/locales/{code}` with `{"display_name"?, "icon"?, "enabled"?, "is_default"?,
/// "sort_order"?}`: answers the changed language.
pub async fn update_locale(
    _admin: AdminSession,
    State(db): State<Arc<Database>>,
    PathParams(code): PathParams<String>,
    JsonBody(changes): JsonBody<LocaleChanges>,
) -> Result<Json<ManagedLocale>, AppErrors> {
    Ok(Json(
        translation_editing::change_locale(db, code, changes).await?,
    ))
}

/// `GET /api/v1/locales/{code}/texts`: every key, frontend and email alike, with its English
/// text, its hint and the language's own text.
pub async fn list_locale_texts(
    _admin: AdminSession,
    State(db): State<Arc<Database>>,
    PathParams(code): PathParams<String>,
) -> Result<Json<Vec<EditorText>>, AppErrors> {
    Ok(Json(translation_editing::texts(db, code).await?))
}

/// `PUT /api/v1/locales/{code}/texts/{namespace}/{name}` with `{"text"}`: answers the key as the
/// editor lists it.
pub async fn save_locale_text(
    _admin: AdminSession,
    State(db): State<Arc<Database>>,
    PathParams((code, namespace, name)): PathParams<(String, String, String)>,
    JsonBody(change): JsonBody<TextChange>,
) -> Result<Json<EditorText>, AppErrors> {
    let text = translation_editing::save_text(db, code, namespace, name, change.text).await?;
    Ok(Json(text))
}

/// `DELETE /api/v1/locales/{code}/texts/{namespace}/{name}`: answers the key as the editor lists
/// it now — in a shipped language with its shipped text back.
pub async fn delete_locale_text(
    _admin: AdminSession,
    State(db): State<Arc<Database>>,
    PathParams((code, namespace, name)): PathParams<(String, String, String)>,
) -> Result<Json<EditorText>, AppErrors> {
    let text = translation_editing::delete_text(db, code, namespace, name).await?;
    Ok(Json(text))
}

/// A JSON answer with its ETag, the BLAKE3 hash of `body`; or 304 without the body when the
/// request's `If-None-Match` names that ETag. `no-cache`: a client may keep the answer, but asks
/// again before it uses it.
fn revalidated_json(request: &HeaderMap, body: Vec<u8>) -> Response<Body> {
    let etag = format!("\"{}\"", blake3::hash(&body).to_hex());
    let cache_headers = [
        (ETAG, etag.clone()),
        (CACHE_CONTROL, "no-cache".to_string()),
    ];
    if none_match_names(request, &etag) {
        (StatusCode::NOT_MODIFIED, cache_headers).into_response()
    } else {
        (cache_headers, [(CONTENT_TYPE, "application/json")], body).into_response()
    }
}

/// Whether the request's `If-None-Match` names `etag`: `*`, or one of its tags, strong or weak
/// (`W/"…"`) — RFC 9110 compares this header's tags by their quoted value alone.
fn none_match_names(request: &HeaderMap, etag: &str) -> bool {
    request
        .get_all(IF_NONE_MATCH)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .map(str::trim)
        .any(|tag| tag == "*" || tag.strip_prefix("W/").unwrap_or(tag) == etag)
}

#[cfg(test)]
mod tests {
    use axum::{
        body::{to_bytes, Body},
        http::{Request, StatusCode},
    };
    use tower::ServiceExt;

    use axum::{http::HeaderMap, Router};

    use crate::{
        routes::email_helper::Mailer,
        test_support::{authorized, call, insert_texts, json, TempDatabase},
    };

    use crate::routes::api_routes::core_app;
    use crate::test_support::{bare, core_answer, logged_in, post_json, sign_up_body};

    use axum::http::HeaderValue;

    use super::*;

    fn names(values: &[&str], etag: &str) -> bool {
        let mut headers = HeaderMap::new();
        for value in values {
            headers.append(IF_NONE_MATCH, HeaderValue::from_str(value).unwrap());
        }
        none_match_names(&headers, etag)
    }

    #[test]
    fn if_none_match_names_the_etag_as_itself_weak_in_a_list_or_as_a_star() {
        let etag = "\"abc\"";
        for values in [
            vec!["\"abc\""],
            vec!["W/\"abc\""],
            vec!["\"other\", \"abc\""],
            vec!["\"other\",W/\"abc\""],
            vec!["\"other\"", "\"abc\""],
            vec!["*"],
        ] {
            assert!(names(&values, etag), "{values:?}");
        }
        for values in [
            vec![],
            vec!["\"other\""],
            vec!["abc"],
            vec!["\"ABC\""],
            vec!["\"abc"],
            vec![""],
        ] {
            assert!(!names(&values, etag), "{values:?}");
        }
    }

    #[test]
    fn the_etag_is_the_quoted_hash_of_the_body_and_follows_it() {
        let etag = |body: &[u8]| {
            revalidated_json(&HeaderMap::new(), body.to_vec()).headers()[ETAG]
                .to_str()
                .unwrap()
                .to_string()
        };
        assert_eq!(etag(b"{}"), format!("\"{}\"", blake3::hash(b"{}").to_hex()));
        assert_eq!(etag(b"{}"), etag(b"{}"));
        assert_ne!(etag(b"{}"), etag(br#"{"a":{}}"#));
    }

    /// `call` for an answer longer than its 4 KB, such as a whole language's texts.
    async fn call_long(app: &Router, request: Request<Body>) -> (StatusCode, Vec<u8>) {
        let response = app.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        (status, body.to_vec())
    }

    #[tokio::test]
    async fn a_sign_up_over_http_stores_its_language_and_refuses_one_not_offered() {
        let temp = TempDatabase::open();
        let app = core_app(temp.core_state(Mailer::Disabled));
        let mut body = sign_up_body("alice", "alice@example.com");

        body["locale"] = serde_json::json!("fr");
        let (status, _, answer) =
            call(&app, post_json("/api/v1/auth/register", body.clone())).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(
            json(&answer),
            serde_json::json!({ "error": "invalid_locale" })
        );

        body["locale"] = serde_json::json!("de");
        let (status, _, answer) = call(&app, post_json("/api/v1/auth/register", body)).await;
        assert_eq!(status, StatusCode::OK);
        let token = json(&answer)["session_token"].as_str().unwrap().to_string();
        let (status, _, settings) = call(
            &app,
            authorized("GET", "/api/v1/account/settings", &token, None),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json(&settings), serde_json::json!({ "locale": "de" }));
    }

    #[tokio::test]
    async fn the_catalog_needs_no_session_and_ignores_a_dead_one() {
        let temp = TempDatabase::open();
        temp.db
            .setup_new_transaction(|conn| {
                insert_texts(
                    conn,
                    "frontend",
                    "test",
                    "title",
                    &[("en", "Title"), ("de", "Titel")],
                );
                Ok(())
            })
            .unwrap();
        let app = core_app(temp.core_state(Mailer::Disabled));

        for token in [None, Some("not-a-session")] {
            let request = |uri: &str| match token {
                Some(token) => authorized("GET", uri, token, None),
                None => bare("GET", uri),
            };

            let (status, _, body) = call(&app, request("/api/v1/locales")).await;
            assert_eq!(status, StatusCode::OK, "{token:?}");
            assert_eq!(
                json(&body),
                serde_json::json!([
                    {"code": "en", "display_name": "English", "icon": null, "is_default": true},
                    {"code": "de", "display_name": "Deutsch", "icon": null, "is_default": false},
                ])
            );

            let uri = "/api/v1/locales/de/translations?sections=test";
            let (status, _, body) = call(&app, request(uri)).await;
            assert_eq!(status, StatusCode::OK, "{token:?}");
            assert_eq!(
                json(&body),
                serde_json::json!({ "test": { "title": "Titel" } })
            );
        }
    }

    #[tokio::test]
    async fn a_language_the_server_doesnt_offer_answers_404_json() {
        let temp = TempDatabase::open();
        temp.db
            .setup_new_transaction(|conn| {
                conn.execute("UPDATE locales SET enabled = FALSE WHERE code = 'de'", [])
                    .unwrap();
                Ok(())
            })
            .unwrap();
        let app = core_app(temp.core_state(Mailer::Disabled));

        for uri in [
            "/api/v1/locales/fr/translations",
            "/api/v1/locales/de/translations",
        ] {
            let (status, _, body) = call(&app, bare("GET", uri)).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{uri}");
            assert_eq!(
                json(&body),
                serde_json::json!({ "error": "not_found" }),
                "{uri}"
            );
        }
    }

    #[tokio::test]
    async fn a_catalog_query_the_server_cant_read_answers_400_json() {
        let (status, body) = core_answer(bare(
            "GET",
            "/api/v1/locales/en/translations?sections=errors&sections=email",
        ))
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(body, serde_json::json!({ "error": "invalid_request" }));
    }

    fn catalog_request(uri: &str, if_none_match: Option<&str>) -> Request<Body> {
        let mut request = Request::get(uri);
        if let Some(tags) = if_none_match {
            request = request.header("if-none-match", tags);
        }
        request.body(Body::empty()).unwrap()
    }

    async fn etag_of_answer(app: &Router, uri: &str) -> String {
        let (status, headers, _) = call(app, catalog_request(uri, None)).await;
        assert_eq!(status, StatusCode::OK, "{uri}");
        headers["etag"].to_str().unwrap().to_string()
    }

    /// Several keys in two namespaces, so a map that iterated in a random order would show up as
    /// a changing ETag; `test.untranslated` has no German text.
    fn add_catalog_fixture(temp: &TempDatabase) {
        temp.db
            .setup_new_transaction(|conn| {
                for name in ["title", "subtitle", "body", "footer"] {
                    let german = format!("{name} auf Deutsch");
                    insert_texts(
                        conn,
                        "frontend",
                        "test",
                        name,
                        &[("en", name), ("de", german.as_str())],
                    );
                }
                insert_texts(
                    conn,
                    "frontend",
                    "test",
                    "untranslated",
                    &[("en", "Only English")],
                );
                insert_texts(conn, "frontend", "other", "a", &[("en", "A")]);
                Ok(())
            })
            .unwrap();
    }

    #[tokio::test]
    async fn the_catalog_answers_304_to_an_app_that_has_its_etag() {
        let temp = TempDatabase::open();
        add_catalog_fixture(&temp);
        let app = core_app(temp.core_state(Mailer::Disabled));
        let uri = "/api/v1/locales/de/translations?sections=test,other";

        let (status, headers, body) = call(&app, catalog_request(uri, None)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(headers["content-type"], "application/json");
        assert_eq!(headers["cache-control"], "no-cache");
        assert_eq!(json(&body)["test"]["title"], "title auf Deutsch");
        let etag = headers["etag"].to_str().unwrap().to_string();
        assert_eq!(
            etag_of_answer(&app, uri).await,
            etag,
            "the same texts give the same ETag"
        );

        let weak = format!("W/{etag}");
        let listed = format!("\"stale\", {etag}");
        for tags in [etag.as_str(), weak.as_str(), listed.as_str(), "*"] {
            let (status, headers, body) = call(&app, catalog_request(uri, Some(tags))).await;
            assert_eq!(status, StatusCode::NOT_MODIFIED, "{tags}");
            assert_eq!(headers["etag"], etag.as_str(), "{tags}");
            assert_eq!(headers["cache-control"], "no-cache", "{tags}");
            assert!(body.is_empty(), "{tags}");
        }

        let (status, _, body) = call(&app, catalog_request(uri, Some("\"stale\""))).await;
        assert_eq!(status, StatusCode::OK, "another tag gets the texts");
        assert_eq!(json(&body)["other"]["a"], "A");
    }

    #[tokio::test]
    async fn the_etag_changes_exactly_when_the_answer_does() {
        let temp = TempDatabase::open();
        add_catalog_fixture(&temp);
        let app = core_app(temp.core_state(Mailer::Disabled));
        let change = |sql: &str| {
            temp.db
                .setup_new_transaction(|conn| {
                    conn.execute(sql, []).unwrap();
                    Ok(())
                })
                .unwrap();
        };
        let german = "/api/v1/locales/de/translations?sections=test";

        let first = etag_of_answer(&app, german).await;
        change("UPDATE translations SET value = 'Changed' WHERE value = 'Only English'");
        let after_english_edit = etag_of_answer(&app, german).await;
        assert_ne!(
            after_english_edit, first,
            "German shows this English text as its fallback"
        );

        change("UPDATE translations SET value = 'Neu' WHERE value = 'title auf Deutsch'");
        assert_ne!(etag_of_answer(&app, german).await, after_english_edit);
        change("UPDATE translations SET value = 'title auf Deutsch' WHERE value = 'Neu'");
        assert_eq!(
            etag_of_answer(&app, german).await,
            after_english_edit,
            "the same texts again give the same ETag again"
        );

        let both = "/api/v1/locales/de/translations?sections=test,other";
        assert_ne!(
            etag_of_answer(&app, both).await,
            etag_of_answer(&app, german).await,
            "another selection is another answer"
        );
    }

    #[tokio::test]
    async fn only_an_admin_manages_languages_and_their_texts() {
        let temp = TempDatabase::open();
        let member = logged_in(&temp, "bob", "member");
        let app = core_app(temp.core_state(Mailer::Disabled));
        let text = serde_json::json!({ "text": "Verfasser" });

        for (method, uri, body) in [
            (
                "POST",
                "/api/v1/locales",
                Some(serde_json::json!({ "code": "pl", "display_name": "Polski" })),
            ),
            ("GET", "/api/v1/locales/managed", None),
            (
                "PATCH",
                "/api/v1/locales/de",
                Some(serde_json::json!({ "enabled": false })),
            ),
            ("GET", "/api/v1/locales/de/texts", None),
            ("PUT", "/api/v1/locales/de/texts/browse/author", Some(text)),
            ("DELETE", "/api/v1/locales/de/texts/browse/author", None),
        ] {
            let (status, _, answer) = call(&app, authorized(method, uri, &member, body)).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{method} {uri}");
            assert_eq!(json(&answer), serde_json::json!({ "error": "forbidden" }));
        }
        let (_, _, answer) = call(&app, bare("GET", "/api/v1/locales")).await;
        let codes: Vec<String> = json(&answer)
            .as_array()
            .unwrap()
            .iter()
            .map(|locale| locale["code"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(
            codes,
            ["en", "de"],
            "no language added, German still offered"
        );
        let (_, answer) = call_long(&app, bare("GET", "/api/v1/locales/de/translations")).await;
        assert_eq!(json(&answer)["browse"]["author"], "Autor");
    }

    #[tokio::test]
    async fn an_admin_adds_a_language_translates_it_and_offers_it() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let app = core_app(temp.core_state(Mailer::Disabled));
        let send = |method: &'static str, uri: &'static str, body: Option<serde_json::Value>| {
            call(&app, authorized(method, uri, &admin, body))
        };

        let (status, _, answer) = send(
            "POST",
            "/api/v1/locales",
            Some(serde_json::json!({ "code": "pl", "display_name": "Polski", "icon": "🇵🇱" })),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let total = json(&answer)["total"].clone();
        assert!(total.as_i64().unwrap() > 100, "{total}");
        assert_eq!(
            json(&answer),
            serde_json::json!({
                "code": "pl",
                "display_name": "Polski",
                "icon": "🇵🇱",
                "is_default": false,
                "enabled": false,
                "sort_order": 3,
                "translated": 0,
                "total": total,
            })
        );
        let (status, _, answer) = send(
            "POST",
            "/api/v1/locales",
            Some(serde_json::json!({ "code": "pl", "display_name": "Polski" })),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(
            json(&answer),
            serde_json::json!({ "error": "language_taken" })
        );

        let (status, _, answer) = send(
            "PUT",
            "/api/v1/locales/pl/texts/browse/book_count.few",
            Some(serde_json::json!({ "text": "{count} książki" })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            json(&answer),
            serde_json::json!({
                "namespace": "browse",
                "name": "book_count.few",
                "english": null,
                "hint": null,
                "text": "{count} książki",
            })
        );
        let (status, _, answer) = send(
            "PUT",
            "/api/v1/locales/pl/texts/browse/author",
            Some(serde_json::json!({ "text": "Autor" })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json(&answer)["text"], "Autor");

        let (status, _, answer) = send(
            "PATCH",
            "/api/v1/locales/pl",
            Some(serde_json::json!({ "enabled": true, "icon": null })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json(&answer)["enabled"], true);
        assert_eq!(json(&answer)["icon"], serde_json::Value::Null);
        assert_eq!(json(&answer)["display_name"], "Polski");
        assert_eq!(
            json(&answer)["translated"],
            1,
            "the author; few has no English"
        );

        let (_, _, answer) = call(&app, bare("GET", "/api/v1/locales")).await;
        assert_eq!(json(&answer)[2]["code"], "pl");
        let (_, answer) = call_long(&app, bare("GET", "/api/v1/locales/pl/translations")).await;
        assert_eq!(json(&answer)["browse"]["book_count.few"], "{count} książki");
        assert_eq!(json(&answer)["browse"]["author"], "Autor");
        assert_eq!(json(&answer)["browse"]["book_count.other"], "{count} books");

        let (status, _, answer) = send("GET", "/api/v1/locales/managed", None).await;
        assert_eq!(status, StatusCode::OK);
        let codes: Vec<String> = json(&answer)
            .as_array()
            .unwrap()
            .iter()
            .map(|locale| locale["code"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(codes, ["en", "de", "pl"]);

        let (status, answer) = call_long(
            &app,
            authorized("GET", "/api/v1/locales/pl/texts", &admin, None),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let few = json(&answer)
            .as_array()
            .unwrap()
            .iter()
            .find(|text| text["name"] == "book_count.few")
            .cloned()
            .unwrap();
        assert_eq!(few["text"], "{count} książki");

        let (status, _, answer) = send(
            "DELETE",
            "/api/v1/locales/pl/texts/browse/book_count.few",
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json(&answer)["text"], serde_json::Value::Null);
        let (status, _, answer) =
            send("DELETE", "/api/v1/locales/de/texts/browse/author", None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json(&answer)["text"], "Autor", "German's shipped text");
    }

    #[tokio::test]
    async fn the_editor_s_refusals_answer_their_own_status_and_key() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let app = core_app(temp.core_state(Mailer::Disabled));
        let text = |text: &str| Some(serde_json::json!({ "text": text }));

        for (method, uri, body, status, key) in [
            (
                "POST",
                "/api/v1/locales",
                Some(serde_json::json!({ "code": "Polish", "display_name": "Polski" })),
                StatusCode::BAD_REQUEST,
                "invalid_language_code",
            ),
            (
                "POST",
                "/api/v1/locales",
                Some(serde_json::json!({ "code": "pl", "display_name": " " })),
                StatusCode::BAD_REQUEST,
                "invalid_name",
            ),
            (
                "POST",
                "/api/v1/locales",
                Some(serde_json::json!({ "code": "pl", "display_name": "Polski", "icon": "" })),
                StatusCode::BAD_REQUEST,
                "invalid_icon",
            ),
            (
                "PATCH",
                "/api/v1/locales/en",
                Some(serde_json::json!({ "enabled": false })),
                StatusCode::CONFLICT,
                "default_language_disabled",
            ),
            (
                "PATCH",
                "/api/v1/locales/de",
                Some(serde_json::json!({ "is_default": false })),
                StatusCode::BAD_REQUEST,
                "invalid_request",
            ),
            (
                "PATCH",
                "/api/v1/locales/de",
                Some(serde_json::json!({ "icon": 5 })),
                StatusCode::BAD_REQUEST,
                "invalid_request",
            ),
            (
                "PATCH",
                "/api/v1/locales/pl",
                Some(serde_json::json!({ "enabled": true })),
                StatusCode::NOT_FOUND,
                "not_found",
            ),
            (
                "GET",
                "/api/v1/locales/pl/texts",
                None,
                StatusCode::NOT_FOUND,
                "not_found",
            ),
            (
                "PUT",
                "/api/v1/locales/en/texts/browse/author",
                text("Writer"),
                StatusCode::CONFLICT,
                "source_language_read_only",
            ),
            (
                "PUT",
                "/api/v1/locales/de/texts/browse/book_count.one",
                text("ein Buch"),
                StatusCode::BAD_REQUEST,
                "placeholder_mismatch",
            ),
            (
                "PUT",
                "/api/v1/locales/de/texts/browse/nope",
                text("Nein"),
                StatusCode::NOT_FOUND,
                "not_found",
            ),
            (
                "DELETE",
                "/api/v1/locales/de/texts/browse/nope",
                None,
                StatusCode::NOT_FOUND,
                "not_found",
            ),
            (
                "PUT",
                "/api/v1/locales/de/texts/browse/author",
                text(" "),
                StatusCode::BAD_REQUEST,
                "invalid_request",
            ),
            (
                "PUT",
                "/api/v1/locales/de/texts/browse",
                text("Autor"),
                StatusCode::NOT_FOUND,
                "not_found",
            ),
        ] {
            let (answered, _, answer) = call(&app, authorized(method, uri, &admin, body)).await;
            assert_eq!(answered, status, "{method} {uri}");
            assert_eq!(
                json(&answer),
                serde_json::json!({ "error": key }),
                "{method} {uri}"
            );
        }
    }
}
