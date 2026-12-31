//! Optional production error reporting via a Sentry-compatible DSN (`KUMI_ERRORS_DSN`).
//!
//! When `KUMI_ERRORS_DSN` is unset, every call here is a no-op with zero threads or network I/O.
//!
//! Sending is a part a release may be built without: it needs a TLS client, about a megabyte
//! that an app without one should not carry for a setting it never uses. [`start`] is the only
//! way into it, and a release names `start` when its app says `[ops] errors = true` in
//! `kumi.toml` or talks TLS anyway. Everything else here is [`report`], which hands an event
//! on when somebody started, and the message for who set the variable on a build without it.
//! When set, a single bounded background thread sends standard Sentry v7 envelopes asynchronously
//! for server panics, 5xx script errors, and final/timed-out job failures. Request handling never
//! waits on the error collector; if the collector is slow or unreachable, excess events are
//! dropped cleanly.
use crate::json;
use crate::time::DateTime;
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::OnceLock;
use std::sync::mpsc::{self, SyncSender};
use std::time::{Duration, Instant};

/// Bounded channel capacity: never lets a slow collector grow memory or block requests.
const QUEUE_CAP: usize = 64;
/// Per-envelope connect + read + write timeout.
const SEND_TIMEOUT: Duration = Duration::from_secs(5);
/// Minimum interval between delivery-failure warnings so stderr is never flooded.
const WARN_INTERVAL: Duration = Duration::from_secs(60);

/// Parsed Sentry-compatible DSN (`https://<key>@<host>[:port][/<prefix>]/<project_id>`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dsn {
    pub raw: String,
    pub tls: bool,
    pub public_key: String,
    pub host: String,
    pub port: u16,
    pub host_header: String,
    pub envelope_path: String,
}

impl Dsn {
    /// Parse and validate a DSN string. `https://` is required except for loopback hosts
    /// (`127.0.0.1`, `localhost`, `::1`), which also accept `http://` for local proxies and tests.
    pub fn parse(raw: &str) -> Result<Dsn, String> {
        let raw = raw.trim();
        let (tls, rest) = if let Some(r) = raw.strip_prefix("https://") {
            (true, r)
        } else if let Some(r) = raw.strip_prefix("http://") {
            (false, r)
        } else {
            return Err("KUMI_ERRORS_DSN must start with https:// (or http:// for localhost/127.0.0.1)".into());
        };
        if raw.contains(['\r', '\n', '\0', ' ', '\t']) {
            return Err("KUMI_ERRORS_DSN must not contain whitespace or control characters".into());
        }
        let (userinfo, after_at) = rest.split_once('@').ok_or_else(|| "KUMI_ERRORS_DSN is missing `<key>@<host>/<project_id>`".to_string())?;
        let public_key = userinfo.split(':').next().unwrap_or("").trim();
        if public_key.is_empty() {
            return Err("KUMI_ERRORS_DSN has an empty public key before `@`".into());
        }
        let (authority, path_part) = after_at.split_once('/').ok_or_else(|| "KUMI_ERRORS_DSN is missing `/<project_id>`".to_string())?;
        let path_clean = path_part.split(['?', '#']).next().unwrap_or("").trim_end_matches('/');
        if path_clean.is_empty() {
            return Err("KUMI_ERRORS_DSN is missing `/<project_id>`".into());
        }
        let (prefix, project_id) = match path_clean.rsplit_once('/') {
            Some((p, id)) => (format!("/{p}"), id),
            None => (String::new(), path_clean),
        };
        if project_id.is_empty() || !project_id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') {
            return Err(format!("KUMI_ERRORS_DSN has an invalid project id `{project_id}`"));
        }
        let (host, port, host_header) = parse_authority(authority, tls)?;
        let is_loopback = host.eq_ignore_ascii_case("localhost") || host == "127.0.0.1" || host == "::1";
        if !tls && !is_loopback {
            return Err("KUMI_ERRORS_DSN must use https:// for non-loopback hosts".into());
        }
        let envelope_path = format!("{prefix}/api/{project_id}/envelope/");
        Ok(Dsn { raw: raw.to_string(), tls, public_key: public_key.to_string(), host, port, host_header, envelope_path })
    }
}

fn parse_authority(authority: &str, tls: bool) -> Result<(String, u16, String), String> {
    let default_port = if tls { 443 } else { 80 };
    if let Some(after_open) = authority.strip_prefix('[') {
        let (addr, rest) = after_open.split_once(']').ok_or_else(|| "KUMI_ERRORS_DSN has an unclosed IPv6 host".to_string())?;
        if addr.is_empty() {
            return Err("KUMI_ERRORS_DSN has an empty host".into());
        }
        let port = match rest {
            "" => default_port,
            r => match r.strip_prefix(':') {
                Some(p) => p.parse::<u16>().map_err(|_| format!("KUMI_ERRORS_DSN has an invalid port `{p}`"))?,
                None => return Err(format!("KUMI_ERRORS_DSN has an invalid host `{authority}`")),
            },
        };
        let host_header = if port == default_port { format!("[{addr}]") } else { format!("[{addr}]:{port}") };
        return Ok((addr.to_string(), port, host_header));
    }
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) => (h, p.parse::<u16>().map_err(|_| format!("KUMI_ERRORS_DSN has an invalid port `{p}`"))?),
        None => (authority, default_port),
    };
    if host.is_empty() {
        return Err("KUMI_ERRORS_DSN has an empty host".into());
    }
    let host_header = if port == default_port { host.to_string() } else { format!("{host}:{port}") };
    Ok((host.to_string(), port, host_header))
}

/// One error event queued for asynchronous Sentry envelope delivery.
#[derive(Debug, Clone)]
pub struct Event {
    pub kind: &'static str,
    pub script: String,
    pub route: Option<String>,
    pub code: String,
    pub message: String,
    pub status: Option<u16>,
    pub call_id: Option<i64>,
    pub job_id: Option<i64>,
    pub attempt: Option<i64>,
    pub at_ms: i64,
}

struct Config {
    dsn: Dsn,
    release: String,
    environment: String,
}

static SENDER: OnceLock<Option<SyncSender<Event>>> = OnceLock::new();

/// Where [`report`] hands events: set by [`start`] once there is a thread to send them.
/// A pointer, so that `report` does not name the sender and a build without it drops it.
static SINK: OnceLock<fn(Event)> = OnceLock::new();

/// How a server starts error reporting: [`start`], in a build that carries it.
pub type StartFn = fn(app_name: &str, dev: bool) -> Result<(), String>;

/// `KUMI_ERRORS_DSN`, when it is set to something.
fn dsn_setting() -> Option<String> {
    crate::run::env_kumi("KUMI_ERRORS_DSN").filter(|v| !v.trim().is_empty())
}

/// Read `KUMI_ERRORS_DSN` before sockets or databases are opened, and start the thread that
/// sends when it is set. A malformed DSN is refused.
#[cold]
#[inline(never)]
pub fn start(app_name: &str, dev: bool) -> Result<(), String> {
    if let Some(raw) = dsn_setting() {
        Dsn::parse(&raw)?;
        init(app_name, dev);
    }
    Ok(())
}

/// In place of [`start`] in a release built without error reporting: a server whose operator
/// asked for it says that it is not there, and what to do. It never prints the DSN.
#[cold]
#[inline(never)]
pub(crate) fn not_built() {
    if dsn_setting().is_some() {
        crate::log::warn(
            "errors",
            "KUMI_ERRORS_DSN is set, but this release was built without error reporting, so no error is sent. Add `errors = true` under `[ops]` in kumi.toml and build it again; until then errors are in this log only",
        );
    }
}

/// Runtime version label (safe under both Cargo builds and direct `rustc` kumi-rt builds).
const RUNTIME_VER: &str = match option_env!("CARGO_PKG_VERSION") {
    Some(v) => v,
    None => "0.1",
};

/// Initialize the background error-reporting thread when `KUMI_ERRORS_DSN` is set.
#[cold]
#[inline(never)]
fn init(app_name: &str, dev: bool) {
    let sender = SENDER.get_or_init(|| {
        let raw = dsn_setting()?;
        let dsn = Dsn::parse(&raw).ok()?;
        let release = crate::run::env_kumi("KUMI_RELEASE").filter(|v| !v.trim().is_empty()).unwrap_or_else(|| format!("{app_name}@{RUNTIME_VER}"));
        let environment = crate::run::env_kumi("KUMI_ENVIRONMENT")
            .filter(|v| !v.trim().is_empty())
            .unwrap_or_else(|| if dev { "development".to_string() } else { "production".to_string() });
        let cfg = Config { dsn, release, environment };
        let (tx, rx) = mpsc::sync_channel::<Event>(QUEUE_CAP);
        let spawned = std::thread::Builder::new().name("kumi-errors".into()).spawn(move || {
            let mut last_warn: Option<Instant> = None;
            while let Ok(ev) = rx.recv() {
                if let Err(e) = send_envelope(&cfg, &ev)
                    && last_warn.is_none_or(|t| t.elapsed() >= WARN_INTERVAL)
                {
                    last_warn = Some(Instant::now());
                    crate::log::warn("errors", &format!("could not send error event to KUMI_ERRORS_DSN: {e}"));
                }
            }
        });
        spawned.ok().map(|_| tx)
    });
    if sender.is_some() {
        let _ = SINK.set(|ev| {
            if let Some(Some(tx)) = SENDER.get() {
                let _ = tx.try_send(ev);
            }
        });
    }
}

/// True while events go somewhere: what an event is made of need not be put together before.
pub fn on() -> bool {
    SINK.get().is_some()
}

/// Queue an error event for asynchronous reporting. Non-blocking and safe to call on every error.
pub fn report(ev: Event) {
    if let Some(send) = SINK.get() {
        send(ev);
    }
}

/// Format a standard Sentry v7 envelope body (`header\nitem_header\npayload\n`).
pub fn build_envelope(dsn: &Dsn, release: &str, environment: &str, ev: &Event) -> String {
    let event_id = format!("{:016x}{:016x}", crate::run::fresh_seed(), crate::run::fresh_seed());
    let sent_at = DateTime::from_ms(ev.at_ms).to_iso_ms();
    let mut payload = String::with_capacity(512);
    payload.push_str("{\"event_id\":");
    json::str_into(&mut payload, &event_id);
    payload.push_str(&format!(
        ",\"timestamp\":{}.{:03},\"level\":\"error\",\"platform\":\"rust\",\"logger\":\"kumi\",\"release\":",
        ev.at_ms / 1000,
        (ev.at_ms % 1000).abs()
    ));
    json::str_into(&mut payload, release);
    payload.push_str(",\"environment\":");
    json::str_into(&mut payload, environment);
    let tx_name = match &ev.route {
        Some(r) => r.clone(),
        None => format!("{} {}", ev.kind, ev.script),
    };
    payload.push_str(",\"transaction\":");
    json::str_into(&mut payload, &tx_name);
    payload.push_str(",\"exception\":{\"values\":[{\"type\":");
    json::str_into(&mut payload, &ev.code);
    payload.push_str(",\"value\":");
    json::str_into(&mut payload, &ev.message);
    payload.push_str("}]},\"tags\":{\"script\":");
    json::str_into(&mut payload, &ev.script);
    payload.push_str(",\"kind\":");
    json::str_into(&mut payload, ev.kind);
    payload.push_str(",\"error_code\":");
    json::str_into(&mut payload, &ev.code);
    if let Some(route) = &ev.route {
        payload.push_str(",\"route\":");
        json::str_into(&mut payload, route);
    }
    payload.push_str("},\"extra\":{");
    let mut first = true;
    if let Some(st) = ev.status {
        payload.push_str(&format!("\"status\":{st}"));
        first = false;
    }
    if let Some(cid) = ev.call_id {
        if !first {
            payload.push(',');
        }
        payload.push_str(&format!("\"call_id\":{cid}"));
        first = false;
    }
    if let Some(jid) = ev.job_id {
        if !first {
            payload.push(',');
        }
        payload.push_str(&format!("\"job_id\":{jid}"));
        first = false;
    }
    if let Some(att) = ev.attempt {
        if !first {
            payload.push(',');
        }
        payload.push_str(&format!("\"attempt\":{att}"));
    }
    payload.push_str("}}");

    let mut env = String::with_capacity(payload.len() + 256);
    env.push_str("{\"event_id\":");
    json::str_into(&mut env, &event_id);
    env.push_str(",\"sent_at\":");
    json::str_into(&mut env, &sent_at);
    env.push_str(",\"dsn\":");
    json::str_into(&mut env, &dsn.raw);
    env.push_str("}\n");
    env.push_str(&format!("{{\"type\":\"event\",\"content_type\":\"application/json\",\"length\":{}}}\n", payload.len()));
    env.push_str(&payload);
    env.push('\n');
    env
}

fn send_envelope(cfg: &Config, ev: &Event) -> Result<(), String> {
    let body = build_envelope(&cfg.dsn, &cfg.release, &cfg.environment, ev);
    post_envelope(&cfg.dsn, &body)
}

/// POST a pre-built Sentry envelope to `dsn`.
pub fn post_envelope(dsn: &Dsn, body: &str) -> Result<(), String> {
    let addrs: Vec<_> = (dsn.host.as_str(), dsn.port).to_socket_addrs().map_err(|e| format!("resolve {}: {e}", dsn.host))?.collect();
    let Some(addr) = addrs.first() else {
        return Err(format!("could not resolve {}", dsn.host));
    };
    let tcp = TcpStream::connect_timeout(addr, SEND_TIMEOUT).map_err(|e| format!("connect {}: {e}", dsn.host))?;
    let _ = tcp.set_read_timeout(Some(SEND_TIMEOUT));
    let _ = tcp.set_write_timeout(Some(SEND_TIMEOUT));
    let auth = format!("Sentry sentry_version=7, sentry_client=kumi/{RUNTIME_VER}, sentry_key={}", dsn.public_key);
    let mut req = Vec::with_capacity(256 + body.len());
    let _ = write!(
        req,
        "POST {} HTTP/1.1\r\nHost: {}\r\nContent-Type: application/x-sentry-envelope\r\nX-Sentry-Auth: {}\r\nUser-Agent: kumi/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        dsn.envelope_path,
        dsn.host_header,
        auth,
        RUNTIME_VER,
        body.len()
    );
    req.extend_from_slice(body.as_bytes());
    let mut resp_head = [0u8; 256];
    let n = if dsn.tls {
        let mut tls = crate::tls::connect_verified(tcp, &dsn.host)?;
        tls.write_all(&req).map_err(|e| format!("write: {e}"))?;
        let _ = tls.flush();
        tls.read(&mut resp_head).unwrap_or(0)
    } else {
        let mut tcp = tcp;
        tcp.write_all(&req).map_err(|e| format!("write: {e}"))?;
        let _ = tcp.flush();
        tcp.read(&mut resp_head).unwrap_or(0)
    };
    let head = std::str::from_utf8(&resp_head[..n]).unwrap_or("");
    let status: u16 = head.lines().next().and_then(|l| l.split_whitespace().nth(1)).and_then(|s| s.parse().ok()).unwrap_or(0);
    if (200..300).contains(&status) { Ok(()) } else { Err(format!("collector answered HTTP {status}")) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn parses_standard_and_prefixed_dsns() {
        let d = Dsn::parse("https://abc123@sentry.example.com/42").unwrap();
        assert!(d.tls);
        assert_eq!(d.public_key, "abc123");
        assert_eq!(d.host, "sentry.example.com");
        assert_eq!(d.port, 443);
        assert_eq!(d.envelope_path, "/api/42/envelope/");

        let d2 = Dsn::parse("https://k1:sec@cloud.example.com:8443/ingest/proj-9/").unwrap();
        assert_eq!(d2.public_key, "k1");
        assert_eq!(d2.port, 8443);
        assert_eq!(d2.host_header, "cloud.example.com:8443");
        assert_eq!(d2.envelope_path, "/ingest/api/proj-9/envelope/");

        // Plain HTTP is refused for remote hosts, allowed for loopback.
        assert!(Dsn::parse("http://abc@sentry.example.com/1").is_err());
        let local = Dsn::parse("http://abc@127.0.0.1:9999/7").unwrap();
        assert!(!local.tls);
        assert_eq!(local.port, 9999);
        assert_eq!(local.envelope_path, "/api/7/envelope/");
    }

    #[test]
    fn posts_valid_sentry_v7_envelope_to_loopback() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = std::thread::spawn(move || {
            let (mut sock, _) = listener.accept().unwrap();
            let mut buf = vec![0u8; 8192];
            let n = sock.read(&mut buf).unwrap();
            let _ = sock.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}");
            String::from_utf8_lossy(&buf[..n]).to_string()
        });
        let dsn = Dsn::parse(&format!("http://pubk@127.0.0.1:{port}/17")).unwrap();
        let ev = Event {
            kind: "http",
            script: "admin/export".into(),
            route: Some("POST /admin/export".into()),
            code: "panic".into(),
            message: "script panicked".into(),
            status: Some(500),
            call_id: Some(99),
            job_id: None,
            attempt: None,
            at_ms: 1_700_000_000_123,
        };
        let body = build_envelope(&dsn, "app@1.2.3", "staging", &ev);
        post_envelope(&dsn, &body).unwrap();
        let raw_req = handle.join().unwrap();
        assert!(raw_req.starts_with("POST /api/17/envelope/ HTTP/1.1\r\n"), "{raw_req}");
        assert!(raw_req.contains("X-Sentry-Auth: Sentry sentry_version=7"), "{raw_req}");
        assert!(raw_req.contains("sentry_key=pubk"), "{raw_req}");
        assert!(raw_req.contains("\"script\":\"admin/export\""), "{raw_req}");
        assert!(raw_req.contains("\"call_id\":99"), "{raw_req}");
        assert!(raw_req.contains("\"release\":\"app@1.2.3\""), "{raw_req}");
    }
}
