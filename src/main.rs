use anyhow::Context;
use bookserver_backend::app_state::CoreState;
use bookserver_backend::book_module::BooksModule;
use bookserver_backend::config;
use bookserver_backend::database_related_scripts::db::checked_unix_time;
use bookserver_backend::database_related_scripts::db_email_settings;
use bookserver_backend::database_related_scripts::db_metadata;
use bookserver_backend::database_related_scripts::db_users;
use bookserver_backend::db::Database;
use bookserver_backend::listener::{plain_http_warning, Certificate};
use bookserver_backend::metadata::contact::Contact;
use bookserver_backend::metadata::metadata_jobs::MetadataJobs;
use bookserver_backend::metadata::provider_keys::ProviderKeyCipher;
use bookserver_backend::metadata::MetadataProviders;
use bookserver_backend::models::Directory;
use bookserver_backend::models::{MailSource, SmtpTls};
use bookserver_backend::routes::admin_web::PAGE_PATH;
use bookserver_backend::routes::api_routes::start_server;
use bookserver_backend::routes::email_helper::Mailer;
use bookserver_backend::routes::email_settings::MailSettings;
use bookserver_backend::routes::rate_limit::{AuthLimits, AUTH_PACE, SWEEP_INTERVAL};
use bookserver_backend::routes::registration::SetupCode;
use bookserver_backend::routes::totp_cipher::TotpCipher;
use bookserver_backend::routes::uploads;
use bookserver_backend::routes::watch_rooms::{self, WatchRooms};
use bookserver_backend::scanner::cover_image_retriever::Covers;
use bookserver_backend::scanner::folder_watch::FolderWatch;
use bookserver_backend::scanner::pdfium::bind_pdfium;
use bookserver_backend::scanner::scan_jobs::ScanJobs;
use bookserver_backend::server::server_modules;
use bookserver_backend::video_module::VideoModule;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::SystemTime;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt::init();

    let listen_address = config::get_listen_address().context("The listen settings are invalid")?;
    let certificate = match config::get_tls_files().context("The TLS settings are incomplete")? {
        Some(files) => Some(
            Certificate::load(files)
                .await
                .context("The certificate can't serve HTTPS")?,
        ),
        None => None,
    };
    if let Some(warning) = plain_http_warning(listen_address, certificate.is_some()) {
        tracing::warn!("{warning}");
    }
    let data = config::data_folder().context("The data folder can't be used")?;
    tracing::info!(
        "bookserver {}, data folder {}",
        env!("CARGO_PKG_VERSION"),
        data.display()
    );
    let admin_page =
        config::admin_page_folder().context("The ADMIN_WEB_DIR setting names no admin page")?;
    match &admin_page {
        Some(folder) => tracing::info!(
            "The admin page at {PAGE_PATH} is served from {}",
            folder.display()
        ),
        None => tracing::warn!(
            "No admin page found, so nothing is served at {PAGE_PATH}: put the release's admin folder beside the binary, or name it with ADMIN_WEB_DIR"
        ),
    }
    let db = Arc::new(Database::in_folder(&data).context("Failed to initialize the database")?);
    let started = checked_unix_time(SystemTime::now()).unwrap_or_default();
    tokio::spawn(uploads::sweep_staging(Arc::clone(&db), started));
    let secrets = config::load_or_create_secrets(&data).context("Failed to load secrets.toml")?;
    let signing_key = secrets.signing_key()?;
    let totp_cipher = TotpCipher::from_signing_key(&signing_key);
    let provider_keys = ProviderKeyCipher::from_signing_key(&signing_key);

    let email = config::get_email_config().context("The SMTP_* settings are incomplete")?;
    let metadata_contact = config::get_metadata_contact()
        .context("The METADATA_CONTACT or OPENLIBRARY_CONTACT setting is invalid")?;
    if email
        .as_ref()
        .is_some_and(|email| email.tls == SmtpTls::Off)
    {
        tracing::warn!(
            "SMTP_TLS=none: mail leaves this server unencrypted; use it only with a local catcher such as Mailpit"
        );
    }
    let email_in_app = Arc::clone(&db)
        .read(|conn| Ok(db_email_settings::stored(conn)?))
        .await
        .context("Failed to read the email settings set in the app")?;
    let mail = MailSettings::new(Mailer::from_config(email), &signing_key, email_in_app);
    match mail.source() {
        None => tracing::info!(
            "Email is off: SMTP_HOST is not set, and no settings were set in the app"
        ),
        Some(MailSource::App) => {
            tracing::info!("Email goes out through the settings set in the app")
        }
        Some(MailSource::Server) => {}
    }

    let (setup_code, setup_code_text) = SetupCode::generate();
    let has_accounts = Arc::clone(&db)
        .read(|conn| Ok(db_users::any_exists(conn)?))
        .await
        .context("Failed to check whether an account exists")?;
    if !has_accounts {
        // The one secret that is logged: the log is how it reaches whoever installed the
        // server, and it is worthless once the first account exists.
        tracing::warn!(
            "No account exists yet: the first sign-up needs the setup code {setup_code_text}"
        );
    }

    let covers = Covers::in_folder(&data.join("covers"))
        .context("Failed to create the cover folder in the data folder")?;

    let contact_in_app = Arc::clone(&db)
        .read(|conn| Ok(db_metadata::stored_contact(conn)?))
        .await
        .context("Failed to read the metadata contact set in the app")?;
    let metadata = MetadataProviders::new(
        Contact::new(metadata_contact, contact_in_app),
        provider_keys.clone(),
    )
    .context("Failed to set up the HTTP client for the metadata providers")?;

    let auth_limits = AuthLimits::new(AUTH_PACE);
    tokio::spawn(auth_limits.clone().sweep_every(SWEEP_INTERVAL));
    let watch_rooms = WatchRooms::new();
    tokio::spawn(watch_rooms.clone().tick_every(watch_rooms::TICK));

    let modules = server_modules(
        BooksModule::new(provider_keys, metadata, MetadataJobs::new())
            .with_pdfium(bind_pdfium().map(Arc::new)),
        VideoModule::new(watch_rooms),
    )
    .context("The compiled-in modules conflict")?;
    let scans = ScanJobs::start(Arc::clone(&db), covers.clone(), modules.clone());
    let directories = Arc::clone(&db)
        .read(|conn| {
            Ok(Database::get_all_entries_with_connection::<Directory>(
                conn,
            )?)
        })
        .await
        .context("Failed to read the added directories")?;
    let watch = FolderWatch::start(
        scans.clone(),
        directories
            .into_iter()
            .filter(|directory| directory.data.scanned)
            .map(|directory| (directory.id, PathBuf::from(directory.data.path))),
    );
    let core = CoreState {
        db,
        mail,
        setup_code,
        totp_cipher,
        covers,
        scans,
        watch,
        auth_limits,
        modules,
    };

    let stopped = start_server(core, listen_address, admin_page.as_deref(), certificate)
        .await
        .context("Server stopped with an error");
    // Returning would end the runtime, which waits for every blocking task, and one can be stuck
    // for good on a share that stopped answering (`within`, folder_watch.rs).
    std::process::exit(match stopped {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("Error: {error:?}");
            1
        }
    })
}
