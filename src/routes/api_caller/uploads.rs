//! The upload routes: the folders inside an added directory, what the scan will make of files
//! before they are sent, and storing one.

use std::sync::Arc;

use axum::{
    body::Body,
    extract::State,
    http::{HeaderMap, StatusCode},
    Json,
};

use crate::{
    data_models::upload_model::{FolderQuery, UploadPreview, UploadPreviewRequest, UploadedFile},
    db::Database,
    error_types::AppErrors,
    routes::uploads::{self, Upload},
    scanner::{folder_watch::FolderWatch, scan_jobs::ScanJobs},
};

use super::extractors::{AdminSession, JsonBody, PathParams, QueryParams};

/// `GET /api/v1/directories/{id}/folders?path=…`: the folders inside the directory's folder at
/// `path` — `/` between its names, left out for the directory's own — that an upload can go into,
/// in natural order.
pub async fn list_folders(
    _admin: AdminSession,
    State(db): State<Arc<Database>>,
    PathParams(id): PathParams<i64>,
    QueryParams(query): QueryParams<FolderQuery>,
) -> Result<Json<Vec<String>>, AppErrors> {
    Ok(Json(uploads::folders_at(db, id, &query.path).await?))
}

/// `POST /api/v1/directories/{id}/upload_previews` with `{"folder", "names"}`: what the scan will
/// make of each file once uploaded into that folder, or why its upload would be refused, and the
/// room left there.
pub async fn preview_uploads(
    _admin: AdminSession,
    State(db): State<Arc<Database>>,
    PathParams(id): PathParams<i64>,
    JsonBody(request): JsonBody<UploadPreviewRequest>,
) -> Result<Json<UploadPreview>, AppErrors> {
    Ok(Json(uploads::preview(db, id, request).await?))
}

/// `PUT /api/v1/directories/{id}/files/{*path}` with the file itself as the body and its
/// `Content-Length`: stores it at `path` inside the directory, making the folders missing on the
/// way; answers 201 with the path it took there. The body is no JSON, so no `JsonBody`: it is
/// streamed to disk as it arrives, never held whole.
pub async fn upload_file(
    AdminSession(session): AdminSession,
    State(db): State<Arc<Database>>,
    State(watch): State<FolderWatch>,
    State(scans): State<ScanJobs>,
    PathParams((id, path)): PathParams<(i64, String)>,
    headers: HeaderMap,
    body: Body,
) -> Result<(StatusCode, Json<UploadedFile>), AppErrors> {
    let upload = Upload {
        admin_id: session.user_id,
        directory_id: id,
        path,
        length: uploads::declared_length(&headers)?,
    };
    let path = uploads::store(db, watch, scans, upload, body.into_data_stream()).await?;
    Ok((StatusCode::CREATED, Json(UploadedFile { path })))
}
