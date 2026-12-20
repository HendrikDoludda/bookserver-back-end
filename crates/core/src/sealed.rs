//! Secrets at rest: sealed with XChaCha20-Poly1305 under a key derived from the server's signing
//! key, one key for each kind of secret.

use base64::{engine::general_purpose::STANDARD, Engine};
use chacha20poly1305::{
    aead::{Aead, Payload},
    Key, KeyInit, XChaCha20Poly1305, XNonce,
};
use rand::{rngs::SysRng, TryRng};

pub const NONCE_BYTES: usize = 24;
pub const TAG_BYTES: usize = 16;

/// Seals and opens the secrets of one kind. No `Debug`: it holds a key.
#[derive(Clone)]
pub struct Sealer(XChaCha20Poly1305);

/// Why a secret could not be sealed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SealFailure {
    /// The system gave no randomness for the nonce.
    NoRandomness,
    Encryption,
}

impl Sealer {
    /// The sealer of the secrets `context` names: BLAKE3 derives an unrelated key for every
    /// context string, so no other use of the signing key can end up with this one.
    pub fn new(signing_key: &[u8; 32], context: &str) -> Self {
        let key = blake3::derive_key(context, signing_key);
        Sealer(XChaCha20Poly1305::new(&Key::from(key)))
    }

    /// `secret` as it is stored: base64 of a fresh nonce, the ciphertext and its tag, with
    /// `associated` authenticated along with it.
    pub fn seal(&self, associated: &str, secret: &[u8]) -> Result<String, SealFailure> {
        let mut nonce = [0u8; NONCE_BYTES];
        SysRng
            .try_fill_bytes(&mut nonce)
            .map_err(|_| SealFailure::NoRandomness)?;
        let sealed = self
            .0
            .encrypt(
                &XNonce::from(nonce),
                Payload {
                    msg: secret,
                    aad: associated.as_bytes(),
                },
            )
            .map_err(|_| SealFailure::Encryption)?;
        let mut stored = nonce.to_vec();
        stored.extend_from_slice(&sealed);
        Ok(STANDARD.encode(stored))
    }

    /// The secret behind `stored`; `None` for a value that was changed, sealed with other
    /// associated data, or under another key.
    pub fn open(&self, associated: &str, stored: &str) -> Option<Vec<u8>> {
        let bytes = STANDARD.decode(stored).ok()?;
        if bytes.len() < NONCE_BYTES + TAG_BYTES {
            return None;
        }
        let (nonce, sealed) = bytes.split_at(NONCE_BYTES);
        let nonce: [u8; NONCE_BYTES] = nonce.try_into().ok()?;
        self.0
            .decrypt(
                &XNonce::from(nonce),
                Payload {
                    msg: sealed,
                    aad: associated.as_bytes(),
                },
            )
            .ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIGNING_KEY: [u8; 32] = [7; 32];
    const CONTEXT: &str = "bookserver_backend test secrets";
    const SECRET: &[u8] = b"a secret";

    fn sealer() -> Sealer {
        Sealer::new(&SIGNING_KEY, CONTEXT)
    }

    #[test]
    fn a_sealed_secret_opens_to_itself_and_never_shows_in_what_is_stored() {
        let stored = sealer().seal("owner:1", SECRET).unwrap();

        assert_eq!(sealer().open("owner:1", &stored).unwrap(), SECRET);
        let bytes = STANDARD.decode(&stored).unwrap();
        assert_eq!(bytes.len(), NONCE_BYTES + SECRET.len() + TAG_BYTES);
        assert!(!bytes.windows(SECRET.len()).any(|window| window == SECRET));
    }

    #[test]
    fn every_seal_takes_a_fresh_nonce() {
        let first = sealer().seal("owner:1", SECRET).unwrap();
        let second = sealer().seal("owner:1", SECRET).unwrap();

        assert_ne!(first, second);
        assert_eq!(sealer().open("owner:1", &second).unwrap(), SECRET);
    }

    #[test]
    fn a_secret_opens_only_with_its_associated_data_its_context_and_its_signing_key() {
        let stored = sealer().seal("owner:1", SECRET).unwrap();

        assert_eq!(sealer().open("owner:2", &stored), None);
        assert_eq!(
            Sealer::new(&SIGNING_KEY, "another kind").open("owner:1", &stored),
            None
        );
        assert_eq!(
            Sealer::new(&[8; 32], CONTEXT).open("owner:1", &stored),
            None
        );
    }

    #[test]
    fn a_changed_byte_or_garbage_does_not_open_and_does_not_panic() {
        let stored = sealer().seal("owner:1", SECRET).unwrap();
        let mut bytes = STANDARD.decode(&stored).unwrap();
        for position in [0, NONCE_BYTES, bytes.len() - 1] {
            bytes[position] ^= 1;
            assert_eq!(
                sealer().open("owner:1", &STANDARD.encode(&bytes)),
                None,
                "a change at byte {position}"
            );
            bytes[position] ^= 1;
        }
        let too_short = STANDARD.encode([0u8; NONCE_BYTES + TAG_BYTES - 1]);
        for garbage in ["", "not base64!", too_short.as_str()] {
            assert_eq!(sealer().open("owner:1", garbage), None, "{garbage:?}");
        }
    }
}
