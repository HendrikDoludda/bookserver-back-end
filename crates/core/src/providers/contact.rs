//! The contact the providers that ask for one are told the server's admin is reached at: the one
//! set in the app, else the start-up setting's. It can change while the server runs, so each
//! request reads it as it goes out.

use std::sync::{Arc, RwLock};

use axum::http::StatusCode;
use serde::Serialize;
use thiserror::Error;

use crate::error_types::{ApplicationSetUpErrors, ModuleError};

/// An admin setting the contact in the app.
#[derive(Error, Debug)]
pub enum ContactError {
    #[error("A metadata contact is 1 to 200 printable ASCII characters")]
    Invalid,
}

impl ModuleError for ContactError {
    fn status_and_key(&self) -> (StatusCode, &'static str) {
        match self {
            ContactError::Invalid => (StatusCode::BAD_REQUEST, "invalid_metadata_contact"),
        }
    }
}

/// Where the contact requests name comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ContactSource {
    /// Set by an admin in the app.
    App,
    /// The start-up setting, `METADATA_CONTACT` or `OPENLIBRARY_CONTACT`.
    Server,
}

/// The start-up setting's contact and the app's. Clones share the app's, so one set there reaches
/// every provider at once.
#[derive(Debug, Clone, Default)]
pub struct Contact {
    at_start: Option<String>,
    in_app: Arc<RwLock<Option<String>>>,
}

impl Contact {
    /// `at_start` from the start-up setting, `in_app` as the database kept it.
    pub fn new(at_start: Option<String>, in_app: Option<String>) -> Self {
        Contact {
            at_start,
            in_app: Arc::new(RwLock::new(in_app)),
        }
    }

    /// The contact requests name, and where it comes from: the app's, else the start-up
    /// setting's; `None` without either.
    pub fn current(&self) -> Option<(String, ContactSource)> {
        let in_app = self
            .in_app
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        match in_app {
            Some(contact) => Some((contact, ContactSource::App)),
            None => self
                .at_start
                .clone()
                .map(|contact| (contact, ContactSource::Server)),
        }
    }

    /// Whether requests name a contact.
    pub fn is_set(&self) -> bool {
        self.current().is_some()
    }

    /// Makes `contact` the app's, in place of any before; `None` leaves the start-up setting's.
    pub fn set_in_app(&self, contact: Option<String>) {
        *self
            .in_app
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = contact;
    }
}

/// Far longer than an email address or a phone number gets; the value travels in a header.
const MAX_CONTACT_CHARS: usize = 200;

/// The settings a contact is read from, the first one set first: `OPENLIBRARY_CONTACT` came before
/// a second provider asked for one, and still works where it was set.
const CONTACT_SETTINGS: [&str; 2] = ["METADATA_CONTACT", "OPENLIBRARY_CONTACT"];

/// `METADATA_CONTACT`, else `OPENLIBRARY_CONTACT`: the email address, phone number or web address
/// the requests of the providers that ask for one name in their User-Agent; `None` when both are
/// unset or blank. Over 200 characters, or a character outside printable ASCII, is an error naming
/// the setting it was read from.
pub fn get_metadata_contact() -> Result<Option<String>, ApplicationSetUpErrors> {
    metadata_contact_from(|name| std::env::var(name).ok())
}

/// Reads through `lookup`, so tests can pass their own.
fn metadata_contact_from(
    lookup: impl Fn(&'static str) -> Option<String>,
) -> Result<Option<String>, ApplicationSetUpErrors> {
    let set = |name| {
        lookup(name)
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
    };
    let Some((name, contact)) = CONTACT_SETTINGS
        .into_iter()
        .find_map(|name| Some((name, set(name)?)))
    else {
        return Ok(None);
    };
    if name == CONTACT_SETTINGS[0] && set(CONTACT_SETTINGS[1]).is_some() {
        tracing::warn!("OPENLIBRARY_CONTACT is left unread: METADATA_CONTACT is set");
    }
    checked_contact(&contact)
        .map(Some)
        .ok_or(ApplicationSetUpErrors::InvalidSetting(name))
}

/// `given`, trimmed, when it can be a contact in a User-Agent: 1 to `MAX_CONTACT_CHARS` printable
/// ASCII characters; `None` when it can't.
pub fn checked_contact(given: &str) -> Option<String> {
    let contact = given.trim();
    // A line break, or any other control character, would end the header and start another.
    let printable = contact
        .chars()
        .all(|character| (' '..='~').contains(&character));
    (printable && (1..=MAX_CONTACT_CHARS).contains(&contact.chars().count()))
        .then(|| contact.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The contact read from `OPENLIBRARY_CONTACT` set to `value`, `METADATA_CONTACT` unset.
    fn contact(value: Option<&str>) -> Result<Option<String>, ApplicationSetUpErrors> {
        contacts(None, value)
    }

    fn contacts(
        metadata: Option<&str>,
        openlibrary: Option<&str>,
    ) -> Result<Option<String>, ApplicationSetUpErrors> {
        let (metadata, openlibrary) = (
            metadata.map(str::to_string),
            openlibrary.map(str::to_string),
        );
        metadata_contact_from(move |name| match name {
            "METADATA_CONTACT" => metadata.clone(),
            "OPENLIBRARY_CONTACT" => openlibrary.clone(),
            other => panic!("{other} is no contact setting"),
        })
    }

    #[test]
    fn the_metadata_contact_comes_first_and_the_open_library_one_when_it_is_unset_or_blank() {
        assert_eq!(
            contacts(Some(" https://example.org/admin "), None)
                .unwrap()
                .as_deref(),
            Some("https://example.org/admin")
        );
        for metadata in [None, Some(""), Some("  ")] {
            assert_eq!(
                contacts(metadata, Some("admin@example.org"))
                    .unwrap()
                    .as_deref(),
                Some("admin@example.org"),
                "{metadata:?}"
            );
        }
        assert_eq!(contacts(Some(" "), Some("\t")).unwrap(), None);
    }

    #[test]
    fn with_both_set_the_open_library_contact_is_left_unread_and_that_is_logged() {
        let mut contact = None;
        let logs = crate::test_support::capture_logs(|| {
            contact = Some(contacts(
                Some("new@example.org"),
                Some("old\nbroken@example.org"),
            ));
        });

        assert_eq!(
            contact.unwrap().unwrap().as_deref(),
            Some("new@example.org")
        );
        assert!(
            logs.contains("OPENLIBRARY_CONTACT is left unread: METADATA_CONTACT is set"),
            "{logs}"
        );
    }

    #[test]
    fn a_metadata_contact_that_could_break_its_header_is_refused_by_its_own_name() {
        assert!(matches!(
            contacts(
                Some("admin@example.org\r\nX-Injected: yes"),
                Some("ok@example.org")
            ),
            Err(ApplicationSetUpErrors::InvalidSetting("METADATA_CONTACT"))
        ));
    }

    #[test]
    fn an_open_library_contact_is_taken_trimmed_and_none_when_unset_or_blank() {
        assert_eq!(contact(None).unwrap(), None);
        assert_eq!(contact(Some("  \t")).unwrap(), None);
        assert_eq!(
            contact(Some("  admin@example.org ")).unwrap().as_deref(),
            Some("admin@example.org")
        );
        assert_eq!(
            contact(Some("+49 170 1234567")).unwrap().as_deref(),
            Some("+49 170 1234567")
        );
        let longest = "a".repeat(MAX_CONTACT_CHARS);
        assert_eq!(contact(Some(&longest)).unwrap(), Some(longest));
    }

    #[test]
    fn an_open_library_contact_that_could_break_its_header_or_is_too_long_is_refused_by_name() {
        for refused in [
            "admin@example.org\r\nX-Injected: yes".to_string(),
            "admin\n@example.org".to_string(),
            "tab\there".to_string(),
            "jürgen@example.org".to_string(),
            "a".repeat(MAX_CONTACT_CHARS + 1),
        ] {
            assert!(
                matches!(
                    contact(Some(&refused)),
                    Err(ApplicationSetUpErrors::InvalidSetting(
                        "OPENLIBRARY_CONTACT"
                    ))
                ),
                "{refused:?}"
            );
        }
    }

    #[test]
    fn the_apps_contact_wins_and_without_it_the_start_up_settings_counts() {
        let contact = Contact::new(Some("server@example.org".to_string()), None);
        let shared = contact.clone();
        assert_eq!(
            contact.current(),
            Some(("server@example.org".to_string(), ContactSource::Server))
        );

        shared.set_in_app(Some("app@example.org".to_string()));
        assert_eq!(
            contact.current(),
            Some(("app@example.org".to_string(), ContactSource::App)),
            "a clone sets it for every one"
        );

        contact.set_in_app(None);
        assert_eq!(
            shared.current(),
            Some(("server@example.org".to_string(), ContactSource::Server))
        );
    }

    #[test]
    fn without_either_there_is_none() {
        let contact = Contact::new(None, None);
        assert_eq!(contact.current(), None);
        assert!(!contact.is_set());
        contact.set_in_app(Some("app@example.org".to_string()));
        assert!(contact.is_set());
    }
}
