use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::present;

/// One language in `GET /api/v1/locales`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Locale {
    pub code: String,
    /// The language's name in itself: `Deutsch`, not `German`.
    pub display_name: String,
    pub icon: Option<String>,
    pub is_default: bool,
}

/// The query of `GET /api/v1/locales/{code}/translations`.
#[derive(Debug, Deserialize)]
pub struct TranslationsQuery {
    /// Namespaces, comma-separated; absent or empty means all of them.
    pub sections: Option<String>,
}

/// `GET /api/v1/locales/{code}/translations`: by namespace, then by name, the text. `BTreeMap`s
/// are sorted, so the same texts always serialize to the same bytes, and so to the same ETag.
pub type Translations = BTreeMap<String, BTreeMap<String, String>>;

/// One language as the admins manage it (`GET /api/v1/locales/managed`): offered or not, and how
/// much of the English source it has a text of its own for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ManagedLocale {
    pub code: String,
    pub display_name: String,
    pub icon: Option<String>,
    pub is_default: bool,
    /// Whether the server offers it: listed in `GET /api/v1/locales`, chosen in the settings.
    pub enabled: bool,
    pub sort_order: i64,
    /// The keys with an English text that this language has a text of its own for.
    pub translated: i64,
    /// The keys with an English text.
    pub total: i64,
}

/// `POST /api/v1/locales`: a language to add, its code shaped like `de` or `pt-BR`.
#[derive(Debug, Deserialize)]
pub struct NewLocale {
    pub code: String,
    pub display_name: String,
    pub icon: Option<String>,
}

/// `PATCH /api/v1/locales/{code}`: only `true` for `is_default`, which moves the default here.
#[derive(Debug, Default, Deserialize)]
pub struct LocaleChanges {
    pub display_name: Option<String>,
    #[serde(default, deserialize_with = "present")]
    pub icon: Option<Option<String>>,
    pub enabled: Option<bool>,
    pub is_default: Option<bool>,
    pub sort_order: Option<i64>,
}

/// One key as the editor shows it for a language (`GET /api/v1/locales/{code}/texts`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct EditorText {
    pub namespace: String,
    pub name: String,
    /// `None` for a count form English doesn't use, such as `few`: the base's English `other`
    /// stands in for it.
    pub english: Option<String>,
    pub hint: Option<String>,
    /// The language's own text; `None` while it has none, and the apps show the English one.
    pub text: Option<String>,
}

/// `PUT /api/v1/locales/{code}/texts/{namespace}/{name}`: the language's text for the key.
#[derive(Debug, Deserialize)]
pub struct TextChange {
    pub text: String,
}
