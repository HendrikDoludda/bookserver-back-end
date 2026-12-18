use std::path::Path;

use axum::{
    body::Body,
    http::{header, HeaderValue, Request, StatusCode},
    response::{IntoResponse, Response},
};
use tower::ServiceExt; // for `oneshot`
use tower_http::services::ServeFile;

use crate::error_types::error_response;

/// Serves the file at `path` with HTTP range support, as `media_type` when given, else as what its
/// extension suggests. Anything that isn't a file there — nothing, or a folder — answers the JSON
/// `not_found`.
pub async fn serve_file(
    path: &Path,
    media_type: Option<&'static str>,
    request: Request<Body>,
) -> Response<Body> {
    // `ServeFile` streams a folder as if it were a file — a 200 whose body then breaks off — and
    // answers a missing file with an empty 404.
    let is_file = tokio::fs::metadata(path)
        .await
        .is_ok_and(|metadata| metadata.is_file());
    if !is_file {
        return not_found();
    }
    let Ok(response) = ServeFile::new(path).oneshot(request).await;
    if response.status() == StatusCode::NOT_FOUND {
        // Gone between the check above and the open.
        return not_found();
    }
    let mut response = response.into_response();
    if let Some(media_type) = media_type.filter(|_| response.status().is_success()) {
        response
            .headers_mut()
            .insert(header::CONTENT_TYPE, HeaderValue::from_static(media_type));
    }
    response
}

fn not_found() -> Response<Body> {
    error_response(StatusCode::NOT_FOUND, "not_found")
}

#[cfg(test)]
mod tests {
    use axum::body::to_bytes;

    use super::*;
    use crate::test_support::TempDir;

    async fn serve(path: &Path, range: Option<&str>) -> (StatusCode, Option<String>, Vec<u8>) {
        serve_as(path, None, range).await
    }

    async fn serve_as(
        path: &Path,
        media_type: Option<&'static str>,
        range: Option<&str>,
    ) -> (StatusCode, Option<String>, Vec<u8>) {
        let mut request = Request::get("/");
        if let Some(range) = range {
            request = request.header("range", range);
        }
        let response = serve_file(path, media_type, request.body(Body::empty()).unwrap()).await;
        let status = response.status();
        let content_type = response
            .headers()
            .get("content-type")
            .map(|value| value.to_str().unwrap().to_string());
        let body = to_bytes(response.into_body(), 1024).await.unwrap().to_vec();
        (status, content_type, body)
    }

    #[tokio::test]
    async fn a_file_is_served_whole_or_by_range_with_its_media_type() {
        let dir = TempDir::new();
        let file = dir.write("book.pdf", b"%PDF-1.7 tiny");

        let (status, content_type, body) = serve(&file, None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(content_type.as_deref(), Some("application/pdf"));
        assert_eq!(body, b"%PDF-1.7 tiny");

        let (status, _, body) = serve(&file, Some("bytes=0-3")).await;
        assert_eq!(status, StatusCode::PARTIAL_CONTENT);
        assert_eq!(body, b"%PDF");
    }

    #[tokio::test]
    async fn a_media_type_given_is_answered_whole_or_by_range_but_never_on_an_error() {
        let dir = TempDir::new();
        let file = dir.write("Dune.m4b", b"not really audio");

        let (status, content_type, _) = serve(&file, None).await;
        assert_eq!(status, StatusCode::OK);
        assert_ne!(content_type.as_deref(), Some("audio/mp4"));
        for (range, expected) in [
            (None, StatusCode::OK),
            (Some("bytes=0-2"), StatusCode::PARTIAL_CONTENT),
        ] {
            let (status, content_type, _) = serve_as(&file, Some("audio/mp4"), range).await;
            assert_eq!(status, expected, "{range:?}");
            assert_eq!(content_type.as_deref(), Some("audio/mp4"), "{range:?}");
        }

        let (status, content_type, _) =
            serve_as(&file, Some("audio/mp4"), Some("bytes=900-")).await;
        assert_eq!(status, StatusCode::RANGE_NOT_SATISFIABLE);
        assert_ne!(content_type.as_deref(), Some("audio/mp4"));
        let gone = dir.path().join("gone.m4b");
        let (status, content_type, _) = serve_as(&gone, Some("audio/mp4"), None).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(content_type.as_deref(), Some("application/json"));
    }

    #[tokio::test]
    async fn a_missing_file_or_a_folder_answers_the_json_not_found() {
        let dir = TempDir::new();
        dir.write("pages/001.png", b"not really a png");

        for path in [dir.path().join("gone.pdf"), dir.path().join("pages")] {
            let (status, content_type, body) = serve(&path, None).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{path:?}");
            assert_eq!(content_type.as_deref(), Some("application/json"));
            assert_eq!(body, br#"{"error":"not_found"}"#, "{path:?}");
        }
    }
}
