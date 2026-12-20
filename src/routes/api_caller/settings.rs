//! The settings handlers: a user's own settings.

use std::sync::Arc;

use axum::{extract::State, Json};

use crate::{
    data_models::settings_model::Settings, db::Database, error_types::AppErrors,
    routes::user_settings,
};

use super::extractors::{AuthSession, JsonBody};

/// `GET /api/v1/account/settings`: the defaults while the user has changed none.
pub async fn get_settings(
    session: AuthSession,
    State(db): State<Arc<Database>>,
) -> Result<Json<Settings>, AppErrors> {
    Ok(Json(
        user_settings::read_settings(db, session.0.user_id).await?,
    ))
}

/// `PUT /api/v1/account/settings`: answers the settings as stored.
pub async fn replace_settings(
    session: AuthSession,
    State(db): State<Arc<Database>>,
    JsonBody(settings): JsonBody<Settings>,
) -> Result<Json<Settings>, AppErrors> {
    Ok(Json(
        user_settings::replace_settings(db, session.0.user_id, settings).await?,
    ))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;

    use crate::{
        routes::email_helper::Mailer,
        test_support::{authorized, call, json, TempDatabase},
    };

    use crate::routes::api_routes::core_app;
    use crate::test_support::logged_in;

    #[tokio::test]
    async fn reading_and_replacing_the_settings_over_http() {
        let temp = TempDatabase::open();
        let alice = logged_in(&temp, "alice", "member");
        let bob = logged_in(&temp, "bob", "member");
        let app = core_app(temp.core_state(Mailer::Disabled));
        let read_as = |token: &str| authorized("GET", "/api/v1/account/settings", token, None);
        let replace = |settings: serde_json::Value| {
            authorized("PUT", "/api/v1/account/settings", &alice, Some(settings))
        };

        let (status, _, body) = call(&app, read_as(&alice)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            json(&body),
            serde_json::json!({ "locale": null }),
            "the defaults"
        );

        let (status, _, body) = call(&app, replace(serde_json::json!({ "locale": "de" }))).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json(&body), serde_json::json!({ "locale": "de" }));
        let (_, _, body) = call(&app, read_as(&alice)).await;
        assert_eq!(json(&body), serde_json::json!({ "locale": "de" }));
        let (_, _, body) = call(&app, read_as(&bob)).await;
        assert_eq!(
            json(&body),
            serde_json::json!({ "locale": null }),
            "bob's own"
        );

        for (settings, key) in [
            (serde_json::json!({ "locale": "pt-BR" }), "invalid_locale"),
            (serde_json::json!({ "locale": "german" }), "invalid_locale"),
            (serde_json::json!({ "locale": "" }), "invalid_locale"),
            (serde_json::json!({ "locale": 49 }), "invalid_request"),
        ] {
            let (status, _, body) = call(&app, replace(settings.clone())).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{settings}");
            assert_eq!(
                json(&body),
                serde_json::json!({ "error": key }),
                "{settings}"
            );
        }
        let (_, _, body) = call(&app, read_as(&alice)).await;
        assert_eq!(
            json(&body),
            serde_json::json!({ "locale": "de" }),
            "unchanged"
        );

        let (status, _, body) = call(&app, replace(serde_json::json!({ "locale": null }))).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json(&body), serde_json::json!({ "locale": null }));
        let (_, _, body) = call(&app, read_as(&alice)).await;
        assert_eq!(json(&body), serde_json::json!({ "locale": null }), "reset");
    }
}
