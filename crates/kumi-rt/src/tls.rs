//! Pure-Rust TLS client layer (`rustls` + `ring` + `webpki-roots`), shared by PostgreSQL,
//! SMTP, outbound HTTP and optional error reporting.
//!
//! Trusted roots start from Mozilla's WebPKI bundle (`webpki-roots`). Setting `KUMI_TLS_CA`
//! to the path of a PEM file adds those CA certificates to the trust store (for private CAs,
//! corporate proxies, and local tests).
//!
//! Even servers without outbound requests can enable HTTPS error reporting at runtime.
use rustls::client::WebPkiServerVerifier;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::CryptoProvider;
use rustls::{CertificateError, ClientConfig, ClientConnection, DigitallySignedStruct, Error as TlsError, RootCertStore, SignatureScheme};
use rustls_pki_types::pem::PemObject;
use rustls_pki_types::{CertificateDer, ServerName, UnixTime};
use std::io;
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Instant, SystemTime};

/// A TLS client connection wrapping a `TcpStream`.
pub type TlsStream = rustls::StreamOwned<ClientConnection, TcpStream>;

#[allow(deprecated)] // We intentionally use `ring` (no CMake/aws-lc-rs build dependency).
fn provider() -> Arc<CryptoProvider> {
    static PROVIDER: OnceLock<Arc<CryptoProvider>> = OnceLock::new();
    PROVIDER.get_or_init(|| Arc::new(rustls::crypto::ring::default_provider())).clone()
}

fn env_ca_path() -> Option<PathBuf> {
    std::env::var_os("KUMI_TLS_CA").filter(|v| !v.is_empty()).map(PathBuf::from)
}

fn root_store(ca_path: Option<&Path>) -> Result<Arc<RootCertStore>, String> {
    let mut roots = RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    if let Some(path) = ca_path {
        let bytes = std::fs::read(path).map_err(|e| format!("KUMI_TLS_CA ({}): {e}", path.display()))?;
        add_pem_certs(&mut roots, &bytes, &path.display().to_string())?;
    }
    Ok(Arc::new(roots))
}

fn add_pem_certs(roots: &mut RootCertStore, pem: &[u8], source: &str) -> Result<(), String> {
    let mut added = 0usize;
    for item in CertificateDer::pem_slice_iter(pem) {
        let cert = item.map_err(|e| format!("tls: cannot parse certificate in {source}: {e}"))?;
        roots.add(cert).map_err(|e| format!("tls: invalid CA certificate in {source}: {e}"))?;
        added += 1;
    }
    if added == 0 {
        return Err(format!("tls: {source} contains no PEM certificates"));
    }
    Ok(())
}

fn build_verified_config(roots: Arc<RootCertStore>) -> Result<Arc<ClientConfig>, String> {
    let cfg = ClientConfig::builder_with_provider(provider())
        .with_safe_default_protocol_versions()
        .map_err(|e| format!("tls: {e}"))?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(Arc::new(cfg))
}

fn build_verify_ca_config(roots: Arc<RootCertStore>) -> Result<Arc<ClientConfig>, String> {
    let prov = provider();
    let inner = WebPkiServerVerifier::builder_with_provider(roots, prov.clone()).build().map_err(|e| format!("tls: {e}"))?;
    let cfg = ClientConfig::builder_with_provider(prov)
        .with_safe_default_protocol_versions()
        .map_err(|e| format!("tls: {e}"))?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(VerifyCaOnly { inner }))
        .with_no_client_auth();
    Ok(Arc::new(cfg))
}

fn build_no_verify_config() -> Result<Arc<ClientConfig>, String> {
    let prov = provider();
    let cfg = ClientConfig::builder_with_provider(prov.clone())
        .with_safe_default_protocol_versions()
        .map_err(|e| format!("tls: {e}"))?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(NoVerify { provider: prov }))
        .with_no_client_auth();
    Ok(Arc::new(cfg))
}

#[derive(Clone, PartialEq, Eq)]
struct CaStamp {
    path: PathBuf,
    len: u64,
    modified: Option<SystemTime>,
}

fn ca_stamp(path: &Path) -> Option<CaStamp> {
    let meta = std::fs::metadata(path).ok()?;
    Some(CaStamp { path: path.to_path_buf(), len: meta.len(), modified: meta.modified().ok() })
}

type CustomCaSlot = OnceLock<Mutex<Option<(CaStamp, Arc<ClientConfig>)>>>;

fn cached_config(
    ca_path: Option<&Path>,
    default_slot: &OnceLock<Arc<ClientConfig>>,
    custom_slot: &CustomCaSlot,
    build: fn(Arc<RootCertStore>) -> Result<Arc<ClientConfig>, String>,
) -> Result<Arc<ClientConfig>, String> {
    let Some(path) = ca_path else {
        if let Some(cfg) = default_slot.get() {
            return Ok(cfg.clone());
        }
        let cfg = build(root_store(None)?)?;
        let _ = default_slot.set(cfg.clone());
        return Ok(cfg);
    };
    let stamp = ca_stamp(path);
    let slot = custom_slot.get_or_init(|| Mutex::new(None));
    if let Some(st) = &stamp
        && let Ok(guard) = slot.lock()
        && let Some((cached_stamp, cfg)) = guard.as_ref()
        && cached_stamp == st
    {
        return Ok(cfg.clone());
    }
    let cfg = build(root_store(Some(path))?)?;
    if let Some(st) = stamp
        && let Ok(mut guard) = slot.lock()
    {
        *guard = Some((st, cfg.clone()));
    }
    Ok(cfg)
}

fn verified_config(ca_path: Option<&Path>) -> Result<Arc<ClientConfig>, String> {
    static DEFAULT: OnceLock<Arc<ClientConfig>> = OnceLock::new();
    static CUSTOM: CustomCaSlot = OnceLock::new();
    cached_config(ca_path, &DEFAULT, &CUSTOM, build_verified_config)
}

fn verify_ca_config(ca_path: Option<&Path>) -> Result<Arc<ClientConfig>, String> {
    static DEFAULT: OnceLock<Arc<ClientConfig>> = OnceLock::new();
    static CUSTOM: CustomCaSlot = OnceLock::new();
    cached_config(ca_path, &DEFAULT, &CUSTOM, build_verify_ca_config)
}

fn no_verify_config() -> Result<Arc<ClientConfig>, String> {
    static DEFAULT: OnceLock<Arc<ClientConfig>> = OnceLock::new();
    if let Some(cfg) = DEFAULT.get() {
        return Ok(cfg.clone());
    }
    let cfg = build_no_verify_config()?;
    let _ = DEFAULT.set(cfg.clone());
    Ok(cfg)
}

fn server_name(host: &str, allow_fallback: bool) -> Result<ServerName<'static>, String> {
    let clean = host.trim_start_matches('[').trim_end_matches(']');
    match ServerName::try_from(clean.to_string()) {
        Ok(name) => Ok(name),
        Err(_) if allow_fallback => Ok(ServerName::try_from("localhost".to_string()).expect("localhost is a valid DNS name")),
        Err(e) => Err(format!("tls: invalid server name `{host}`: {e}")),
    }
}

/// Complete a TLS handshake on `stream` using `config` and return the ready stream.
pub(crate) fn connect_with_config(mut stream: TcpStream, host: &str, config: Arc<ClientConfig>, allow_fallback_name: bool) -> Result<TlsStream, String> {
    let name = server_name(host, allow_fallback_name)?;
    let mut conn = ClientConnection::new(config, name).map_err(|e| format!("tls: {e}"))?;
    let each = stream.read_timeout().map_err(|e| format!("tls: {e}"))?;
    let mut timed = Timed { sock: &mut stream, until: each.map(|t| Instant::now() + t) };
    while conn.is_handshaking() {
        match conn.complete_io(&mut timed) {
            Ok((0, 0)) => return Err("tls: peer closed the connection during handshake".into()),
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(format!("tls: {e}")),
        }
    }
    stream.set_read_timeout(each).map_err(|e| format!("tls: {e}"))?;
    Ok(rustls::StreamOwned::new(conn, stream))
}

/// The socket during a handshake, which as a whole has the time one read has otherwise: a
/// server that sends a byte now and then would hold the caller for as long as it likes.
struct Timed<'a> {
    sock: &'a mut TcpStream,
    until: Option<Instant>,
}

impl io::Read for Timed<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if let Some(until) = self.until {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(io::Error::new(io::ErrorKind::TimedOut, "the handshake timed out"));
            }
            self.sock.set_read_timeout(Some(left))?;
        }
        self.sock.read(buf)
    }
}

impl io::Write for Timed<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.sock.write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.sock.flush()
    }
}

/// How many reads the look at an idle connection may take. A server says a few records at
/// most between two uses; one that keeps talking is not idle.
const IDLE_READS: usize = 16;

/// True unless the peer closed this idle connection, or said something on it that a caller
/// would have to read. Asks the socket without waiting.
///
/// Bytes on the socket alone say nothing about a TLS connection: a TLS 1.3 server sends
/// session tickets and new keys whenever it likes, and OpenSSL sends its tickets after the
/// handshake. Those are taken in here, as the next read would have. What counts is what they
/// decrypt to.
pub(crate) fn idle_and_open(tls: &mut TlsStream) -> bool {
    if tls.sock.set_nonblocking(true).is_err() {
        return false;
    }
    let open = says_nothing(&mut tls.conn, &mut tls.sock);
    tls.sock.set_nonblocking(false).is_ok() && open
}

fn says_nothing(conn: &mut ClientConnection, sock: &mut TcpStream) -> bool {
    for _ in 0..IDLE_READS {
        // First of all what is here already: a goodbye can have come with the last answer.
        match conn.process_new_packets() {
            Ok(state) if state.plaintext_bytes_to_read() == 0 && !state.peer_has_closed() => {}
            _ => return false,
        }
        match conn.read_tls(sock) {
            Ok(0) => return false,
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return e.kind() == io::ErrorKind::WouldBlock,
        }
    }
    false
}

/// Upgrade `stream` to TLS with full certificate chain and hostname verification against
/// WebPKI roots and any custom CA certificates in `KUMI_TLS_CA`.
pub fn connect_verified(stream: TcpStream, host: &str) -> Result<TlsStream, String> {
    let ca = env_ca_path();
    connect_verified_with_ca(stream, host, ca.as_deref())
}

/// Like [`connect_verified`], with an explicit optional CA PEM file path.
pub(crate) fn connect_verified_with_ca(stream: TcpStream, host: &str, ca_path: Option<&Path>) -> Result<TlsStream, String> {
    let cfg = verified_config(ca_path)?;
    connect_with_config(stream, host, cfg, false)
}

/// Upgrade `stream` to TLS verifying the certificate chain against WebPKI roots and
/// `KUMI_TLS_CA`, without checking the hostname (for PostgreSQL `sslmode=verify-ca`).
pub fn connect_verify_ca(stream: TcpStream, host: &str) -> Result<TlsStream, String> {
    let ca = env_ca_path();
    connect_verify_ca_with_ca(stream, host, ca.as_deref())
}

/// Like [`connect_verify_ca`], with an explicit optional CA PEM file path.
pub(crate) fn connect_verify_ca_with_ca(stream: TcpStream, host: &str, ca_path: Option<&Path>) -> Result<TlsStream, String> {
    let cfg = verify_ca_config(ca_path)?;
    connect_with_config(stream, host, cfg, true)
}

/// Upgrade `stream` to TLS without verifying the certificate chain or hostname
/// (only for PostgreSQL `sslmode=require`, matching libpq semantics).
pub fn connect_no_verify(stream: TcpStream, host: &str) -> Result<TlsStream, String> {
    let cfg = no_verify_config()?;
    connect_with_config(stream, host, cfg, true)
}

/// Verifies the full certificate chain and signature against `inner`, ignoring only a
/// hostname mismatch (libpq `sslmode=verify-ca`).
#[derive(Debug)]
struct VerifyCaOnly {
    inner: Arc<WebPkiServerVerifier>,
}

impl ServerCertVerifier for VerifyCaOnly {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp_response: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, TlsError> {
        match self.inner.verify_server_cert(end_entity, intermediates, server_name, ocsp_response, now) {
            Ok(v) => Ok(v),
            Err(TlsError::InvalidCertificate(CertificateError::NotValidForName | CertificateError::NotValidForNameContext { .. })) => {
                Ok(ServerCertVerified::assertion())
            }
            Err(e) => Err(e),
        }
    }

    fn verify_tls12_signature(&self, message: &[u8], cert: &CertificateDer<'_>, dss: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, TlsError> {
        self.inner.verify_tls12_signature(message, cert, dss)
    }

    fn verify_tls13_signature(&self, message: &[u8], cert: &CertificateDer<'_>, dss: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, TlsError> {
        self.inner.verify_tls13_signature(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.inner.supported_verify_schemes()
    }
}

/// Accepts any server certificate without chain or hostname checks (libpq `sslmode=require`).
/// Still verifies TLS handshake signatures so the peer must possess the certificate's key.
#[derive(Debug)]
struct NoVerify {
    provider: Arc<CryptoProvider>,
}

impl ServerCertVerifier for NoVerify {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, TlsError> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(&self, message: &[u8], cert: &CertificateDer<'_>, dss: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, TlsError> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.provider.signature_verification_algorithms)
    }

    fn verify_tls13_signature(&self, message: &[u8], cert: &CertificateDer<'_>, dss: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, TlsError> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.provider.signature_verification_algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider.signature_verification_algorithms.supported_schemes()
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;
    use rustls::ServerConfig;
    use rustls_pki_types::PrivateKeyDer;

    /// Test CA certificate (ECDSA P-256, valid 2020-2099).
    pub(crate) const CA_PEM: &str = "\
-----BEGIN CERTIFICATE-----
MIIBmTCCAT+gAwIBAgIUXK1dpCRci/1nHeFL1wDUldmzP9IwCgYIKoZIzj0EAwIw
GTEXMBUGA1UEAwwORXJyYW5kIFRlc3QgQ0EwIBcNMjAwMTAxMDAwMDAwWhgPMjA5
OTEyMzEyMzU5NTlaMBkxFzAVBgNVBAMMDkVycmFuZCBUZXN0IENBMFkwEwYHKoZI
zj0CAQYIKoZIzj0DAQcDQgAEaVwK5aTvGJptWxuQIv8Oc2I2QJh0eBbo2MlLXUSw
rMQ8NNYxc4k8zzirlSyQnePzdyuiHfn8F3rGHxmGeP/ElKNjMGEwHQYDVR0OBBYE
FGpO5IS5DXYRMsFkuMmE5YBqL95SMB8GA1UdIwQYMBaAFGpO5IS5DXYRMsFkuMmE
5YBqL95SMA8GA1UdEwEB/wQFMAMBAf8wDgYDVR0PAQH/BAQDAgEGMAoGCCqGSM49
BAMCA0gAMEUCIG+WN+w2kHvnBmIXiW5quE9ntc3Tu1IVrqm2zAIE9FStAiEAnjXe
QYb8al2mORTdP+NusaAJjgYWQVQjOAqanA7Ra7Y=
-----END CERTIFICATE-----
";

    /// Test server certificate signed by `CA_PEM` (SANs: localhost, 127.0.0.1, ::1; valid 2020-2099).
    pub(crate) const SERVER_PEM: &str = "\
-----BEGIN CERTIFICATE-----
MIIB0zCCAXmgAwIBAgIUA5W7Ocp7OcqUF+DIJ2OYCZHVMrwwCgYIKoZIzj0EAwIw
GTEXMBUGA1UEAwwORXJyYW5kIFRlc3QgQ0EwIBcNMjAwMTAxMDAwMDAwWhgPMjA5
OTEyMzEyMzU5NTlaMBQxEjAQBgNVBAMMCWxvY2FsaG9zdDBZMBMGByqGSM49AgEG
CCqGSM49AwEHA0IABHYnTw1anZTTBjQ/aFoDG+ueVrYHMh6kvrU1mPUbfKKXaszA
uPI4Kbm41DH9yD/V9jVnZGQ3Ta/+kNLCopbZmLmjgaEwgZ4wCQYDVR0TBAIwADAO
BgNVHQ8BAf8EBAMCB4AwEwYDVR0lBAwwCgYIKwYBBQUHAwEwLAYDVR0RBCUwI4IJ
bG9jYWxob3N0hwR/AAABhxAAAAAAAAAAAAAAAAAAAAABMB0GA1UdDgQWBBSSLXY9
JtkaMc9wWX8g5ixLgqBRJjAfBgNVHSMEGDAWgBRqTuSEuQ12ETLBZLjJhOWAai/e
UjAKBggqhkjOPQQDAgNIADBFAiAfnY+CJYOnwJcFcqj4S0w8aApDWnxtiSOGsXbb
jd9C7wIhAMfcL/Sjr/6atYNK41YDXSbMS4appCfUZ3+NvmsQ1PjE
-----END CERTIFICATE-----
";

    /// Test server private key matching `SERVER_PEM`.
    pub(crate) const SERVER_KEY_PEM: &str = "\
-----BEGIN EC PRIVATE KEY-----
MHcCAQEEIMB4c8HRr1ddW/JW9Z6S+SSGCy7x9n6HRKgt9Q17P3HuoAoGCCqGSM49
AwEHoUQDQgAEdidPDVqdlNMGND9oWgMb655WtgcyHqS+tTWY9Rt8opdqzMC48jgp
ubjUMf3IP9X2NWdkZDdNr/6Q0sKiltmYuQ==
-----END EC PRIVATE KEY-----
";

    pub(crate) fn server_config() -> Arc<ServerConfig> {
        let cert = CertificateDer::from_pem_slice(SERVER_PEM.as_bytes()).expect("server cert");
        let key = PrivateKeyDer::from_pem_slice(SERVER_KEY_PEM.as_bytes()).expect("server key");
        Arc::new(
            ServerConfig::builder_with_provider(provider())
                .with_safe_default_protocol_versions()
                .expect("tls versions")
                .with_no_client_auth()
                .with_single_cert(vec![cert], key)
                .expect("server config"),
        )
    }

    /// Write `CA_PEM` to a temporary file once per process for tests that exercise `ca_path`.
    pub(crate) fn ca_file() -> PathBuf {
        static FILE: OnceLock<PathBuf> = OnceLock::new();
        FILE.get_or_init(|| {
            let path = std::env::temp_dir().join(format!("kumi-rt-test-ca-{}.pem", std::process::id()));
            std::fs::write(&path, CA_PEM).expect("write test CA PEM");
            path
        })
        .clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::time::Duration;

    fn echo_tls_server() -> (u16, std::thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let cfg = test_support::server_config();
        let handle = std::thread::spawn(move || {
            if let Ok((sock, _)) = listener.accept() {
                let conn = rustls::ServerConnection::new(cfg).unwrap();
                let mut stream = rustls::StreamOwned::new(conn, sock);
                let mut buf = [0u8; 64];
                if let Ok(n) = stream.read(&mut buf) {
                    let _ = stream.write_all(&buf[..n]);
                    let _ = stream.flush();
                }
            }
        });
        (port, handle)
    }

    #[test]
    fn verified_accepts_trusted_ca_and_rejects_untrusted_and_wrong_host() {
        let ca = test_support::ca_file();

        // Trusted CA + matching hostname succeeds.
        let (port, h) = echo_tls_server();
        let sock = TcpStream::connect(("127.0.0.1", port)).unwrap();
        let mut tls = connect_verified_with_ca(sock, "localhost", Some(&ca)).unwrap();
        tls.write_all(b"ping").unwrap();
        tls.flush().unwrap();
        let mut got = [0u8; 4];
        tls.read_exact(&mut got).unwrap();
        assert_eq!(&got, b"ping");
        drop(tls);
        h.join().unwrap();

        // Without custom CA, self-signed test CA is rejected.
        let (port, h) = echo_tls_server();
        let sock = TcpStream::connect(("127.0.0.1", port)).unwrap();
        let err = connect_verified_with_ca(sock, "localhost", None).unwrap_err();
        assert!(err.contains("tls:"), "{err}");
        let _ = h.join();

        // With trusted CA but wrong hostname: verify_full fails, verify_ca succeeds.
        let (port, h) = echo_tls_server();
        let sock = TcpStream::connect(("127.0.0.1", port)).unwrap();
        let err = connect_verified_with_ca(sock, "wrong.example.com", Some(&ca)).unwrap_err();
        assert!(err.contains("tls:"), "{err}");
        let _ = h.join();

        let (port, h) = echo_tls_server();
        let sock = TcpStream::connect(("127.0.0.1", port)).unwrap();
        let mut tls = connect_verify_ca_with_ca(sock, "wrong.example.com", Some(&ca)).unwrap();
        tls.write_all(b"ok").unwrap();
        tls.flush().unwrap();
        let mut got = [0u8; 2];
        tls.read_exact(&mut got).unwrap();
        assert_eq!(&got, b"ok");
        drop(tls);
        h.join().unwrap();

        // verify_ca still rejects untrusted CA.
        let (port, h) = echo_tls_server();
        let sock = TcpStream::connect(("127.0.0.1", port)).unwrap();
        let err = connect_verify_ca_with_ca(sock, "localhost", None).unwrap_err();
        assert!(err.contains("tls:"), "{err}");
        let _ = h.join();

        // no_verify accepts untrusted CA + wrong hostname.
        let (port, h) = echo_tls_server();
        let sock = TcpStream::connect(("127.0.0.1", port)).unwrap();
        let mut tls = connect_no_verify(sock, "wrong.example.com").unwrap();
        tls.write_all(b"hi").unwrap();
        tls.flush().unwrap();
        let mut got = [0u8; 2];
        tls.read_exact(&mut got).unwrap();
        assert_eq!(&got, b"hi");
        drop(tls);
        h.join().unwrap();
    }

    /// Each read had the whole time, so a server that sent a byte now and then held the caller
    /// for as long as it liked.
    #[test]
    fn a_handshake_has_one_time_in_all() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut sock, _) = listener.accept().unwrap();
            // The start of a handshake record of 16 KB, and then its bytes one at a time.
            let mut left = 1000;
            let mut open = sock.write_all(&[22, 3, 3, 0x40, 0]).is_ok();
            while open && left > 0 {
                std::thread::sleep(Duration::from_millis(10));
                open = sock.write_all(&[0]).is_ok();
                left -= 1;
            }
            left
        });
        let sock = TcpStream::connect(addr).unwrap();
        sock.set_read_timeout(Some(Duration::from_millis(300))).unwrap();
        let err = connect_no_verify(sock, "localhost").unwrap_err();
        assert!(err.contains("timed out"), "{err}");
        assert!(server.join().unwrap() > 0, "the handshake lasted as long as the server cared to send");
    }

    #[test]
    fn the_time_of_a_read_is_what_it_was_after_the_handshake() {
        for time in [None, Some(Duration::from_secs(7))] {
            let (port, h) = echo_tls_server();
            let sock = TcpStream::connect(("127.0.0.1", port)).unwrap();
            sock.set_read_timeout(time).unwrap();
            let tls = connect_no_verify(sock, "localhost").unwrap();
            assert_eq!(tls.sock.read_timeout().unwrap(), time);
            drop(tls);
            h.join().unwrap();
        }
    }
}
