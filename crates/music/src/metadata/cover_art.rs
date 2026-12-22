//! The Cover Art Archive's front covers of MusicBrainz's releases. The archive answers a cover's
//! address with a redirect to where the picture lies on archive.org, so its client follows
//! redirects, unlike the providers' — but only over HTTPS, and only to the archive's own hosts.

use std::time::Duration;

use reqwest::{redirect, Client, Url};

use super::ReleaseId;
use bookserver_core::providers::{
    cover::{FetchedCover, FetchedCoverError},
    http::{self, CONNECT_TIMEOUT, USER_AGENT_NAME},
};

/// Where the archive answers.
pub const COVER_ORIGIN: &str = "https://coverartarchive.org";

/// Where the archive's redirects lead: archive.org, then one of its storage servers.
const ARCHIVE_HOST: &str = "archive.org";

/// The archive redirects once, archive.org once more to the server that holds the file; one
/// spare.
const MAX_REDIRECTS: usize = 3;

/// The Cover Art Archive, and the client its covers are fetched with.
#[derive(Debug, Clone)]
pub struct CoverArt {
    origin: String,
    client: Client,
}

/// Where a cover's redirects may lead: each over `scheme`, to `origin_host`, or to `archive_host`
/// or a host under it.
#[derive(Debug, Clone)]
struct Trusted {
    scheme: &'static str,
    origin_host: String,
    archive_host: String,
}

impl Trusted {
    /// Whether the redirect to `url`, the `hop`th of its request, is followed; why not, when it
    /// isn't.
    fn follows(&self, url: &Url, hop: usize) -> Result<(), String> {
        if hop > MAX_REDIRECTS {
            return Err(format!("more than {MAX_REDIRECTS} redirects"));
        }
        if url.scheme() != self.scheme {
            return Err(format!(
                "a redirect to {}, which isn't {}",
                url, self.scheme
            ));
        }
        let host = url.host_str().unwrap_or_default();
        let archive = host == self.archive_host
            || host
                .strip_suffix(&self.archive_host)
                .is_some_and(|above| above.ends_with('.'));
        if host == self.origin_host || archive {
            Ok(())
        } else {
            Err(format!("a redirect to {url}, off the archive's hosts"))
        }
    }
}

impl CoverArt {
    /// The Cover Art Archive, giving up on a request after `timeout`.
    pub fn new(timeout: Duration) -> reqwest::Result<Self> {
        let trusted = Trusted {
            scheme: "https",
            origin_host: "coverartarchive.org".to_string(),
            archive_host: ARCHIVE_HOST.to_string(),
        };
        Self::trusting(COVER_ORIGIN, trusted, timeout)
    }

    /// A stand-in at `origin`, over plain HTTP, whose redirects may lead to its own host or to
    /// `archive_host`.
    #[cfg(test)]
    pub fn at(origin: &str, archive_host: &str, timeout: Duration) -> reqwest::Result<Self> {
        let host = Url::parse(origin)
            .ok()
            .and_then(|url| url.host_str().map(str::to_string))
            .expect("a stand-in's origin has a host");
        let trusted = Trusted {
            scheme: "http",
            origin_host: host,
            archive_host: archive_host.to_string(),
        };
        Self::trusting(origin, trusted, timeout)
    }

    fn trusting(origin: &str, trusted: Trusted, timeout: Duration) -> reqwest::Result<Self> {
        let policy = redirect::Policy::custom(move |attempt| {
            // `previous` holds the request's own address, then each redirect's before this one.
            match trusted.follows(attempt.url(), attempt.previous().len()) {
                Ok(()) => attempt.follow(),
                Err(why) => attempt.error(why),
            }
        });
        let client = Client::builder()
            .redirect(policy)
            .connect_timeout(CONNECT_TIMEOUT.min(timeout))
            .timeout(timeout)
            .user_agent(USER_AGENT_NAME)
            .build()?;
        Ok(CoverArt {
            origin: origin.to_string(),
            client,
        })
    }

    /// The address of the release `id`'s small front cover, for an admin's app to show beside
    /// the release.
    pub fn thumbnail(&self, id: &ReleaseId) -> String {
        format!("{}/release/{id}/front-250", self.origin)
    }

    /// The release `id`'s front cover, 500 pixels wide, fetched and checked. `None`, logged, when
    /// the release has none, or it can't be fetched, is over `MAX_COVER_BYTES`, or is no JPEG,
    /// PNG or WebP.
    pub async fn front(&self, id: &ReleaseId) -> Option<FetchedCover> {
        let url = format!("{}/release/{id}/front-500", self.origin);
        let fetched = match self.client.get(&url).send().await {
            Ok(response) => FetchedCover::read(response).await,
            Err(err) => Err(FetchedCoverError::RequestFailed(http::causes(&err))),
        };
        match fetched {
            Ok(cover) => Some(cover),
            Err(FetchedCoverError::Status(404)) => {
                tracing::info!("The Cover Art Archive has no front cover of release {id}");
                None
            }
            Err(err) => {
                tracing::warn!("The Cover Art Archive's cover of release {id} is not kept: {err}");
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use axum::{
        http::{header::LOCATION, StatusCode},
        response::{IntoResponse, Response},
    };
    use std::sync::{Arc, OnceLock};

    use image::ImageFormat;

    use super::*;
    use bookserver_core::test_support::{capture_logs_of, encoded_image, ProviderStub};

    const RELEASE: &str = "c2b6e1a4-1b4f-4c1e-9d4b-7b2c1e0f3a5d";

    fn release() -> ReleaseId {
        ReleaseId::parse(RELEASE).unwrap()
    }

    fn archive() -> Trusted {
        Trusted {
            scheme: "https",
            origin_host: "coverartarchive.org".to_string(),
            archive_host: ARCHIVE_HOST.to_string(),
        }
    }

    fn url(text: &str) -> Url {
        Url::parse(text).unwrap()
    }

    #[test]
    fn a_redirect_is_followed_over_https_to_the_archive_and_archive_org_alone() {
        let trusted = archive();
        for followed in [
            "https://coverartarchive.org/release/x/front-500",
            "https://archive.org/download/mbid-x/mbid-x-1_thumb500.jpg",
            "https://ia800204.us.archive.org/12/items/mbid-x/mbid-x-1_thumb500.jpg",
            "https://s3.us.archive.org/mbid-x/1.jpg",
        ] {
            assert_eq!(trusted.follows(&url(followed), 1), Ok(()), "{followed}");
        }
        for refused in [
            "http://archive.org/download/mbid-x/1.jpg",
            "http://ia800204.us.archive.org/1.jpg",
            "https://evil.example/archive.org/1.jpg",
            "https://notarchive.org/1.jpg",
            "https://archive.org.evil.example/1.jpg",
            "https://coverartarchive.org.evil.example/1.jpg",
            "ftp://archive.org/1.jpg",
        ] {
            assert!(trusted.follows(&url(refused), 1).is_err(), "{refused}");
        }
        let fine = url("https://archive.org/1.jpg");
        assert_eq!(trusted.follows(&fine, MAX_REDIRECTS), Ok(()));
        assert!(trusted.follows(&fine, MAX_REDIRECTS + 1).is_err());
    }

    #[test]
    fn a_thumbnail_is_the_releases_front_250() {
        let art = CoverArt::new(Duration::from_secs(5)).unwrap();

        assert_eq!(
            art.thumbnail(&release()),
            format!("https://coverartarchive.org/release/{RELEASE}/front-250")
        );
    }

    fn redirect_to(location: &str) -> Response {
        (StatusCode::TEMPORARY_REDIRECT, [(LOCATION, location)]).into_response()
    }

    /// The archive's stand-in: `/release/…/front-500` redirects through `hops` more redirects of
    /// its own, then to what `target` makes of the stand-in's port — the picture's address.
    async fn archive_stub(
        hops: usize,
        target: fn(u16) -> String,
        picture: Vec<u8>,
    ) -> ProviderStub {
        let port: Arc<OnceLock<u16>> = Arc::default();
        let known = Arc::clone(&port);
        let stub = ProviderStub::routing(move |uri| {
            let hop = match uri.strip_prefix("/download/") {
                Some(hop) => hop.parse::<usize>().unwrap() + 1,
                None if uri.ends_with("/front-500") => 0,
                None if uri == "/picture.png" => {
                    return (StatusCode::OK, picture.clone()).into_response();
                }
                None => return StatusCode::NOT_FOUND.into_response(),
            };
            if hop < hops {
                redirect_to(&format!("/download/{hop}"))
            } else {
                redirect_to(&target(*known.get().unwrap()))
            }
        })
        .await;
        port.set(Url::parse(&stub.url).unwrap().port().unwrap())
            .unwrap();
        stub
    }

    /// The picture on the stand-in, reached by another of its names: the archive's storage host.
    fn on_storage_host(port: u16) -> String {
        format!("http://localhost:{port}/picture.png")
    }

    #[tokio::test]
    async fn a_front_cover_is_fetched_through_the_archives_redirects_to_its_storage_host() {
        let picture = encoded_image(ImageFormat::Png, 4, 4);
        let stub = archive_stub(2, on_storage_host, picture).await;
        let art = CoverArt::at(&stub.url, "localhost", Duration::from_secs(5)).unwrap();

        let cover = art.front(&release()).await;

        assert!(cover.is_some());
        let paths: Vec<String> = stub.seen().into_iter().map(|seen| seen.uri).collect();
        assert_eq!(
            paths,
            [
                format!("/release/{RELEASE}/front-500"),
                "/download/0".to_string(),
                "/download/1".to_string(),
                "/picture.png".to_string(),
            ]
        );
    }

    #[tokio::test]
    async fn a_redirect_off_the_archive_or_past_three_hops_fetches_nothing_and_is_logged() {
        let picture = encoded_image(ImageFormat::Png, 4, 4);
        let off_host = archive_stub(
            0,
            |_| "http://evil.example/picture.png".to_string(),
            picture.clone(),
        )
        .await;
        // Three redirects of the stand-in's own, then the picture's: four in all.
        let too_many = archive_stub(3, on_storage_host, picture).await;

        for (stub, refused) in [
            (&off_host, "off the archive's hosts"),
            (&too_many, "more than 3 redirects"),
        ] {
            let art = CoverArt::at(&stub.url, "localhost", Duration::from_secs(5)).unwrap();

            let (cover, logs) = capture_logs_of(art.front(&release())).await;

            assert!(cover.is_none(), "{refused}");
            assert!(logs.contains(refused), "{refused}: {logs}");
            assert!(
                stub.seen().iter().all(|seen| seen.uri != "/picture.png"),
                "{refused}"
            );
        }
    }

    #[tokio::test]
    async fn a_release_without_a_cover_or_with_one_that_is_no_picture_keeps_none() {
        let missing = ProviderStub::answering(StatusCode::NOT_FOUND, &[], "").await;
        let text = ProviderStub::answering(StatusCode::OK, &[], "not a picture").await;

        for stub in [missing, text] {
            let art = CoverArt::at(&stub.url, "localhost", Duration::from_secs(5)).unwrap();

            assert!(art.front(&release()).await.is_none());
        }
    }
}
