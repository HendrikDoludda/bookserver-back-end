use axum::{extract::State, Json};

use crate::{
    app_state::CoreState,
    data_models::module_model::{ModuleAnswer, ModuleSwitch},
    error_types::AppErrors,
    modules::{ModuleSwitches, Modules},
    routes::module_switches,
};

use super::extractors::{AdminSession, AuthSession, JsonBody, PathParams};

/// `GET /api/v1/modules`: each module compiled into the server, in the order it runs, and whether
/// it is on.
pub async fn list_modules(
    _session: AuthSession,
    State(modules): State<Modules>,
    State(switches): State<ModuleSwitches>,
) -> Json<Vec<ModuleAnswer>> {
    Json(module_switches::all_modules(&modules, &switches))
}

/// `PATCH /api/v1/modules/{name}` with `{"enabled"}`: answers the module as `GET /modules` lists
/// it; 404 `not_found` for one not compiled in. Switched off, its routes answer 404, its folders
/// are neither scanned nor watched and its libraries are left out of `GET /libraries`; switched on,
/// its folders are watched and scanned again. Its rows stay either way.
pub async fn switch_module(
    _admin: AdminSession,
    State(core): State<CoreState>,
    PathParams(name): PathParams<String>,
    JsonBody(change): JsonBody<ModuleSwitch>,
) -> Result<Json<ModuleAnswer>, AppErrors> {
    Ok(Json(
        module_switches::switch(&core, &name, change.enabled).await?,
    ))
}

#[cfg(test)]
mod tests {
    use axum::{http::StatusCode, Router};

    use crate::{
        app_state::CoreState,
        models::LibraryType,
        modules::{ModuleId, ModuleSwitches, Modules},
        routes::{api_routes::app, email_helper::Mailer},
        test_support::{authorized, call, json, logged_in, reader, TempDatabase},
    };

    /// The core's routes, books and video registered as modules that do nothing else.
    fn app_with_modules(temp: &TempDatabase) -> Router {
        let modules = Modules::new(vec![
            reader(ModuleId::Books, &[LibraryType::Books]),
            reader(ModuleId::Video, &[]),
        ])
        .unwrap();
        let switches = ModuleSwitches::load(&temp.db, &modules).unwrap();
        app(CoreState {
            modules,
            switches,
            ..temp.core_state(Mailer::Disabled)
        })
    }

    #[tokio::test]
    async fn any_session_lists_the_modules_and_an_admin_switches_one() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let member = logged_in(&temp, "bob", "member");
        let app = app_with_modules(&temp);

        let (status, _, listed) =
            call(&app, authorized("GET", "/api/v1/modules", &member, None)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            json(&listed),
            serde_json::json!([
                { "name": "books", "enabled": true },
                { "name": "video", "enabled": true },
            ])
        );

        let off = serde_json::json!({ "enabled": false });
        let (status, _, answer) = call(
            &app,
            authorized("PATCH", "/api/v1/modules/video", &admin, Some(off)),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            json(&answer),
            serde_json::json!({ "name": "video", "enabled": false })
        );
        let (_, _, listed) = call(&app, authorized("GET", "/api/v1/modules", &member, None)).await;
        assert_eq!(
            json(&listed),
            serde_json::json!([
                { "name": "books", "enabled": true },
                { "name": "video", "enabled": false },
            ])
        );
    }

    #[tokio::test]
    async fn a_switch_by_a_member_of_a_module_not_compiled_in_or_without_a_state_is_refused() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let member = logged_in(&temp, "bob", "member");
        let app = app_with_modules(&temp);
        let off = || Some(serde_json::json!({ "enabled": false }));

        for (token, uri, body, expected, key) in [
            (
                &member,
                "/api/v1/modules/video",
                off(),
                StatusCode::FORBIDDEN,
                "forbidden",
            ),
            (
                &admin,
                "/api/v1/modules/music",
                off(),
                StatusCode::NOT_FOUND,
                "not_found",
            ),
            (
                &admin,
                "/api/v1/modules/video",
                Some(serde_json::json!({})),
                StatusCode::BAD_REQUEST,
                "invalid_request",
            ),
            (
                &admin,
                "/api/v1/modules/video",
                Some(serde_json::json!({ "enabled": "no" })),
                StatusCode::BAD_REQUEST,
                "invalid_request",
            ),
        ] {
            let (status, _, answer) = call(&app, authorized("PATCH", uri, token, body)).await;
            assert_eq!(status, expected, "{uri} {key}");
            assert_eq!(json(&answer), serde_json::json!({ "error": key }), "{uri}");
        }
        let stored: i64 = temp
            .db
            .read_now(|conn| {
                Ok(conn
                    .query_row("SELECT COUNT(*) FROM modules", [], |row| row.get(0))
                    .unwrap())
            })
            .unwrap();
        assert_eq!(stored, 0, "nothing refused is stored");
    }
}
