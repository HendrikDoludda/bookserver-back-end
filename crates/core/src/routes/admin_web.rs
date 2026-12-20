//! The admin web page: the app built for the browser, served from its folder under `/admin`.

use std::{convert::Infallible, path::Path, sync::Arc};

use axum::{
    body::Body,
    http::{header, HeaderValue, Method, Request, StatusCode},
    response::Response,
    Router,
};
use tower::{service_fn, ServiceBuilder, ServiceExt};
use tower_http::{
    services::{ServeDir, ServeFile},
    set_header::SetResponseHeaderLayer,
};

use crate::routes::api_caller::helpers::{method_not_allowed, not_found};

/// Where the page is served.
pub const PAGE_PATH: &str = "/admin";

/// Everything from the page's own address only, plus what the Flutter engine needs beyond that:
/// CanvasKit's WebAssembly, and the styles it writes into its own elements.
const CONTENT_SECURITY_POLICY: &str = "default-src 'self'; \
    script-src 'self' 'wasm-unsafe-eval'; \
    style-src 'self' 'unsafe-inline'; \
    object-src 'none'; \
    base-uri 'self'; \
    form-action 'self'; \
    frame-ancestors 'none'";

/// `router` with the page in `folder` served under `/admin`, or as it is without one.
pub fn with_admin_page<S>(router: Router<S>, folder: Option<&Path>) -> Router<S>
where
    S: Clone + Send + Sync + 'static,
{
    let Some(folder) = folder else {
        return router;
    };
    let index = Arc::new(folder.join("index.html"));
    let files = ServeDir::new(folder)
        // The redirect would drop the `/admin` the router strips before the files are looked up.
        .redirect_to_trailing_slash(false)
        .call_fallback_on_method_not_allowed(true)
        .fallback(service_fn(move |request: Request<Body>| {
            let index = Arc::clone(&index);
            async move { Ok::<_, Infallible>(not_a_file(&index, request).await) }
        }));
    let page = ServiceBuilder::new()
        .layer(SetResponseHeaderLayer::overriding(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static(CONTENT_SECURITY_POLICY),
        ))
        .layer(SetResponseHeaderLayer::overriding(
            header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        ))
        .layer(SetResponseHeaderLayer::overriding(
            header::REFERRER_POLICY,
            HeaderValue::from_static("no-referrer"),
        ))
        // Every load asks whether a file changed, so a browser never runs an old page against a
        // server that was just updated.
        .layer(SetResponseHeaderLayer::overriding(
            header::CACHE_CONTROL,
            HeaderValue::from_static("no-cache"),
        ))
        .service(files);
    router.nest_service(PAGE_PATH, page)
}

/// The answer to a request no file of the page answers: its `index.html` for a path without an
/// extension — a screen of the page, reloaded — else the API's JSON 404, or its JSON 405 for any
/// method but GET and HEAD.
async fn not_a_file(index: &Path, request: Request<Body>) -> Response {
    if !matches!(*request.method(), Method::GET | Method::HEAD) {
        return method_not_allowed().await;
    }
    let last_segment = request.uri().path().rsplit('/').next().unwrap_or_default();
    if Path::new(last_segment).extension().is_some() {
        return not_found().await;
    }
    match ServeFile::new(index).oneshot(request).await {
        Ok(response) if response.status() != StatusCode::NOT_FOUND => response.map(Body::new),
        _ => not_found().await,
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use axum::{
        body::{to_bytes, Body, Bytes},
        http::{HeaderMap, Request, StatusCode},
        Router,
    };
    use tower::ServiceExt;

    use super::*;
    use crate::{
        routes::{api_routes::core_app, email_helper::Mailer},
        test_support::{TempDatabase, TempDir},
    };

    const INDEX: &str = "<!DOCTYPE html><title>The page</title>";
    const SCRIPT: &str = "console.log('page');";
    const WASM: &[u8] = b"\0asm\x01\0\0\0";
    const MANIFEST: &str = "[]";

    /// The temp folders, kept until the test ends, and the router serving the page.
    struct Served {
        _database: TempDatabase,
        dir: TempDir,
        app: Router,
    }

    /// A page as a Flutter web build lays it out, beside a file outside it, served through the
    /// whole router; `mounted` false serves none.
    fn served(mounted: bool) -> Served {
        let dir = TempDir::new();
        let page = dir.path().join("admin");
        fs::create_dir_all(page.join("canvaskit")).unwrap();
        fs::create_dir_all(page.join("assets")).unwrap();
        fs::write(page.join("index.html"), INDEX).unwrap();
        fs::write(page.join("main.dart.js"), SCRIPT).unwrap();
        fs::write(page.join("canvaskit").join("canvaskit.wasm"), WASM).unwrap();
        fs::write(page.join("assets").join("FontManifest.json"), MANIFEST).unwrap();
        fs::write(dir.path().join("secret.txt"), "outside the page").unwrap();

        let database = TempDatabase::open();
        let app = with_admin_page(
            core_app(database.core_state(Mailer::Disabled)),
            mounted.then_some(page.as_path()),
        );
        Served {
            _database: database,
            dir,
            app,
        }
    }

    async fn call(app: &Router, request: Request<Body>) -> (StatusCode, HeaderMap, Bytes) {
        let response = app.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let headers = response.headers().clone();
        let body = to_bytes(response.into_body(), 1 << 20).await.unwrap();
        (status, headers, body)
    }

    fn request(method: &str, uri: &str) -> Request<Body> {
        Request::builder()
            .method(method)
            .uri(uri)
            .body(Body::empty())
            .unwrap()
    }

    async fn get(app: &Router, uri: &str) -> (StatusCode, HeaderMap, Bytes) {
        call(app, request("GET", uri)).await
    }

    fn header<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
        headers.get(name).map(|value| value.to_str().unwrap())
    }

    fn assert_page_headers(headers: &HeaderMap, uri: &str) {
        assert_eq!(
            header(headers, "content-security-policy"),
            Some(
                "default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; \
                 style-src 'self' 'unsafe-inline'; object-src 'none'; base-uri 'self'; \
                 form-action 'self'; frame-ancestors 'none'"
            ),
            "{uri}"
        );
        assert_eq!(
            header(headers, "x-content-type-options"),
            Some("nosniff"),
            "{uri}"
        );
        assert_eq!(
            header(headers, "referrer-policy"),
            Some("no-referrer"),
            "{uri}"
        );
        assert_eq!(header(headers, "cache-control"), Some("no-cache"), "{uri}");
    }

    fn assert_json_error(body: &Bytes, key: &str, uri: &str) {
        let answer: serde_json::Value = serde_json::from_slice(body).unwrap();
        assert_eq!(answer, serde_json::json!({ "error": key }), "{uri}");
    }

    #[tokio::test]
    async fn the_page_answers_its_index_with_its_headers_at_admin_with_or_without_a_slash() {
        let served = served(true);

        for uri in ["/admin", "/admin/", "/admin/index.html"] {
            let (status, headers, body) = get(&served.app, uri).await;

            assert_eq!(status, StatusCode::OK, "{uri}");
            assert_eq!(&body[..], INDEX.as_bytes(), "{uri}");
            assert_eq!(header(&headers, "content-type"), Some("text/html"), "{uri}");
            assert_page_headers(&headers, uri);
        }
    }

    #[tokio::test]
    async fn the_page_s_files_answer_with_their_types_and_headers() {
        let served = served(true);

        for (uri, content_type, contents) in [
            ("/admin/main.dart.js", "text/javascript", SCRIPT.as_bytes()),
            ("/admin/canvaskit/canvaskit.wasm", "application/wasm", WASM),
            (
                "/admin/assets/FontManifest.json",
                "application/json",
                MANIFEST.as_bytes(),
            ),
        ] {
            let (status, headers, body) = get(&served.app, uri).await;

            assert_eq!(status, StatusCode::OK, "{uri}");
            assert_eq!(&body[..], contents, "{uri}");
            assert_eq!(
                header(&headers, "content-type"),
                Some(content_type),
                "{uri}"
            );
            assert_page_headers(&headers, uri);
        }
    }

    #[tokio::test]
    async fn a_screen_of_the_page_reloaded_answers_its_index() {
        let served = served(true);

        for uri in [
            "/admin/users",
            "/admin/manage/libraries",
            "/admin/users/",
            "/admin/assets",
            "/admin/canvaskit/",
        ] {
            let (status, headers, body) = get(&served.app, uri).await;

            assert_eq!(status, StatusCode::OK, "{uri}");
            assert_eq!(&body[..], INDEX.as_bytes(), "{uri}");
            assert_eq!(header(&headers, "content-type"), Some("text/html"), "{uri}");
            assert_page_headers(&headers, uri);
        }
    }

    #[tokio::test]
    async fn a_missing_file_answers_the_json_404_with_the_page_s_headers() {
        let served = served(true);

        for uri in [
            "/admin/missing.js",
            "/admin/canvaskit/missing.wasm",
            "/admin/users/main.dart.js",
        ] {
            let (status, headers, body) = get(&served.app, uri).await;

            assert_eq!(status, StatusCode::NOT_FOUND, "{uri}");
            assert_eq!(
                header(&headers, "content-type"),
                Some("application/json"),
                "{uri}"
            );
            assert_json_error(&body, "not_found", uri);
            assert_page_headers(&headers, uri);
        }
    }

    #[tokio::test]
    async fn a_page_whose_index_went_missing_answers_the_json_404() {
        let served = served(true);
        fs::remove_file(served.dir.path().join("admin").join("index.html")).unwrap();

        for uri in ["/admin", "/admin/", "/admin/users"] {
            let (status, headers, body) = get(&served.app, uri).await;

            assert_eq!(status, StatusCode::NOT_FOUND, "{uri}");
            assert_json_error(&body, "not_found", uri);
            assert_page_headers(&headers, uri);
        }
    }

    #[tokio::test]
    async fn a_path_out_of_the_page_s_folder_reads_nothing_outside_it() {
        let served = served(true);
        assert!(served.dir.path().join("secret.txt").is_file());

        for uri in [
            "/admin/../secret.txt",
            "/admin/..%2fsecret.txt",
            "/admin/assets/..%2F..%2Fsecret.txt",
            "/admin/%2e%2e/secret.txt",
        ] {
            let (status, _, body) = get(&served.app, uri).await;

            assert_eq!(status, StatusCode::NOT_FOUND, "{uri}");
            assert_json_error(&body, "not_found", uri);
        }
    }

    #[tokio::test]
    async fn only_get_and_head_are_answered_any_other_method_gets_the_json_405() {
        let served = served(true);

        for method in ["POST", "PUT", "PATCH", "DELETE", "OPTIONS"] {
            for uri in ["/admin", "/admin/", "/admin/main.dart.js", "/admin/users"] {
                let (status, headers, body) = call(&served.app, request(method, uri)).await;

                assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED, "{method} {uri}");
                assert_json_error(&body, "method_not_allowed", uri);
                assert_page_headers(&headers, uri);
            }
        }

        for uri in ["/admin/", "/admin/main.dart.js", "/admin/users"] {
            let (status, headers, body) = call(&served.app, request("HEAD", uri)).await;

            assert_eq!(status, StatusCode::OK, "HEAD {uri}");
            assert!(body.is_empty(), "HEAD {uri}");
            assert!(headers.contains_key("content-type"), "HEAD {uri}");
            assert_page_headers(&headers, uri);
        }
    }

    #[tokio::test]
    async fn nothing_under_admin_redirects() {
        let served = served(true);

        for uri in [
            "/admin",
            "/admin/",
            "/admin/assets",
            "/admin/canvaskit",
            "/admin/users/",
            "/admin/missing/",
        ] {
            let (status, headers, _) = get(&served.app, uri).await;

            assert!(!status.is_redirection(), "{uri}: {status}");
            assert!(!headers.contains_key("location"), "{uri}");
        }
    }

    #[tokio::test]
    async fn an_unchanged_file_is_answered_304_once_the_browser_names_its_etag() {
        let served = served(true);

        for uri in ["/admin/main.dart.js", "/admin/", "/admin/users"] {
            let (_, headers, _) = get(&served.app, uri).await;
            let etag = header(&headers, "etag").expect("an ETag").to_string();

            let revalidated = Request::get(uri)
                .header("if-none-match", &etag)
                .body(Body::empty())
                .unwrap();
            let (status, headers, body) = call(&served.app, revalidated).await;

            assert_eq!(status, StatusCode::NOT_MODIFIED, "{uri}");
            assert!(body.is_empty(), "{uri}");
            assert_page_headers(&headers, uri);
        }
    }

    #[tokio::test]
    async fn the_api_s_answers_carry_none_of_the_page_s_headers() {
        let served = served(true);

        for uri in [
            "/health",
            "/api/v1/locales",
            "/api/v1/nothing",
            "/administrator",
            "/adminx/index.html",
        ] {
            let (_, headers, _) = get(&served.app, uri).await;

            for name in [
                "content-security-policy",
                "x-content-type-options",
                "referrer-policy",
            ] {
                assert!(!headers.contains_key(name), "{uri}: {name}");
            }
        }
        let (status, _, body) = get(&served.app, "/administrator").await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_json_error(&body, "not_found", "/administrator");
    }

    #[tokio::test]
    async fn without_a_page_admin_answers_the_api_s_json_404() {
        let served = served(false);

        for uri in ["/admin", "/admin/", "/admin/index.html", "/admin/users"] {
            let (status, headers, body) = get(&served.app, uri).await;

            assert_eq!(status, StatusCode::NOT_FOUND, "{uri}");
            assert_json_error(&body, "not_found", uri);
            assert!(!headers.contains_key("content-security-policy"), "{uri}");
        }
    }
}
