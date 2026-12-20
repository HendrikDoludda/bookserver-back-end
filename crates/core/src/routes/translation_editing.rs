//! What admins change about the translation catalog: the languages — adding one, and its name,
//! icon, place in the order, whether the server offers it and which one is the default — and a
//! language's texts, written over the shipped ones or where the shipped files have none.

use std::sync::Arc;

use rusqlite::Connection;

use crate::{
    data_models::translations_model::{EditorText, LocaleChanges, ManagedLocale, NewLocale},
    database_related_scripts::{
        db_translations::{self, SOURCE_LOCALE},
        translation_seed::{self, Catalog, KeyName},
    },
    db::Database,
    error_types::{AppErrors, TranslationError},
};

const MAX_NAME_CHARS: usize = 200;

// An emoji of several code points — a flag, a family — fits with room to spare, and so does the
// name of an icon the app bundles.
const MAX_ICON_CHARS: usize = 32;

/// Every language, offered or not, in its order, with how much of the English source it has a
/// text of its own for.
pub async fn managed_locales(db: Arc<Database>) -> Result<Vec<ManagedLocale>, AppErrors> {
    db.read(|conn| Ok(db_translations::managed_locales(conn)?))
        .await
}

/// Adds the language `new.code`, after every other and not offered yet, so its texts can be
/// written before anyone picks it.
pub async fn add_locale(db: Arc<Database>, new: NewLocale) -> Result<ManagedLocale, AppErrors> {
    let NewLocale {
        code,
        display_name,
        icon,
    } = new;
    if !translation_seed::is_language_code(&code) {
        return Err(TranslationError::InvalidLanguageCode.into());
    }
    let display_name = checked_name(&display_name)?;
    let icon = icon.as_deref().map(checked_icon).transpose()?;

    db.transact(move |conn| {
        if db_translations::language_exists(conn, &code)? {
            return Err(TranslationError::LanguageTaken.into());
        }
        db_translations::add_language(conn, &code, &display_name, icon.as_deref())?;
        stored(conn, &code)
    })
    .await
}

/// Changes the language `code` as `changes` says. Made the default, it takes that from the
/// language that was; the default stays offered.
pub async fn change_locale(
    db: Arc<Database>,
    code: String,
    changes: LocaleChanges,
) -> Result<ManagedLocale, AppErrors> {
    let LocaleChanges {
        display_name,
        icon,
        enabled,
        is_default,
        sort_order,
    } = changes;
    let nothing_to_change = display_name.is_none()
        && icon.is_none()
        && enabled.is_none()
        && is_default.is_none()
        && sort_order.is_none();
    // The default moves only by naming its new language: none at all, and the next start would
    // make English the default again.
    if nothing_to_change || is_default == Some(false) {
        return Err(AppErrors::InvalidRequest);
    }
    let display_name = display_name.as_deref().map(checked_name).transpose()?;
    let icon = match icon {
        Some(Some(icon)) => Some(Some(checked_icon(&icon)?)),
        left_out_or_cleared => left_out_or_cleared,
    };

    db.transact(move |conn| {
        let current =
            db_translations::managed_locale(conn, &code)?.ok_or(TranslationError::UnknownLocale)?;
        let enabled = enabled.unwrap_or(current.enabled);
        let becomes_default = is_default == Some(true) && !current.is_default;
        if (current.is_default || becomes_default) && !enabled {
            return Err(TranslationError::DefaultLanguageDisabled.into());
        }
        db_translations::update_language(
            conn,
            &code,
            display_name.as_deref().unwrap_or(&current.display_name),
            match &icon {
                Some(icon) => icon.as_deref(),
                None => current.icon.as_deref(),
            },
            enabled,
            sort_order.unwrap_or(current.sort_order),
        )?;
        if becomes_default {
            db_translations::make_default(conn, &code)?;
        }
        stored(conn, &code)
    })
    .await
}

/// Every key with its English text, its hint and the language `code`'s own text: what the
/// editor shows.
pub async fn texts(db: Arc<Database>, code: String) -> Result<Vec<EditorText>, AppErrors> {
    db.read(move |conn| {
        if !db_translations::language_exists(conn, &code)? {
            return Err(TranslationError::UnknownLocale.into());
        }
        Ok(db_translations::editor_texts(conn, &code)?)
    })
    .await
}

/// Stores `text` as the admins' text of `namespace`/`name` in the language `code`, which the sync
/// at start keeps. A count form English doesn't use, such as `few`, gets its key here.
pub async fn save_text(
    db: Arc<Database>,
    code: String,
    namespace: String,
    name: String,
    text: String,
) -> Result<EditorText, AppErrors> {
    if text.trim().is_empty() {
        return Err(AppErrors::InvalidRequest);
    }
    let key = KeyName::new(&namespace, name);
    db.transact(move |conn| {
        let catalog = editable(conn, &code)?;
        let (source, english) =
            translation_seed::source_of(&catalog.keys, &key).ok_or(TranslationError::UnknownKey)?;
        if translation_seed::placeholders(&text) != translation_seed::placeholders(english) {
            return Err(TranslationError::PlaceholderMismatch.into());
        }
        let key_id = match db_translations::key_id(conn, &key.namespace, &key.name)? {
            Some(key_id) => key_id,
            None => {
                db_translations::insert_key(conn, &key.namespace, &key.name, source.audience, None)?
            }
        };
        db_translations::save_admin_text(conn, &code, key_id, &text)?;
        Ok(db_translations::editor_text(conn, &code, key_id)?)
    })
    .await
}

/// Deletes the language `code`'s text of `namespace`/`name`: a shipped language takes its shipped
/// text back at once, any other shows the English one.
pub async fn delete_text(
    db: Arc<Database>,
    code: String,
    namespace: String,
    name: String,
) -> Result<EditorText, AppErrors> {
    let key = KeyName::new(&namespace, name);
    db.transact(move |conn| {
        let catalog = editable(conn, &code)?;
        let key_id = db_translations::key_id(conn, &key.namespace, &key.name)?
            .ok_or(TranslationError::UnknownKey)?;
        match catalog
            .keys
            .get(&key)
            .and_then(|shipped| shipped.text(&code))
        {
            Some(shipped) => db_translations::save_text(conn, &code, key_id, shipped)?,
            None => db_translations::delete_text(conn, &code, key_id)?,
        }
        Ok(db_translations::editor_text(conn, &code, key_id)?)
    })
    .await
}

/// The shipped files, once `code` names a language whose texts the admins may change: one that
/// exists, and not English, the source.
fn editable(conn: &Connection, code: &str) -> Result<Catalog, AppErrors> {
    if !db_translations::language_exists(conn, code)? {
        return Err(TranslationError::UnknownLocale.into());
    }
    if code == SOURCE_LOCALE {
        return Err(TranslationError::SourceReadOnly.into());
    }
    translation_seed::shipped().map_err(|err| {
        tracing::error!("The shipped translations are broken: {err}");
        TranslationError::ShippedUnreadable.into()
    })
}

/// The language `code` as the admins see it, once a change to it is written.
fn stored(conn: &Connection, code: &str) -> Result<ManagedLocale, AppErrors> {
    Ok(db_translations::managed_locale(conn, code)?.ok_or(TranslationError::UnknownLocale)?)
}

/// A language's name as it is stored: trimmed, and 1 to 200 characters long.
fn checked_name(name: &str) -> Result<String, TranslationError> {
    let name = name.trim();
    if (1..=MAX_NAME_CHARS).contains(&name.chars().count()) {
        Ok(name.to_string())
    } else {
        Err(TranslationError::InvalidName)
    }
}

/// A language's icon as it is stored: trimmed, and 1 to 32 characters long.
fn checked_icon(icon: &str) -> Result<String, TranslationError> {
    let icon = icon.trim();
    if (1..=MAX_ICON_CHARS).contains(&icon.chars().count()) {
        Ok(icon.to_string())
    } else {
        Err(TranslationError::InvalidIcon)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        data_models::translations_model::Translations,
        database_related_scripts::translation_seed::{shipped, sync},
        routes::translations,
        test_support::TempDatabase,
    };

    fn new_locale(code: &str, display_name: &str, icon: Option<&str>) -> NewLocale {
        NewLocale {
            code: code.to_string(),
            display_name: display_name.to_string(),
            icon: icon.map(str::to_string),
        }
    }

    async fn add(temp: &TempDatabase, code: &str) -> ManagedLocale {
        add_locale(Arc::clone(&temp.db), new_locale(code, code, None))
            .await
            .unwrap()
    }

    async fn change(
        temp: &TempDatabase,
        code: &str,
        changes: LocaleChanges,
    ) -> Result<ManagedLocale, AppErrors> {
        change_locale(Arc::clone(&temp.db), code.to_string(), changes).await
    }

    async fn save(
        temp: &TempDatabase,
        code: &str,
        key: &str,
        text: &str,
    ) -> Result<EditorText, AppErrors> {
        let (namespace, name) = key.split_once('.').unwrap();
        save_text(
            Arc::clone(&temp.db),
            code.to_string(),
            namespace.to_string(),
            name.to_string(),
            text.to_string(),
        )
        .await
    }

    async fn delete(temp: &TempDatabase, code: &str, key: &str) -> Result<EditorText, AppErrors> {
        let (namespace, name) = key.split_once('.').unwrap();
        delete_text(
            Arc::clone(&temp.db),
            code.to_string(),
            namespace.to_string(),
            name.to_string(),
        )
        .await
    }

    async fn catalog_of(temp: &TempDatabase, code: &str) -> Translations {
        translations::translations(Arc::clone(&temp.db), code.to_string(), None)
            .await
            .unwrap()
    }

    fn query<T>(temp: &TempDatabase, read: impl FnOnce(&Connection) -> T) -> T {
        temp.db
            .setup_new_transaction(|conn| Ok(read(conn)))
            .unwrap()
    }

    /// What a restart does to the catalog: the shipped files synced in again.
    fn restart(temp: &TempDatabase) {
        temp.db
            .setup_new_transaction(|conn| Ok(sync(conn, &shipped().unwrap())?))
            .unwrap();
    }

    fn english_texts(temp: &TempDatabase) -> i64 {
        query(temp, |conn| {
            conn.query_row(
                "SELECT COUNT(*) FROM translations WHERE locale_code = 'en'",
                [],
                |row| row.get(0),
            )
            .unwrap()
        })
    }

    fn key_count(temp: &TempDatabase) -> i64 {
        query(temp, |conn| {
            conn.query_row("SELECT COUNT(*) FROM translation_keys", [], |row| {
                row.get(0)
            })
            .unwrap()
        })
    }

    #[tokio::test]
    async fn an_added_language_comes_last_not_offered_yet_and_with_nothing_translated() {
        let temp = TempDatabase::open();

        let polish = add_locale(
            Arc::clone(&temp.db),
            new_locale("pl", "  Polski ", Some(" 🇵🇱 ")),
        )
        .await
        .unwrap();

        assert_eq!(
            polish,
            ManagedLocale {
                code: "pl".to_string(),
                display_name: "Polski".to_string(),
                icon: Some("🇵🇱".to_string()),
                is_default: false,
                enabled: false,
                sort_order: 3,
                translated: 0,
                total: english_texts(&temp),
            }
        );
        let offered = translations::locales(Arc::clone(&temp.db)).await.unwrap();
        assert!(offered.iter().all(|locale| locale.code != "pl"));
        assert_eq!(add(&temp, "pt-BR").await.sort_order, 4);
    }

    #[tokio::test]
    async fn a_new_language_needs_a_free_code_of_a_language_s_shape_a_name_and_a_short_icon() {
        let temp = TempDatabase::open();
        add(&temp, "pl").await;
        let refused = |code: &str, name: &str, icon: Option<&str>| {
            add_locale(Arc::clone(&temp.db), new_locale(code, name, icon))
        };

        for code in ["pl", "en", "de"] {
            assert!(
                matches!(
                    refused(code, "Name", None).await,
                    Err(AppErrors::Translation(TranslationError::LanguageTaken))
                ),
                "{code}"
            );
        }
        for code in [
            "", "p", "polish", "PL", "pt-br", "pt_BR", "pt-BRA", "de-", " pl",
        ] {
            assert!(
                matches!(
                    refused(code, "Name", None).await,
                    Err(AppErrors::Translation(
                        TranslationError::InvalidLanguageCode
                    ))
                ),
                "{code:?}"
            );
        }
        for name in [String::new(), "   ".to_string(), "ł".repeat(201)] {
            assert!(
                matches!(
                    refused("cs", &name, None).await,
                    Err(AppErrors::Translation(TranslationError::InvalidName))
                ),
                "{name:?}"
            );
        }
        for icon in [String::new(), "  ".to_string(), "ł".repeat(33)] {
            assert!(
                matches!(
                    refused("cs", "Čeština", Some(&icon)).await,
                    Err(AppErrors::Translation(TranslationError::InvalidIcon))
                ),
                "{icon:?}"
            );
        }
        let codes: Vec<String> = query(&temp, |conn| {
            conn.prepare("SELECT code FROM locales ORDER BY code")
                .unwrap()
                .query_map([], |row| row.get(0))
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap()
        });
        assert_eq!(codes, ["de", "en", "pl"], "nothing refused was added");

        let longest = add_locale(
            Arc::clone(&temp.db),
            new_locale("cs", &"ł".repeat(200), Some(&"ł".repeat(32))),
        )
        .await
        .unwrap();
        assert_eq!(longest.display_name.chars().count(), 200);
    }

    #[tokio::test]
    async fn a_change_writes_only_the_fields_it_names_and_null_clears_the_icon() {
        let temp = TempDatabase::open();
        add_locale(Arc::clone(&temp.db), new_locale("pl", "Polski", Some("🇵🇱")))
            .await
            .unwrap();

        let renamed = change(
            &temp,
            "pl",
            LocaleChanges {
                display_name: Some(" Polszczyzna ".to_string()),
                ..LocaleChanges::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(
            (renamed.display_name.as_str(), renamed.icon.as_deref()),
            ("Polszczyzna", Some("🇵🇱"))
        );

        let moved = change(
            &temp,
            "pl",
            LocaleChanges {
                sort_order: Some(0),
                enabled: Some(true),
                ..LocaleChanges::default()
            },
        )
        .await
        .unwrap();
        assert_eq!((moved.sort_order, moved.enabled), (0, true));
        assert_eq!(moved.display_name, "Polszczyzna");
        let offered = translations::locales(Arc::clone(&temp.db)).await.unwrap();
        assert_eq!(offered[0].code, "pl", "first in the order");

        let cleared = change(
            &temp,
            "pl",
            LocaleChanges {
                icon: Some(None),
                ..LocaleChanges::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(cleared.icon, None);
        assert_eq!((cleared.sort_order, cleared.enabled), (0, true));

        let icon = change(
            &temp,
            "pl",
            LocaleChanges {
                icon: Some(Some(" pl_flag ".to_string())),
                ..LocaleChanges::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(icon.icon.as_deref(), Some("pl_flag"));
    }

    #[tokio::test]
    async fn a_change_is_refused_whole_for_an_unknown_language_or_a_field_out_of_bounds() {
        let temp = TempDatabase::open();
        add(&temp, "pl").await;
        let before = managed_locales(Arc::clone(&temp.db)).await.unwrap();

        let cases = [
            (LocaleChanges::default(), "nothing to change"),
            (
                LocaleChanges {
                    is_default: Some(false),
                    ..LocaleChanges::default()
                },
                "the default moves only by naming its new language",
            ),
        ];
        for (changes, label) in cases {
            assert!(
                matches!(
                    change(&temp, "pl", changes).await,
                    Err(AppErrors::InvalidRequest)
                ),
                "{label}"
            );
        }
        let out_of_bounds = [
            LocaleChanges {
                display_name: Some(" ".to_string()),
                enabled: Some(true),
                ..LocaleChanges::default()
            },
            LocaleChanges {
                icon: Some(Some("x".repeat(33))),
                enabled: Some(true),
                ..LocaleChanges::default()
            },
        ];
        for changes in out_of_bounds {
            assert!(matches!(
                change(&temp, "pl", changes).await,
                Err(AppErrors::Translation(
                    TranslationError::InvalidName | TranslationError::InvalidIcon
                ))
            ));
        }
        let unknown = LocaleChanges {
            enabled: Some(true),
            ..LocaleChanges::default()
        };
        assert!(matches!(
            change(&temp, "cs", unknown).await,
            Err(AppErrors::Translation(TranslationError::UnknownLocale))
        ));

        assert_eq!(managed_locales(Arc::clone(&temp.db)).await.unwrap(), before);
    }

    fn default_language(temp: &TempDatabase) -> String {
        query(temp, |conn| {
            conn.query_row("SELECT code FROM locales WHERE is_default", [], |row| {
                row.get(0)
            })
            .unwrap()
        })
    }

    #[tokio::test]
    async fn the_default_moves_whole_to_the_language_named_and_stays_offered() {
        let temp = TempDatabase::open();
        add(&temp, "pl").await;
        let make_default = |enabled: Option<bool>| LocaleChanges {
            is_default: Some(true),
            enabled,
            ..LocaleChanges::default()
        };

        let german = change(&temp, "de", make_default(None)).await.unwrap();
        assert!(german.is_default);
        assert_eq!(default_language(&temp), "de");
        let languages = managed_locales(Arc::clone(&temp.db)).await.unwrap();
        assert_eq!(
            languages
                .iter()
                .filter(|language| language.is_default)
                .count(),
            1
        );
        change(&temp, "de", make_default(None)).await.unwrap();
        assert_eq!(default_language(&temp), "de", "naming the default again");

        for (code, changes) in [
            (
                "de",
                LocaleChanges {
                    enabled: Some(false),
                    ..LocaleChanges::default()
                },
            ),
            ("pl", make_default(None)),
            ("pl", make_default(Some(false))),
            ("en", make_default(Some(false))),
        ] {
            assert!(
                matches!(
                    change(&temp, code, changes).await,
                    Err(AppErrors::Translation(
                        TranslationError::DefaultLanguageDisabled
                    ))
                ),
                "{code}"
            );
        }
        assert_eq!(default_language(&temp), "de");

        let polish = change(&temp, "pl", make_default(Some(true))).await.unwrap();
        assert!(polish.is_default && polish.enabled);
        assert_eq!(default_language(&temp), "pl");
        let english = change(&temp, "en", make_default(None)).await.unwrap();
        assert!(english.is_default, "English can take the default back");
        let german = change(
            &temp,
            "de",
            LocaleChanges {
                enabled: Some(false),
                ..LocaleChanges::default()
            },
        )
        .await
        .unwrap();
        assert!(
            !german.enabled,
            "a language that isn't the default can be turned off"
        );
    }

    #[tokio::test]
    async fn the_editor_lists_every_key_with_its_english_text_its_hint_and_the_language_s_own() {
        let temp = TempDatabase::open();
        add(&temp, "pl").await;
        // Made after every shipped key, it sorts among them.
        save(&temp, "pl", "browse.book_count.few", "{count} książki")
            .await
            .unwrap();

        let polish = texts(Arc::clone(&temp.db), "pl".to_string()).await.unwrap();
        assert_eq!(polish.len() as i64, key_count(&temp));
        let names: Vec<(String, String)> = polish
            .iter()
            .map(|text| (text.namespace.clone(), text.name.clone()))
            .collect();
        let mut sorted = names.clone();
        sorted.sort();
        assert_eq!(names, sorted, "by namespace, then name");
        assert!(
            polish.iter().any(|text| text.namespace == "email"),
            "email texts too"
        );
        let find = |texts: &[EditorText], name: &str| {
            texts
                .iter()
                .find(|text| text.namespace == "browse" && text.name == name)
                .cloned()
                .unwrap()
        };
        let shipped = shipped().unwrap();
        let author = &shipped.keys[&KeyName::new("browse", "author".to_string())];
        assert_eq!(
            find(&polish, "author"),
            EditorText {
                namespace: "browse".to_string(),
                name: "author".to_string(),
                english: Some("Author".to_string()),
                hint: author.hint.clone(),
                text: None,
            }
        );
        assert!(author.hint.is_some());
        assert_eq!(find(&polish, "book_count.one").hint, None);

        let german = texts(Arc::clone(&temp.db), "de".to_string()).await.unwrap();
        assert_eq!(find(&german, "author").text.as_deref(), Some("Autor"));

        assert!(matches!(
            texts(Arc::clone(&temp.db), "cs".to_string()).await,
            Err(AppErrors::Translation(TranslationError::UnknownLocale))
        ));
    }

    #[tokio::test]
    async fn a_saved_text_keeps_the_placeholders_of_its_english_text() {
        let temp = TempDatabase::open();
        add(&temp, "pl").await;

        let saved = save(&temp, "pl", "browse.book_count.other", "{count} książek")
            .await
            .unwrap();
        assert_eq!(saved.text.as_deref(), Some("{count} książek"));
        assert_eq!(saved.english.as_deref(), Some("{count} books"));
        for text in [
            "książek",
            "{count} z {total}",
            "{liczba} książek",
            "{Count} książek",
        ] {
            assert!(
                matches!(
                    save(&temp, "pl", "browse.book_count.one", text).await,
                    Err(AppErrors::Translation(
                        TranslationError::PlaceholderMismatch
                    ))
                ),
                "{text}"
            );
        }
        assert!(
            save(&temp, "pl", "browse.author", "Autor").await.is_ok(),
            "no placeholders in English, none in the text"
        );
        assert!(matches!(
            save(&temp, "pl", "browse.author", "Autor {count}").await,
            Err(AppErrors::Translation(
                TranslationError::PlaceholderMismatch
            ))
        ));
        assert!(matches!(
            save(&temp, "pl", "browse.book_count.few", "książki").await,
            Err(AppErrors::Translation(
                TranslationError::PlaceholderMismatch
            ))
        ));
    }

    #[tokio::test]
    async fn only_a_key_of_the_catalog_or_a_count_form_english_doesnt_use_takes_a_text() {
        let temp = TempDatabase::open();
        add(&temp, "pl").await;
        let keys_before = key_count(&temp);

        for key in [
            "browse.nope",
            "nope.author",
            "browse.author.few",
            "browse.book_count.dozen",
            "browse.book_count",
            "browse.few",
        ] {
            assert!(
                matches!(
                    save(&temp, "pl", key, "Tekst").await,
                    Err(AppErrors::Translation(TranslationError::UnknownKey))
                ),
                "{key}"
            );
            assert!(
                matches!(
                    delete(&temp, "pl", key).await,
                    Err(AppErrors::Translation(TranslationError::UnknownKey))
                ),
                "{key}"
            );
        }
        assert_eq!(key_count(&temp), keys_before, "no key was made");
    }

    #[tokio::test]
    async fn english_and_unknown_languages_take_no_text_nor_does_a_blank_one() {
        let temp = TempDatabase::open();
        let english = |temp: &TempDatabase| {
            query(temp, |conn| {
                conn.query_row(
                    "SELECT COUNT(*) FROM translations WHERE locale_code = 'en' AND by_admin",
                    [],
                    |row| row.get::<_, i64>(0),
                )
                .unwrap()
            })
        };

        assert!(matches!(
            save(&temp, "en", "browse.author", "Writer").await,
            Err(AppErrors::Translation(TranslationError::SourceReadOnly))
        ));
        assert!(matches!(
            delete(&temp, "en", "browse.author").await,
            Err(AppErrors::Translation(TranslationError::SourceReadOnly))
        ));
        assert_eq!(english(&temp), 0);
        let catalog = catalog_of(&temp, "en").await;
        assert_eq!(catalog["browse"]["author"], "Author");

        for code in ["cs", "EN"] {
            assert!(
                matches!(
                    save(&temp, code, "browse.author", "Autor").await,
                    Err(AppErrors::Translation(TranslationError::UnknownLocale))
                ),
                "{code}"
            );
            assert!(
                matches!(
                    delete(&temp, code, "browse.author").await,
                    Err(AppErrors::Translation(TranslationError::UnknownLocale))
                ),
                "{code}"
            );
        }
        for blank in ["", "  ", "\n"] {
            assert!(
                matches!(
                    save(&temp, "de", "browse.author", blank).await,
                    Err(AppErrors::InvalidRequest)
                ),
                "{blank:?}"
            );
        }
        assert_eq!(catalog_of(&temp, "de").await["browse"]["author"], "Autor");
    }

    fn by_admin(temp: &TempDatabase, code: &str, namespace: &str, name: &str) -> Option<bool> {
        query(temp, |conn| {
            conn.query_row(
                "SELECT t.by_admin FROM translations t \
                 JOIN translation_keys k ON k.id = t.key_id \
                 WHERE t.locale_code = ?1 AND k.namespace = ?2 AND k.name = ?3",
                rusqlite::params![code, namespace, name],
                |row| row.get(0),
            )
            .ok()
        })
    }

    #[tokio::test]
    async fn a_german_text_an_admin_saved_survives_a_restart_and_deleting_it_brings_the_shipped_one_back(
    ) {
        let temp = TempDatabase::open();

        save(&temp, "de", "browse.author", "Verfasser")
            .await
            .unwrap();
        assert_eq!(by_admin(&temp, "de", "browse", "author"), Some(true));
        restart(&temp);
        assert_eq!(
            catalog_of(&temp, "de").await["browse"]["author"],
            "Verfasser"
        );

        let deleted = delete(&temp, "de", "browse.author").await.unwrap();
        assert_eq!(deleted.text.as_deref(), Some("Autor"), "answered at once");
        assert_eq!(catalog_of(&temp, "de").await["browse"]["author"], "Autor");
        assert_eq!(
            by_admin(&temp, "de", "browse", "author"),
            Some(false),
            "the shipped text is the files' again: their next value replaces it"
        );

        let untouched = delete(&temp, "de", "browse.books_empty").await.unwrap();
        assert_eq!(
            untouched.text.as_deref(),
            Some("In dieser Serie gibt es noch keine Bücher."),
            "deleting a text no admin wrote changes nothing"
        );
    }

    #[tokio::test]
    async fn a_polish_count_form_gets_its_key_survives_a_restart_and_reaches_polish_alone() {
        let temp = TempDatabase::open();
        add(&temp, "pl").await;
        change(
            &temp,
            "pl",
            LocaleChanges {
                enabled: Some(true),
                ..LocaleChanges::default()
            },
        )
        .await
        .unwrap();
        let keys_before = key_count(&temp);

        let few = save(&temp, "pl", "browse.book_count.few", "{count} książki")
            .await
            .unwrap();
        assert_eq!(
            few,
            EditorText {
                namespace: "browse".to_string(),
                name: "book_count.few".to_string(),
                english: None,
                hint: None,
                text: Some("{count} książki".to_string()),
            }
        );
        assert_eq!(key_count(&temp), keys_before + 1);
        let audience: String = query(&temp, |conn| {
            conn.query_row(
                "SELECT audience FROM translation_keys WHERE name = 'book_count.few'",
                [],
                |row| row.get(0),
            )
            .unwrap()
        });
        assert_eq!(audience, "frontend", "the side of its count text");

        add(&temp, "cs").await;
        save(&temp, "cs", "browse.book_count.few", "{count} knihy")
            .await
            .unwrap();
        assert_eq!(
            key_count(&temp),
            keys_before + 1,
            "one key for every language"
        );

        restart(&temp);

        assert_eq!(
            catalog_of(&temp, "pl").await["browse"]["book_count.few"],
            "{count} książki"
        );
        assert!(!catalog_of(&temp, "de").await["browse"].contains_key("book_count.few"));
        assert!(!catalog_of(&temp, "en").await["browse"].contains_key("book_count.few"));

        let deleted = delete(&temp, "pl", "browse.book_count.few").await.unwrap();
        assert_eq!(deleted.text, None, "Polish ships nothing to bring back");
        assert!(!catalog_of(&temp, "pl").await["browse"].contains_key("book_count.few"));
        let czech = texts(Arc::clone(&temp.db), "cs".to_string()).await.unwrap();
        assert!(czech
            .iter()
            .any(|text| text.name == "book_count.few" && text.text.is_some()));
    }

    #[tokio::test]
    async fn the_counts_say_how_much_of_the_english_source_each_language_has() {
        let temp = TempDatabase::open();
        add(&temp, "pl").await;
        let total = english_texts(&temp);
        let german: i64 = query(&temp, |conn| {
            conn.query_row(
                "SELECT COUNT(*) FROM translations WHERE locale_code = 'de'",
                [],
                |row| row.get(0),
            )
            .unwrap()
        });
        save(&temp, "pl", "browse.author", "Autor").await.unwrap();
        save(&temp, "pl", "email.verify_email.subject", "Potwierdź adres")
            .await
            .unwrap();
        save(&temp, "pl", "browse.book_count.few", "{count} książki")
            .await
            .unwrap();

        let counts: Vec<(String, i64, i64)> = managed_locales(Arc::clone(&temp.db))
            .await
            .unwrap()
            .into_iter()
            .map(|language| (language.code, language.translated, language.total))
            .collect();
        assert_eq!(
            counts,
            [
                ("en".to_string(), total, total),
                ("de".to_string(), german, total),
                ("pl".to_string(), 2, total),
            ],
            "Polish's few counts for nothing: English has no few"
        );
    }
}
