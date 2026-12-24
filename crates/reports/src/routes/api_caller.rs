//! Reports' handlers.

use std::{
    sync::Arc,
    time::{Duration, SystemTime},
};

use axum::{
    body::Body,
    extract::State,
    http::{HeaderName, Response, StatusCode},
    response::{
        sse::{Event, KeepAlive, Sse},
        IntoResponse,
    },
    Json,
};
use futures::StreamExt;

use crate::{
    api_models::{
        BatchAnswer, EditBatch, EventsQuery, ReportEntry, ReportText, ReportTitle, Restoration,
        Version, VersionText,
    },
    routes::{
        live::{self, OpenReports, ReportEvent},
        reports,
    },
};
use bookserver_core::{
    db::Database,
    error_types::AppErrors,
    models::WithId,
    routes::api_caller::extractors::{AuthSession, JsonBody, PathParams, QueryParams},
};

/// Well inside the app's 45 s without a byte before it calls the stream dead.
const KEEP_ALIVE: Duration = Duration::from_secs(10);

/// nginx, in front of a server, would otherwise hold the events back to fill its buffer.
const X_ACCEL_BUFFERING: HeaderName = HeaderName::from_static("x-accel-buffering");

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
    State(open): State<OpenReports>,
    PathParams(id): PathParams<i64>,
    JsonBody(body): JsonBody<ReportTitle>,
) -> Result<Json<WithId<ReportEntry>>, AppErrors> {
    Ok(Json(
        reports::rename(db, open, session.0.user_id, id, &body.title).await?,
    ))
}

/// `DELETE /api/v1/reports/{id}`: 204; its log goes with it.
pub async fn delete_report(
    session: AuthSession,
    State(db): State<Arc<Database>>,
    State(open): State<OpenReports>,
    PathParams(id): PathParams<i64>,
) -> Result<StatusCode, AppErrors> {
    reports::delete(db, open, session.0.user_id, id).await?;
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
    State(open): State<OpenReports>,
    PathParams(id): PathParams<i64>,
    JsonBody(batch): JsonBody<EditBatch>,
) -> Result<Json<BatchAnswer>, AppErrors> {
    Ok(Json(
        reports::apply(db, open, session.0.user_id, id, batch).await?,
    ))
}

/// `GET /api/v1/reports/{id}/events?after=<revision>`: `text/event-stream` of the report's
/// `title` — first as it is —, its `ops` after that revision, answered as `POST …/ops` does, and
/// `deleted`, the last. It closes when the caller's session token runs out, so a signed-out or
/// disabled account stops hearing the report. 400 `invalid_request` for a revision it never had.
pub async fn report_events(
    AuthSession(session): AuthSession,
    State(db): State<Arc<Database>>,
    State(open): State<OpenReports>,
    PathParams(id): PathParams<i64>,
    QueryParams(EventsQuery { after }): QueryParams<EventsQuery>,
) -> Result<Response<Body>, AppErrors> {
    let events = live::events(db, open, session.user_id, id, after).await?;
    let left = session
        .session_token_expiration_date
        .duration_since(SystemTime::now())
        .unwrap_or_default();
    let stream = events.map(sse_event).take_until(tokio::time::sleep(left));
    let sse = Sse::new(stream).keep_alive(KeepAlive::new().interval(KEEP_ALIVE));
    Ok(([(X_ACCEL_BUFFERING, "no")], sse).into_response())
}

fn sse_event(event: ReportEvent) -> Result<Event, axum::Error> {
    match event {
        ReportEvent::Title(title) => Event::default()
            .event("title")
            .json_data(ReportTitle { title }),
        ReportEvent::Ops(news) => Event::default().event("ops").json_data(news),
        // An event without data is never handed to a browser's EventSource.
        ReportEvent::Deleted => Ok(Event::default().event("deleted").data("{}")),
    }
}

/// `GET /api/v1/reports/{id}/versions`: the report's history, the newest first and 1,000 at most:
/// edits less than 5 minutes apart are one version, named by its last revision.
pub async fn get_versions(
    session: AuthSession,
    State(db): State<Arc<Database>>,
    PathParams(id): PathParams<i64>,
) -> Result<Json<Vec<Version>>, AppErrors> {
    Ok(Json(reports::versions(db, session.0.user_id, id).await?))
}

/// `GET /api/v1/reports/{id}/versions/{revision}`: the report's lines as they were at that
/// revision; 404 `not_found` for one it never had.
pub async fn get_version(
    session: AuthSession,
    State(db): State<Arc<Database>>,
    PathParams((id, revision)): PathParams<(i64, i64)>,
) -> Result<Json<VersionText>, AppErrors> {
    Ok(Json(
        reports::version(db, session.0.user_id, id, revision).await?,
    ))
}

/// `POST /api/v1/reports/{id}/restorations` with `{"revision"}`: the report, its lines as they
/// were at that revision, by edits added to its history; 404 `not_found` for one it never had.
pub async fn restore_version(
    session: AuthSession,
    State(db): State<Arc<Database>>,
    State(open): State<OpenReports>,
    PathParams(id): PathParams<i64>,
    JsonBody(Restoration { revision }): JsonBody<Restoration>,
) -> Result<Json<WithId<ReportText>>, AppErrors> {
    Ok(Json(
        reports::restore(db, open, session.0.user_id, id, revision).await?,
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
        let events = format!("{one}/events?after=0");
        let versions = format!("{one}/versions");
        let version = format!("{one}/versions/0");
        let restorations = format!("{one}/restorations");

        for token in [&admin, &bob] {
            for (method, uri, body) in [
                ("GET", &one, None),
                ("PATCH", &one, Some(json!({ "title": "Mine" }))),
                ("DELETE", &one, None),
                ("POST", &ops, Some(json!({ "based_on": 0, "ops": [] }))),
                ("GET", &events, None),
                ("GET", &versions, None),
                ("GET", &version, None),
                ("POST", &restorations, Some(json!({ "revision": 0 }))),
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

    #[tokio::test]
    async fn the_history_is_listed_read_and_restored_through_the_routes() {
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
        let sent = json!({ "based_on": 0, "ops": [
            { "id": "1", "op": { "type": "insert", "line": "a", "after": null, "text": "old" } },
            { "id": "2", "op": { "type": "edit", "line": "a", "text": "new" } },
        ] });
        send(&app, &alice, "POST", &format!("{one}/ops"), Some(sent)).await;

        let (_, versions) = send(&app, &alice, "GET", &format!("{one}/versions"), None).await;
        assert_eq!(versions.as_array().unwrap().len(), 1);
        assert_eq!(versions[0]["revision"], 2);
        assert!(versions[0]["created_at"].is_i64());
        let old = json!([{ "id": "a", "text": "old" }]);
        assert_eq!(
            send(&app, &alice, "GET", &format!("{one}/versions/1"), None).await,
            (StatusCode::OK, json!({ "revision": 1, "lines": old }))
        );
        let restorations = format!("{one}/restorations");
        let back = Some(json!({ "revision": 1 }));
        let (status, restored) = send(&app, &alice, "POST", &restorations, back).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            (&restored["revision"], &restored["lines"]),
            (&json!(3), &old)
        );
        for (method, uri, body) in [
            ("GET", format!("{one}/versions/4"), None),
            ("POST", restorations, Some(json!({ "revision": 4 }))),
        ] {
            let (status, _) = send(&app, &alice, method, &uri, body).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{method} {uri}");
        }
    }
}
