use std::{net::SocketAddr, sync::Arc, time::Duration};

use axum::Router;
use axum_server::{
    tls_rustls::{RustlsAcceptor, RustlsConfig},
    Handle,
};
use rustls::{
    pki_types::{pem::PemObject, CertificateDer, PrivateKeyDer},
    ServerConfig,
};
use tracing::{info, warn};

use crate::{
    config::TlsFiles,
    error_types::{CertificateError, RoutingErrors},
};

/// How long requests under way get to finish once the server is told to stop.
// `docker stop` kills the process 10 s after its SIGTERM.
pub const SHUTDOWN_GRACE: Duration = Duration::from_secs(8);

/// How long a connection gets for its first request, and for the head of each request.
pub const CONNECTION_TIME_LIMIT: Duration = Duration::from_secs(30);

/// How often the certificate files are read again for a renewed certificate.
pub const CERTIFICATE_CHECK_INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);

/// The certificate the server answers HTTPS with, and the file contents it was made from.
pub struct Certificate {
    files: TlsFiles,
    pem: Pem,
    config: RustlsConfig,
}

#[derive(PartialEq)]
struct Pem {
    certificate: Vec<u8>,
    key: Vec<u8>,
}

/// What reading the certificate files again found.
#[derive(Debug)]
pub enum Reload {
    Unchanged,
    Swapped,
    Failed(CertificateError),
}

impl Certificate {
    /// Reads the files `files` names and checks that they hold a certificate and its key.
    pub async fn load(files: TlsFiles) -> Result<Self, CertificateError> {
        let pem = read(&files).await?;
        let config = RustlsConfig::from_config(server_config(&pem)?);
        Ok(Self { files, pem, config })
    }

    /// The TLS settings connections are accepted with; a reload changes them for every clone.
    pub fn config(&self) -> RustlsConfig {
        self.config.clone()
    }

    /// Reads the files again. If they changed and hold a usable certificate, it serves every
    /// connection from now on; else the one served so far stays, with a warning.
    pub async fn reload(&mut self) -> Reload {
        let reload = match read(&self.files).await {
            Err(error) => Reload::Failed(error),
            Ok(pem) if pem == self.pem => Reload::Unchanged,
            Ok(pem) => match server_config(&pem) {
                Err(error) => Reload::Failed(error),
                Ok(config) => {
                    self.config.reload_from_config(config);
                    self.pem = pem;
                    Reload::Swapped
                }
            },
        };
        match &reload {
            Reload::Unchanged => {}
            Reload::Swapped => info!(
                "Serving the renewed certificate from {}",
                self.files.certificate.display()
            ),
            Reload::Failed(error) => {
                warn!("The certificate files can't be read again, so the server keeps its certificate: {error}")
            }
        }
        reload
    }

    /// Reloads once every `every`, for as long as the server runs.
    pub async fn reload_every(mut self, every: Duration) {
        loop {
            tokio::time::sleep(every).await;
            self.reload().await;
        }
    }
}

async fn read(files: &TlsFiles) -> Result<Pem, CertificateError> {
    let certificate = tokio::fs::read(&files.certificate)
        .await
        .map_err(|error| CertificateError::Unreadable("TLS_CERT_FILE", error))?;
    let key = tokio::fs::read(&files.key)
        .await
        .map_err(|error| CertificateError::Unreadable("TLS_KEY_FILE", error))?;
    Ok(Pem { certificate, key })
}

fn server_config(pem: &Pem) -> Result<Arc<ServerConfig>, CertificateError> {
    let chain = CertificateDer::pem_slice_iter(&pem.certificate)
        .collect::<Result<Vec<_>, _>>()
        .ok()
        .filter(|chain| !chain.is_empty())
        .ok_or(CertificateError::NoCertificate)?;
    let key = PrivateKeyDer::from_pem_slice(&pem.key).map_err(|_| CertificateError::NoKey)?;
    let mut config = ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(chain, key)
        .map_err(CertificateError::Unusable)?;
    // The one protocol `serve` speaks, so no client picks HTTP/2 during the handshake.
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(Arc::new(config))
}

/// Serves `app` on `listener` until `handle` is told to stop — over HTTPS only when `tls` is
/// given — and tells each request its client's address (`ConnectInfo<SocketAddr>`). A connection
/// gets `time_limit` for its first request and for the head of each request after it.
pub async fn serve(
    app: Router,
    listener: std::net::TcpListener,
    tls: Option<RustlsConfig>,
    handle: Handle<SocketAddr>,
    time_limit: Duration,
) -> Result<(), RoutingErrors> {
    // HTTP/1.1 alone, as `axum::serve` spoke it: both time limits are HTTP/1's, and an HTTP/2
    // connection would get neither.
    let mut server = axum_server::from_tcp(listener)
        .map_err(RoutingErrors::TcpListenerCreationFailed)?
        .http1_only()
        .handle(handle)
        .first_request_timeout(time_limit);
    // hyper's timer for a request's head also runs while a kept-alive connection waits for its
    // next request, so it closes one left idle that long.
    server
        .http_builder()
        .http1()
        .header_read_timeout(time_limit);
    let app = app.into_make_service_with_connect_info::<SocketAddr>();
    match tls {
        None => server.serve(app).await,
        Some(config) => {
            server
                .acceptor(RustlsAcceptor::new(config))
                .serve(app)
                .await
        }
    }
    .map_err(RoutingErrors::AxumInitializationFailed)
}

/// Stops the server through `handle` on Ctrl-C, or on SIGTERM where there is one, giving the
/// requests under way `SHUTDOWN_GRACE` to finish.
pub async fn stop_on_signal(handle: Handle<SocketAddr>) {
    stop_requested().await;
    info!(
        "Stopping: requests under way get up to {} seconds to finish",
        SHUTDOWN_GRACE.as_secs()
    );
    handle.graceful_shutdown(Some(SHUTDOWN_GRACE));
}

/// The warning for a server listening at `address`, beyond this machine, without a certificate:
/// its plain HTTP crosses the network.
pub fn plain_http_warning(address: SocketAddr, has_certificate: bool) -> Option<String> {
    let ip = address.ip();
    if has_certificate || ip.to_canonical().is_loopback() {
        return None;
    }
    Some(format!(
        "BIND_ADDRESS {ip} reaches other machines over plain HTTP, so passwords and tokens cross \
         the network readable. Set TLS_CERT_FILE and TLS_KEY_FILE, or reach the server through \
         `tailscale serve`; in a container, publish its port on 127.0.0.1"
    ))
}

/// Waits for Ctrl-C, or for SIGTERM, which `docker stop` sends.
async fn stop_requested() {
    let interrupt = async {
        if let Err(error) = tokio::signal::ctrl_c().await {
            warn!("Ctrl-C can't stop the server gracefully: {error}");
            std::future::pending::<()>().await;
        }
    };
    #[cfg(unix)]
    let terminate = async {
        use tokio::signal::unix::{signal, SignalKind};
        match signal(SignalKind::terminate()) {
            Ok(mut signals) => {
                signals.recv().await;
            }
            Err(error) => {
                warn!("SIGTERM can't stop the server gracefully: {error}");
                std::future::pending::<()>().await;
            }
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        () = interrupt => {}
        () = terminate => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{capture_logs_of, TempDir};

    #[test]
    fn only_a_plain_http_server_reaching_other_machines_is_warned_about() {
        let warning = |address: &str, has_certificate| {
            plain_http_warning(address.parse().unwrap(), has_certificate)
        };
        for address in ["127.0.0.1:8080", "[::1]:8080", "[::ffff:127.0.0.1]:8080"] {
            assert_eq!(warning(address, false), None, "{address}");
        }
        for address in ["0.0.0.0:8080", "[::]:8080", "192.168.1.20:8080"] {
            assert_eq!(warning(address, true), None, "{address}: HTTPS");
            let text = warning(address, false).unwrap();
            assert!(text.contains("plain HTTP"), "{text}");
        }
        assert!(warning("0.0.0.0:8080", false)
            .unwrap()
            .starts_with("BIND_ADDRESS 0.0.0.0 "));
    }
    use axum::{extract::ConnectInfo, routing::get};
    use std::time::Instant;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpStream,
        sync::Notify,
        task::JoinHandle,
        time::timeout,
    };

    /// Short enough for a test to wait it out.
    const LIMIT: Duration = Duration::from_millis(300);
    const PATIENCE: Duration = Duration::from_secs(5);

    struct TestCertificate {
        pem: String,
        key: String,
        der: Vec<u8>,
    }

    fn certificate_for_localhost() -> TestCertificate {
        let rcgen::CertifiedKey { cert, signing_key } =
            rcgen::generate_simple_self_signed(vec!["localhost".to_string()])
                .expect("make a certificate");
        TestCertificate {
            pem: cert.pem(),
            key: signing_key.serialize_pem(),
            der: cert.der().to_vec(),
        }
    }

    /// Writes `certificate` into `dir` as the two files the settings name.
    fn write_files(dir: &TempDir, certificate: &TestCertificate) -> TlsFiles {
        TlsFiles {
            certificate: dir.write("cert.pem", certificate.pem.as_bytes()),
            key: dir.write("key.pem", certificate.key.as_bytes()),
        }
    }

    fn files_in(dir: &TempDir) -> TlsFiles {
        TlsFiles {
            certificate: dir.path().join("cert.pem"),
            key: dir.path().join("key.pem"),
        }
    }

    fn test_app() -> Router {
        Router::new()
            .route("/health", get(|| async { "pong" }))
            .route(
                "/client",
                get(|ConnectInfo(client): ConnectInfo<SocketAddr>| async move {
                    client.ip().to_string()
                }),
            )
    }

    struct Running {
        address: SocketAddr,
        handle: Handle<SocketAddr>,
        served: JoinHandle<Result<(), RoutingErrors>>,
    }

    /// Serves `app` on a free local port; the listener is bound before this returns, so a
    /// connection made at once waits to be accepted.
    fn start(app: Router, tls: Option<RustlsConfig>, time_limit: Duration) -> Running {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind a free port");
        let address = listener.local_addr().expect("read the port");
        let handle = Handle::new();
        let served = tokio::spawn(serve(app, listener, tls, handle.clone(), time_limit));
        Running {
            address,
            handle,
            served,
        }
    }

    fn plain_client() -> reqwest::Client {
        reqwest::Client::builder()
            .no_proxy()
            .build()
            .expect("build a client")
    }

    /// A client that trusts `certificate` alone, finds `localhost` at `address` and keeps the
    /// certificate a server answered with. A fresh one each time, so no connection is reused.
    fn https_client(certificate: &TestCertificate, address: SocketAddr) -> reqwest::Client {
        reqwest::Client::builder()
            .no_proxy()
            .tls_certs_only([reqwest::Certificate::from_pem(certificate.pem.as_bytes())
                .expect("read the certificate")])
            .tls_info(true)
            .resolve("localhost", address)
            .build()
            .expect("build a client")
    }

    /// The certificate the server at `address` answers HTTPS with, if `trusted` is trusted.
    async fn served_certificate(trusted: &TestCertificate, address: SocketAddr) -> Option<Vec<u8>> {
        let url = format!("https://localhost:{}/health", address.port());
        let response = https_client(trusted, address).get(url).send().await.ok()?;
        let info = response.extensions().get::<reqwest::tls::TlsInfo>()?;
        info.peer_certificate().map(<[u8]>::to_vec)
    }

    #[tokio::test]
    async fn plain_http_answers_and_tells_a_handler_its_clients_address() {
        let running = start(test_app(), None, LIMIT);

        let client = plain_client();
        let health = client
            .get(format!("http://{}/health", running.address))
            .send()
            .await
            .unwrap();
        assert_eq!(health.text().await.unwrap(), "pong");
        let address = client
            .get(format!("http://{}/client", running.address))
            .send()
            .await
            .unwrap();
        assert_eq!(address.text().await.unwrap(), "127.0.0.1");
    }

    #[tokio::test]
    async fn with_a_certificate_https_answers_and_plain_http_gets_nothing() {
        let dir = TempDir::new();
        let issued = certificate_for_localhost();
        let certificate = Certificate::load(write_files(&dir, &issued)).await.unwrap();
        let running = start(test_app(), Some(certificate.config()), LIMIT);
        assert_eq!(
            certificate.config().get_inner().alpn_protocols,
            [b"http/1.1".to_vec()]
        );

        let url = format!("https://localhost:{}/client", running.address.port());
        let answer = https_client(&issued, running.address)
            .get(url)
            .send()
            .await
            .unwrap();
        assert_eq!(answer.text().await.unwrap(), "127.0.0.1");
        assert_eq!(
            served_certificate(&issued, running.address).await,
            Some(issued.der.clone())
        );

        let plain = plain_client()
            .get(format!("http://{}/health", running.address))
            .send()
            .await;
        assert!(plain.is_err(), "{plain:?}");
    }

    #[tokio::test]
    async fn a_certificate_that_cant_be_read_or_used_is_refused_naming_its_setting() {
        let dir = TempDir::new();
        let issued = certificate_for_localhost();
        let other = certificate_for_localhost();
        let files = files_in(&dir);

        let error = Certificate::load(files.clone()).await.err().unwrap();
        assert!(
            matches!(error, CertificateError::Unreadable("TLS_CERT_FILE", _)),
            "{error:?}"
        );
        assert!(error.to_string().contains("TLS_CERT_FILE"), "{error}");

        dir.write("cert.pem", issued.pem.as_bytes());
        let error = Certificate::load(files.clone()).await.err().unwrap();
        assert!(
            matches!(error, CertificateError::Unreadable("TLS_KEY_FILE", _)),
            "{error:?}"
        );

        let not_a_certificate = [
            issued.key.as_str(),
            "",
            "-----BEGIN CERTIFICATE-----\nnot base64 at all!\n-----END CERTIFICATE-----\n",
        ];
        dir.write("key.pem", issued.key.as_bytes());
        for wrong in not_a_certificate {
            dir.write("cert.pem", wrong.as_bytes());
            let error = Certificate::load(files.clone()).await.err().unwrap();
            assert!(
                matches!(error, CertificateError::NoCertificate),
                "{wrong}: {error:?}"
            );
            assert!(error.to_string().contains("TLS_CERT_FILE"), "{error}");
        }

        dir.write("cert.pem", issued.pem.as_bytes());
        for wrong in [issued.pem.as_str(), ""] {
            dir.write("key.pem", wrong.as_bytes());
            let error = Certificate::load(files.clone()).await.err().unwrap();
            assert!(
                matches!(error, CertificateError::NoKey),
                "{wrong}: {error:?}"
            );
            assert!(error.to_string().contains("TLS_KEY_FILE"), "{error}");
        }

        dir.write("key.pem", other.key.as_bytes());
        let error = Certificate::load(files.clone()).await.err().unwrap();
        assert!(matches!(error, CertificateError::Unusable(_)), "{error:?}");

        dir.write("key.pem", issued.key.as_bytes());
        assert!(Certificate::load(files).await.is_ok());
    }

    #[tokio::test]
    async fn a_reload_serves_a_renewed_certificate_and_keeps_the_old_one_while_the_files_fail() {
        let dir = TempDir::new();
        let first = certificate_for_localhost();
        let files = write_files(&dir, &first);
        let mut certificate = Certificate::load(files.clone()).await.unwrap();
        let running = start(test_app(), Some(certificate.config()), LIMIT);

        let (reload, logged) = capture_logs_of(certificate.reload()).await;
        assert!(matches!(reload, Reload::Unchanged), "{reload:?}");
        assert_eq!(logged, "");

        let renewed = certificate_for_localhost();
        write_files(&dir, &renewed);
        let (reload, logged) = capture_logs_of(certificate.reload()).await;
        assert!(matches!(reload, Reload::Swapped), "{reload:?}");
        assert!(
            logged.contains("Serving the renewed certificate from"),
            "{logged}"
        );
        assert_eq!(
            served_certificate(&renewed, running.address).await,
            Some(renewed.der.clone())
        );
        assert_eq!(served_certificate(&first, running.address).await, None);
        let (reload, logged) = capture_logs_of(certificate.reload()).await;
        assert!(matches!(reload, Reload::Unchanged), "{reload:?}");
        assert_eq!(logged, "");

        // Half-renewed: the new certificate beside the old key.
        let later = certificate_for_localhost();
        dir.write("cert.pem", later.pem.as_bytes());
        let (reload, logged) = capture_logs_of(certificate.reload()).await;
        assert!(
            matches!(reload, Reload::Failed(CertificateError::Unusable(_))),
            "{reload:?}"
        );
        assert!(logged.contains("WARN"), "{logged}");
        assert!(
            logged.contains("so the server keeps its certificate"),
            "{logged}"
        );
        assert_eq!(
            served_certificate(&renewed, running.address).await,
            Some(renewed.der.clone())
        );

        std::fs::remove_file(&files.key).unwrap();
        let reload = certificate.reload().await;
        assert!(
            matches!(
                reload,
                Reload::Failed(CertificateError::Unreadable("TLS_KEY_FILE", _))
            ),
            "{reload:?}"
        );

        // Once the key arrives too, the next look takes them both.
        dir.write("key.pem", later.key.as_bytes());
        let reload = certificate.reload().await;
        assert!(matches!(reload, Reload::Swapped), "{reload:?}");
        assert_eq!(
            served_certificate(&later, running.address).await,
            Some(later.der.clone())
        );
    }

    #[tokio::test]
    async fn the_certificate_files_are_read_again_at_each_interval() {
        let dir = TempDir::new();
        let first = certificate_for_localhost();
        let certificate = Certificate::load(write_files(&dir, &first)).await.unwrap();
        let running = start(test_app(), Some(certificate.config()), LIMIT);
        let reloading = tokio::spawn(certificate.reload_every(Duration::from_millis(50)));

        let renewed = certificate_for_localhost();
        write_files(&dir, &renewed);
        let started = Instant::now();
        while served_certificate(&renewed, running.address)
            .await
            .is_none()
        {
            assert!(
                started.elapsed() < PATIENCE,
                "the renewed one was never served"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        reloading.abort();
    }

    #[tokio::test]
    async fn a_stop_lets_a_request_under_way_finish_and_takes_no_new_connection() {
        let started = Arc::new(Notify::new());
        let app = Router::new().route(
            "/slow",
            get({
                let started = Arc::clone(&started);
                move || async move {
                    started.notify_one();
                    tokio::time::sleep(Duration::from_millis(300)).await;
                    "finished"
                }
            }),
        );
        let running = start(app, None, LIMIT);
        let request = tokio::spawn(
            plain_client()
                .get(format!("http://{}/slow", running.address))
                .send(),
        );
        started.notified().await;

        running.handle.graceful_shutdown(Some(SHUTDOWN_GRACE));

        let answer = request.await.unwrap().expect("the request finished");
        assert_eq!(answer.text().await.unwrap(), "finished");
        let served = timeout(PATIENCE, running.served)
            .await
            .expect("the server stopped");
        assert!(matches!(served, Ok(Ok(()))), "{served:?}");
        assert!(TcpStream::connect(running.address).await.is_err());
    }

    #[tokio::test]
    async fn a_stop_ends_the_server_after_the_grace_even_with_a_request_that_never_finishes() {
        let started = Arc::new(Notify::new());
        let app = Router::new().route(
            "/stuck",
            get({
                let started = Arc::clone(&started);
                move || async move {
                    started.notify_one();
                    std::future::pending::<&str>().await
                }
            }),
        );
        let running = start(app, None, LIMIT);
        let request = tokio::spawn(
            plain_client()
                .get(format!("http://{}/stuck", running.address))
                .send(),
        );
        started.notified().await;

        running.handle.graceful_shutdown(Some(LIMIT));

        let served = timeout(PATIENCE, running.served)
            .await
            .expect("the server stopped");
        assert!(matches!(served, Ok(Ok(()))), "{served:?}");
        assert!(request.await.unwrap().is_err());
    }

    /// Reads until the server closes the connection; answers how long that took.
    async fn closed_after(stream: &mut TcpStream) -> Duration {
        let started = Instant::now();
        let mut buffer = [0u8; 1024];
        loop {
            let read = timeout(PATIENCE, stream.read(&mut buffer))
                .await
                .expect("the server closed the connection");
            match read {
                Ok(0) | Err(_) => return started.elapsed(),
                Ok(_) => {}
            }
        }
    }

    /// Sends a whole request on `stream` and reads its answer, leaving the connection open.
    async fn ask_health(stream: &mut TcpStream) {
        stream
            .write_all(b"GET /health HTTP/1.1\r\nHost: localhost\r\n\r\n")
            .await
            .unwrap();
        let mut answer = Vec::new();
        let mut buffer = [0u8; 1024];
        while !answer.ends_with(b"pong") {
            let read = timeout(PATIENCE, stream.read(&mut buffer))
                .await
                .expect("an answer")
                .unwrap();
            assert_ne!(read, 0, "closed before the answer");
            answer.extend_from_slice(&buffer[..read]);
        }
        assert!(answer.starts_with(b"HTTP/1.1 200 OK"));
    }

    #[tokio::test]
    async fn a_client_opening_with_http2_gets_no_http2_answer() {
        let running = start(test_app(), None, LIMIT);
        let mut stream = TcpStream::connect(running.address).await.unwrap();
        stream
            .write_all(b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n\0\0\0\x04\0\0\0\0\0")
            .await
            .unwrap();

        let mut answer = Vec::new();
        timeout(PATIENCE, stream.read_to_end(&mut answer))
            .await
            .expect("the server closed the connection")
            .ok();
        // An HTTP/2 server answers with a SETTINGS frame: type 4 in the frame's fourth byte.
        assert!(answer.get(3) != Some(&4), "{answer:?}");
    }

    #[tokio::test]
    async fn a_connection_that_sends_no_request_is_closed_after_the_time_limit() {
        let running = start(test_app(), None, LIMIT);
        let mut stream = TcpStream::connect(running.address).await.unwrap();

        assert!(closed_after(&mut stream).await >= LIMIT);
    }

    #[tokio::test]
    async fn a_request_head_that_stops_arriving_is_cut_off() {
        let running = start(test_app(), None, LIMIT);
        let mut stream = TcpStream::connect(running.address).await.unwrap();
        stream
            .write_all(b"GET /health HTTP/1.1\r\nHost: loc")
            .await
            .unwrap();

        assert!(closed_after(&mut stream).await >= LIMIT);
    }

    #[tokio::test]
    async fn a_kept_alive_connection_is_closed_once_idle_for_the_time_limit() {
        let running = start(test_app(), None, LIMIT);
        let mut stream = TcpStream::connect(running.address).await.unwrap();
        ask_health(&mut stream).await;
        ask_health(&mut stream).await;

        // hyper's timer starts as it waits for the next head, a moment before this read does.
        assert!(closed_after(&mut stream).await >= LIMIT / 2);
    }

    #[tokio::test]
    async fn the_head_of_a_later_request_on_a_kept_alive_connection_is_cut_off_too() {
        let running = start(test_app(), None, LIMIT);
        let mut stream = TcpStream::connect(running.address).await.unwrap();
        ask_health(&mut stream).await;
        stream.write_all(b"GET /health HTTP/1.1\r\n").await.unwrap();

        assert!(closed_after(&mut stream).await >= LIMIT / 2);
    }

    /// Sends `signal` to this process once `stop_requested` listens, and waits for it to return.
    #[cfg(unix)]
    async fn signal_stops(signal: &str) {
        let mut stop = Box::pin(stop_requested());
        assert!(futures::poll!(&mut stop).is_pending(), "it waits");
        let sent = std::process::Command::new("kill")
            .args([signal, &std::process::id().to_string()])
            .status()
            .expect("run kill");
        assert!(sent.success());
        timeout(PATIENCE, stop)
            .await
            .expect("the signal ended the wait");
    }

    // One test, one signal after the other: each wait hears both signals, so a second test
    // sending its own at the same time would end this one's wait too.
    #[cfg(unix)]
    #[tokio::test]
    async fn sigterm_and_ctrl_c_each_ask_the_server_to_stop() {
        signal_stops("-TERM").await;
        signal_stops("-INT").await;
    }
}
