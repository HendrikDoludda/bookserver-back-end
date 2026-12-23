//! Photos' HTTP handlers, served under `/api/v1/photos`.

use std::sync::Arc;

use axum::{
    body::Body,
    extract::State,
    http::{Request, Response},
    Json,
};

use crate::{
    api_models::{
        AlbumDetails, AlbumEntry, HeicQuery, PhotoEntry, PhotoItem, PhotoListQuery, PhotoMonths,
    },
    routes::{
        browse,
        readers::{PhotoAlbumReader, PhotoReader},
        served_files,
    },
};
use bookserver_core::{
    db::Database,
    error_types::AppErrors,
    models::WithId,
    routes::api_caller::extractors::{LibraryReader, QueryParams},
    stream_reader::serve_file,
};

/// `GET /api/v1/photos/libraries/{id}/months?heic=`: how many photos the library holds, how many
/// of them its list holds — without HEIC when `heic` is `false` — and how many each month, the
/// newest first; 404 `not_found` for a library that holds no photos.
pub async fn get_library_months(
    LibraryReader { id: library_id, .. }: LibraryReader,
    State(db): State<Arc<Database>>,
    QueryParams(query): QueryParams<HeicQuery>,
) -> Result<Json<PhotoMonths>, AppErrors> {
    let heic = query.heic.unwrap_or(true);
    Ok(Json(browse::months_of_library(db, library_id, heic).await?))
}

/// `GET /api/v1/photos/libraries/{id}/items?heic=&limit=&offset=`: the library's photos, the
/// newest first, without HEIC when `heic` is `false`, at most 500 and as many without `limit`; 404
/// `not_found` for a library that holds no photos.
pub async fn get_library_photos(
    LibraryReader { id: library_id, .. }: LibraryReader,
    State(db): State<Arc<Database>>,
    QueryParams(query): QueryParams<PhotoListQuery>,
) -> Result<Json<Vec<WithId<PhotoEntry>>>, AppErrors> {
    Ok(Json(
        browse::photos_of_library(db, library_id, query).await?,
    ))
}

/// `GET /api/v1/photos/libraries/{id}/albums`: the library's top albums by name, each with how
/// many photos lie in it and below it and whose thumbnail stands for it; 404 `not_found` for a
/// library that holds no photos.
pub async fn get_library_albums(
    LibraryReader { id: library_id, .. }: LibraryReader,
    State(db): State<Arc<Database>>,
) -> Result<Json<Vec<WithId<AlbumEntry>>>, AppErrors> {
    Ok(Json(browse::albums_of_library(db, library_id).await?))
}

/// `GET /api/v1/photos/albums/{id}?heic=`: the album, the albums in it by name, how many photos
/// lie directly in it and how many of them its list holds.
pub async fn get_album(
    PhotoAlbumReader { id: album_id }: PhotoAlbumReader,
    State(db): State<Arc<Database>>,
    QueryParams(query): QueryParams<HeicQuery>,
) -> Result<Json<WithId<AlbumDetails>>, AppErrors> {
    let heic = query.heic.unwrap_or(true);
    Ok(Json(browse::album(db, album_id, heic).await?))
}

/// `GET /api/v1/photos/albums/{id}/items?heic=&limit=&offset=`: the photos directly in the album
/// as they were taken, paged as [`get_library_photos`] does.
pub async fn get_album_photos(
    PhotoAlbumReader { id: album_id }: PhotoAlbumReader,
    State(db): State<Arc<Database>>,
    QueryParams(query): QueryParams<PhotoListQuery>,
) -> Result<Json<Vec<WithId<PhotoEntry>>>, AppErrors> {
    Ok(Json(browse::photos_of_album(db, album_id, query).await?))
}

/// `GET /api/v1/photos/items/{id}`: the photo's details — whether it names a place, never which.
pub async fn get_photo(
    PhotoReader { id: photo_id }: PhotoReader,
    State(db): State<Arc<Database>>,
) -> Result<Json<WithId<PhotoItem>>, AppErrors> {
    Ok(Json(browse::photo(db, photo_id).await?))
}

/// `GET /api/v1/photos/items/{id}/thumbnail`: the photo as a small JPEG; 404 `not_found` while
/// there is none.
pub async fn get_photo_thumbnail(
    PhotoReader { id: photo_id }: PhotoReader,
    State(db): State<Arc<Database>>,
    request: Request<Body>,
) -> Result<Response<Body>, AppErrors> {
    let path = served_files::thumbnail_file(db, photo_id).await?;
    Ok(serve_file(&path, None, request).await)
}

/// `GET /api/v1/photos/items/{id}/file`: the original, unchanged — its place included — as the
/// media type of what it holds, with HTTP range support.
pub async fn get_photo_file(
    PhotoReader { id: photo_id }: PhotoReader,
    State(db): State<Arc<Database>>,
    request: Request<Body>,
) -> Result<Response<Body>, AppErrors> {
    let (path, format) = served_files::original_file(db, photo_id).await?;
    Ok(serve_file(&path, Some(format.media_type()), request).await)
}
