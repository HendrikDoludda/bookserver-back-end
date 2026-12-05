//! The upload routes: the folders inside an added directory, and what the scan will make of files
//! before they are sent.

use std::sync::Arc;

use axum::{extract::State, Json};

use crate::{
    data_models::upload_model::{FolderQuery, UploadPreview, UploadPreviewRequest},
    db::Database,
    error_types::AppErrors,
    routes::uploads,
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
