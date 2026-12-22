//! The contact an admin sets in the app for the online providers that ask for one, whichever
//! module asks them.

use std::{sync::Arc, time::SystemTime};

use axum::{extract::State, http::StatusCode, Json};

use crate::{
    data_models::provider_model::{MetadataContact, MetadataContactChange},
    database_related_scripts::db_providers,
    db::{convert_system_time_to_unix_time, Database},
    error_types::AppErrors,
    providers::contact::{checked_contact, Contact, ContactError},
};

use super::extractors::{AdminSession, JsonBody};

/// `GET /api/v1/metadata/contact`: the contact the providers that ask for one are told, and where
/// it comes from — `app` or `server`, the start-up setting — both `null` without one.
pub async fn get_metadata_contact(
    _admin: AdminSession,
    State(contact): State<Contact>,
) -> Json<MetadataContact> {
    Json(match contact.current() {
        Some((contact, from)) => MetadataContact {
            contact: Some(contact),
            from: Some(from),
        },
        None => MetadataContact {
            contact: None,
            from: None,
        },
    })
}

/// `PUT /api/v1/metadata/contact` with `{"contact"}`: the contact the admin sets in the app, in
/// place of any before and over the start-up setting's; kept first, then named by the next
/// request. 204; 400 `invalid_metadata_contact` for one that isn't 1 to 200 printable ASCII
/// characters once trimmed.
pub async fn set_metadata_contact(
    _admin: AdminSession,
    State(db): State<Arc<Database>>,
    State(contact): State<Contact>,
    JsonBody(change): JsonBody<MetadataContactChange>,
) -> Result<StatusCode, AppErrors> {
    let checked = checked_contact(&change.contact).ok_or(ContactError::Invalid)?;
    let kept = checked.clone();
    let now = convert_system_time_to_unix_time(SystemTime::now());
    db.transact(move |conn| Ok(db_providers::keep_contact(conn, &kept, now)?))
        .await?;
    contact.set_in_app(Some(checked));
    tracing::info!("The metadata contact was set in the app");
    Ok(StatusCode::NO_CONTENT)
}

/// `DELETE /api/v1/metadata/contact`: the contact set in the app is removed, and the start-up
/// setting's — if there is one — counts again. 204, also when none was set.
pub async fn remove_metadata_contact(
    _admin: AdminSession,
    State(db): State<Arc<Database>>,
    State(contact): State<Contact>,
) -> Result<StatusCode, AppErrors> {
    db.transact(|conn| Ok(db_providers::forget_contact(conn)?))
        .await?;
    contact.set_in_app(None);
    tracing::info!("The metadata contact set in the app was removed");
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use axum::{http::StatusCode, Router};

    use crate::{
        app_state::CoreState,
        database_related_scripts::db_providers,
        providers::contact::{Contact, ContactSource},
        routes::{api_routes::core_app, email_helper::Mailer},
        test_support::{authorized, call, capture_logs_of, json, logged_in, TempDatabase},
    };

    const CONTACT: &str = "/api/v1/metadata/contact";

    /// The contact the app set, as the database keeps it.
    fn stored_contact(temp: &TempDatabase) -> Option<String> {
        temp.db
            .read_now(|conn| Ok(db_providers::stored_contact(conn)?))
            .unwrap()
    }

    /// What `GET /api/v1/metadata/contact` answers.
    async fn contact_shown(app: &Router, admin: &str) -> serde_json::Value {
        let (status, _, body) = call(app, authorized("GET", CONTACT, admin, None)).await;
        assert_eq!(status, StatusCode::OK);
        json(&body)
    }

    fn body(contact: &str) -> Option<serde_json::Value> {
        Some(serde_json::json!({ "contact": contact }))
    }

    #[tokio::test]
    async fn an_admin_sets_and_removes_the_metadata_contact_which_the_state_names_at_once_and_is_never_logged(
    ) {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let member = logged_in(&temp, "bob", "member");
        let core = temp.core_state(Mailer::Disabled);
        let contact = core.contact.clone();
        let app = core_app(core);

        for (method, sent) in [
            ("GET", None),
            ("PUT", body("bob@example.org")),
            ("DELETE", None),
        ] {
            let (status, _, _) = call(&app, authorized(method, CONTACT, &member, sent)).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{method}");
        }
        assert_eq!(stored_contact(&temp), None);
        assert_eq!(
            contact_shown(&app, &admin).await,
            serde_json::json!({ "contact": null, "from": null })
        );

        let ((status, _, answer), logs) = capture_logs_of(call(
            &app,
            authorized("PUT", CONTACT, &admin, body("  alice@example.org  ")),
        ))
        .await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert!(answer.is_empty());
        assert!(
            logs.contains("The metadata contact was set in the app"),
            "{logs}"
        );
        assert!(!logs.contains("alice@example.org"), "{logs}");
        assert_eq!(stored_contact(&temp).as_deref(), Some("alice@example.org"));
        assert_eq!(
            contact.current(),
            Some(("alice@example.org".to_string(), ContactSource::App)),
            "every module's providers name it from the next request on"
        );
        assert_eq!(
            contact_shown(&app, &admin).await,
            serde_json::json!({ "contact": "alice@example.org", "from": "app" })
        );

        let (status, _, _) = call(
            &app,
            authorized("PUT", CONTACT, &admin, body("https://example.org/alice")),
        )
        .await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert_eq!(
            stored_contact(&temp).as_deref(),
            Some("https://example.org/alice")
        );

        for _ in 0..2 {
            let (status, _, _) = call(&app, authorized("DELETE", CONTACT, &admin, None)).await;
            assert_eq!(status, StatusCode::NO_CONTENT, "also with none left");
        }
        assert_eq!(stored_contact(&temp), None);
        assert_eq!(contact.current(), None);
        assert_eq!(
            contact_shown(&app, &admin).await,
            serde_json::json!({ "contact": null, "from": null })
        );
    }

    #[tokio::test]
    async fn the_start_up_settings_contact_counts_while_the_app_has_none() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let app = core_app(CoreState {
            contact: Contact::new(Some("server@example.org".to_string()), None),
            ..temp.core_state(Mailer::Disabled)
        });
        let server = serde_json::json!({ "contact": "server@example.org", "from": "server" });

        assert_eq!(contact_shown(&app, &admin).await, server);

        let (status, _, _) = call(
            &app,
            authorized("PUT", CONTACT, &admin, body("app@example.org")),
        )
        .await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert_eq!(
            contact_shown(&app, &admin).await,
            serde_json::json!({ "contact": "app@example.org", "from": "app" }),
            "the app's wins"
        );

        let (status, _, _) = call(&app, authorized("DELETE", CONTACT, &admin, None)).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert_eq!(contact_shown(&app, &admin).await, server);
    }

    #[tokio::test]
    async fn a_contact_that_cannot_be_one_is_refused_and_nothing_is_kept() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let app = core_app(temp.core_state(Mailer::Disabled));

        let too_long = format!("{}@example.org", "a".repeat(190));
        for refused in [
            "",
            "   ",
            too_long.as_str(),
            "jörg@example.org",
            "alice@example.org\r\nX-Injected: 1",
            "tab\tinside@example.org",
        ] {
            let (status, _, answer) =
                call(&app, authorized("PUT", CONTACT, &admin, body(refused))).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{refused:?}");
            assert_eq!(
                json(&answer),
                serde_json::json!({ "error": "invalid_metadata_contact" }),
                "{refused:?}"
            );
        }
        let (status, _, _) = call(
            &app,
            authorized(
                "PUT",
                CONTACT,
                &admin,
                Some(serde_json::json!({ "email": "alice@example.org" })),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(stored_contact(&temp), None);
        assert_eq!(
            contact_shown(&app, &admin).await,
            serde_json::json!({ "contact": null, "from": null })
        );
    }
}
