use std::sync::Arc;

use axum::{extract::State, http::StatusCode, Json};
use serde_json::{Map, Value};

use crate::{
    data_models::library_model::{LibraryAnswer, NewLibrary},
    db::Database,
    error_types::AppErrors,
    modules::{ModuleSwitches, Modules},
    routes::libraries,
};

use super::extractors::{AdminSession, AuthSession, JsonBody, PathParams};

/// `GET /api/v1/libraries`: every library, each with its module's part as the caller sees it.
pub async fn get_libraries(
    session: AuthSession,
    State(db): State<Arc<Database>>,
    State(modules): State<Modules>,
    State(switches): State<ModuleSwitches>,
) -> Result<Json<Vec<LibraryAnswer>>, AppErrors> {
    Ok(Json(
        libraries::list_libraries(db, modules, switches, session.0.user_id).await?,
    ))
}

/// `POST /api/v1/libraries` with `{"name", "library_type", "description"?}`: answers 201 and the
/// new library as `GET /libraries` lists it.
pub async fn add_library(
    admin: AdminSession,
    State(db): State<Arc<Database>>,
    State(modules): State<Modules>,
    State(switches): State<ModuleSwitches>,
    JsonBody(new): JsonBody<NewLibrary>,
) -> Result<(StatusCode, Json<LibraryAnswer>), AppErrors> {
    let library = libraries::create_library(db, modules, switches, admin.0.user_id, new).await?;
    Ok((StatusCode::CREATED, Json(library)))
}

/// `PATCH /api/v1/libraries/{id}` with `{"name"?, "library_type"?, "description"?,
/// "is_sensitive"?}` and its module's fields: answers the changed library as `GET /libraries`
/// lists it.
pub async fn update_library(
    admin: AdminSession,
    State(db): State<Arc<Database>>,
    State(modules): State<Modules>,
    State(switches): State<ModuleSwitches>,
    PathParams(id): PathParams<i64>,
    JsonBody(body): JsonBody<Map<String, Value>>,
) -> Result<Json<LibraryAnswer>, AppErrors> {
    Ok(Json(
        libraries::change_library(db, modules, switches, admin.0.user_id, id, body).await?,
    ))
}

/// `DELETE /api/v1/libraries/{id}`: 404 when no library has it; 409 `library_has_directories`
/// while a directory names it and its folders would go to another module.
pub async fn delete_library(
    _admin: AdminSession,
    State(db): State<Arc<Database>>,
    State(modules): State<Modules>,
    PathParams(id): PathParams<i64>,
) -> Result<StatusCode, AppErrors> {
    libraries::delete_library(db, modules, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use axum::{http::StatusCode, Router};

    use crate::{
        app_state::CoreState,
        db::Database,
        models::{LibraryMetadata, LibraryType},
        modules::{ModuleId, Modules},
        routes::{
            api_routes::{app, core_app},
            email_helper::Mailer,
        },
        test_support::{authorized, call, json, logged_in, reader, TempDatabase},
    };

    const LIBRARIES: &str = "/api/v1/libraries";

    /// The core's routes, books, comics and manga read by a module that adds nothing and serves no
    /// routes.
    fn app_reading(temp: &TempDatabase) -> Router {
        let modules = Modules::new(vec![reader(
            ModuleId::Books,
            &[LibraryType::Books, LibraryType::Comics, LibraryType::Manga],
        )])
        .unwrap();
        app(CoreState {
            modules,
            ..temp.core_state(Mailer::Disabled)
        })
    }

    fn stored(db: &Database) -> Vec<LibraryMetadata> {
        db.get_all_entries::<LibraryMetadata>()
            .unwrap()
            .into_iter()
            .map(|library| library.data)
            .collect()
    }

    #[tokio::test]
    async fn a_library_of_a_module_that_adds_nothing_is_answered_with_the_cores_fields_only() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let app = app_reading(&temp);

        let body = serde_json::json!({
            "name": " Manga ",
            "library_type": "manga",
            "description": "Picked by hand",
        });
        let (status, _, created) =
            call(&app, authorized("POST", LIBRARIES, &admin, Some(body))).await;
        assert_eq!(status, StatusCode::CREATED);
        let library = json(&created)["id"].as_i64().unwrap();
        let answer = serde_json::json!({
            "id": library,
            "name": "Manga",
            "library_type": "manga",
            "description": "Picked by hand",
            "is_sensitive": false,
        });
        assert_eq!(json(&created), answer);
        let (status, _, listed) = call(&app, authorized("GET", LIBRARIES, &admin, None)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json(&listed), serde_json::json!([answer]));

        let uri = format!("{LIBRARIES}/{library}");
        let body = serde_json::json!({ "is_sensitive": true, "description": null });
        let (status, _, changed) = call(&app, authorized("PATCH", &uri, &admin, Some(body))).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            json(&changed),
            serde_json::json!({
                "id": library,
                "name": "Manga",
                "library_type": "manga",
                "description": null,
                "is_sensitive": true,
            })
        );

        let body = serde_json::json!({ "adult_metadata": true });
        let (status, _, refused) = call(&app, authorized("PATCH", &uri, &admin, Some(body))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "no module takes the field");
        assert_eq!(
            json(&refused),
            serde_json::json!({ "error": "invalid_request" })
        );

        let (status, _, body) = call(&app, authorized("DELETE", &uri, &admin, None)).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert!(body.is_empty());
        let (_, _, listed) = call(&app, authorized("GET", LIBRARIES, &admin, None)).await;
        assert_eq!(json(&listed), serde_json::json!([]));
    }

    #[tokio::test]
    async fn a_library_with_an_unknown_type_a_blank_name_or_no_change_is_refused() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let app = app_reading(&temp);
        let create = |body: serde_json::Value| authorized("POST", LIBRARIES, &admin, Some(body));

        let (status, _, body) = call(
            &app,
            create(serde_json::json!({ "name": "Novels", "library_type": "novels" })),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(
            json(&body),
            serde_json::json!({ "error": "invalid_request" })
        );

        let (status, _, body) = call(
            &app,
            create(serde_json::json!({ "name": "  ", "library_type": "books" })),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(json(&body), serde_json::json!({ "error": "invalid_name" }));

        let (_, _, created) = call(
            &app,
            create(serde_json::json!({ "name": "Manga", "library_type": "comics" })),
        )
        .await;
        let library = json(&created)["id"].as_i64().unwrap();
        let uri = format!("{LIBRARIES}/{library}");
        for nothing in [serde_json::json!({}), serde_json::json!([])] {
            let (status, _, body) = call(
                &app,
                authorized("PATCH", &uri, &admin, Some(nothing.clone())),
            )
            .await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{nothing}");
            assert_eq!(
                json(&body),
                serde_json::json!({ "error": "invalid_request" })
            );
        }

        let unknown = format!("{LIBRARIES}/{}", library + 1);
        let body = serde_json::json!({ "name": "Comics" });
        let (status, _, answer) =
            call(&app, authorized("PATCH", &unknown, &admin, Some(body))).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(json(&answer), serde_json::json!({ "error": "not_found" }));
        assert_eq!(stored(&temp.db)[0].name, "Manga");
    }

    #[tokio::test]
    async fn only_an_admin_creates_changes_or_deletes_a_library() {
        let temp = TempDatabase::open();
        let member = logged_in(&temp, "bob", "member");
        let library = temp
            .db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "INSERT INTO library (library_name, library_type) VALUES ('manga', 'comics')",
                    [],
                )
                .unwrap();
                Ok(conn.last_insert_rowid())
            })
            .unwrap();
        let app = core_app(temp.core_state(Mailer::Disabled));
        let uri = format!("{LIBRARIES}/{library}");

        for (method, uri, body) in [
            (
                "POST",
                LIBRARIES,
                Some(serde_json::json!({ "name": "Mine", "library_type": "books" })),
            ),
            (
                "PATCH",
                uri.as_str(),
                Some(serde_json::json!({ "name": "Mine" })),
            ),
            (
                "PATCH",
                uri.as_str(),
                Some(serde_json::json!({ "is_sensitive": true })),
            ),
            ("DELETE", uri.as_str(), None),
        ] {
            let (status, _, answer) = call(&app, authorized(method, uri, &member, body)).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{method} {uri}");
            assert_eq!(json(&answer), serde_json::json!({ "error": "forbidden" }));
        }

        let (status, _, listed) = call(&app, authorized("GET", LIBRARIES, &member, None)).await;
        assert_eq!(status, StatusCode::OK, "a member lists them");
        assert_eq!(json(&listed)[0]["name"], "manga");
        let stored = stored(&temp.db);
        assert_eq!(stored.len(), 1, "a member creates and deletes nothing");
        assert_eq!(stored[0].name, "manga", "a member renames nothing");
        assert!(!stored[0].is_sensitive, "a member marks nothing sensitive");
    }

    #[tokio::test]
    async fn a_library_description_past_10_000_characters_answers_400() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let app = app_reading(&temp);
        let body = serde_json::json!({ "name": "Manga", "library_type": "manga" });
        let (status, _, created) =
            call(&app, authorized("POST", LIBRARIES, &admin, Some(body))).await;
        assert_eq!(status, StatusCode::CREATED);
        let library = json(&created)["id"].as_i64().unwrap();
        let too_long = "x".repeat(10_001);

        for (method, uri, body) in [
            (
                "POST",
                LIBRARIES.to_string(),
                serde_json::json!({ "name": "Comics", "library_type": "comics", "description": too_long }),
            ),
            (
                "PATCH",
                format!("{LIBRARIES}/{library}"),
                serde_json::json!({ "description": too_long }),
            ),
        ] {
            let (status, _, answer) =
                call(&app, authorized(method, &uri, &admin, Some(body))).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{method} {uri}");
            assert_eq!(
                json(&answer),
                serde_json::json!({ "error": "invalid_description" }),
                "{method} {uri}"
            );
        }
        assert_eq!(
            stored(&temp.db).len(),
            1,
            "a refused library is not created"
        );
    }

    #[tokio::test]
    async fn deleting_a_library_no_one_has_answers_404_json() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let app = core_app(temp.core_state(Mailer::Disabled));

        let uri = format!("{LIBRARIES}/999");
        let (status, _, body) = call(&app, authorized("DELETE", &uri, &admin, None)).await;

        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(json(&body), serde_json::json!({ "error": "not_found" }));
    }

    #[tokio::test]
    async fn a_type_no_module_reads_and_a_library_whose_folders_would_change_hands_answer_409() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let app = app_reading(&temp);
        let music = temp
            .db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "INSERT INTO library (library_name, library_type) VALUES ('Albums', 'music')",
                    [],
                )
                .unwrap();
                let library = conn.last_insert_rowid();
                conn.execute(
                    "INSERT INTO directories (path, library_id) VALUES ('/media/music', ?1)",
                    [library],
                )
                .unwrap();
                Ok(library)
            })
            .unwrap();
        let uri = format!("{LIBRARIES}/{music}");

        for (method, uri, body, key) in [
            (
                "POST",
                LIBRARIES,
                Some(serde_json::json!({ "name": "Albums", "library_type": "music" })),
                "module_off",
            ),
            (
                "PATCH",
                uri.as_str(),
                Some(serde_json::json!({ "library_type": "books" })),
                "library_has_directories",
            ),
            ("DELETE", uri.as_str(), None, "library_has_directories"),
        ] {
            let (status, _, answer) = call(&app, authorized(method, uri, &admin, body)).await;
            assert_eq!(status, StatusCode::CONFLICT, "{method} {uri}");
            assert_eq!(
                json(&answer),
                serde_json::json!({ "error": key }),
                "{method} {uri}"
            );
        }
        let stored = stored(&temp.db);
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].library_type, LibraryType::Music);
    }
}
