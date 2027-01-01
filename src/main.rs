use anyhow::Context;
use bookserver_backend::server::{server_modules, BuiltModules};
#[cfg(feature = "books")]
use bookserver_books::{
    book_module::BooksModule,
    metadata::{metadata_jobs::MetadataJobs, MetadataProviders},
    routes::uploads,
    scanner::{pdf_helper, pdf_helpers::PdfHelpers},
};
use bookserver_core::app_state::CoreState;
use bookserver_core::config;
#[cfg(feature = "books")]
use bookserver_core::database_related_scripts::db::checked_unix_time;
use bookserver_core::database_related_scripts::db_email_settings;
use bookserver_core::database_related_scripts::db_providers;
use bookserver_core::database_related_scripts::db_users;
use bookserver_core::db::Database;
use bookserver_core::listener::{plain_http_warning, Certificate};
use bookserver_core::models::{MailSource, SmtpTls};
use bookserver_core::modules::ModuleSwitches;
use bookserver_core::providers::contact::{get_metadata_contact, Contact};
use bookserver_core::providers::keys::ProviderKeyCipher;
use bookserver_core::routes::admin_web::PAGE_PATH;
use bookserver_core::routes::api_routes::start_server;
use bookserver_core::routes::email_helper::Mailer;
use bookserver_core::routes::email_settings::MailSettings;
use bookserver_core::routes::module_switches::watched_directories;
use bookserver_core::routes::rate_limit::{AuthLimits, AUTH_PACE, SWEEP_INTERVAL};
use bookserver_core::routes::registration::SetupCode;
use bookserver_core::routes::totp_cipher::TotpCipher;
use bookserver_core::scanner::cover_image_retriever::Covers;
use bookserver_core::scanner::folder_watch::FolderWatch;
use bookserver_core::scanner::scan_jobs::ScanJobs;
#[cfg(feature = "music")]
use bookserver_music::{metadata::MusicMetadata, music_module::MusicModule};
#[cfg(feature = "photos")]
use bookserver_photos::photos_module::PhotosModule;
#[cfg(feature = "reports")]
use bookserver_reports::reports_module::ReportsModule;
#[cfg(feature = "video")]
use bookserver_video::{
    conversion::{encoders::Converter, sessions::Conversions},
    metadata::{upkeep, VideoMetadata},
    routes::watch_rooms::{self, WatchRooms},
    scanner::ffprobe::Ffprobe,
    video_module::VideoModule,
};
use std::sync::Arc;

fn main() -> anyhow::Result<()> {
    // Before anything of the server starts: a helper has no log, no settings and no data folder.
    #[cfg(feature = "books")]
    if std::env::args_os()
        .nth(1)
        .is_some_and(|argument| argument == pdf_helper::ARGUMENT)
    {
        return pdf_helper::run().context("The PDF helper stopped");
    }
    serve()
}

#[tokio::main]
async fn serve() -> anyhow::Result<()> {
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
    let secrets = config::load_or_create_secrets(&data).context("Failed to load secrets.toml")?;
    let signing_key = secrets.signing_key()?;
    let totp_cipher = TotpCipher::from_signing_key(&signing_key);

    let email = config::get_email_config().context("The SMTP_* settings are incomplete")?;

    #[cfg(any(feature = "books", feature = "video", feature = "photos"))]
    let scan_threads = config::get_scan_threads().context("The SCAN_THREADS setting is invalid")?;
    // The modules are built before the database opens, which runs their migrations too; the
    // contact set in the app is read into the providers' contact once it is open.
    let metadata_contact = get_metadata_contact()
        .context("The METADATA_CONTACT or OPENLIBRARY_CONTACT setting is invalid")?;
    let contact = Contact::new(metadata_contact, None);
    let provider_keys = ProviderKeyCipher::from_signing_key(&signing_key);
    #[cfg(feature = "books")]
    let books = {
        let metadata = MetadataProviders::new(contact.clone(), provider_keys.clone())
            .context("Failed to set up the HTTP client for the metadata providers")?;
        let pdf_helpers =
            PdfHelpers::of_this_binary().context("The server's own binary can't be found")?;
        let on_trial = pdf_helpers.clone();
        std::thread::spawn(move || on_trial.try_out());
        BooksModule::new(metadata, MetadataJobs::new())
            .with_pdf_helpers(pdf_helpers)
            .with_scan_threads(scan_threads)
    };
    #[cfg(feature = "music")]
    let music = MusicModule::new(
        MusicMetadata::new(contact.clone())
            .context("Failed to set up the HTTP clients for MusicBrainz")?,
    );
    #[cfg(feature = "video")]
    let video_metadata = VideoMetadata::new(provider_keys.clone())
        .context("Failed to set up the HTTP client for TMDB")?;
    #[cfg(feature = "video")]
    let video = {
        let watch_rooms = WatchRooms::new();
        tokio::spawn(watch_rooms.clone().tick_every(watch_rooms::TICK));
        let folder =
            config::get_ffmpeg_folder().context("The FFMPEG_PATH setting names no ffmpeg")?;
        let ffprobe = Ffprobe::of(folder.clone());
        let converter = Converter::of(folder);
        let on_trial = (ffprobe.clone(), converter.clone());
        std::thread::spawn(move || {
            on_trial.0.try_out();
            on_trial.1.try_out();
        });
        let conversions = Conversions::in_folder(data.join("conversions"), converter)
            .context("The data folder's conversions folder can't be emptied")?;
        tokio::spawn(conversions.clone().keep_up());
        VideoModule::new(watch_rooms, video_metadata.clone())
            .with_ffprobe(ffprobe)
            .with_conversions(conversions)
            .with_scan_threads(scan_threads)
    };
    let modules = server_modules(BuiltModules {
        #[cfg(feature = "books")]
        books,
        #[cfg(feature = "music")]
        music,
        #[cfg(feature = "video")]
        video,
        #[cfg(feature = "photos")]
        photos: PhotosModule::new(scan_threads),
        #[cfg(feature = "reports")]
        reports: ReportsModule::default(),
    })
    .context("The compiled-in modules conflict")?;
    tracing::info!(
        "Modules compiled in: {}",
        modules
            .iter()
            .map(|module| module.id().as_str())
            .collect::<Vec<_>>()
            .join(", ")
    );

    let db = Arc::new(
        Database::in_folder(&data, &modules).context("Failed to initialize the database")?,
    );
    #[cfg(feature = "books")]
    {
        let started = checked_unix_time(std::time::SystemTime::now()).unwrap_or_default();
        tokio::spawn(uploads::sweep_staging(Arc::clone(&db), started));
    }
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
        .read(|conn| Ok(db_providers::stored_contact(conn)?))
        .await
        .context("Failed to read the metadata contact set in the app")?;
    contact.set_in_app(contact_in_app);

    let auth_limits = AuthLimits::new(AUTH_PACE);
    tokio::spawn(auth_limits.clone().sweep_every(SWEEP_INTERVAL));
    let switches = ModuleSwitches::load(&db, &modules)
        .context("Failed to read which modules are switched off")?;
    #[cfg(feature = "video")]
    tokio::spawn(upkeep::keep_up(
        video_metadata,
        Arc::clone(&db),
        covers.clone(),
        modules.clone(),
        switches.clone(),
    ));
    let scans = ScanJobs::start(
        Arc::clone(&db),
        covers.clone(),
        modules.clone(),
        switches.clone(),
    );
    let directories = db
        .read_now(|conn| watched_directories(conn, &modules, &switches))
        .context("Failed to read the added directories")?;
    let watch = FolderWatch::start(scans.clone(), directories);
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
        switches,
        contact,
        provider_keys,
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
