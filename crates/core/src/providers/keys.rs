//! The keys an admin gives the providers that answer only with one: checked as they are given,
//! sealed for the database, and opened only to be sent to their provider.

use std::fmt;

use axum::http::StatusCode;
use thiserror::Error;

use crate::{error_types::ModuleError, sealed::Sealer};

// Changing the string makes every stored key unreadable.
const KEY_CONTEXT: &str = "bookserver_backend 2026-11-30 metadata provider keys at rest";

/// Far above any provider's key — TMDB's longest, a signed token, has under 300 characters — and
/// low enough that a pasted page isn't taken for one.
const MOST_KEY_CHARS: usize = 1000;

/// An admin setting or removing a provider's key.
#[derive(Error, Debug)]
pub enum KeyError {
    #[error("No provider of this name takes a key")]
    NoKeyedProvider,
    #[error("A provider's key is 1 to 1000 printable ASCII characters")]
    Invalid,
    #[error("A provider's key could not be sealed")]
    NotSealed,
}

impl ModuleError for KeyError {
    fn status_and_key(&self) -> (StatusCode, &'static str) {
        match self {
            KeyError::NoKeyedProvider => (StatusCode::NOT_FOUND, "not_found"),
            KeyError::Invalid => (StatusCode::BAD_REQUEST, "invalid_provider_key"),
            KeyError::NotSealed => (StatusCode::INTERNAL_SERVER_ERROR, "internal_error"),
        }
    }
}

/// A provider's key as an admin gave it, trimmed: 1 to `MOST_KEY_CHARS` printable ASCII
/// characters. No `Debug` and no `Serialize`: it is a secret, never logged or answered.
pub struct ProviderKey(String);

impl ProviderKey {
    /// `given`, trimmed, when it can be a key; else `Invalid`.
    pub fn new(given: &str) -> Result<Self, KeyError> {
        let key = given.trim();
        let printable = key.bytes().all(|byte| (b' '..=b'~').contains(&byte));
        if printable && (1..=MOST_KEY_CHARS).contains(&key.len()) {
            Ok(ProviderKey(key.to_string()))
        } else {
            Err(KeyError::Invalid)
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// A provider's key as it is stored, sealed. Its `Debug` shows nothing of it.
#[derive(Clone)]
pub struct SealedKey(String);

impl SealedKey {
    pub fn new(stored: String) -> Self {
        SealedKey(stored)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for SealedKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("SealedKey(..)")
    }
}

/// Seals provider keys for the database and opens them for a request, under a key derived from
/// the server's signing key. Its `Debug` shows nothing of the key it holds.
#[derive(Clone)]
pub struct ProviderKeyCipher(Sealer);

impl fmt::Debug for ProviderKeyCipher {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("ProviderKeyCipher(..)")
    }
}

impl ProviderKeyCipher {
    pub fn from_signing_key(signing_key: &[u8; 32]) -> Self {
        ProviderKeyCipher(Sealer::new(signing_key, KEY_CONTEXT))
    }

    /// `key` as it is stored for `provider`.
    pub fn seal(&self, provider: &str, key: &ProviderKey) -> Result<String, KeyError> {
        self.0
            .seal(&associated_data(provider), key.0.as_bytes())
            .map_err(|failure| {
                tracing::error!("a key for {provider} can't be sealed: {failure:?}");
                KeyError::NotSealed
            })
    }

    /// The key stored for `provider`; `None` — which is logged — for a value that was changed,
    /// belongs to another provider, or was sealed under another signing key.
    pub fn open(&self, provider: &str, stored: &str) -> Option<ProviderKey> {
        let key = self
            .0
            .open(&associated_data(provider), stored)
            .and_then(|bytes| String::from_utf8(bytes).ok())
            .and_then(|text| ProviderKey::new(&text).ok());
        if key.is_none() {
            tracing::error!("the key of {provider} does not decrypt; was secrets.toml replaced?");
        }
        key
    }
}

/// Authenticated along with the key, so a key copied into another provider's row doesn't open
/// there.
fn associated_data(provider: &str) -> String {
    format!("provider_key:{provider}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{capture_logs, test_provider_keys as cipher};

    fn key(given: &str) -> ProviderKey {
        ProviderKey::new(given).unwrap()
    }

    #[test]
    fn a_key_is_trimmed_and_1_to_1000_printable_ascii_characters() {
        assert_eq!(key("  abc123  ").as_str(), "abc123");
        assert_eq!(key("a").as_str(), "a");
        assert_eq!(key(&"k".repeat(1000)).as_str(), "k".repeat(1000));
        assert_eq!(key("with space ~!").as_str(), "with space ~!");
        let too_long = "k".repeat(1001);
        for refused in [
            "",
            "   ",
            too_long.as_str(),
            "schlüssel",
            "tab\there",
            "line\nbreak",
        ] {
            assert!(
                matches!(ProviderKey::new(refused), Err(KeyError::Invalid)),
                "{refused:?}"
            );
        }
    }

    #[test]
    fn a_sealed_key_opens_for_its_own_provider_only() {
        let stored = cipher().seal("metron", &key("metron-token")).unwrap();

        assert!(!stored.contains("metron-token"));
        let opened = cipher().open("metron", &stored).unwrap();
        assert_eq!(opened.as_str(), "metron-token");

        let logs = capture_logs(|| {
            assert!(cipher().open("comicvine", &stored).is_none());
        });
        assert!(
            logs.contains("the key of comicvine does not decrypt"),
            "{logs}"
        );
        assert!(!logs.contains("metron-token"), "{logs}");
    }

    #[test]
    fn a_key_sealed_under_another_signing_key_or_for_totp_does_not_open() {
        let stored = cipher().seal("metron", &key("metron-token")).unwrap();

        let other = ProviderKeyCipher::from_signing_key(&[8; 32]);
        assert!(other.open("metron", &stored).is_none());

        let totp_context = Sealer::new(
            &[7; 32],
            "bookserver_backend 2026-11-09 TOTP secrets at rest",
        );
        assert_eq!(totp_context.open("provider_key:metron", &stored), None);
    }

    #[test]
    fn a_key_sealed_before_the_store_moved_to_the_core_still_opens() {
        let stored = "EyIH/nUU6bYFg1RpvmuaHtzLua2NzCHBlgZz5VGzZEtseGkGLT7fRZRV4ifBe4SresGOSw==";

        let opened = cipher().open("metron", stored).unwrap();

        assert_eq!(opened.as_str(), "metron-token");
    }
}
