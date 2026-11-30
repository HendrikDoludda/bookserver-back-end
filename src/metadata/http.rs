//! The one HTTP client every provider is asked through, and how a request to a provider goes out
//! and its answer is read.

use std::{error::Error, fmt::Display, time::Duration};

use reqwest::{
    header::{HeaderMap, HeaderValue, RETRY_AFTER, USER_AGENT},
    redirect, Client, RequestBuilder, Response, StatusCode, Url,
};
use serde::Serialize;

use super::{
    provider_keys::ProviderKey, rate_limit::RateLimit, Caller, KeyPlacement, MetadataProvider,
};
use crate::error_types::MetadataError;

/// Long enough for a slow provider, short enough that an admin isn't kept waiting on a dead one.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
pub const TIMEOUT: Duration = Duration::from_secs(20);

/// Far above any real answer — AniList's ten candidates are some 100 kB — so a provider gone
/// wrong can't fill the server's memory.
pub const MAX_ANSWER_BYTES: usize = 2 * 1024 * 1024;

/// When a 429 names no wait in seconds: AniList counts its limit per minute.
const DEFAULT_RETRY_AFTER: Duration = Duration::from_secs(60);

/// How every request to a provider names the server.
pub const USER_AGENT_NAME: &str = concat!("bookserver/", env!("CARGO_PKG_VERSION"));

/// The client every provider is asked through, giving up on a request after `timeout`.
pub fn client(timeout: Duration) -> reqwest::Result<Client> {
    Client::builder()
        // A redirect could lead the request, and what it carries, to a host other than the
        // provider's.
        .redirect(redirect::Policy::none())
        .connect_timeout(CONNECT_TIMEOUT.min(timeout))
        .timeout(timeout)
        .user_agent(USER_AGENT_NAME)
        .build()
}

/// One provider's address, the client it is reached with, its pace, and the User-Agent its
/// requests carry when it isn't the client's.
#[derive(Debug, Clone)]
pub struct Endpoint {
    provider: MetadataProvider,
    url: String,
    client: Client,
    rate: RateLimit,
    user_agent: Option<HeaderValue>,
}

impl Endpoint {
    /// `provider` at `url`, its requests at least `interval` apart.
    pub fn new(provider: MetadataProvider, url: &str, client: Client, interval: Duration) -> Self {
        Endpoint {
            provider,
            url: url.to_string(),
            client,
            rate: RateLimit::new(interval),
            user_agent: None,
        }
    }

    /// The same endpoint, its requests naming `contact` in their User-Agent; `None` leaves it the
    /// client's.
    pub fn with_contact(mut self, contact: Option<&str>) -> Self {
        self.user_agent = contact.and_then(|contact| {
            HeaderValue::from_str(&format!("{USER_AGENT_NAME} ({contact})")).ok()
        });
        self
    }

    /// The same provider at `url`, sharing this endpoint's turns and User-Agent: for a provider
    /// that answers on several hosts but counts their requests together.
    pub fn sharing_turns(&self, url: &str) -> Self {
        Endpoint {
            url: url.to_string(),
            ..self.clone()
        }
    }

    /// Posts `body` as JSON to `path` under the provider's address once the provider's turn comes,
    /// and answers the status and the body. A 429 moves the provider's next turn to the time it
    /// names and answers `RateLimited`; a request that fails or times out, or an answer over
    /// `MAX_ANSWER_BYTES`, `ProviderUnavailable`.
    pub async fn post_json(
        &self,
        path: &str,
        body: &impl Serialize,
        caller: Caller,
    ) -> Result<(StatusCode, Vec<u8>), MetadataError> {
        let url = format!("{}{path}", self.url);
        self.send(self.client.post(url).json(body), caller).await
    }

    /// Asks for `path` under the provider's address with GET, each of `query` a parameter whose
    /// value is encoded whole; answers as `post_json` does.
    pub async fn get_json(
        &self,
        path: &str,
        query: &[(&str, &str)],
        caller: Caller,
    ) -> Result<(StatusCode, Vec<u8>), MetadataError> {
        let url = self.address(path, query)?;
        self.send(self.client.get(url), caller).await
    }

    /// As `get_json`, with `key` where the provider takes it. A 401 or 403 answers
    /// `ProviderKeyRefused`.
    pub async fn get_json_with_key(
        &self,
        path: &str,
        query: &[(&str, &str)],
        key: &ProviderKey,
        caller: Caller,
    ) -> Result<(StatusCode, Vec<u8>), MetadataError> {
        let placement = self
            .provider
            .key_placement()
            .ok_or_else(|| self.unavailable("it takes no key"))?;
        let mut url = self.address(path, query)?;
        let request = match placement {
            KeyPlacement::Bearer => self.client.get(url).bearer_auth(key.as_str()),
            KeyPlacement::Query(name) => {
                url.query_pairs_mut().append_pair(name, key.as_str());
                self.client.get(url)
            }
        };
        let (status, body) = self.send(request, caller).await?;
        if matches!(status, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) {
            tracing::warn!("{} refused its key with {status}", self.provider.as_str());
            return Err(MetadataError::ProviderKeyRefused);
        }
        Ok((status, body))
    }

    /// `path` under the provider's address, each of `query` a parameter whose value is encoded
    /// whole.
    fn address(&self, path: &str, query: &[(&str, &str)]) -> Result<Url, MetadataError> {
        let mut url = Url::parse(&format!("{}{path}", self.url))
            .map_err(|err| self.unavailable(format_args!("its address can't be built: {err}")))?;
        if !query.is_empty() {
            url.query_pairs_mut().extend_pairs(query);
        }
        Ok(url)
    }

    async fn send(
        &self,
        request: RequestBuilder,
        caller: Caller,
    ) -> Result<(StatusCode, Vec<u8>), MetadataError> {
        self.rate
            .take_turn(caller.max_wait())
            .await
            .map_err(|retry_after| MetadataError::RateLimited { retry_after })?;
        let request = match &self.user_agent {
            Some(user_agent) => request.header(USER_AGENT, user_agent.clone()),
            None => request,
        };
        let response = request.send().await.map_err(|err| self.failed(err))?;
        let status = response.status();
        if status == StatusCode::TOO_MANY_REQUESTS {
            let retry_after = self.rate.defer(retry_after(response.headers()));
            tracing::warn!(
                "{} limits its requests: the next one waits {} s",
                self.provider.as_str(),
                retry_after.as_secs()
            );
            return Err(MetadataError::RateLimited { retry_after });
        }
        Ok((status, self.read(response).await?))
    }

    /// How far apart its requests go out.
    #[cfg(test)]
    pub fn interval(&self) -> Duration {
        self.rate.interval()
    }

    /// Whether its requests wait for `other`'s turns.
    #[cfg(test)]
    pub fn shares_turns_with(&self, other: &Endpoint) -> bool {
        self.rate.shares_turns_with(&other.rate)
    }

    /// The User-Agent its requests carry in place of the client's; `None` for the client's.
    #[cfg(test)]
    pub fn own_user_agent(&self) -> Option<&str> {
        self.user_agent
            .as_ref()
            .and_then(|value| value.to_str().ok())
    }

    /// Logs why the provider can't be used now, and answers `ProviderUnavailable`.
    pub fn unavailable(&self, why: impl Display) -> MetadataError {
        tracing::warn!("{} is unavailable: {why}", self.provider.as_str());
        MetadataError::ProviderUnavailable
    }

    /// The answer's body, read until it ends or passes `MAX_ANSWER_BYTES`.
    async fn read(&self, response: Response) -> Result<Vec<u8>, MetadataError> {
        body_up_to(response, MAX_ANSWER_BYTES)
            .await
            .map_err(|err| self.failed(err))?
            .ok_or_else(|| {
                self.unavailable(format_args!(
                    "its answer is longer than {MAX_ANSWER_BYTES} bytes"
                ))
            })
    }

    fn failed(&self, err: reqwest::Error) -> MetadataError {
        // Without its URL: a provider's key can travel in the query string.
        self.unavailable(causes(&err.without_url()))
    }
}

/// The wait a 429 names in whole seconds; `DEFAULT_RETRY_AFTER` when it names none, or a date.
fn retry_after(headers: &HeaderMap) -> Duration {
    headers
        .get(RETRY_AFTER)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.trim().parse().ok())
        .map_or(DEFAULT_RETRY_AFTER, Duration::from_secs)
}

/// The body of `response`, read until it ends; `None` once it passes `max_bytes`, read no further.
pub async fn body_up_to(
    mut response: Response,
    max_bytes: usize,
) -> reqwest::Result<Option<Vec<u8>>> {
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        if body.len() + chunk.len() > max_bytes {
            return Ok(None);
        }
        body.extend_from_slice(&chunk);
    }
    Ok(Some(body))
}

/// `err` and each error it came from, on one line: reqwest's own text alone doesn't say what went
/// wrong.
pub fn causes(err: &dyn Error) -> String {
    let mut text = err.to_string();
    let mut source = err.source();
    while let Some(cause) = source {
        text.push_str(": ");
        text.push_str(&cause.to_string());
        source = cause.source();
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{capture_logs_of, unused_port, ProviderStub};
    use reqwest::header::HeaderValue;

    fn naming(value: &'static str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(RETRY_AFTER, HeaderValue::from_static(value));
        headers
    }

    #[tokio::test(start_paused = true)]
    async fn an_endpoint_sharing_turns_waits_for_the_others_turns_and_names_the_same_contact() {
        let client = client(TIMEOUT).unwrap();
        let first = Endpoint::new(
            MetadataProvider::OpenLibrary,
            "https://one.example",
            client,
            Duration::from_secs(2),
        )
        .with_contact(Some("admin@example.org"));
        let second = first.sharing_turns("https://two.example");
        let start = tokio::time::Instant::now();

        first.rate.take_turn(None).await.unwrap();
        second.rate.take_turn(None).await.unwrap();
        first.rate.take_turn(None).await.unwrap();

        assert_eq!(start.elapsed(), Duration::from_secs(4));
        assert_eq!(second.url, "https://two.example");
        assert_eq!(second.own_user_agent(), first.own_user_agent());
    }

    fn endpoint(provider: MetadataProvider, url: &str) -> Endpoint {
        Endpoint::new(
            provider,
            url,
            client(Duration::from_secs(5)).unwrap(),
            Duration::ZERO,
        )
    }

    fn key(given: &str) -> ProviderKey {
        ProviderKey::new(given).unwrap()
    }

    #[tokio::test]
    async fn metrons_key_goes_only_in_the_authorization_header() {
        let stub = ProviderStub::answering(StatusCode::OK, &[], "{}").await;

        let (status, _) = endpoint(MetadataProvider::Metron, &stub.url)
            .get_json_with_key(
                "/series/",
                &[("name", "Saga")],
                &key("m-token"),
                Caller::Admin,
            )
            .await
            .unwrap();

        assert_eq!(status, StatusCode::OK);
        let seen = &stub.seen()[0];
        assert_eq!(seen.authorization.as_deref(), Some("Bearer m-token"));
        assert_eq!(seen.uri, "/series/?name=Saga");
    }

    #[tokio::test]
    async fn comic_vines_key_goes_only_in_its_api_key_parameter() {
        let stub = ProviderStub::answering(StatusCode::OK, &[], "{}").await;

        endpoint(MetadataProvider::ComicVine, &stub.url)
            .get_json_with_key(
                "/search/",
                &[("query", "Saga")],
                &key("cv key&x"),
                Caller::Admin,
            )
            .await
            .unwrap();

        let seen = &stub.seen()[0];
        assert_eq!(seen.authorization, None);
        assert_eq!(seen.uri, "/search/?query=Saga&api_key=cv+key%26x");
    }

    #[tokio::test]
    async fn a_401_or_403_to_a_key_is_its_refusal_and_the_log_never_names_the_key() {
        for (provider, status) in [
            (MetadataProvider::Metron, StatusCode::UNAUTHORIZED),
            (MetadataProvider::ComicVine, StatusCode::FORBIDDEN),
        ] {
            let stub = ProviderStub::answering(status, &[], "").await;

            let (result, logs) = capture_logs_of(endpoint(provider, &stub.url).get_json_with_key(
                "/series/",
                &[],
                &key("secret-key"),
                Caller::Admin,
            ))
            .await;

            assert!(
                matches!(result, Err(MetadataError::ProviderKeyRefused)),
                "{provider:?}"
            );
            assert!(logs.contains("refused its key"), "{logs}");
            assert!(!logs.contains("secret-key"), "{logs}");
        }
    }

    #[tokio::test]
    async fn a_request_with_a_key_that_fails_logs_no_key() {
        let unreachable = format!("http://127.0.0.1:{}", unused_port());

        let (result, logs) = capture_logs_of(
            endpoint(MetadataProvider::ComicVine, &unreachable).get_json_with_key(
                "/search/",
                &[],
                &key("secret-key"),
                Caller::Admin,
            ),
        )
        .await;

        assert!(matches!(result, Err(MetadataError::ProviderUnavailable)));
        assert!(logs.contains("comicvine is unavailable"), "{logs}");
        assert!(!logs.contains("secret-key"), "{logs}");
    }

    #[tokio::test]
    async fn a_provider_that_takes_no_key_is_never_sent_one() {
        let stub = ProviderStub::answering(StatusCode::OK, &[], "{}").await;

        let result = endpoint(MetadataProvider::AniList, &stub.url)
            .get_json_with_key("", &[], &key("secret-key"), Caller::Admin)
            .await;

        assert!(matches!(result, Err(MetadataError::ProviderUnavailable)));
        assert!(stub.seen().is_empty());
    }

    #[test]
    fn a_429_is_waited_out_for_the_seconds_it_names_or_a_minute() {
        assert_eq!(retry_after(&naming("30")), Duration::from_secs(30));
        assert_eq!(retry_after(&naming(" 7 ")), Duration::from_secs(7));
        assert_eq!(retry_after(&naming("0")), Duration::ZERO);
        for unusable in ["Wed, 21 Oct 2026 07:28:00 GMT", "-5", "1.5", ""] {
            assert_eq!(
                retry_after(&naming(unusable)),
                DEFAULT_RETRY_AFTER,
                "{unusable:?}"
            );
        }
        assert_eq!(retry_after(&HeaderMap::new()), DEFAULT_RETRY_AFTER);
    }
}
