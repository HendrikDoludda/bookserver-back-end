pub mod authentication_model;
pub mod book_models;
pub mod books_model;
pub mod directory_model;
pub mod library_model;
pub mod metadata_model;
pub mod models;
pub mod scan_model;
pub mod server_model;
pub mod settings_model;
pub mod totp_model;
pub mod translations_model;
pub mod upload_model;
pub mod users_model;
pub mod watch_room_model;

use serde::{Deserialize, Deserializer};

/// Reads a PATCH field that can be cleared, together with `#[serde(default)]`: left out is
/// `None`, `null` is `Some(None)`, a value is `Some(Some(value))`.
// A plain `Option` reads a left-out field and `null` alike, so nothing could be cleared.
pub(crate) fn present<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    T::deserialize(deserializer).map(Some)
}
