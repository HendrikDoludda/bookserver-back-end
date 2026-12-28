//! Reports' handlers.

use std::sync::Arc;

use axum::{
    body::Body,
    extract::State,
    http::{header, HeaderValue, Request, Response, StatusCode},
    response::{sse::Event, IntoResponse},
    Json,
};
use futures::StreamExt;

use crate::{
    api_models::{
        BatchAnswer, EditBatch, EditedDocument, EditedPresentation, EditedWorkbook, EventsQuery,
        NewReport, PictureQuery, ReportDocument, ReportEntry, ReportPresentation, ReportResults,
        ReportText, ReportTitle, ReportWorkbook, Restoration, SheetQuery, Version, VersionText,
    },
    documents::{self, Download},
    presentations,
    report_models::ReportKind,
    routes::{
        live::{self, OpenReports, ReportEvent},
        reports,
    },
    workbooks,
};
use bookserver_core::{
    db::Database,
    error_types::AppErrors,
    models::WithId,
    routes::api_caller::{
        event_stream::event_stream,
        extractors::{AuthSession, JsonBody, LibraryReader, PathParams, QueryParams},
    },
    stream_reader::serve_file,
};

/// `GET /api/v1/reports/libraries/{id}/items`: the library's reports, the last changed first, each
/// with whether the caller may rename and delete it; 404 `not_found` for a library that holds no
/// reports or that the caller doesn't see.
pub async fn get_library_reports(
    LibraryReader { user_id, id }: LibraryReader,
    State(db): State<Arc<Database>>,
) -> Result<Json<Vec<WithId<ReportEntry>>>, AppErrors> {
    Ok(Json(reports::reports_of(db, user_id, id).await?))
}

/// `POST /api/v1/reports/libraries/{id}/items` with `{"title", "folder"?, "kind"?}`: 201 with the library's new, empty
/// report; 404 as [`get_library_reports`], 400 `invalid_name` for a title of no or more than 200 characters once trimmed, 409
/// `too_many_reports` for a library with 10,000. In a library with a folder it is a new file there,
/// or in `folder` inside it: 404 for a folder that isn't there, 400 `report_name_invalid` for a
/// title no file can have, 409 `report_name_taken` or `folder_not_writable`, 503
/// `directory_unavailable`, 507 `insufficient_storage`. `kind` is `markdown` when left out, or
/// `word`: 409 `report_needs_folder` for one in a library without a folder.
pub async fn create_report(
    LibraryReader { user_id, id }: LibraryReader,
    State(db): State<Arc<Database>>,
    JsonBody(body): JsonBody<NewReport>,
) -> Result<(StatusCode, Json<WithId<ReportText>>), AppErrors> {
    let folder = body.folder.as_deref();
    let created = reports::create(db, user_id, id, &body.title, folder, body.kind).await?;
    Ok((StatusCode::CREATED, Json(created)))
}

/// `GET /api/v1/reports/{id}`: the report with its lines and their revision; 404 `not_found` for
/// one in a library the caller doesn't see, as on every route below. 409 `report_is_document` for a
/// Word, Excel or PowerPoint file, as on the routes of edits, events and versions.
pub async fn get_report(
    session: AuthSession,
    State(db): State<Arc<Database>>,
    PathParams(id): PathParams<i64>,
) -> Result<Json<WithId<ReportText>>, AppErrors> {
    Ok(Json(reports::read(db, session.0.user_id, id).await?))
}

/// `GET /api/v1/reports/{id}/document`: the Word document read from its file, as blocks, with its
/// revision and why it is `read_only`, if it is; 404 `not_found` for any other report. 409
/// `document_unreadable` or `document_too_large`, 503 `directory_unavailable`.
pub async fn get_document(
    session: AuthSession,
    State(db): State<Arc<Database>>,
    PathParams(id): PathParams<i64>,
) -> Result<Json<WithId<ReportDocument>>, AppErrors> {
    Ok(Json(documents::read(db, session.0.user_id, id).await?))
}

/// `PUT /api/v1/reports/{id}/document` with `{"based_on", "blocks", "looks"}`: the document with those
/// blocks in its file, answered as [`get_document`] does. 409 `report_changed` when the file is no
/// longer as it was at the revision `based_on`, `document_read_only`, or `document_not_saved` when
/// the new file didn't read back as it was sent; 400 `invalid_request` for blocks that can't come
/// from this document. Nothing is written then.
pub async fn save_document(
    session: AuthSession,
    State(db): State<Arc<Database>>,
    PathParams(id): PathParams<i64>,
    JsonBody(edited): JsonBody<EditedDocument>,
) -> Result<Json<WithId<ReportDocument>>, AppErrors> {
    Ok(Json(
        documents::save(db, session.0.user_id, id, edited).await?,
    ))
}

/// `GET /api/v1/reports/{id}/workbook?sheet=&language=`: the Excel file's sheets, and the cells of
/// one, the first unless `sheet` numbers another; numbers and dates show in `language`, English
/// unless it is `de`. 404 `not_found` for a report of another kind or a sheet that isn't shown;
/// else refused as [`get_document`].
pub async fn get_workbook(
    session: AuthSession,
    State(db): State<Arc<Database>>,
    PathParams(id): PathParams<i64>,
    QueryParams(query): QueryParams<SheetQuery>,
) -> Result<Json<WithId<ReportWorkbook>>, AppErrors> {
    Ok(Json(
        workbooks::read(db, session.0.user_id, id, query).await?,
    ))
}

/// `PUT /api/v1/reports/{id}/workbook` with `{"based_on", "changes": [{"sheet", "cell", "value",
/// "bold", "italic"}], "sheet", "language"}`: the file with those cells changed, answered as
/// [`get_workbook`] does. Refused as [`save_document`]; 400 `formula_invalid` for a formula Excel
/// can't read, `invalid_request` for a cell that isn't edited. Nothing is written then.
pub async fn save_workbook(
    session: AuthSession,
    State(db): State<Arc<Database>>,
    PathParams(id): PathParams<i64>,
    JsonBody(edited): JsonBody<EditedWorkbook>,
) -> Result<Json<WithId<ReportWorkbook>>, AppErrors> {
    Ok(Json(
        workbooks::save(db, session.0.user_id, id, edited).await?,
    ))
}

/// `POST /api/v1/reports/{id}/workbook/results` with what [`save_workbook`] takes: what the formulas
/// of the sheet asked for come to with those changes, `{"sheet", "results": [{"cell", "shown",
/// "numeric", "outdated"}]}`; nothing is written. Refused as [`save_workbook`].
pub async fn get_workbook_results(
    session: AuthSession,
    State(db): State<Arc<Database>>,
    PathParams(id): PathParams<i64>,
    JsonBody(edited): JsonBody<EditedWorkbook>,
) -> Result<Json<ReportResults>, AppErrors> {
    Ok(Json(
        workbooks::results(db, session.0.user_id, id, edited).await?,
    ))
}

/// `GET /api/v1/reports/{id}/presentation`: the PowerPoint file's slides as they show, each text
/// that is edited with its number. Refused as [`get_document`].
pub async fn get_presentation(
    session: AuthSession,
    State(db): State<Arc<Database>>,
    PathParams(id): PathParams<i64>,
) -> Result<Json<WithId<ReportPresentation>>, AppErrors> {
    Ok(Json(presentations::read(db, session.0.user_id, id).await?))
}

/// `PUT /api/v1/reports/{id}/presentation` with `{"based_on", "changes": [{"slide", "text",
/// "paragraphs"}]}`: the file with those texts changed, answered as [`get_presentation`] does.
/// Refused as [`save_document`], 400 `invalid_request` for a text that isn't edited.
pub async fn save_presentation(
    session: AuthSession,
    State(db): State<Arc<Database>>,
    PathParams(id): PathParams<i64>,
    JsonBody(edited): JsonBody<EditedPresentation>,
) -> Result<Json<WithId<ReportPresentation>>, AppErrors> {
    Ok(Json(
        presentations::save(db, session.0.user_id, id, edited).await?,
    ))
}

/// `GET /api/v1/reports/{id}/presentation/pictures/{number}?revision=`: a picture of the
/// PowerPoint file, as [`get_presentation`] numbered it at that revision; 409 `report_changed`
/// when the file has changed since, 404 `not_found` for what is no picture an app can show.
pub async fn get_picture(
    session: AuthSession,
    State(db): State<Arc<Database>>,
    PathParams((id, number)): PathParams<(i64, usize)>,
    QueryParams(query): QueryParams<PictureQuery>,
) -> Result<Response<Body>, AppErrors> {
    let user_id = session.0.user_id;
    let picture = presentations::picture(db, user_id, id, number, query.revision).await?;
    let headers = [
        (header::CONTENT_TYPE, picture.media_type),
        // The bytes are a stranger's: a browser must not take them for anything else.
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
    ];
    Ok((headers, picture.bytes).into_response())
}

/// `GET /api/v1/reports/{id}/file`: the Word, Excel or PowerPoint file as it is on the disk, with
/// HTTP range support, or a Markdown report's text as its file has it once every edit is written;
/// 404 `not_found` as [`get_document`].
pub async fn get_file(
    session: AuthSession,
    State(db): State<Arc<Database>>,
    PathParams(id): PathParams<i64>,
    request: Request<Body>,
) -> Result<Response<Body>, AppErrors> {
    let mut response = match documents::download(db, session.0.user_id, id).await? {
        Download::File(path, kind) => serve_file(&path, Some(kind.media_type()), request).await,
        Download::Text(text) => {
            let kind = ReportKind::Markdown.media_type();
            ([(header::CONTENT_TYPE, kind)], text).into_response()
        }
    };
    // As in [`get_picture`].
    response.headers_mut().insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    Ok(response)
}

/// `PATCH /api/v1/reports/{id}` with `{"title"}`: the renamed report; 400 `invalid_name` as on
/// creation, 403 `not_report_creator` to anyone but its creator and admins. Its file is renamed
/// with it, refused as on creation.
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

/// `DELETE /api/v1/reports/{id}`: 204; its log and its file go with it. 403 as [`rename_report`];
/// 409 `folder_not_writable` or 503 `directory_unavailable` when its file can't be deleted, and
/// then the report stays.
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
/// its log after `based_on` — without edits when the log no longer goes back that far, and the
/// device reads the report anew. 400 `invalid_request` for more than 500 edits, a line over 10,000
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
/// `title` with `{"title", "file", "file_failed"}` — first as they are, then whenever one of them
/// changes —, its `ops` after that revision, answered as `POST …/ops` does, and `deleted`, the last. It closes when the caller's session token runs out, so a signed-out or
/// disabled account stops hearing the report, and at the next change once the caller no longer sees
/// its library. 400 `invalid_request` for a revision it never had.
pub async fn report_events(
    AuthSession(session): AuthSession,
    State(db): State<Arc<Database>>,
    State(open): State<OpenReports>,
    PathParams(id): PathParams<i64>,
    QueryParams(EventsQuery { after }): QueryParams<EventsQuery>,
) -> Result<Response<Body>, AppErrors> {
    let events = live::events(db, open, session.user_id, id, after).await?;
    Ok(event_stream(&session, events.map(sse_event)))
}

fn sse_event(event: ReportEvent) -> Result<Event, axum::Error> {
    match event {
        ReportEvent::State(state) => Event::default().event("title").json_data(state),
        ReportEvent::Ops(news) => Event::default().event("ops").json_data(news),
        // An event without data is never handed to a browser's EventSource.
        ReportEvent::Deleted => Ok(Event::default().event("deleted").data("{}")),
    }
}

/// `GET /api/v1/reports/{id}/versions`: the report's history, the newest first and 1,000 at most:
/// edits less than 5 minutes apart and in
/// the same hour are one version, named by its last revision.
pub async fn get_versions(
    session: AuthSession,
    State(db): State<Arc<Database>>,
    PathParams(id): PathParams<i64>,
) -> Result<Json<Vec<Version>>, AppErrors> {
    Ok(Json(reports::versions(db, session.0.user_id, id).await?))
}

/// `GET /api/v1/reports/{id}/versions/{revision}`: the report's lines as they were at that
/// revision; 404 `not_found` for one it never had, or older than its history goes back.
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
/// were at that revision, by edits added to its history; 404 `not_found` as [`get_version`].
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
    use crate::test_support::{reports_app, reports_database, LIBRARY};
    use bookserver_core::test_support::{authorized, call, logged_in, restrict, TempDatabase};

    const REPORTS: &str = "/api/v1/reports";
    /// The reports of [`LIBRARY`].
    const ITEMS: &str = "/api/v1/reports/libraries/1/items";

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
            send(&app, &alice, "GET", ITEMS, None).await,
            (StatusCode::OK, json!([]))
        );

        let title = |title: &str| Some(json!({ "title": title }));
        let (status, trip) = send(&app, &alice, "POST", ITEMS, title(" Trip ")).await;
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(trip["title"], "Trip");
        assert_eq!(trip["revision"], 0);
        assert_eq!(trip["lines"], json!([]));
        assert!(trip.get("created_by").is_none());
        assert_eq!(trip["library_id"], json!(LIBRARY));
        assert_eq!(trip["can_manage"], json!(true));
        let (_, food) = send(&app, &alice, "POST", ITEMS, title("Food")).await;
        set_updated_at(&temp, &trip["id"], 20);
        set_updated_at(&temp, &food["id"], 10);
        let (_, listed) = send(&app, &alice, "GET", ITEMS, None).await;
        assert_eq!(listed[0]["title"], "Trip");
        assert_eq!(listed[1]["title"], "Food");

        let one = format!("{REPORTS}/{}", food["id"]);
        let (status, renamed) = send(&app, &alice, "PATCH", &one, title("Recipes")).await;
        assert_eq!(
            (status, &renamed["title"]),
            (StatusCode::OK, &json!("Recipes"))
        );
        let (_, listed) = send(&app, &alice, "GET", ITEMS, None).await;
        assert_eq!(listed[0]["title"], "Recipes", "renaming changes it");

        for bad in ["", "  ", &"x".repeat(201)] {
            for (method, uri) in [("POST", ITEMS), ("PATCH", &one)] {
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
            ITEMS,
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

    /// Every route of the report at `one`, but deleting it.
    fn routes_of(one: &str) -> Vec<(&'static str, String, Option<Value>)> {
        vec![
            ("GET", one.to_string(), None),
            ("PATCH", one.to_string(), Some(json!({ "title": "Mine" }))),
            (
                "POST",
                format!("{one}/ops"),
                Some(json!({ "based_on": 0, "ops": [] })),
            ),
            ("GET", format!("{one}/versions"), None),
            ("GET", format!("{one}/versions/0"), None),
            (
                "POST",
                format!("{one}/restorations"),
                Some(json!({ "revision": 0 })),
            ),
        ]
    }

    #[tokio::test]
    async fn whoever_sees_the_library_writes_in_a_report_its_creator_and_admins_manage() {
        let temp = reports_database();
        let alice = logged_in(&temp, "alice", "member");
        let admin = logged_in(&temp, "root", "admin");
        let bob = logged_in(&temp, "bob", "member");
        let app = reports_app(&temp);
        let trip = Some(json!({ "title": "Trip" }));
        let (_, made) = send(&app, &alice, "POST", ITEMS, trip).await;
        let one = format!("{REPORTS}/{}", made["id"]);
        let refused = (
            StatusCode::FORBIDDEN,
            json!({ "error": "not_report_creator" }),
        );

        for (token, line) in [(&alice, "a"), (&bob, "b"), (&admin, "c")] {
            let op = json!({ "type": "insert", "line": line, "after": null, "text": line });
            let sent = json!({ "based_on": 0, "ops": [{ "id": line, "op": op }] });
            let (status, _) = send(&app, token, "POST", &format!("{one}/ops"), Some(sent)).await;
            assert_eq!(status, StatusCode::OK);
        }
        let (_, read) = send(&app, &bob, "GET", &one, None).await;
        assert_eq!(read["lines"].as_array().unwrap().len(), 3);
        for (token, manages) in [(&alice, true), (&bob, false), (&admin, true)] {
            let (_, listed) = send(&app, token, "GET", ITEMS, None).await;
            assert_eq!(listed[0]["can_manage"], json!(manages));
            let (_, read) = send(&app, token, "GET", &one, None).await;
            assert_eq!(read["can_manage"], json!(manages));
            for (method, uri, body) in routes_of(&one) {
                let answer = send(&app, token, method, &uri, body).await;
                match method {
                    "PATCH" if !manages => assert_eq!(answer, refused),
                    _ => assert_eq!(answer.0, StatusCode::OK, "{method} {uri}"),
                }
            }
        }
        assert_eq!(send(&app, &bob, "DELETE", &one, None).await, refused);
        let (status, _) = send(&app, &admin, "DELETE", &one, None).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
    }

    #[tokio::test]
    async fn a_report_is_not_found_on_any_route_by_who_does_not_see_its_library() {
        let temp = reports_database();
        let alice = logged_in(&temp, "alice", "member");
        let bob = logged_in(&temp, "bob", "member");
        let app = reports_app(&temp);
        let diary = || Some(json!({ "title": "Diary" }));
        let (_, by_alice) = send(&app, &alice, "POST", ITEMS, diary()).await;
        let (_, by_bob) = send(&app, &bob, "POST", ITEMS, diary()).await;
        restrict(&temp, "bob", &[]);

        let mut asked = vec![
            ("GET", ITEMS.to_string(), None),
            ("POST", ITEMS.to_string(), diary()),
        ];
        for made in [&by_alice, &by_bob] {
            let one = format!("{REPORTS}/{}", made["id"]);
            asked.extend(routes_of(&one));
            asked.push(("GET", format!("{one}/events?after=0"), None));
            asked.push(("DELETE", one, None));
        }
        for (method, uri, body) in asked {
            assert_eq!(
                send(&app, &bob, method, &uri, body).await,
                (StatusCode::NOT_FOUND, json!({ "error": "not_found" })),
                "{method} {uri}"
            );
        }
        let (_, still) = send(&app, &alice, "GET", ITEMS, None).await;
        assert_eq!(still.as_array().unwrap().len(), 2);

        restrict(&temp, "bob", &[LIBRARY]);
        let (_, back) = send(&app, &bob, "GET", ITEMS, None).await;
        assert_eq!(back.as_array().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn a_library_of_another_type_or_none_holds_no_reports() {
        let temp = reports_database();
        let admin = logged_in(&temp, "root", "admin");
        let app = reports_app(&temp);
        let books = temp
            .db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "INSERT INTO library (library_name, library_type) VALUES ('Novels', 'books')",
                    [],
                )
                .unwrap();
                Ok(conn.last_insert_rowid())
            })
            .unwrap();
        for library in [books, books + 1] {
            let uri = format!("{REPORTS}/libraries/{library}/items");
            for (method, body) in [("GET", None), ("POST", Some(json!({ "title": "Trip" })))] {
                let (status, _) = send(&app, &admin, method, &uri, body).await;
                assert_eq!(status, StatusCode::NOT_FOUND, "{method} {uri}");
            }
        }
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
            ITEMS,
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
