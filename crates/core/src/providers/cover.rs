//! A provider's cover picture: fetched only from the provider's own image host, and kept in the
//! cover folder.

use imagesize::ImageType;
use reqwest::{Client, Response, Url};
use thiserror::Error;

use super::http;
use crate::scanner::cover_image_retriever::{Covers, NamingGuard};

/// Far above AniList's largest covers (some 600 kB), so a host gone wrong can't fill the
/// server's memory.
pub const MAX_COVER_BYTES: usize = 10 * 1024 * 1024;

/// Why a provider's cover wasn't fetched. Only logged: the entry is merged without it.
#[derive(Error, Debug)]
pub enum FetchedCoverError {
    #[error("its address isn't an https one on the provider's image host")]
    OffImageHost,
    #[error("the request failed: {0}")]
    RequestFailed(String),
    #[error("the image host answered {0}")]
    Status(u16),
    #[error("it is larger than a cover may be")]
    TooLarge,
    #[error("it is no JPEG, PNG or WebP")]
    NotAPicture,
}

/// Where one provider's covers are fetched from: every cover address must have the scheme, host
/// and port of `origin`.
#[derive(Debug, Clone)]
pub struct CoverHost {
    /// The name it is logged under.
    provider: &'static str,
    origin: Url,
    client: Client,
}

impl CoverHost {
    /// `provider`'s covers, fetched from `origin` with `client`.
    ///
    /// # Panics
    /// When `origin` is no address: it is a constant, or a test's stand-in.
    pub fn new(provider: &'static str, origin: &str, client: Client) -> Self {
        CoverHost {
            provider,
            origin: Url::parse(origin).expect("a cover origin is an address"),
            client,
        }
    }

    /// The image host's scheme, host and port, as an address starts with them.
    pub fn origin(&self) -> String {
        self.origin.origin().ascii_serialization()
    }

    /// Whether `cover_url` has the image host's scheme, host and port.
    pub fn hosts(&self, cover_url: &str) -> bool {
        on_origin(cover_url, &self.origin).is_some()
    }

    /// The cover at `cover_url`, fetched and checked. `None`, logged, when the address lies off
    /// the image host, or the picture can't be fetched, is over `MAX_COVER_BYTES`, or is no JPEG,
    /// PNG or WebP.
    pub async fn fetch(&self, cover_url: &str) -> Option<FetchedCover> {
        match self.fetch_checked(cover_url).await {
            Ok(cover) => Some(cover),
            Err(err) => {
                tracing::warn!("{}'s cover {cover_url:?} is not kept: {err}", self.provider);
                None
            }
        }
    }

    async fn fetch_checked(&self, cover_url: &str) -> Result<FetchedCover, FetchedCoverError> {
        let url = on_origin(cover_url, &self.origin).ok_or(FetchedCoverError::OffImageHost)?;
        let response = self
            .client
            .get(url)
            .send()
            .await
            .map_err(|err| FetchedCoverError::RequestFailed(http::causes(&err)))?;
        FetchedCover::read(response).await
    }
}

/// A provider's cover, fetched and found to be a JPEG, PNG or WebP; not written yet.
pub struct FetchedCover {
    image: Vec<u8>,
    extension: &'static str,
}

impl FetchedCover {
    /// The picture `response` answered, checked: refused for a status other than success, a body
    /// over `MAX_COVER_BYTES`, or one that is no JPEG, PNG or WebP.
    pub async fn read(response: Response) -> Result<FetchedCover, FetchedCoverError> {
        let status = response.status();
        if !status.is_success() {
            return Err(FetchedCoverError::Status(status.as_u16()));
        }
        let image = http::body_up_to(response, MAX_COVER_BYTES)
            .await
            .map_err(|err| FetchedCoverError::RequestFailed(http::causes(&err)))?
            .ok_or(FetchedCoverError::TooLarge)?;
        tokio::task::spawn_blocking(move || {
            picture_extension(&image).map(|extension| FetchedCover { image, extension })
        })
        .await
        .ok()
        .flatten()
        .ok_or(FetchedCoverError::NotAPicture)
    }

    /// Writes it to `covers` under the hash of its bytes; its file name. `naming` is held until a
    /// row names the file. `None`, logged, when the file can't be written.
    pub async fn write(self, covers: &Covers, naming: &NamingGuard) -> Option<String> {
        let (covers, naming) = (covers.clone(), naming.clone());
        let written = tokio::task::spawn_blocking(move || {
            covers.write_named_by_hash(&self.image, self.extension, &naming)
        })
        .await;
        match written {
            Ok(Ok(name)) => Some(name),
            Ok(Err(err)) => {
                tracing::error!("A fetched cover can't be written: {err}");
                None
            }
            Err(err) => {
                tracing::error!("Writing a fetched cover panicked: {err}");
                None
            }
        }
    }
}

/// `cover_url` once it has `origin`'s scheme, host and port.
fn on_origin(cover_url: &str, origin: &Url) -> Option<Url> {
    Url::parse(cover_url)
        .ok()
        .filter(|url| url.origin() == origin.origin())
}

/// The extension of the JPEG, PNG or WebP `image` is, once its header can be read.
fn picture_extension(image: &[u8]) -> Option<&'static str> {
    let extension = match imagesize::image_type(image).ok()? {
        ImageType::Jpeg => "jpg",
        ImageType::Png => "png",
        ImageType::Webp => "webp",
        _ => return None,
    };
    // A file's first bytes alone could be anything's: its header is read too.
    imagesize::blob_size(image).ok().map(|_| extension)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{capture_logs_of, encoded_image, ProviderStub, TempDir};
    use axum::http::StatusCode;
    use image::ImageFormat;
    use std::{fs, path::Path, time::Duration};

    fn covers_in(dir: &TempDir) -> Covers {
        Covers::unmade(dir.path().join("covers"))
    }

    fn host_at(origin: &str) -> CoverHost {
        let client = http::client(Duration::from_secs(5)).unwrap();
        CoverHost::new("anilist", origin, client)
    }

    /// AniList's image host, whose addresses the tests take apart.
    const COVER_ORIGIN: &str = "https://s4.anilist.co";

    fn files_in(folder: &Path) -> Vec<String> {
        let Ok(entries) = fs::read_dir(folder) else {
            return vec![];
        };
        let mut names: Vec<String> = entries
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn a_cover_address_is_taken_only_over_https_on_the_image_host_and_its_port() {
        let anilist = Url::parse(COVER_ORIGIN).unwrap();
        let taken = |url: &str| on_origin(url, &anilist).is_some();

        for accepted in [
            "https://s4.anilist.co/file/anilistcdn/media/manga/cover/large/bx30002-Cul4OeN7bYtn.jpg",
            "https://S4.AniList.co/cover.png",
            "https://s4.anilist.co:443/cover.png",
        ] {
            assert!(taken(accepted), "{accepted}");
        }
        for refused in [
            "http://s4.anilist.co/cover.png",
            "https://s4.anilist.co:8443/cover.png",
            "https://anilist.co/cover.png",
            "https://s5.anilist.co/cover.png",
            "https://s4.anilist.co.example.com/cover.png",
            "https://example.com/?next=https://s4.anilist.co/cover.png",
            "https://127.0.0.1/cover.png",
            "//s4.anilist.co/cover.png",
            "file:///etc/passwd",
            "not an address",
            "",
        ] {
            assert!(!taken(refused), "{refused}");
        }
    }

    #[test]
    fn only_a_jpeg_png_or_webp_whose_header_gives_a_size_is_a_picture() {
        assert_eq!(
            picture_extension(&encoded_image(ImageFormat::Jpeg, 2, 3)),
            Some("jpg")
        );
        assert_eq!(
            picture_extension(&encoded_image(ImageFormat::Png, 2, 3)),
            Some("png")
        );
        assert_eq!(
            picture_extension(&encoded_image(ImageFormat::WebP, 2, 3)),
            Some("webp")
        );

        let png = encoded_image(ImageFormat::Png, 2, 3);
        for (refused, what) in [
            (encoded_image(ImageFormat::Gif, 2, 3), "a GIF"),
            (encoded_image(ImageFormat::Bmp, 2, 3), "a BMP"),
            (b"<html>Not found</html>".to_vec(), "a web page"),
            (png[..12].to_vec(), "a PNG cut off before its size"),
            (vec![], "nothing"),
        ] {
            assert_eq!(picture_extension(&refused), None, "{what}");
        }
    }

    #[tokio::test]
    async fn a_fetched_cover_lands_whole_in_the_cover_folder_under_the_hash_of_its_bytes() {
        let dir = TempDir::new();
        let covers = covers_in(&dir);
        let png = encoded_image(ImageFormat::Png, 2, 3);
        let images = ProviderStub::answering(StatusCode::OK, &[], &png).await;
        let host = host_at(&images.url);

        let fetched = host
            .fetch(&format!("{}/media/bx30002.png", images.url))
            .await
            .expect("a picture");
        assert!(!covers.folder.exists(), "fetching writes nothing");
        let naming = covers.hold_naming().await;
        let name = fetched.write(&covers, &naming).await;

        let expected = format!("{}.png", blake3::hash(&png).to_hex());
        assert_eq!(name.as_deref(), Some(expected.as_str()));
        assert_eq!(fs::read(covers.path_of(&expected)).unwrap(), png);
        assert_eq!(
            files_in(&covers.folder),
            [expected],
            "no temporary file is left"
        );
        assert_eq!(images.requests().len(), 1);
    }

    #[tokio::test]
    async fn a_cover_off_the_image_host_is_never_requested_and_its_refusal_is_logged() {
        let images = ProviderStub::answering(StatusCode::OK, &[], "").await;
        let elsewhere =
            ProviderStub::answering(StatusCode::OK, &[], encoded_image(ImageFormat::Png, 2, 3))
                .await;
        let host = host_at(&images.url);
        let cover_url = format!("{}/cover.png", elsewhere.url);

        let (fetched, logs) = capture_logs_of(host.fetch(&cover_url)).await;

        assert!(fetched.is_none());
        assert!(elsewhere.requests().is_empty());
        assert!(images.requests().is_empty());
        assert!(
            logs.contains(&format!(
                "anilist's cover {cover_url:?} is not kept: its address isn't an https one on \
                 the provider's image host"
            )),
            "{logs}"
        );
    }

    #[tokio::test]
    async fn a_cover_that_is_missing_too_large_or_no_picture_is_refused() {
        // A real picture, padded past the cap: only the cap can refuse it.
        let mut too_large = encoded_image(ImageFormat::Png, 2, 3);
        too_large.resize(MAX_COVER_BYTES + 1, 0);

        for (status, body, expected) in [
            (StatusCode::NOT_FOUND, b"Not Found".to_vec(), "Status(404)"),
            (StatusCode::OK, too_large, "TooLarge"),
            (
                StatusCode::OK,
                b"<html>a login page</html>".to_vec(),
                "NotAPicture",
            ),
        ] {
            let images = ProviderStub::answering(status, &[], body).await;
            let host = host_at(&images.url);

            let refused = host
                .fetch_checked(&format!("{}/cover.png", images.url))
                .await
                .err()
                .expect(expected);

            assert_eq!(format!("{refused:?}"), expected);
        }
    }

    #[tokio::test]
    async fn a_redirect_from_the_image_host_is_not_followed() {
        let elsewhere =
            ProviderStub::answering(StatusCode::OK, &[], encoded_image(ImageFormat::Png, 2, 3))
                .await;
        let location = format!("{}/cover.png", elsewhere.url);
        let images =
            ProviderStub::answering(StatusCode::FOUND, &[("location", location.as_str())], "")
                .await;
        let host = host_at(&images.url);

        let refused = host
            .fetch_checked(&format!("{}/cover.png", images.url))
            .await;

        assert!(matches!(refused, Err(FetchedCoverError::Status(302))));
        assert!(elsewhere.requests().is_empty());
    }
}
