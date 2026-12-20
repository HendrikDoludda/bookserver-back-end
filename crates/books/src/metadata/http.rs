//! The one HTTP client every provider is asked through, and how a request to a provider goes out
//! and its answer is read.

use std::{error::Error, fmt::Display, time::Duration};

use reqwest::{
    header::{HeaderMap, HeaderValue, RETRY_AFTER, USER_AGENT},
    redirect, Client, RequestBuilder, Response, StatusCode, Url,
};
use serde::Serialize;

use super::{
    contact::Contact, provider_keys::ProviderKey, rate_limit::RateLimit, Caller, KeyPlacement,
    MetadataProvider,
};
use crate::book_errors::MetadataError;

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

/// One provider's address, the client it is reached with, its pace, and the contact its requests
/// name when it asks for one.
#[derive(Debug, Clone)]
pub struct Endpoint {
    provider: MetadataProvider,
    url: String,
    client: Client,
    rate: RateLimit,
    contact: Option<Contact>,
}

impl Endpoint {
    /// `provider` at `url`, its requests at least `interval` apart.
    pub fn new(provider: MetadataProvider, url: &str, client: Client, interval: Duration) -> Self {
        Endpoint {
            provider,
            url: url.to_string(),
            client,
            rate: RateLimit::new(interval),
            contact: None,
        }
    }

    /// The same endpoint, its requests naming `contact` in their User-Agent whenever it is set, and
    /// then going out `interval` apart.
    pub fn with_contact(mut self, contact: &Contact, interval: Duration) -> Self {
        self.rate = self.rate.faster_with(contact, interval);
        self.contact = Some(contact.clone());
        self
    }

    /// The User-Agent its requests carry in place of the client's — the server's name and the
    /// contact as it is set now; `None` for the client's.
    fn user_agent(&self) -> Option<HeaderValue> {
        let (contact, _) = self.contact.as_ref()?.current()?;
        HeaderValue::from_str(&format!("{USER_AGENT_NAME} ({contact})")).ok()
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
        let request = match self.user_agent() {
            Some(user_agent) => request.header(USER_AGENT, user_agent),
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
    pub fn own_user_agent(&self) -> Option<String> {
        self.user_agent()
            .and_then(|value| value.to_str().ok().map(str::to_string))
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
    use crate::test_support::ProviderStub;
    use bookserver_core::test_support::{capture_logs_of, unused_port};
    use flate2::{write::GzEncoder, Compression};
    use reqwest::header::HeaderValue;
    use std::io::Write;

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
        .with_contact(
            &Contact::new(Some("admin@example.org".to_string()), None),
            Duration::from_secs(2),
        );
        let second = first.sharing_turns("https://two.example");
        let start = tokio::time::Instant::now();

        first.rate.take_turn(None).await.unwrap();
        second.rate.take_turn(None).await.unwrap();
        first.rate.take_turn(None).await.unwrap();

        assert_eq!(start.elapsed(), Duration::from_secs(4));
        assert_eq!(second.url, "https://two.example");
        assert_eq!(second.own_user_agent(), first.own_user_agent());
    }

    #[tokio::test(start_paused = true)]
    async fn a_contact_set_while_the_server_runs_is_named_and_quickens_the_next_turn() {
        let contact = Contact::new(None, None);
        let endpoint = Endpoint::new(
            MetadataProvider::Wikidata,
            "https://www.wikidata.org",
            client(TIMEOUT).unwrap(),
            Duration::from_secs(7),
        )
        .with_contact(&contact, Duration::from_secs(1));
        assert_eq!(endpoint.own_user_agent(), None);
        assert_eq!(endpoint.interval(), Duration::from_secs(7));
        let start = tokio::time::Instant::now();

        endpoint.rate.take_turn(None).await.unwrap();
        contact.set_in_app(Some("app@example.org".to_string()));
        endpoint.rate.take_turn(None).await.unwrap();
        endpoint.rate.take_turn(None).await.unwrap();

        assert_eq!(
            start.elapsed(),
            Duration::from_secs(8),
            "the turn taken before still waits 7 s, the one after 1"
        );
        assert_eq!(
            endpoint.own_user_agent().as_deref(),
            Some(concat!(
                "bookserver/",
                env!("CARGO_PKG_VERSION"),
                " (app@example.org)"
            ))
        );
        contact.set_in_app(None);
        assert_eq!(endpoint.own_user_agent(), None);
        assert_eq!(endpoint.interval(), Duration::from_secs(7));
    }

    #[tokio::test]
    async fn each_request_names_the_contact_as_it_is_set_when_it_goes_out() {
        let stub = ProviderStub::answering(StatusCode::OK, &[], "{}").await;
        let contact = Contact::new(Some("server@example.org".to_string()), None);
        let endpoint = endpoint(MetadataProvider::OpenLibrary, &stub.url)
            .with_contact(&contact, Duration::ZERO);

        endpoint.get_json("/a", &[], Caller::Admin).await.unwrap();
        contact.set_in_app(Some("app@example.org".to_string()));
        endpoint.get_json("/b", &[], Caller::Admin).await.unwrap();

        let agents: Vec<Option<String>> = stub
            .seen()
            .into_iter()
            .map(|request| request.user_agent)
            .collect();
        assert_eq!(
            agents,
            [
                Some(format!("{USER_AGENT_NAME} (server@example.org)")),
                Some(format!("{USER_AGENT_NAME} (app@example.org)")),
            ]
        );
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

    fn gzipped(bytes: &[u8]) -> Vec<u8> {
        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(bytes).unwrap();
        encoder.finish().unwrap()
    }

    #[tokio::test]
    async fn every_request_asks_for_a_gzip_compressed_answer() {
        let stub = ProviderStub::answering(StatusCode::OK, &[], "{}").await;
        let endpoint = endpoint(MetadataProvider::AniList, &stub.url);

        endpoint.get_json("/a", &[], Caller::Admin).await.unwrap();
        endpoint
            .post_json("/b", &serde_json::json!({}), Caller::Admin)
            .await
            .unwrap();

        let asked: Vec<Option<String>> = stub
            .seen()
            .into_iter()
            .map(|request| request.accept_encoding)
            .collect();
        assert_eq!(asked, [Some("gzip".to_string()), Some("gzip".to_string())]);
    }

    #[tokio::test]
    async fn a_gzip_compressed_answer_is_read_unpacked() {
        let json = r#"{"search":[{"id":"Q190192","label":"Dune"}]}"#;
        let stub = ProviderStub::answering(
            StatusCode::OK,
            &[("content-encoding", "gzip")],
            gzipped(json.as_bytes()),
        )
        .await;

        let (status, body) = endpoint(MetadataProvider::Wikidata, &stub.url)
            .get_json("/w/api.php", &[], Caller::Admin)
            .await
            .unwrap();

        assert_eq!(status, StatusCode::OK);
        assert_eq!(body, json.as_bytes());
    }

    #[tokio::test]
    async fn a_small_gzip_answer_is_capped_by_its_unpacked_size() {
        for (unpacked, read) in [(MAX_ANSWER_BYTES, true), (MAX_ANSWER_BYTES + 1, false)] {
            let packed = gzipped(&vec![0; unpacked]);
            assert!(packed.len() < MAX_ANSWER_BYTES / 100, "{}", packed.len());
            let stub =
                ProviderStub::answering(StatusCode::OK, &[("content-encoding", "gzip")], packed)
                    .await;

            let (result, logs) = capture_logs_of(
                endpoint(MetadataProvider::Wikidata, &stub.url).get_json("/", &[], Caller::Admin),
            )
            .await;

            if read {
                assert_eq!(result.unwrap().1.len(), unpacked);
            } else {
                assert!(matches!(result, Err(MetadataError::ProviderUnavailable)));
                assert!(
                    logs.contains(&format!(
                        "wikidata is unavailable: its answer is longer than {MAX_ANSWER_BYTES} \
                         bytes"
                    )),
                    "{logs}"
                );
            }
        }
    }

    #[tokio::test]
    async fn an_answer_that_says_gzip_but_isnt_is_the_provider_being_unavailable() {
        let stub =
            ProviderStub::answering(StatusCode::OK, &[("content-encoding", "gzip")], "{}").await;

        let (result, logs) = capture_logs_of(
            endpoint(MetadataProvider::Wikidata, &stub.url).get_json("/", &[], Caller::Admin),
        )
        .await;

        assert!(matches!(result, Err(MetadataError::ProviderUnavailable)));
        assert!(logs.contains("wikidata is unavailable"), "{logs}");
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
