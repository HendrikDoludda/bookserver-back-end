//! The one HTTP client every provider is asked through, and how a request to a provider goes out
//! and its answer is read: one provider's address, its pace and the contact it names.

use std::{error::Error, fmt::Display, time::Duration};

use reqwest::{
    header::{HeaderMap, HeaderValue, LOCATION, RETRY_AFTER, USER_AGENT},
    redirect, Client, RequestBuilder, Response, StatusCode, Url,
};
use serde::Serialize;

use super::{contact::Contact, rate_limit::RateLimit, ProviderError};

/// Long enough for a slow provider, short enough that an admin isn't kept waiting on a dead one.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
pub const TIMEOUT: Duration = Duration::from_secs(20);

/// Far above any real answer — AniList's ten candidates are some 100 kB — so a provider gone
/// wrong can't fill the server's memory.
pub const MAX_ANSWER_BYTES: usize = 2 * 1024 * 1024;

/// When a 429 names no wait in seconds: AniList counts its limit per minute.
const DEFAULT_RETRY_AFTER: Duration = Duration::from_secs(60);

/// An admin's request answers within this, waited or not; an app gives up not much later.
const ADMIN_WAIT: Duration = Duration::from_secs(10);

/// Who waits for a provider's turn, which says how long.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Caller {
    /// An admin's request: it waits at most `ADMIN_WAIT`, else answers `RateLimited`.
    Admin,
    /// The bulk pass: it waits as long as the provider asks.
    BulkPass,
}

impl Caller {
    fn max_wait(self) -> Option<Duration> {
        match self {
            Caller::Admin => Some(ADMIN_WAIT),
            Caller::BulkPass => None,
        }
    }
}

/// Where a provider that answers only with a key takes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyPlacement {
    /// `Authorization: Bearer <key>`.
    Bearer,
    /// A query parameter of this name.
    Query(&'static str),
}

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

/// One provider's address, the client it is reached with, its pace, the contact its requests
/// name when it asks for one, and where it takes a key.
#[derive(Debug, Clone)]
pub struct Endpoint {
    /// The name it is logged and its answers are kept under.
    provider: &'static str,
    url: String,
    client: Client,
    rate: RateLimit,
    contact: Option<Contact>,
    key_placement: Option<KeyPlacement>,
    throttled_by_503: bool,
    max_answer_bytes: usize,
}

impl Endpoint {
    /// `provider` at `url`, its requests at least `interval` apart.
    pub fn new(provider: &'static str, url: &str, client: Client, interval: Duration) -> Self {
        Endpoint {
            provider,
            url: url.to_string(),
            client,
            rate: RateLimit::new(interval),
            contact: None,
            key_placement: None,
            throttled_by_503: false,
            max_answer_bytes: MAX_ANSWER_BYTES,
        }
    }

    /// The same endpoint, taking the key `get_json_with_key` is given at `placement`.
    pub fn taking_key(mut self, placement: KeyPlacement) -> Self {
        self.key_placement = Some(placement);
        self
    }

    /// The same endpoint, a 503 answered as its throttling, as a 429 is.
    pub fn throttled_by_503(mut self) -> Self {
        self.throttled_by_503 = true;
        self
    }

    /// The same endpoint, its answers up to `max_bytes` long in place of `MAX_ANSWER_BYTES`.
    pub fn answering_up_to(mut self, max_bytes: usize) -> Self {
        self.max_answer_bytes = max_bytes;
        self
    }

    /// The name it is logged and its answers are kept under.
    pub fn provider(&self) -> &'static str {
        self.provider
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
    /// and answers the status and the body. A 429 — or a 503 when it is `throttled_by_503` — moves
    /// the provider's next turn to the time it names and answers `RateLimited`; a request that
    /// fails or times out, or an answer that is too long, `Unavailable`.
    pub async fn post_json(
        &self,
        path: &str,
        body: &impl Serialize,
        caller: Caller,
    ) -> Result<(StatusCode, Vec<u8>), ProviderError> {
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
    ) -> Result<(StatusCode, Vec<u8>), ProviderError> {
        let url = self.address(path, query)?;
        self.send(self.client.get(url), caller).await
    }

    /// As `get_json`, answering in place of the body the address the provider redirects to, which
    /// isn't followed; `None` when it names none.
    pub async fn get_redirect(
        &self,
        path: &str,
        query: &[(&str, &str)],
        caller: Caller,
    ) -> Result<(StatusCode, Option<String>), ProviderError> {
        let url = self.address(path, query)?;
        let response = self.respond(self.client.get(url), caller).await?;
        let location = response.headers().get(LOCATION);
        let location = location.and_then(|value| value.to_str().ok().map(str::to_string));
        Ok((response.status(), location))
    }

    /// As `get_json`, with `key` where the provider takes it. A 401 or 403 answers `KeyRefused`;
    /// a provider that takes no key is never sent one, and answers `Unavailable`.
    pub async fn get_json_with_key(
        &self,
        path: &str,
        query: &[(&str, &str)],
        key: &str,
        caller: Caller,
    ) -> Result<(StatusCode, Vec<u8>), ProviderError> {
        let placement = self
            .key_placement
            .ok_or_else(|| self.unavailable::<ProviderError>("it takes no key"))?;
        let mut url = self.address(path, query)?;
        let request = match placement {
            KeyPlacement::Bearer => self.client.get(url).bearer_auth(key),
            KeyPlacement::Query(name) => {
                url.query_pairs_mut().append_pair(name, key);
                self.client.get(url)
            }
        };
        let (status, body) = self.send(request, caller).await?;
        if matches!(status, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) {
            tracing::warn!("{} refused its key with {status}", self.provider);
            return Err(ProviderError::KeyRefused);
        }
        Ok((status, body))
    }

    /// `path` under the provider's address, each of `query` a parameter whose value is encoded
    /// whole.
    fn address(&self, path: &str, query: &[(&str, &str)]) -> Result<Url, ProviderError> {
        let mut url = Url::parse(&format!("{}{path}", self.url)).map_err(|err| {
            self.unavailable::<ProviderError>(format_args!("its address can't be built: {err}"))
        })?;
        if !query.is_empty() {
            url.query_pairs_mut().extend_pairs(query);
        }
        Ok(url)
    }

    async fn send(
        &self,
        request: RequestBuilder,
        caller: Caller,
    ) -> Result<(StatusCode, Vec<u8>), ProviderError> {
        let response = self.respond(request, caller).await?;
        Ok((response.status(), self.read(response).await?))
    }

    /// What the provider answers to `request` once its turn comes, its body not read yet.
    async fn respond(
        &self,
        request: RequestBuilder,
        caller: Caller,
    ) -> Result<Response, ProviderError> {
        self.rate
            .take_turn(caller.max_wait())
            .await
            .map_err(|retry_after| ProviderError::RateLimited { retry_after })?;
        let request = match self.user_agent() {
            Some(user_agent) => request.header(USER_AGENT, user_agent),
            None => request,
        };
        let response = request.send().await.map_err(|err| self.failed(err))?;
        let status = response.status();
        let throttled = status == StatusCode::TOO_MANY_REQUESTS
            || (self.throttled_by_503 && status == StatusCode::SERVICE_UNAVAILABLE);
        if throttled {
            let retry_after = self.rate.defer(retry_after(response.headers()));
            tracing::warn!(
                "{} limits its requests: the next one waits {} s",
                self.provider,
                retry_after.as_secs()
            );
            return Err(ProviderError::RateLimited { retry_after });
        }
        Ok(response)
    }

    /// How far apart its requests go out.
    #[cfg(any(test, feature = "test-support"))]
    pub fn interval(&self) -> Duration {
        self.rate.interval()
    }

    /// Whether its requests wait for `other`'s turns.
    #[cfg(any(test, feature = "test-support"))]
    pub fn shares_turns_with(&self, other: &Endpoint) -> bool {
        self.rate.shares_turns_with(&other.rate)
    }

    /// The User-Agent its requests carry in place of the client's; `None` for the client's.
    #[cfg(any(test, feature = "test-support"))]
    pub fn own_user_agent(&self) -> Option<String> {
        self.user_agent()
            .and_then(|value| value.to_str().ok().map(str::to_string))
    }

    /// Logs why the provider can't be used now, and answers `Unavailable` as the caller's error.
    pub fn unavailable<E: From<ProviderError>>(&self, why: impl Display) -> E {
        tracing::warn!("{} is unavailable: {why}", self.provider);
        ProviderError::Unavailable.into()
    }

    /// The answer's body, read until it ends or passes `max_answer_bytes`.
    async fn read(&self, response: Response) -> Result<Vec<u8>, ProviderError> {
        let max_bytes = self.max_answer_bytes;
        body_up_to(response, max_bytes)
            .await
            .map_err(|err| self.failed(err))?
            .ok_or_else(|| {
                self.unavailable(format_args!("its answer is longer than {max_bytes} bytes"))
            })
    }

    fn failed(&self, err: reqwest::Error) -> ProviderError {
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
            "openlibrary",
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
            "wikidata",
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
        let endpoint = endpoint("openlibrary", &stub.url).with_contact(&contact, Duration::ZERO);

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

    fn endpoint(provider: &'static str, url: &str) -> Endpoint {
        Endpoint::new(
            provider,
            url,
            client(Duration::from_secs(5)).unwrap(),
            Duration::ZERO,
        )
    }

    #[tokio::test]
    async fn metrons_key_goes_only_in_the_authorization_header() {
        let stub = ProviderStub::answering(StatusCode::OK, &[], "{}").await;

        let (status, _) = endpoint("metron", &stub.url)
            .taking_key(KeyPlacement::Bearer)
            .get_json_with_key("/series/", &[("name", "Saga")], "m-token", Caller::Admin)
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

        endpoint("comicvine", &stub.url)
            .taking_key(KeyPlacement::Query("api_key"))
            .get_json_with_key("/search/", &[("query", "Saga")], "cv key&x", Caller::Admin)
            .await
            .unwrap();

        let seen = &stub.seen()[0];
        assert_eq!(seen.authorization, None);
        assert_eq!(seen.uri, "/search/?query=Saga&api_key=cv+key%26x");
    }

    #[tokio::test]
    async fn a_401_or_403_to_a_key_is_its_refusal_and_the_log_never_names_the_key() {
        for (placement, status) in [
            (KeyPlacement::Bearer, StatusCode::UNAUTHORIZED),
            (KeyPlacement::Query("api_key"), StatusCode::FORBIDDEN),
        ] {
            let stub = ProviderStub::answering(status, &[], "").await;

            let (result, logs) = capture_logs_of(
                endpoint("metron", &stub.url)
                    .taking_key(placement)
                    .get_json_with_key("/series/", &[], "secret-key", Caller::Admin),
            )
            .await;

            assert!(
                matches!(result, Err(ProviderError::KeyRefused)),
                "{placement:?}"
            );
            assert!(logs.contains("refused its key"), "{logs}");
            assert!(!logs.contains("secret-key"), "{logs}");
        }
    }

    #[tokio::test]
    async fn a_request_with_a_key_that_fails_logs_no_key() {
        let unreachable = format!("http://127.0.0.1:{}", unused_port());

        let (result, logs) = capture_logs_of(
            endpoint("comicvine", &unreachable)
                .taking_key(KeyPlacement::Query("api_key"))
                .get_json_with_key("/search/", &[], "secret-key", Caller::Admin),
        )
        .await;

        assert!(matches!(result, Err(ProviderError::Unavailable)));
        assert!(logs.contains("comicvine is unavailable"), "{logs}");
        assert!(!logs.contains("secret-key"), "{logs}");
    }

    #[tokio::test]
    async fn a_provider_that_takes_no_key_is_never_sent_one() {
        let stub = ProviderStub::answering(StatusCode::OK, &[], "{}").await;

        let result = endpoint("anilist", &stub.url)
            .get_json_with_key("", &[], "secret-key", Caller::Admin)
            .await;

        assert!(matches!(result, Err(ProviderError::Unavailable)));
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
        let endpoint = endpoint("anilist", &stub.url);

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

        let (status, body) = endpoint("wikidata", &stub.url)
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

            let (result, logs) =
                capture_logs_of(endpoint("wikidata", &stub.url).get_json("/", &[], Caller::Admin))
                    .await;

            if read {
                assert_eq!(result.unwrap().1.len(), unpacked);
            } else {
                assert!(matches!(result, Err(ProviderError::Unavailable)));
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

        let (result, logs) =
            capture_logs_of(endpoint("wikidata", &stub.url).get_json("/", &[], Caller::Admin))
                .await;

        assert!(matches!(result, Err(ProviderError::Unavailable)));
        assert!(logs.contains("wikidata is unavailable"), "{logs}");
    }

    #[tokio::test]
    async fn a_503_is_throttling_only_for_an_endpoint_throttled_by_it_and_defers_its_next_turn() {
        let stub = ProviderStub::answering(
            StatusCode::SERVICE_UNAVAILABLE,
            &[("retry-after", "30")],
            "",
        )
        .await;
        let plain = endpoint("anilist", &stub.url);
        let throttled = endpoint("musicbrainz", &stub.url).throttled_by_503();

        let (status, _) = plain.get_json("/a", &[], Caller::Admin).await.unwrap();
        let refused = throttled.get_json("/b", &[], Caller::Admin).await;
        let waited = throttled.get_json("/c", &[], Caller::Admin).await;

        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert!(matches!(
            refused,
            Err(ProviderError::RateLimited { retry_after }) if retry_after == Duration::from_secs(30)
        ));
        assert!(
            matches!(waited, Err(ProviderError::RateLimited { retry_after }) if retry_after <= Duration::from_secs(30)),
            "the next turn waits for the time the 503 named: {waited:?}"
        );
        assert_eq!(stub.seen().len(), 2, "the third request never went out");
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

    #[tokio::test]
    async fn a_redirect_is_answered_as_the_address_it_names_and_not_followed() {
        let stub = ProviderStub::answering(
            StatusCode::MOVED_PERMANENTLY,
            &[("location", "https://elsewhere.example/shows/5")],
            "null",
        )
        .await;
        let tvmaze = endpoint("tvmaze", &stub.url);

        let (status, address) = tvmaze
            .get_redirect("/lookup", &[("imdb", "tt1&x=y")], Caller::Admin)
            .await
            .unwrap();
        assert_eq!(status, StatusCode::MOVED_PERMANENTLY);
        assert_eq!(
            address.as_deref(),
            Some("https://elsewhere.example/shows/5")
        );
        let seen = stub.seen();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].uri, "/lookup?imdb=tt1%26x%3Dy");

        let stub = ProviderStub::answering(StatusCode::NOT_FOUND, &[], "").await;
        let unknown = endpoint("tvmaze", &stub.url)
            .get_redirect("/lookup", &[], Caller::Admin)
            .await
            .unwrap();
        assert_eq!(unknown, (StatusCode::NOT_FOUND, None));
    }

    #[tokio::test]
    async fn a_provider_with_long_answers_has_a_cap_of_its_own() {
        for (length, read) in [(MAX_ANSWER_BYTES + 1, true), (MAX_ANSWER_BYTES + 2, false)] {
            let stub = ProviderStub::answering(StatusCode::OK, &[], vec![b' '; length]).await;
            let answer = endpoint("tvmaze", &stub.url)
                .answering_up_to(MAX_ANSWER_BYTES + 1)
                .get_json("/", &[], Caller::Admin)
                .await;
            assert_eq!(answer.is_ok(), read, "{length}");
        }
    }
}
