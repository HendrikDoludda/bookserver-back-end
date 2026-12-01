//! The contact the providers that ask for one are told the server's admin is reached at: the one
//! set in the app, else the start-up setting's. It can change while the server runs, so each
//! request reads it as it goes out.

use std::sync::{Arc, RwLock};

use serde::Serialize;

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

#[cfg(test)]
mod tests {
    use super::*;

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
