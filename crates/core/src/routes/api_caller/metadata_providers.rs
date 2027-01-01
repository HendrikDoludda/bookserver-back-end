//! The online providers of every module, and the keys an admin gives those that answer only with
//! one.

use std::{sync::Arc, time::SystemTime};

use axum::{extract::State, http::StatusCode, Json};

use crate::{
    app_state::CoreState,
    data_models::provider_model::{ProviderKeyChange, ProviderSummary},
    db::Database,
    error_types::AppErrors,
    modules::{ModuleSwitches, Modules},
    routes::metadata_providers,
};

use super::extractors::{AdminSession, JsonBody, PathParams};

/// `GET /api/v1/metadata/providers`: every provider of the modules that are on, with the library
/// types it may describe — the choices of a library's provider picker — whether it answers only
/// with the admin's own key, and whether one is set; never the key.
pub async fn list_metadata_providers(
    _admin: AdminSession,
    State(db): State<Arc<Database>>,
    State(modules): State<Modules>,
    State(switches): State<ModuleSwitches>,
) -> Result<Json<Vec<ProviderSummary>>, AppErrors> {
    Ok(Json(
        metadata_providers::summaries(db, &modules, &switches).await?,
    ))
}

/// `PUT /api/v1/metadata/providers/{name}/key` with `{"key"}`: the key the provider answers the
/// admin with, in place of any key before; it is never answered again, and the modules that are on
/// look up what waited for it. 204; 400
/// `invalid_provider_key` for one that isn't 1 to 1,000 printable ASCII characters once trimmed,
/// 404 `not_found` for a provider that takes no key.
pub async fn set_provider_key(
    _admin: AdminSession,
    State(core): State<CoreState>,
    PathParams(name): PathParams<String>,
    JsonBody(change): JsonBody<ProviderKeyChange>,
) -> Result<StatusCode, AppErrors> {
    let CoreState {
        db,
        covers,
        modules,
        switches,
        provider_keys,
        ..
    } = core;
    let provider = metadata_providers::keyed_provider(&modules, &switches, &name)?;
    let now = SystemTime::now();
    metadata_providers::set_key(Arc::clone(&db), &provider_keys, provider, &change.key, now)
        .await?;
    modules.may_look_up(&switches, &db, &covers);
    Ok(StatusCode::NO_CONTENT)
}

/// `DELETE /api/v1/metadata/providers/{name}/key`: the provider's key is removed. 204, also when it
/// had none; 404 `not_found` for a provider that takes no key.
pub async fn remove_provider_key(
    _admin: AdminSession,
    State(db): State<Arc<Database>>,
    State(modules): State<Modules>,
    State(switches): State<ModuleSwitches>,
    PathParams(name): PathParams<String>,
) -> Result<StatusCode, AppErrors> {
    let provider = metadata_providers::keyed_provider(&modules, &switches, &name)?;
    metadata_providers::remove_key(db, provider).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    };

    use axum::{http::StatusCode, Router};
    use serde_json::{json as body, Value};

    use crate::{
        app_state::CoreState,
        database_related_scripts::db_providers,
        db::Database,
        models::LibraryType,
        modules::{Module, ModuleId, Modules},
        providers::OfferedProvider,
        routes::{api_routes::app, email_helper::Mailer},
        scanner::cover_image_retriever::Covers,
        test_support::{
            authorized, call, capture_logs_of, json, logged_in, test_provider_keys, TempDatabase,
        },
    };

    const PROVIDERS: &str = "/api/v1/metadata/providers";

    /// A module that looks its items up through an open and a keyed provider.
    struct Asking {
        id: ModuleId,
        open: &'static str,
        keyed: &'static str,
        library_types: &'static [LibraryType],
        told: Arc<AtomicUsize>,
    }

    impl Module for Asking {
        fn id(&self) -> ModuleId {
            self.id
        }

        fn library_types(&self) -> &'static [LibraryType] {
            self.library_types
        }

        fn metadata_providers(&self) -> Vec<OfferedProvider> {
            [(self.open, false), (self.keyed, true)]
                .into_iter()
                .map(|(name, needs_key)| OfferedProvider {
                    name,
                    library_types: self.library_types.to_vec(),
                    needs_key,
                })
                .collect()
        }

        fn may_look_up(&self, _: &Arc<Database>, _: &Covers, _: &Modules) {
            self.told.fetch_add(1, Ordering::SeqCst);
        }
    }

    fn two_modules() -> Modules {
        two_modules_told(&Arc::default())
    }

    /// Both count in `told` how often they are told there may be items to look up.
    fn two_modules_told(told: &Arc<AtomicUsize>) -> Modules {
        Modules::new(vec![
            Arc::new(Asking {
                id: ModuleId::Books,
                open: "anilist",
                keyed: "metron",
                library_types: &[LibraryType::Comics],
                told: Arc::clone(told),
            }),
            Arc::new(Asking {
                id: ModuleId::Video,
                open: "tvmaze",
                keyed: "tmdb",
                library_types: &[LibraryType::Movies, LibraryType::Shows],
                told: Arc::clone(told),
            }),
        ])
        .unwrap()
    }

    fn asking_app(temp: &TempDatabase) -> Router {
        app(CoreState {
            modules: two_modules(),
            ..temp.core_state(Mailer::Disabled)
        })
    }

    fn key_of(provider: &str) -> String {
        format!("{PROVIDERS}/{provider}/key")
    }

    fn key(key: &str) -> Option<Value> {
        Some(body!({ "key": key }))
    }

    fn sealed_key(temp: &TempDatabase, provider: &'static str) -> Option<String> {
        temp.db
            .read_now(move |conn| Ok(db_providers::sealed_key(conn, provider)?))
            .unwrap()
    }

    async fn listed(app: &Router, admin: &str) -> Value {
        let (status, _, answer) = call(app, authorized("GET", PROVIDERS, admin, None)).await;
        assert_eq!(status, StatusCode::OK);
        json(&answer)
    }

    #[tokio::test]
    async fn every_modules_providers_are_listed_with_whether_a_key_is_set_while_it_is_on() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let member = logged_in(&temp, "bob", "member");
        let app = asking_app(&temp);

        let (status, _, _) = call(&app, authorized("GET", PROVIDERS, &member, None)).await;
        assert_eq!(status, StatusCode::FORBIDDEN);

        let token = format!("eyJ.{}", "k".repeat(300));
        let (status, _, _) = call(
            &app,
            authorized("PUT", &key_of("tmdb"), &admin, key(&token)),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::NO_CONTENT,
            "a token over 200 characters"
        );
        let books = [
            body!({ "name": "anilist", "library_types": ["comics"], "needs_key": false, "key_set": false }),
            body!({ "name": "metron", "library_types": ["comics"], "needs_key": true, "key_set": false }),
        ];
        let video = [
            body!({ "name": "tvmaze", "library_types": ["movies", "shows"], "needs_key": false, "key_set": false }),
            body!({ "name": "tmdb", "library_types": ["movies", "shows"], "needs_key": true, "key_set": true }),
        ];
        assert_eq!(
            listed(&app, &admin).await,
            Value::from([books.clone(), video].concat())
        );

        let (status, _, _) = call(
            &app,
            authorized(
                "PATCH",
                "/api/v1/modules/video",
                &admin,
                Some(body!({ "enabled": false })),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(listed(&app, &admin).await, Value::from(books.to_vec()));
        for (method, sent) in [("PUT", key("other")), ("DELETE", None)] {
            let (status, _, _) =
                call(&app, authorized(method, &key_of("tmdb"), &admin, sent)).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{method} while it is off");
        }
        let kept = sealed_key(&temp, "tmdb").expect("the key stays for when it is on again");
        let opened = test_provider_keys().open("tmdb", &kept).unwrap();
        assert_eq!(opened.as_str(), token);
    }

    #[tokio::test]
    async fn a_key_is_sealed_replaced_and_removed_by_an_admin_and_never_logged() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let member = logged_in(&temp, "bob", "member");
        let app = asking_app(&temp);
        let uri = key_of("tmdb");

        for (method, sent) in [("PUT", key("t-token")), ("DELETE", None)] {
            let (status, _, _) = call(&app, authorized(method, &uri, &member, sent)).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{method}");
        }
        assert_eq!(sealed_key(&temp, "tmdb"), None);

        for given in ["  t-token  ", "second"] {
            let ((status, _, answer), logs) =
                capture_logs_of(call(&app, authorized("PUT", &uri, &admin, key(given)))).await;
            assert_eq!(status, StatusCode::NO_CONTENT);
            assert!(answer.is_empty());
            assert!(logs.contains("tmdb has a new key"), "{logs}");
            assert!(!logs.contains(given.trim()), "{logs}");
            let sealed = sealed_key(&temp, "tmdb").unwrap();
            assert!(!sealed.contains(given.trim()));
            let opened = test_provider_keys().open("tmdb", &sealed).unwrap();
            assert_eq!(opened.as_str(), given.trim());
        }

        for _ in 0..2 {
            let (status, _, _) = call(&app, authorized("DELETE", &uri, &admin, None)).await;
            assert_eq!(status, StatusCode::NO_CONTENT, "also with no key left");
        }
        assert_eq!(sealed_key(&temp, "tmdb"), None);
    }

    #[tokio::test]
    async fn a_key_is_refused_for_a_provider_that_takes_none_and_when_it_cannot_be_one() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let app = asking_app(&temp);

        for provider in ["anilist", "goodreads", "TMDB"] {
            for (method, sent) in [("PUT", key("a-key")), ("DELETE", None)] {
                let (status, _, answer) =
                    call(&app, authorized(method, &key_of(provider), &admin, sent)).await;
                assert_eq!(status, StatusCode::NOT_FOUND, "{method} {provider}");
                assert_eq!(json(&answer), body!({ "error": "not_found" }));
            }
        }
        let too_long = "k".repeat(1001);
        for refused in [
            "",
            "   ",
            too_long.as_str(),
            "schlüssel",
            "a\r\nX-Injected: 1",
        ] {
            let (status, _, answer) = call(
                &app,
                authorized("PUT", &key_of("tmdb"), &admin, key(refused)),
            )
            .await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{refused:?}");
            assert_eq!(json(&answer), body!({ "error": "invalid_provider_key" }));
        }
        assert_eq!(sealed_key(&temp, "tmdb"), None);
    }

    #[tokio::test]
    async fn a_key_just_set_has_the_modules_look_up_what_waited_for_it_and_a_refused_one_doesnt() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let told = Arc::default();
        let app = app(CoreState {
            modules: two_modules_told(&told),
            ..temp.core_state(Mailer::Disabled)
        });
        let set = |given| authorized("PUT", &key_of("tmdb"), &admin, key(given));

        let (status, _, _) = call(&app, set("")).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(told.load(Ordering::SeqCst), 0);

        let (status, _, _) = call(&app, set("a-key")).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert_eq!(told.load(Ordering::SeqCst), 2);
    }
}
