use std::{net::SocketAddr, path::Path};

use axum::{
    extract::{Request, State},
    middleware::{self, Next},
    response::Response,
    routing::{delete, get, patch, post, put},
    Router,
};
use axum_server::Handle;
use tokio::net::TcpListener;
use tracing::info;

use crate::{
    app_state::CoreState,
    error_types::RoutingErrors,
    listener::{
        serve, stop_on_signal, Certificate, CERTIFICATE_CHECK_INTERVAL, CONNECTION_TIME_LIMIT,
    },
    modules::{ModuleId, ModuleSwitches},
    routes::admin_web::with_admin_page,
    routes::api_caller::{
        account::{
            change_email, change_password, change_username, confirm_email_change,
            end_device_session, get_account, list_sessions,
        },
        authentication::{
            confirm_password_reset, log_out, refresh_session, request_password_reset,
            resend_verification_code, sign_in, sign_up, verify_email,
        },
        directories::{add_directory, list_directories, remove_directory},
        email::{get_email_settings, remove_email_settings, send_test_mail, set_email_settings},
        helpers::{method_not_allowed, not_found, ping_server, server_info},
        invites::{
            add_invite, get_sign_up_settings, list_invites, remove_invite, replace_sign_up_settings,
        },
        libraries::{add_library, delete_library, get_libraries, update_library},
        locales::{
            add_locale, delete_locale_text, get_translations, list_locale_texts, list_locales,
            list_managed_locales, save_locale_text, update_locale,
        },
        metadata_contact::{get_metadata_contact, remove_metadata_contact, set_metadata_contact},
        metadata_providers::{list_metadata_providers, remove_provider_key, set_provider_key},
        modules::{list_modules, switch_module},
        scans::{scan_all_directories, scan_directory, scan_status},
        settings::{get_settings, replace_settings},
        totp::{
            disable_totp, finalize_totp_set_up, renew_totp_recovery_codes, sign_in_totp,
            sign_in_totp_with_recovery_code, totp_start_set_up, totp_status,
        },
        uploads::{list_folders, preview_uploads, upload_file},
        users::{
            create_reset_code, disable_user, enable_user, get_library_access, list_users,
            remove_user, set_library_access, turn_off_two_factor, update_user,
        },
    },
};

/// Binds to `address` and serves the API, and the admin page in `admin_page` if there is one —
/// over HTTPS only when there is a `certificate`, which is read again once a day — until Ctrl-C
/// or SIGTERM stops it.
pub async fn start_server(
    core: CoreState,
    address: SocketAddr,
    admin_page: Option<&Path>,
    certificate: Option<Certificate>,
) -> Result<(), RoutingErrors> {
    let modules = core.modules.clone();
    let router = with_admin_page(app(core), admin_page);

    let listener = TcpListener::bind(address)
        .await
        .and_then(TcpListener::into_std)
        .map_err(RoutingErrors::TcpListenerCreationFailed)?;
    let scheme = if certificate.is_some() {
        "https"
    } else {
        "http"
    };
    info!("Starting server on {scheme}://{address}");

    let tls = certificate.map(|certificate| {
        let config = certificate.config();
        tokio::spawn(certificate.reload_every(CERTIFICATE_CHECK_INTERVAL));
        config
    });
    let handle = Handle::new();
    let stopping = handle.clone();
    let told = tokio::spawn(async move {
        stop_on_signal(stopping).await;
        modules.stopping();
    });
    serve(router, listener, tls, handle, CONNECTION_TIME_LIMIT).await?;
    // Without a request under way that is at once, maybe before the modules have cleaned up.
    let _ = told.await;
    info!("Server stopped");
    Ok(())
}

/// Everything the server answers: `/health`, and under `/api/v1` the core's routes with each
/// module's in `core.modules`, which answer 404 while it is switched off.
pub fn app(core: CoreState) -> Router {
    let api = core
        .modules
        .iter()
        .fold(core_routes().with_state(core.clone()), |api, module| {
            // `layer` rather than `route_layer`, so a wrong method answers 404 too while the module
            // is off; that covers the 405 only once the module's routes carry their own.
            let routes = module
                .router(&core)
                .method_not_allowed_fallback(method_not_allowed)
                .layer(middleware::from_fn_with_state(
                    (core.switches.clone(), module.id()),
                    while_on,
                ));
            match module.id() {
                // The apps already released call books' and video's paths without a module's name.
                ModuleId::Books | ModuleId::Video => api.merge(routes),
                ModuleId::Music | ModuleId::Photos | ModuleId::Reports => {
                    api.nest(&format!("/{}", module.id()), routes)
                }
            }
        });
    // The fallbacks last: `method_not_allowed_fallback` reaches only the routes already there.
    Router::new()
        .route("/health", get(ping_server))
        .nest("/api/v1", api)
        .fallback(not_found)
        .method_not_allowed_fallback(method_not_allowed)
}

/// Lets a request through to module `id`'s route while the module is on; switched off, the route
/// answers as one no module serves.
async fn while_on(
    State((switches, id)): State<(ModuleSwitches, ModuleId)>,
    request: Request,
    next: Next,
) -> Response {
    if switches.is_on(id) {
        next.run(request).await
    } else {
        not_found().await
    }
}

/// The core alone, with no module, for the core's route tests.
#[cfg(any(test, feature = "test-support"))]
pub fn core_app(core: CoreState) -> Router {
    app(CoreState {
        modules: crate::modules::Modules::default(),
        ..core
    })
}

/// The core's routes, relative to `/api/v1`. Routes mapped to `not_implemented` are placeholders
/// whose handlers don't exist yet.
fn core_routes() -> Router<CoreState> {
    Router::new()
        .route("/scan", post(scan_all_directories))
        .route("/scan/status", get(scan_status))
        .route("/libraries", get(get_libraries).post(add_library))
        .route(
            "/libraries/{id}",
            patch(update_library).delete(delete_library),
        )
        .route("/directories", get(list_directories).post(add_directory))
        .route("/directories/{id}", delete(remove_directory))
        .route("/directories/{id}/scan", post(scan_directory))
        .route("/directories/{id}/folders", get(list_folders))
        .route("/directories/{id}/upload_previews", post(preview_uploads))
        .route("/directories/{id}/files/{*path}", put(upload_file))
        .route("/modules", get(list_modules))
        .route("/modules/{name}", patch(switch_module))
        .route(
            "/email/settings",
            get(get_email_settings)
                .put(set_email_settings)
                .delete(remove_email_settings),
        )
        .route("/email/test_mails", post(send_test_mail))
        .route(
            "/metadata/contact",
            get(get_metadata_contact)
                .put(set_metadata_contact)
                .delete(remove_metadata_contact),
        )
        .route("/metadata/providers", get(list_metadata_providers))
        .route(
            "/metadata/providers/{name}/key",
            put(set_provider_key).delete(remove_provider_key),
        )
        .route("/server", get(server_info))
        .route("/auth/register", post(sign_up))
        .route("/auth/verify_email", post(verify_email))
        .route("/auth/verify_email/resend", post(resend_verification_code))
        .route("/auth/login", post(sign_in))
        .route("/auth/login/totp", post(sign_in_totp))
        .route(
            "/auth/login/recovery_code",
            post(sign_in_totp_with_recovery_code),
        )
        .route("/auth/logout", post(log_out))
        .route("/auth/refresh", post(refresh_session))
        .route("/auth/password_reset", post(request_password_reset))
        .route("/auth/password_reset/confirm", post(confirm_password_reset))
        .route("/account", get(get_account))
        .route("/account/password", put(change_password))
        .route("/account/sessions", get(list_sessions))
        .route("/account/sessions/{id}", delete(end_device_session))
        .route("/account/username", put(change_username))
        .route("/account/email", put(change_email))
        .route("/account/email/confirm", post(confirm_email_change))
        .route("/account/settings", get(get_settings).put(replace_settings))
        .route("/account/totp", get(totp_status).post(totp_start_set_up))
        .route("/account/totp/confirm", post(finalize_totp_set_up))
        .route("/account/totp/disable", post(disable_totp))
        .route(
            "/account/totp/recovery_codes",
            post(renew_totp_recovery_codes),
        )
        .route("/users", get(list_users))
        .route("/users/{id}", patch(update_user).delete(remove_user))
        .route(
            "/users/{id}/disabled",
            put(disable_user).delete(enable_user),
        )
        .route("/users/{id}/password_reset_code", post(create_reset_code))
        .route("/users/{id}/two_factor", delete(turn_off_two_factor))
        .route(
            "/users/{id}/library_access",
            get(get_library_access).put(set_library_access),
        )
        .route("/invites", get(list_invites).post(add_invite))
        .route("/invites/{id}", delete(remove_invite))
        .route(
            "/settings/sign_up",
            get(get_sign_up_settings).put(replace_sign_up_settings),
        )
        .route("/locales", get(list_locales).post(add_locale))
        .route("/locales/managed", get(list_managed_locales))
        .route("/locales/{code}", patch(update_locale))
        .route("/locales/{code}/translations", get(get_translations))
        .route("/locales/{code}/texts", get(list_locale_texts))
        .route(
            "/locales/{code}/texts/{namespace}/{name}",
            put(save_locale_text).delete(delete_locale_text),
        )
}

#[cfg(test)]
mod tests {
    use axum::{
        body::{to_bytes, Body},
        http::{Request, StatusCode},
    };
    use tower::ServiceExt;

    use axum::Router;

    use super::core_app;
    use crate::{
        app_state::CoreState,
        routes::email_helper::Mailer,
        test_support::{call, guarded, json, TempDatabase},
    };

    #[tokio::test]
    async fn health_answers_pong_through_the_router() {
        let temp = TempDatabase::open();
        let app = core_app(temp.core_state(Mailer::Disabled));

        let response = app
            .oneshot(Request::get("/health").body(Body::empty()).unwrap())
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        let body = to_bytes(response.into_body(), 1024).await.unwrap();
        assert_eq!(&body[..], b"pong");
    }

    /// A module whose one route, `GET /things`, answers its id.
    struct Mounted(crate::modules::ModuleId);

    impl crate::modules::Module for Mounted {
        fn id(&self) -> crate::modules::ModuleId {
            self.0
        }

        fn library_types(&self) -> &'static [crate::models::LibraryType] {
            &[]
        }

        fn router(&self, _core: &CoreState) -> Router {
            let id = self.0.as_str();
            Router::new().route("/things", axum::routing::get(move || async move { id }))
        }
    }

    fn mounted_app(temp: &TempDatabase) -> Router {
        use crate::modules::{ModuleId, Modules};
        let modules = Modules::new(vec![
            std::sync::Arc::new(Mounted(ModuleId::Video)),
            std::sync::Arc::new(Mounted(ModuleId::Music)),
            std::sync::Arc::new(Mounted(ModuleId::Photos)),
        ])
        .unwrap();
        super::app(CoreState {
            modules,
            ..temp.core_state(Mailer::Disabled)
        })
    }

    #[tokio::test]
    async fn video_routes_are_mounted_under_api_v1_and_a_new_modules_under_its_name() {
        let temp = TempDatabase::open();
        let app = mounted_app(&temp);

        for (uri, expected) in [
            ("/api/v1/things", "video"),
            ("/api/v1/music/things", "music"),
            ("/api/v1/photos/things", "photos"),
        ] {
            let request = Request::get(uri).body(Body::empty()).unwrap();
            let (status, _, body) = call(&app, request).await;
            assert_eq!(status, StatusCode::OK, "{uri}");
            assert_eq!(body, expected.as_bytes(), "{uri}");
        }
        let (status, _, _) = call(&app, guarded(None)).await;
        assert_eq!(
            status,
            StatusCode::UNAUTHORIZED,
            "the core's routes are there too"
        );
    }

    #[tokio::test]
    async fn a_modules_routes_answer_a_wrong_method_or_path_as_the_cores_do() {
        let temp = TempDatabase::open();
        let mounted = mounted_app(&temp);

        for (app, method, uri, status, key) in [
            (
                &mounted,
                "DELETE",
                "/api/v1/music/things",
                405,
                "method_not_allowed",
            ),
            (&mounted, "GET", "/api/v1/music/nothing", 404, "not_found"),
            (&mounted, "GET", "/api/v1/video/things", 404, "not_found"),
        ] {
            let request = Request::builder()
                .method(method)
                .uri(uri)
                .body(Body::empty())
                .unwrap();
            let (answered, _, body) = call(app, request).await;
            assert_eq!(answered.as_u16(), status, "{method} {uri}");
            assert_eq!(
                json(&body),
                serde_json::json!({ "error": key }),
                "{method} {uri}"
            );
        }
    }
}
