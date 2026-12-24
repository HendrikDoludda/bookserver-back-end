//! Reports' handlers.

use std::sync::Arc;

use axum::{extract::State, http::StatusCode, Json};

use crate::{
    api_models::{BatchAnswer, EditBatch, ReportEntry, ReportText, ReportTitle},
    routes::reports,
};
use bookserver_core::{
    db::Database,
    error_types::AppErrors,
    models::WithId,
    routes::api_caller::extractors::{AuthSession, JsonBody, PathParams},
};

/// `GET /api/v1/reports`: the caller's reports, the last changed first.
pub async fn get_reports(
    session: AuthSession,
    State(db): State<Arc<Database>>,
) -> Result<Json<Vec<WithId<ReportEntry>>>, AppErrors> {
    Ok(Json(reports::reports_of(db, session.0.user_id).await?))
}

/// `POST /api/v1/reports` with `{"title"}`: 201 with the caller's new, empty report; 400
/// `invalid_name` for a title of no or more than 200 characters once trimmed, 409
/// `too_many_reports` for a caller with 1,000.
pub async fn create_report(
    session: AuthSession,
    State(db): State<Arc<Database>>,
    JsonBody(body): JsonBody<ReportTitle>,
) -> Result<(StatusCode, Json<WithId<ReportText>>), AppErrors> {
    let created = reports::create(db, session.0.user_id, &body.title).await?;
    Ok((StatusCode::CREATED, Json(created)))
}

/// `GET /api/v1/reports/{id}`: the report with its lines and their revision; 404 `not_found` for
/// one that isn't the caller's, as on every route below.
pub async fn get_report(
    session: AuthSession,
    State(db): State<Arc<Database>>,
    PathParams(id): PathParams<i64>,
) -> Result<Json<WithId<ReportText>>, AppErrors> {
    Ok(Json(reports::read(db, session.0.user_id, id).await?))
}

/// `PATCH /api/v1/reports/{id}` with `{"title"}`: the renamed report; 400 `invalid_name` as on
/// creation.
pub async fn rename_report(
    session: AuthSession,
    State(db): State<Arc<Database>>,
    PathParams(id): PathParams<i64>,
    JsonBody(body): JsonBody<ReportTitle>,
) -> Result<Json<WithId<ReportEntry>>, AppErrors> {
    Ok(Json(
        reports::rename(db, session.0.user_id, id, &body.title).await?,
    ))
}

/// `DELETE /api/v1/reports/{id}`: 204; its log goes with it.
pub async fn delete_report(
    session: AuthSession,
    State(db): State<Arc<Database>>,
    PathParams(id): PathParams<i64>,
) -> Result<StatusCode, AppErrors> {
    reports::delete(db, session.0.user_id, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /api/v1/reports/{id}/ops` with `{"based_on", "ops": [{"id", "op"}, …]}`: the edits a
/// device made on the revision `based_on`, applied all or none; answers the report's revision and
/// its log after `based_on`. 400 `invalid_request` for more than 500 edits, a line over 10,000
/// characters or with a line break, or a line the report never had; 409 `report_full` past 10,000
/// lines or 2 MiB.
pub async fn send_ops(
    session: AuthSession,
    State(db): State<Arc<Database>>,
    PathParams(id): PathParams<i64>,
    JsonBody(batch): JsonBody<EditBatch>,
) -> Result<Json<BatchAnswer>, AppErrors> {
    Ok(Json(
        reports::apply(db, session.0.user_id, id, batch).await?,
    ))
}

#[cfg(test)]
mod tests {
    use axum::Router;
    use serde_json::{json, Value};

    use super::*;
    use crate::test_support::{reports_app, reports_database};
    use bookserver_core::test_support::{authorized, call, logged_in, TempDatabase};

    const REPORTS: &str = "/api/v1/reports";

    async fn send(
        app: &Router,
        token: &str,
        method: &str,
        uri: &str,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let (status, _, body) = call(app, authorized(method, uri, token, body)).await;
        let answer = match body.is_empty() {
            true => Value::Null,
            false => serde_json::from_slice(&body).unwrap(),
        };
        (status, answer)
    }

    fn set_updated_at(temp: &TempDatabase, id: &Value, at: i64) {
        let id = id.as_i64().unwrap();
        temp.db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "UPDATE reports_documents SET updated_at = ?1 WHERE id = ?2",
                    [at, id],
                )
                .unwrap();
                Ok(())
            })
            .unwrap();
    }

    #[tokio::test]
    async fn a_report_is_made_listed_last_changed_first_renamed_and_deleted() {
        let temp = reports_database();
        let alice = logged_in(&temp, "alice", "member");
        let app = reports_app(&temp);
        assert_eq!(
            send(&app, &alice, "GET", REPORTS, None).await,
            (StatusCode::OK, json!([]))
        );

        let title = |title: &str| Some(json!({ "title": title }));
        let (status, trip) = send(&app, &alice, "POST", REPORTS, title(" Trip ")).await;
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(trip["title"], "Trip");
        assert_eq!(trip["revision"], 0);
        assert_eq!(trip["lines"], json!([]));
        assert!(trip.get("user_id").is_none());
        let (_, food) = send(&app, &alice, "POST", REPORTS, title("Food")).await;
        set_updated_at(&temp, &trip["id"], 20);
        set_updated_at(&temp, &food["id"], 10);
        let (_, listed) = send(&app, &alice, "GET", REPORTS, None).await;
        assert_eq!(listed[0]["title"], "Trip");
        assert_eq!(listed[1]["title"], "Food");

        let one = format!("{REPORTS}/{}", food["id"]);
        let (status, renamed) = send(&app, &alice, "PATCH", &one, title("Recipes")).await;
        assert_eq!(
            (status, &renamed["title"]),
            (StatusCode::OK, &json!("Recipes"))
        );
        let (_, listed) = send(&app, &alice, "GET", REPORTS, None).await;
        assert_eq!(listed[0]["title"], "Recipes", "renaming changes it");

        for bad in ["", "  ", &"x".repeat(201)] {
            for (method, uri) in [("POST", REPORTS), ("PATCH", &one)] {
                assert_eq!(
                    send(&app, &alice, method, uri, title(bad)).await,
                    (StatusCode::BAD_REQUEST, json!({ "error": "invalid_name" }))
                );
            }
        }
        assert_eq!(
            send(&app, &alice, "DELETE", &one, None).await,
            (StatusCode::NO_CONTENT, Value::Null)
        );
        let (status, _) = send(&app, &alice, "GET", &one, None).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn edits_go_out_and_come_back_in_the_form_the_app_reads() {
        let temp = reports_database();
        let alice = logged_in(&temp, "alice", "member");
        let app = reports_app(&temp);
        let (_, made) = send(
            &app,
            &alice,
            "POST",
            REPORTS,
            Some(json!({ "title": "Trip" })),
        )
        .await;
        let one = format!("{REPORTS}/{}", made["id"]);
        let insert = json!({ "type": "insert", "line": "a", "after": null, "text": "# Trip" });
        let edit = json!({ "type": "edit", "line": "a", "text": "# Journey" });
        let delete = json!({ "type": "delete", "line": "a" });

        let ops = format!("{one}/ops");
        let sent = json!({ "based_on": 0, "ops": [{ "id": "1", "op": insert }, { "id": "2", "op": edit }] });
        let (status, answer) = send(&app, &alice, "POST", &ops, Some(sent)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            answer,
            json!({ "revision": 2, "ops": [{ "revision": 1, "op": insert }, { "revision": 2, "op": edit }] })
        );
        let (_, read) = send(&app, &alice, "GET", &one, None).await;
        assert_eq!(read["revision"], 2);
        assert_eq!(read["lines"], json!([{ "id": "a", "text": "# Journey" }]));

        let sent = json!({ "based_on": 2, "ops": [{ "id": "3", "op": delete }] });
        let (_, answer) = send(&app, &alice, "POST", &ops, Some(sent)).await;
        assert_eq!(
            answer,
            json!({ "revision": 3, "ops": [{ "revision": 3, "op": delete }] })
        );
        for bad in [
            json!({ "ops": [] }),
            json!({ "based_on": 3, "ops": [{ "id": "4", "op": { "type": "move", "line": "a" } }] }),
        ] {
            assert_eq!(
                send(&app, &alice, "POST", &ops, Some(bad)).await,
                (
                    StatusCode::BAD_REQUEST,
                    json!({ "error": "invalid_request" })
                )
            );
        }
    }

    #[tokio::test]
    async fn anothers_report_is_not_found_on_every_route_an_admin_included() {
        let temp = reports_database();
        let alice = logged_in(&temp, "alice", "member");
        let admin = logged_in(&temp, "root", "admin");
        let bob = logged_in(&temp, "bob", "member");
        let app = reports_app(&temp);
        let (_, made) = send(
            &app,
            &alice,
            "POST",
            REPORTS,
            Some(json!({ "title": "Diary" })),
        )
        .await;
        let one = format!("{REPORTS}/{}", made["id"]);
        let ops = format!("{one}/ops");

        for token in [&admin, &bob] {
            for (method, uri, body) in [
                ("GET", &one, None),
                ("PATCH", &one, Some(json!({ "title": "Mine" }))),
                ("DELETE", &one, None),
                ("POST", &ops, Some(json!({ "based_on": 0, "ops": [] }))),
            ] {
                assert_eq!(
                    send(&app, token, method, uri, body).await,
                    (StatusCode::NOT_FOUND, json!({ "error": "not_found" })),
                    "{method} {uri}"
                );
            }
            let (_, listed) = send(&app, token, "GET", REPORTS, None).await;
            assert_eq!(listed, json!([]));
        }
        let (_, still) = send(&app, &alice, "GET", &one, None).await;
        assert_eq!(still["title"], "Diary");
    }
}
