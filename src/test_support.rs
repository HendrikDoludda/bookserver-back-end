//! Shared fixtures for the unit tests.

use std::{
    fs,
    future::Future,
    io::{Cursor, Write},
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use axum::{
    body::{to_bytes, Body},
    http::{HeaderMap, HeaderName, HeaderValue, Request, StatusCode},
    response::{IntoResponse, Response},
    Router,
};
use image::{DynamicImage, ImageFormat};
use lofty::{
    config::WriteOptions,
    id3::v2::Id3v2Tag,
    mp4::{Atom, AtomData, AtomIdent, Ilst},
    ogg::tag::VorbisComments,
    picture::{Picture, PictureType},
    tag::{ItemKey, ItemValue, Tag, TagExt, TagItem, TagType},
};
use rusqlite::{params, Connection};
use serde_json::{json, Map, Value};
use tower::ServiceExt;
use tracing::{instrument::WithSubscriber, subscriber::NoSubscriber, Dispatch, Subscriber};
use uuid::Uuid;
use zip::{write::SimpleFileOptions, ZipWriter};

use crate::{
    app_state::CoreState,
    audio::tags::Chapter,
    book_module::BooksState,
    database_related_scripts::{
        db::{configure, Database},
        migrations, translation_seed,
    },
    error_types::{AppErrors, ModuleError, INTERNAL},
    metadata::{metadata_jobs::MetadataJobs, provider_keys::ProviderKeyCipher, MetadataProviders},
    models::{EmailConfig, SmtpTls},
    modules::Modules,
    routes::{
        api_routes::core_app,
        auth::{hash_secret, hash_token},
        email_helper::{EmailInformation, Mailer},
        email_settings::MailSettings,
        rate_limit::AuthLimits,
        registration::SetupCode,
        totp_cipher::TotpCipher,
    },
    scanner::{cover_image_retriever::Covers, folder_watch::FolderWatch, scan_jobs::ScanJobs},
};

/// The setup code of every test router; first sign-ups in tests send it.
pub const TEST_SETUP_CODE: &str = "SETUP234";

/// The TOTP cipher of every test router.
pub fn test_cipher() -> TotpCipher {
    TotpCipher::from_signing_key(&[7; 32])
}

pub fn test_provider_keys() -> ProviderKeyCipher {
    ProviderKeyCipher::from_signing_key(&[7; 32])
}

/// A fresh in-memory database with every migration applied and the shipped translations synced,
/// as the server starts.
pub fn memory_connection() -> Connection {
    let mut conn = migrated_connection();
    translation_seed::run(&mut conn).expect("sync the shipped translations");
    conn
}

/// A fresh in-memory database with every migration applied and every table empty, for tests of
/// the schema and of the sync itself.
pub fn migrated_connection() -> Connection {
    let mut conn = Connection::open_in_memory().expect("open an in-memory database");
    configure(&conn).expect("configure the connection");
    migrations::run(&mut conn).expect("run the migrations");
    conn
}

/// Inserts a user with plain SQL, so fixtures don't depend on the model code under test.
pub fn insert_user(conn: &Connection, username: &str) -> i64 {
    conn.execute(
        "INSERT INTO users (username, password_hash, email) VALUES (?1, 'not-a-hash', ?2)",
        params![username, format!("{username}@example.com")],
    )
    .expect("insert a user");
    conn.last_insert_rowid()
}

/// Inserts an enabled language with plain SQL, its code as its name. Tests use codes from
/// `qaa`–`qtz`, which ISO 639-2 reserves for local use, so they never clash with a shipped one.
pub fn insert_language(conn: &Connection, code: &str, sort_order: i64) {
    conn.execute(
        "INSERT INTO locales (code, display_name, sort_order) VALUES (?1, ?1, ?2)",
        params![code, sort_order],
    )
    .expect("insert a language");
}

/// Inserts a key for `audience` (`frontend` or `backend`) with plain SQL, and its text in each
/// language of `texts`.
pub fn insert_texts(
    conn: &Connection,
    audience: &str,
    namespace: &str,
    name: &str,
    texts: &[(&str, &str)],
) {
    conn.execute(
        "INSERT INTO translation_keys (audience, namespace, name) VALUES (?1, ?2, ?3)",
        params![audience, namespace, name],
    )
    .expect("insert a key");
    let key_id = conn.last_insert_rowid();
    for (code, text) in texts {
        conn.execute(
            "INSERT INTO translations (locale_code, key_id, value) VALUES (?1, ?2, ?3)",
            params![code, key_id, text],
        )
        .expect("insert a text");
    }
}

/// A text as the catalog stores it, read with plain SQL.
pub fn stored_text(conn: &Connection, code: &str, namespace: &str, name: &str) -> String {
    conn.query_row(
        "SELECT t.value FROM translations t JOIN translation_keys k ON k.id = t.key_id \
         WHERE t.locale_code = ?1 AND k.namespace = ?2 AND k.name = ?3",
        params![code, namespace, name],
        |row| row.get(0),
    )
    .expect("the text is stored")
}

/// The code in a mail from `email_codes::code_mail`: the line indented by four spaces.
pub fn code_in(mail: &EmailInformation) -> String {
    mail.body
        .lines()
        .find_map(|line| line.strip_prefix("    "))
        .expect("the mail carries a code")
        .to_string()
}

/// The module's error `result` failed with, if it failed with one of type `E`.
pub fn module_error<E: ModuleError>(result: &Result<impl Sized, AppErrors>) -> Option<&E> {
    result.as_ref().err()?.module()
}

/// An answer's status and JSON body.
pub async fn json_answer(response: Response) -> (StatusCode, Value) {
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 1024)
        .await
        .unwrap();
    (status, serde_json::from_slice(&bytes).unwrap())
}

/// Checks that each error answers with its status and `{"error": key}`.
pub async fn assert_error_answers(cases: Vec<(AppErrors, StatusCode, &'static str)>) {
    for (error, expected_status, expected_key) in cases {
        let label = error.to_string();
        let (status, body) = json_answer(error.into_response()).await;
        assert_eq!(status, expected_status, "{label}");
        assert_eq!(body, json!({ "error": expected_key }), "{label}");
    }
}

/// Checks that each error answers 500 `internal_error`, which tells nothing of its detail.
pub async fn assert_internal_answers(cases: Vec<AppErrors>) {
    let (status, key) = INTERNAL;
    assert_error_answers(cases.into_iter().map(|err| (err, status, key)).collect()).await;
}

/// Runs `f` and answers everything it logged through `tracing` on this thread, as plain text.
pub fn capture_logs(f: impl FnOnce()) -> String {
    let (subscriber, buffer) = log_capture();
    tracing::subscriber::with_default(subscriber, f);
    logged(&buffer)
}

/// Runs `future` and answers its output and everything it logged through `tracing` while it ran,
/// as plain text; what a task it hands work to logs is not caught.
pub async fn capture_logs_of<T>(future: impl Future<Output = T>) -> (T, String) {
    let (subscriber, buffer) = log_capture();
    let output = future.with_subscriber(subscriber).await;
    (output, logged(&buffer))
}

// While a single subscriber is registered, tracing caches a log line's interest from the default
// of whichever thread reaches it first — on another test's thread, none — so a capture would miss
// that line; a second one, idle for the whole run, keeps it from doing so.
static IDLE_SUBSCRIBER: LazyLock<Dispatch> =
    LazyLock::new(|| Dispatch::new(NoSubscriber::default()));

/// A subscriber writing plain log lines into the buffer it comes with.
fn log_capture() -> (impl Subscriber + Send + Sync, Arc<Mutex<Vec<u8>>>) {
    LazyLock::force(&IDLE_SUBSCRIBER);
    let buffer = Arc::new(Mutex::new(Vec::new()));
    let writer = {
        let buffer = Arc::clone(&buffer);
        move || LogBuffer(Arc::clone(&buffer))
    };
    let subscriber = tracing_subscriber::fmt()
        .with_writer(writer)
        .with_ansi(false)
        .finish();
    (subscriber, buffer)
}

fn logged(buffer: &Mutex<Vec<u8>>) -> String {
    let bytes = buffer.lock().unwrap().clone();
    String::from_utf8(bytes).expect("log lines are UTF-8")
}

/// The writer behind `capture_logs` and `capture_logs_of`: every line lands in the shared buffer.
struct LogBuffer(Arc<Mutex<Vec<u8>>>);

impl Write for LogBuffer {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// A local port nothing listens on: bound and released at once.
pub fn unused_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .expect("bind a free port")
        .local_addr()
        .expect("read the port")
        .port()
}

/// A mailer whose SMTP server refuses every connection, for the paths where sending fails.
pub fn unreachable_mailer() -> Mailer {
    Mailer::from_config(Some(EmailConfig {
        host: "127.0.0.1".to_string(),
        port: unused_port(),
        tls: SmtpTls::Off,
        credentials: None,
        from: "server@example.com".to_string(),
        from_name: "Book Server".to_string(),
    }))
}

/// How an [`SmtpStub`] answers.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SmtpStubAnswer {
    /// Takes every login and every mail, as Mailpit does.
    Takes,
    /// Refuses every login with 535.
    RefusesLogin,
    /// Refuses every recipient with 550.
    RefusesRecipient,
    /// Takes the connection and never says a word.
    Silent,
}

/// One mail an [`SmtpStub`] took.
#[derive(Debug, Clone)]
pub struct StubMail {
    /// The address of `MAIL FROM:<…>`.
    pub from: String,
    /// The address of each `RCPT TO:<…>`.
    pub to: Vec<String>,
    /// Its headers and body as sent after `DATA`, lines joined by `\n`.
    pub data: String,
    /// Whether the client logged in before sending it.
    pub logged_in: bool,
}

/// A plain SMTP server's stand-in on a local port: it offers `AUTH PLAIN` but no STARTTLS, and
/// keeps each mail it takes.
pub struct SmtpStub {
    pub port: u16,
    mails: Arc<Mutex<Vec<StubMail>>>,
}

impl SmtpStub {
    pub async fn start(answer: SmtpStubAnswer) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind a local port");
        let port = listener.local_addr().expect("read the port").port();
        let mails = Arc::new(Mutex::new(Vec::new()));
        let kept = Arc::clone(&mails);
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                tokio::spawn(smtp_conversation(stream, answer, Arc::clone(&kept)));
            }
        });
        SmtpStub { port, mails }
    }

    /// Settings that mail through this stub: unencrypted, without a login.
    pub fn config(&self) -> EmailConfig {
        EmailConfig {
            host: "127.0.0.1".to_string(),
            port: self.port,
            tls: SmtpTls::Off,
            credentials: None,
            from: "server@example.com".to_string(),
            from_name: "Book Server".to_string(),
        }
    }

    /// The mails taken so far, in order.
    pub fn mails(&self) -> Vec<StubMail> {
        self.mails.lock().unwrap().clone()
    }
}

/// One client's SMTP conversation with a stub, until it quits or hangs up.
async fn smtp_conversation(
    stream: tokio::net::TcpStream,
    answer: SmtpStubAnswer,
    mails: Arc<Mutex<Vec<StubMail>>>,
) {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    if answer == SmtpStubAnswer::Silent {
        let _open = stream;
        return std::future::pending().await;
    }
    let (reader, mut writer) = stream.into_split();
    let mut lines = BufReader::new(reader).lines();
    let mut logged_in = false;
    let mut mail: Option<StubMail> = None;
    let mut reply = "220 stub ESMTP";
    loop {
        if writer
            .write_all(format!("{reply}\r\n").as_bytes())
            .await
            .is_err()
        {
            return;
        }
        let Ok(Some(line)) = lines.next_line().await else {
            return;
        };
        let command = line.to_ascii_uppercase();
        reply = if command.starts_with("EHLO") || command.starts_with("HELO") {
            "250-stub\r\n250 AUTH PLAIN"
        } else if command.starts_with("AUTH ") && answer == SmtpStubAnswer::RefusesLogin {
            "535 5.7.8 Authentication credentials invalid"
        } else if command.starts_with("AUTH ") {
            logged_in = true;
            "235 2.7.0 Authentication successful"
        } else if command.starts_with("MAIL FROM:") {
            mail = Some(StubMail {
                from: bracketed(&line),
                to: Vec::new(),
                data: String::new(),
                logged_in,
            });
            "250 2.1.0 OK"
        } else if command.starts_with("RCPT TO:") && answer == SmtpStubAnswer::RefusesRecipient {
            "550 5.1.1 No such user"
        } else if command.starts_with("RCPT TO:") {
            if let Some(mail) = mail.as_mut() {
                mail.to.push(bracketed(&line));
            }
            "250 2.1.5 OK"
        } else if command == "DATA" {
            if writer.write_all(b"354 Go ahead\r\n").await.is_err() {
                return;
            }
            let mut data = Vec::new();
            loop {
                match lines.next_line().await {
                    Ok(Some(line)) if line == "." => break,
                    // A line that starts with a dot comes with a second one before it.
                    Ok(Some(line)) => {
                        data.push(line.strip_prefix('.').unwrap_or(&line).to_string())
                    }
                    _ => return,
                }
            }
            if let Some(mut mail) = mail.take() {
                mail.data = data.join("\n");
                mails.lock().unwrap().push(mail);
            }
            "250 2.0.0 OK queued"
        } else if command == "QUIT" {
            let _ = writer.write_all(b"221 2.0.0 Bye\r\n").await;
            return;
        } else if command == "RSET" || command == "NOOP" {
            "250 2.0.0 OK"
        } else {
            "502 5.5.2 Command not recognized"
        };
    }
}

/// The address between `<` and `>` in a `MAIL FROM` or `RCPT TO` line.
fn bracketed(line: &str) -> String {
    let start = line.find('<').map_or(0, |at| at + 1);
    let end = line.rfind('>').unwrap_or(line.len());
    line.get(start..end).unwrap_or_default().to_string()
}

/// A pooled `Database` in a temp file, deleted when the value is dropped. A plain
/// `:memory:` path won't do: every pooled connection would get its own empty database.
pub struct TempDatabase {
    pub db: Arc<Database>,
    /// The cover folder of [`TempDatabase::state`], which makes it.
    pub covers: TempDir,
    // Fields drop in declaration order, so the pool closes before its folder is deleted.
    folder: TempDir,
}

impl TempDatabase {
    pub fn open() -> Self {
        // A folder of its own: in the shared temp folder, every test's `TempDir` would lie inside
        // the database's folder, where no directory may be added.
        let folder = TempDir::new();
        fs::create_dir_all(folder.path()).expect("make the database's folder");
        let db = Database::in_folder(folder.path()).expect("open a temp-file database");
        Self {
            db: Arc::new(db),
            covers: TempDir::new(),
            folder,
        }
    }

    pub fn path(&self) -> PathBuf {
        self.folder.path().join("app_data.sqlite")
    }

    /// The core's state on this database, with the given mailer, `TEST_SETUP_CODE`,
    /// `test_cipher()`, [`TempDatabase::covers`] as the cover folder, a scan worker of its own
    /// that no module's scanner reads for, no directory watched, and no limit on the auth routes,
    /// whose requests here come from no client address.
    pub fn core_state(&self, mailer: Mailer) -> CoreState {
        self.core_state_scanned_by(mailer, Modules::default())
    }

    /// [`TempDatabase::core_state`], its scan worker reading through the scanners of `scanners`.
    fn core_state_scanned_by(&self, mailer: Mailer, scanners: Modules) -> CoreState {
        let covers = Covers::in_folder(self.covers.path()).expect("make the cover folder");
        CoreState {
            db: Arc::clone(&self.db),
            mail: MailSettings::new(mailer, &[7; 32], None),
            setup_code: SetupCode::of(TEST_SETUP_CODE),
            totp_cipher: test_cipher(),
            scans: ScanJobs::start(Arc::clone(&self.db), covers.clone(), scanners),
            covers,
            watch: FolderWatch::off(),
            auth_limits: AuthLimits::off(),
            modules: Modules::default(),
        }
    }

    /// Books' state: [`TempDatabase::core_state`], its scan worker reading through books' scanner,
    /// and metadata providers at a port nothing listens on — a test that looks something up gives
    /// its own.
    pub fn state(&self, mailer: Mailer) -> BooksState {
        BooksState {
            core: self.core_state_scanned_by(mailer, crate::book_module::books_modules()),
            provider_keys: test_provider_keys(),
            metadata: MetadataProviders::at(
                &format!("http://127.0.0.1:{}", unused_port()),
                Duration::from_secs(5),
            ),
            metadata_jobs: MetadataJobs::new(),
        }
    }
}

/// Now, in unix seconds.
pub fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

/// A session of `user_id` on `device`, its tokens these, live until `session_expires_at` and its
/// refresh token an hour longer.
pub fn add_session(
    temp: &TempDatabase,
    user_id: i64,
    device: &str,
    session_token: &str,
    refresh_token: &str,
    session_expires_at: i64,
) {
    let device = device.to_string();
    let session_hash = hash_token(session_token);
    let refresh_hash = hash_token(refresh_token);
    temp.db
        .setup_new_transaction(move |conn| {
            conn.execute(
                "INSERT INTO sessions (user_id, device_id, device_name, platform, \
                 refresh_token_hashed, refresh_token_valid_until, session_token_hashed, \
                 session_token_valid_until, last_used_at) \
                 VALUES (?1, ?2, 'phone', 'ios', ?3, ?4, ?5, ?6, 0)",
                params![
                    user_id,
                    device,
                    refresh_hash,
                    session_expires_at + 3600,
                    session_hash,
                    session_expires_at
                ],
            )
            .unwrap();
            Ok(())
        })
        .unwrap();
}

/// Sends `request` through `app`: the status, the headers and up to 4 KB of the body.
pub async fn call(app: &Router, request: Request<Body>) -> (StatusCode, HeaderMap, Vec<u8>) {
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let body = axum::body::to_bytes(response.into_body(), 4096)
        .await
        .unwrap()
        .to_vec();
    (status, headers, body)
}

/// A request with `Authorization: Bearer <token>` and, if given, a JSON body.
pub fn authorized(
    method: &str,
    uri: &str,
    token: &str,
    body: Option<serde_json::Value>,
) -> Request<Body> {
    let request = Request::builder()
        .method(method)
        .uri(uri)
        .header("authorization", format!("Bearer {token}"));
    match body {
        Some(body) => request
            .header("content-type", "application/json")
            .body(Body::from(body.to_string())),
        None => request.body(Body::empty()),
    }
    .unwrap()
}

pub fn json(body: &[u8]) -> Value {
    serde_json::from_slice(body).unwrap()
}

/// `value`, a JSON object, as the map a request body is read into.
pub fn json_object(value: Value) -> Map<String, Value> {
    match value {
        Value::Object(fields) => fields,
        other => panic!("not an object: {other}"),
    }
}

/// A metadata provider's stand-in on a local port: it answers each request as its reply makes of
/// it, and keeps each one in order.
pub struct ProviderStub {
    pub url: String,
    requests: Arc<Mutex<Vec<StubRequest>>>,
}

/// One request a stub got.
#[derive(Debug, Clone)]
pub struct StubRequest {
    /// Its path and query, as sent: `/search.json?title=Berserk`.
    pub uri: String,
    pub user_agent: Option<String>,
    pub authorization: Option<String>,
    pub accept_encoding: Option<String>,
    /// Its JSON body; `null` for none, or one that isn't JSON.
    pub body: Value,
}

/// The answer to a request; `None` never answers.
type StubReply = Arc<dyn Fn(&StubRequest) -> Option<Response> + Send + Sync>;

impl ProviderStub {
    /// Answers every request `status`, with `headers` (names in lowercase) and `body`.
    pub async fn answering(
        status: StatusCode,
        headers: &[(&'static str, &str)],
        body: impl AsRef<[u8]>,
    ) -> Self {
        let headers: Vec<(HeaderName, HeaderValue)> = headers
            .iter()
            .map(|(name, value)| {
                (
                    HeaderName::from_static(name),
                    HeaderValue::from_str(value).expect("a header value"),
                )
            })
            .collect();
        let body = body.as_ref().to_vec();
        Self::start(Arc::new(move |_| {
            let mut response = (status, body.clone()).into_response();
            response.headers_mut().extend(headers.clone());
            Some(response)
        }))
        .await
    }

    /// Answers each request with what `reply` makes of its JSON body (`null` for one that isn't
    /// JSON).
    pub async fn replying(reply: impl Fn(&Value) -> Response + Send + Sync + 'static) -> Self {
        Self::start(Arc::new(move |request| Some(reply(&request.body)))).await
    }

    /// Answers each request with what `reply` makes of its path and query.
    pub async fn routing(reply: impl Fn(&str) -> Response + Send + Sync + 'static) -> Self {
        Self::start(Arc::new(move |request| Some(reply(&request.uri)))).await
    }

    /// Never answers: a request waits until the client gives up.
    pub async fn silent() -> Self {
        Self::start(Arc::new(|_| None)).await
    }

    /// The JSON body of each request so far, in order; `null` for one that wasn't JSON.
    pub fn requests(&self) -> Vec<Value> {
        self.seen()
            .into_iter()
            .map(|request| request.body)
            .collect()
    }

    /// Each request so far, in order.
    pub fn seen(&self) -> Vec<StubRequest> {
        self.requests.lock().unwrap().clone()
    }

    async fn start(reply: StubReply) -> Self {
        let requests = Arc::new(Mutex::new(Vec::new()));
        let kept = Arc::clone(&requests);
        let app = Router::new().fallback(move |request: axum::extract::Request| {
            let reply = Arc::clone(&reply);
            let kept = Arc::clone(&kept);
            async move {
                let (parts, body) = request.into_parts();
                let header = |name| {
                    parts
                        .headers
                        .get(name)
                        .and_then(|value| value.to_str().ok())
                        .map(str::to_string)
                };
                let body = axum::body::to_bytes(body, usize::MAX)
                    .await
                    .unwrap_or_default();
                let request = StubRequest {
                    uri: parts.uri.to_string(),
                    user_agent: header(axum::http::header::USER_AGENT),
                    authorization: header(axum::http::header::AUTHORIZATION),
                    accept_encoding: header(axum::http::header::ACCEPT_ENCODING),
                    body: serde_json::from_slice(&body).unwrap_or(Value::Null),
                };
                let answer = reply(&request);
                kept.lock().unwrap().push(request);
                match answer {
                    Some(response) => response,
                    None => std::future::pending::<Response>().await,
                }
            }
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind a local port");
        let url = format!("http://{}", listener.local_addr().expect("read the port"));
        tokio::spawn(async move { axum::serve(listener, app).await });
        ProviderStub { url, requests }
    }
}

/// A black `width` × `height` image, encoded as `format`.
pub fn encoded_image(format: ImageFormat, width: u32, height: u32) -> Vec<u8> {
    let mut bytes = Cursor::new(Vec::new());
    DynamicImage::new_rgb8(width, height)
        .write_to(&mut bytes, format)
        .expect("encode the image");
    bytes.into_inner()
}

/// A folder path under the system temp directory, unique to the test, deleted with everything in
/// it when dropped. Nothing exists there until something is written into it.
pub struct TempDir(PathBuf);

impl TempDir {
    pub fn new() -> Self {
        TempDir(std::env::temp_dir().join(format!("bookserver-test-{}", Uuid::new_v4())))
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    /// Writes `contents` to `relative` inside the folder, making the folders on the way; answers
    /// the file's path.
    pub fn write(&self, relative: &str, contents: &[u8]) -> PathBuf {
        let path = self.0.join(relative);
        let parent = path.parent().expect("a file has a folder");
        fs::create_dir_all(parent).expect("make the folders");
        fs::write(&path, contents).expect("write the file");
        path
    }

    /// Writes a CBZ to `relative` inside the folder, holding `entries` in this order; an entry
    /// name ending in `/` is a folder entry. Answers the archive's path.
    pub fn write_cbz(&self, relative: &str, entries: &[(&str, &[u8])]) -> PathBuf {
        let path = self.write(relative, b"");
        let mut archive = ZipWriter::new(fs::File::create(&path).expect("create the archive"));
        for (name, contents) in entries {
            if name.ends_with('/') {
                archive
                    .add_directory(*name, SimpleFileOptions::default())
                    .expect("add a folder entry");
            } else {
                archive
                    .start_file(*name, SimpleFileOptions::default())
                    .expect("start an entry");
                archive.write_all(contents).expect("write an entry");
            }
        }
        archive.finish().expect("finish the archive");
        path
    }

    /// Writes an EPUB to `relative` whose `container.xml` names the package document at `package`,
    /// holding `document`; `files` follow. Answers the book's path.
    pub fn write_epub(
        &self,
        relative: &str,
        package: &str,
        document: &str,
        files: &[(&str, &[u8])],
    ) -> PathBuf {
        let container = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
  <rootfiles>
    <rootfile full-path="{package}" media-type="application/oebps-package+xml"/>
  </rootfiles>
</container>"#
        );
        let mut entries = vec![
            ("mimetype", b"application/epub+zip".as_slice()),
            ("META-INF/container.xml", container.as_bytes()),
            (package, document.as_bytes()),
        ];
        entries.extend_from_slice(files);
        self.write_cbz(relative, &entries)
    }

    /// Writes an EPUB to `relative` whose package document states `metadata` and whose spine lists
    /// a chapter for each of `bodies`, in order, holding that body. Answers the book's path.
    pub fn write_epub_chapters(&self, relative: &str, metadata: &str, bodies: &[&str]) -> PathBuf {
        let chapters: Vec<(&str, bool)> = bodies.iter().map(|body| (*body, true)).collect();
        self.write_epub_spine(relative, metadata, &chapters)
    }

    /// [`TempDir::write_epub_chapters`], each chapter with whether it stands in the reading order:
    /// one whose flag is false is marked `linear="no"`.
    pub fn write_epub_spine(
        &self,
        relative: &str,
        metadata: &str,
        chapters: &[(&str, bool)],
    ) -> PathBuf {
        let items: String = (0..chapters.len())
            .map(|n| {
                format!(r#"<item id="c{n}" href="c{n}.xhtml" media-type="application/xhtml+xml"/>"#)
            })
            .collect();
        let spine: String = chapters
            .iter()
            .enumerate()
            .map(|(n, (_, linear))| {
                let marked = if *linear { "" } else { r#" linear="no""# };
                format!(r#"<itemref idref="c{n}"{marked}/>"#)
            })
            .collect();
        let package = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="id">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">{metadata}</metadata>
  <manifest>{items}</manifest>
  <spine>{spine}</spine>
</package>"#
        );
        let files: Vec<(String, String)> = chapters
            .iter()
            .enumerate()
            .map(|(n, (body, _))| {
                let xhtml = format!(
                    r#"<html xmlns="http://www.w3.org/1999/xhtml"><head><title>Chapter {n}</title></head><body>{body}</body></html>"#
                );
                (format!("c{n}.xhtml"), xhtml)
            })
            .collect();
        let files: Vec<(&str, &[u8])> = files
            .iter()
            .map(|(name, xhtml)| (name.as_str(), xhtml.as_bytes()))
            .collect();
        self.write_epub(relative, "content.opf", &package, &files)
    }
}

/// One second of silence in a format the scan reads as audio, from `tests/fixtures/audio`.
#[derive(Debug, Clone, Copy)]
pub enum Silence {
    Flac,
    Mp3,
    M4b,
}

impl Silence {
    pub fn bytes(self) -> &'static [u8] {
        match self {
            Silence::Flac => include_bytes!("../tests/fixtures/audio/silence.flac"),
            Silence::Mp3 => include_bytes!("../tests/fixtures/audio/silence.mp3"),
            Silence::M4b => include_bytes!("../tests/fixtures/audio/silence.m4b"),
        }
    }

    fn tag_type(self) -> TagType {
        match self {
            Silence::Flac => TagType::VorbisComments,
            Silence::Mp3 => TagType::Id3v2,
            Silence::M4b => TagType::Mp4Ilst,
        }
    }
}

/// Three seconds of silence that mark three chapters, from `tests/fixtures/audio`: an M4B's in a
/// QuickTime chapter track and a `chpl` list, an MP3's in `CHAP` frames.
#[derive(Debug, Clone, Copy)]
pub enum Chaptered {
    M4b,
    Mp3,
}

impl Chaptered {
    pub fn bytes(self) -> &'static [u8] {
        match self {
            Chaptered::M4b => include_bytes!("../tests/fixtures/audio/chapters.m4b"),
            Chaptered::Mp3 => include_bytes!("../tests/fixtures/audio/chapters.mp3"),
        }
    }

    /// The chapters each marks, by their start.
    pub fn chapters() -> Vec<Chapter> {
        [(0, "Opening"), (1000, "Arrakis"), (2000, "Dune")]
            .map(|(start_ms, name)| Chapter {
                start_ms,
                name: Some(name.to_string()),
            })
            .into()
    }
}

/// The tags `TempDir::write_audio` gives an audio file: each item, each picture of its type, and
/// each narrator in the format's own field for one.
#[derive(Default)]
pub struct Tagging<'a> {
    pub items: &'a [(ItemKey, &'a str)],
    pub pictures: &'a [(PictureType, &'a [u8])],
    pub narrators: &'a [&'a str],
}

impl TempDir {
    /// Writes `silence` to `relative` inside the folder, tagged as `tagging` says. Answers the
    /// file's path.
    pub fn write_audio(&self, relative: &str, silence: Silence, tagging: &Tagging) -> PathBuf {
        let path = self.write(relative, silence.bytes());
        let mut tag = Tag::new(silence.tag_type());
        for (key, value) in tagging.items {
            let item = TagItem::new(*key, ItemValue::Text(value.to_string()));
            assert!(tag.push(item), "{key:?} has a field in {silence:?}");
        }
        for (kind, bytes) in tagging.pictures {
            let mut picture = Picture::from_reader(&mut &bytes[..]).expect("a picture");
            picture.set_pic_type(*kind);
            tag.push_picture(picture);
        }
        let options = WriteOptions::default();
        match silence {
            Silence::Flac => {
                let mut comments = VorbisComments::from(tag);
                for narrator in tagging.narrators {
                    comments.push("NARRATOR".to_string(), narrator.to_string());
                }
                comments.save_to_path(&path, options).expect("tag the FLAC");
            }
            Silence::Mp3 => {
                let mut frames = Id3v2Tag::from(tag);
                if !tagging.narrators.is_empty() {
                    frames.insert_user_text("NARRATOR".to_string(), tagging.narrators.join("\0"));
                }
                frames.save_to_path(&path, options).expect("tag the MP3");
            }
            Silence::M4b => {
                let mut atoms = Ilst::from(tag);
                for narrator in tagging.narrators {
                    atoms.insert(Atom::new(
                        AtomIdent::Fourcc(*b"\xa9nrt"),
                        AtomData::UTF8(narrator.to_string()),
                    ));
                }
                atoms.save_to_path(&path, options).expect("tag the M4B");
            }
        }
        path
    }
}

/// An EPUB's package document listing `metadata` and `manifest`, besides one chapter. It states no
/// title unless `metadata` holds one.
pub fn package_document(metadata: &str, manifest: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<package xmlns="http://www.idpf.org/2007/opf" xmlns:opf="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="id">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
    <dc:identifier id="id">urn:uuid:4f3c2b1a</dc:identifier>
    {metadata}
  </metadata>
  <manifest>
    <item id="chapter" href="chapter.xhtml" media-type="application/xhtml+xml"/>
    {manifest}
  </manifest>
  <spine>
    <itemref idref="chapter"/>
  </spine>
</package>"#
    )
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The core alone's answer to `request`, on a database of its own.
pub async fn core_answer(request: Request<Body>) -> (StatusCode, serde_json::Value) {
    let temp = TempDatabase::open();
    let app = core_app(temp.core_state(Mailer::Disabled));
    let response = app.oneshot(request).await.unwrap();
    let status = response.status();
    let body = to_bytes(response.into_body(), 1024).await.unwrap();
    (status, serde_json::from_slice(&body).unwrap())
}

pub fn bare(method: &str, uri: &str) -> Request<Body> {
    Request::builder()
        .method(method)
        .uri(uri)
        .body(Body::empty())
        .unwrap()
}

/// A new user with this role (`"admin"` or `"member"`) and a live session; answers the
/// session token.
pub fn logged_in(temp: &TempDatabase, username: &str, role: &str) -> String {
    let user = temp
        .db
        .setup_new_transaction(|conn| {
            let user = insert_user(conn, username);
            conn.execute(
                "UPDATE users SET role = ?1 WHERE id = ?2",
                rusqlite::params![role, user],
            )
            .unwrap();
            Ok(user)
        })
        .unwrap();
    let token = format!("{username}-session");
    add_session(
        temp,
        user,
        "device",
        &token,
        &format!("{username}-refresh"),
        unix_now() + 600,
    );
    token
}

/// `T`'s table and its key column, for `assert_tables_and_keys`.
pub fn keyed<T: crate::database_related_scripts::table::Keyed>(
) -> (&'static str, Option<&'static str>) {
    (T::TABLE, Some(T::KEY))
}

/// Asserts that each table exists in a migrated schema and, where a key is given, that the key is
/// its whole primary key.
pub fn assert_tables_and_keys(tables: &[(&'static str, Option<&'static str>)]) {
    let conn = migrated_connection();
    for (table, key) in tables {
        let columns: Vec<(String, bool)> = conn
            .prepare(&format!("PRAGMA table_info({table})"))
            .unwrap()
            .query_map([], |row| {
                Ok((row.get("name")?, row.get::<_, i64>("pk")? > 0))
            })
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert!(!columns.is_empty(), "the schema has no table {table}");
        if let Some(key) = key {
            let primary: Vec<&str> = columns
                .iter()
                .filter(|(_, primary)| *primary)
                .map(|(name, _)| name.as_str())
                .collect();
            assert_eq!(primary, [*key], "{table}'s primary key");
        }
    }
}

/// A series with plain SQL, as the scanner leaves one; answers its id.
pub fn scanned_series(temp: &TempDatabase, name: &str) -> i64 {
    temp.db
        .setup_new_transaction(|conn| {
            conn.execute("INSERT INTO series (name) VALUES (?1)", [name])
                .unwrap();
            Ok(conn.last_insert_rowid())
        })
        .unwrap()
}

/// A book of `series` with plain SQL, as the scanner writes one.
pub fn scanned_book(temp: &TempDatabase, series: i64, file_path: &str) {
    temp.db
        .setup_new_transaction(|conn| {
            conn.execute(
                "INSERT INTO books (title, author, format, language, tags, file_path, series) \
                 VALUES ('Berserk', 'Unknown Author', 'cbz', 'Unknown', '', ?1, ?2)",
                rusqlite::params![file_path, series],
            )
            .unwrap();
            Ok(())
        })
        .unwrap();
}

/// `path` canonical, as a directory stores it.
pub fn canonical(path: &std::path::Path) -> String {
    std::fs::canonicalize(path)
        .unwrap()
        .to_string_lossy()
        .into_owned()
}

pub fn post_json(uri: &str, body: serde_json::Value) -> Request<Body> {
    Request::post(uri)
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap()
}

/// A request to a route behind `AuthSession` that answers 200 for any live session.
pub fn guarded(authorization: Option<&str>) -> Request<Body> {
    let mut request = Request::get("/api/v1/account/totp");
    if let Some(value) = authorization {
        request = request.header("authorization", value);
    }
    request.body(Body::empty()).unwrap()
}

pub fn post_with_bearer(uri: &str, token: &str) -> Request<Body> {
    Request::post(uri)
        .header("authorization", format!("Bearer {token}"))
        .body(Body::empty())
        .unwrap()
}

/// A sign-up body that carries the setup code; only the first account needs it.
pub fn sign_up_body(username: &str, email: &str) -> serde_json::Value {
    serde_json::json!({
        "email": email,
        "username": username,
        "password": "correct horse battery",
        "password_repeat": "correct horse battery",
        "device_name": "phone",
        "platform": "ios",
        "setup_code": TEST_SETUP_CODE,
    })
}

/// The id of the account `username`.
pub fn id_of(temp: &TempDatabase, username: &str) -> i64 {
    let username = username.to_string();
    temp.db
        .read_now(move |conn| {
            Ok(conn
                .query_row(
                    "SELECT id FROM users WHERE username = ?1",
                    [username],
                    |row| row.get(0),
                )
                .unwrap())
        })
        .unwrap()
}

/// Gives `username` the password `password` and a verified email, so they can log in.
pub async fn with_password(temp: &TempDatabase, username: &str, password: &str) {
    let hash = crate::routes::auth::hash_secret(password.to_string())
        .await
        .unwrap();
    let username = username.to_string();
    temp.db
        .setup_new_transaction(move |conn| {
            conn.execute(
                "UPDATE users SET password_hash = ?1, email_verified = 1 WHERE username = ?2",
                rusqlite::params![hash, username],
            )
            .unwrap();
            Ok(())
        })
        .unwrap();
}

pub async fn sign_in_with(
    app: &Router,
    username: &str,
    password: &str,
) -> (StatusCode, serde_json::Value) {
    let (status, _, body) = call(
        app,
        post_json(
            "/api/v1/auth/login",
            serde_json::json!({
                "username_or_email": username,
                "password": password,
                "device_name": "phone",
                "platform": "ios",
            }),
        ),
    )
    .await;
    (status, json(&body))
}

pub async fn add_alice_with_password(temp: &TempDatabase) {
    let hash = hash_secret("correct horse battery".to_string())
        .await
        .unwrap();
    temp.db
        .setup_new_transaction(move |conn| {
            conn.execute(
                "INSERT INTO users (username, password_hash, email, email_verified) \
                 VALUES ('alice', ?1, 'alice@example.com', 1)",
                [hash],
            )
            .unwrap();
            Ok(())
        })
        .unwrap();
}

pub fn log_in_as_alice() -> Request<Body> {
    post_json(
        "/api/v1/auth/login",
        serde_json::json!({
            "username_or_email": "alice",
            "password": "correct horse battery",
            "device_name": "phone",
            "platform": "ios",
        }),
    )
}

/// Switches 2FA on over HTTP; answers the authenticator app and the recovery codes.
pub async fn enroll_over_http(app: &Router, session: &str) -> (totp_rs::Totp, Vec<String>) {
    let (_, _, body) = call(
        app,
        authorized("POST", "/api/v1/account/totp", session, None),
    )
    .await;
    let authenticator = totp_rs::Builder::new()
        .with_secret(
            totp_rs::Secret::try_from_base32(json(&body)["secret_base32"].as_str().unwrap())
                .unwrap(),
        )
        .build()
        .unwrap();
    let confirmation = serde_json::json!({
        "code": authenticator.generate_current().to_string(),
        "password": "correct horse battery",
    });
    let (status, _, body) = call(
        app,
        authorized(
            "POST",
            "/api/v1/account/totp/confirm",
            session,
            Some(confirmation),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let codes = serde_json::from_value(json(&body)["recovery_codes"].clone()).unwrap();
    (authenticator, codes)
}

/// Logs Alice in with her password; answers the challenge token of the code step.
pub async fn challenge_token(app: &Router) -> String {
    let (status, _, body) = call(app, log_in_as_alice()).await;
    assert_eq!(status, StatusCode::OK);
    let body = json(&body);
    assert_eq!(body["status"], "totp_required");
    body["challenge_token"].as_str().unwrap().to_string()
}

/// `request` as it reaches the router from the client at `address`, as `serve` tells it.
pub fn from_client(mut request: Request<Body>, address: &str) -> Request<Body> {
    let address: std::net::SocketAddr = address.parse().unwrap();
    request
        .extensions_mut()
        .insert(axum::extract::ConnectInfo(address));
    request
}
