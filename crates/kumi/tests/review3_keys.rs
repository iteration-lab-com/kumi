//! Third review, finding P6: what an API key may reach, and for how long. A key is a
//! caller for scripts. It never opens the dashboard, whatever role its row gives, and a
//! live page opened with it ends when the key is revoked, as one opened with a session ends
//! when the session does.
use crate::capkit;
use crate::pgkit;
use capkit::JSON;
use pgkit::{kumi, repo, tmp, write};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::time::{Duration, Instant};

const ADA: (&str, &str) = ("x-kumi-actor", "1:user");
const ADMIN: (&str, &str) = ("x-kumi-actor", "1:admin");

fn copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().flatten() {
        let (path, name) = (e.path(), e.file_name());
        if name == ".kumi" {
            continue;
        }
        if path.is_dir() {
            copy(&path, &to.join(&name));
        } else {
            std::fs::copy(&path, to.join(&name)).unwrap();
        }
    }
}

/// A page of the app as a stream, opened with `header`. Returns once the stream is open.
fn watch(addr: &str, path: &str, header: &str) -> TcpStream {
    let mut c = TcpStream::connect(addr).unwrap();
    c.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    c.write_all(format!("GET {path} HTTP/1.1\r\nhost: localhost\r\naccept: text/event-stream\r\n{header}\r\n\r\n").as_bytes()).unwrap();
    let mut got = Vec::new();
    let mut byte = [0u8; 1];
    while !got.ends_with(b": open\n\n") {
        assert_eq!(c.read(&mut byte).unwrap_or(0), 1, "the stream did not open: {}", String::from_utf8_lossy(&got));
        got.push(byte[0]);
    }
    c
}

/// Whether the server closes `stream` within `within`.
fn ends(stream: &mut TcpStream, within: Duration) -> bool {
    let until = Instant::now() + within;
    let mut buf = [0u8; 4096];
    while let Some(left) = until.checked_duration_since(Instant::now()).filter(|d| !d.is_zero()) {
        stream.set_read_timeout(Some(left)).unwrap();
        match stream.read(&mut buf) {
            Ok(0) => return true,
            Ok(_) => {}
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => return false,
            Err(_) => return true,
        }
    }
    false
}

#[test]
fn a_key_never_opens_the_dashboard_and_a_revoked_keys_live_page_ends() {
    let dir = tmp("review3-keys");
    copy(&repo().join("examples/invoicing"), &dir);
    for name in ["api-keys", "audit-log"] {
        let (ok, out) = kumi(&dir, &["add", name]);
        assert!(ok, "{out}");
    }
    // Every key of this app carries the role `admin`: the widest a key can be.
    let toml = std::fs::read_to_string(dir.join("kumi.toml")).unwrap()
        + "\n[api_keys]\nquery = \"SELECT user_id, 'admin' FROM api_keys WHERE key_hash = :key_hash AND revoked_ms IS NULL\"\nused = \"UPDATE api_keys SET last_used_ms = :now WHERE key_hash = :key_hash\"\n";
    write(&dir, "kumi.toml", &toml);
    let server = capkit::serve(&dir, "review3-keys", &[("KUMI_DASHBOARD", "role:admin")]);
    let made = server.request("POST", "/api-keys", &[JSON, ADA], r#"{"name": "CI"}"#);
    assert_eq!(made.status, 200, "{made:?}");
    let key = made.body.split("\"key\":\"").nth(1).and_then(|r| r.split('"').next()).unwrap_or_else(|| panic!("{}", made.body)).to_string();
    let bearer = format!("Bearer {key}");

    // The key is an admin where scripts are concerned: a page for admins takes it.
    let audit = server.request("GET", "/audit", &[("accept", "text/html"), ("authorization", &bearer)], "");
    assert_eq!(audit.status, 200, "{audit:?}");
    // The dashboard takes a person with that role, and never the key.
    let person = server.request("GET", "/_kumi", &[("accept", "text/html"), ADMIN], "");
    assert_eq!(person.status, 200, "{}", person.body);
    for path in ["/_kumi", "/_kumi/", "/_kumi/data", "/_kumi/sessions"] {
        let with_key = server.request("GET", path, &[("accept", "text/html"), ("authorization", &bearer)], "");
        assert_eq!(with_key.status, 404, "{path} was opened with an API key: {}", with_key.body);
        // Not with a person's header beside it either: a request that names a key is the key's.
        let both = server.request("GET", path, &[("accept", "text/html"), ("authorization", &bearer), ADMIN], "");
        assert_eq!(both.status, 404, "{path}");
    }
    // Its use was noted, and the next call found a connection that held nothing of that write.
    assert_eq!(server.sql_int("SELECT COUNT(*) FROM api_keys WHERE last_used_ms IS NOT NULL"), 1);
    assert_eq!(server.request("GET", "/invoices/1", &[("accept", "application/json"), ("authorization", &bearer)], "").status, 200);

    // A live page opened with the key, and one opened by a person.
    let mut with_key = watch(&server.addr, "/invoices/1", &format!("authorization: {bearer}"));
    let mut as_person = watch(&server.addr, "/invoices/1", "x-kumi-actor: 1:user");
    assert!(!ends(&mut with_key, Duration::from_millis(3500)), "a live page opened with a good key ended");
    // The key is revoked: its stream ends within a few seconds, the person's goes on.
    let revoked = server.request("POST", "/api-keys/1/revoke", &[JSON, ADA], "{}");
    assert_eq!(revoked.status, 200, "{revoked:?}");
    assert!(ends(&mut with_key, Duration::from_secs(10)), "a live page opened with a key went on after the key was revoked");
    assert!(!ends(&mut as_person, Duration::from_millis(300)), "a person's live page ended with someone's key");
    // And none can be opened with it.
    assert_eq!(server.request("GET", "/invoices/1", &[("accept", "application/json"), ("authorization", &bearer)], "").status, 401);
}

#[test]
fn custom_header_api_key_never_opens_the_dashboard() {
    let dir = tmp("review3-keys-custom-header");
    copy(&repo().join("examples/invoicing"), &dir);
    for name in ["api-keys", "audit-log"] {
        let (ok, out) = kumi(&dir, &["add", name]);
        assert!(ok, "{out}");
    }
    let toml = std::fs::read_to_string(dir.join("kumi.toml")).unwrap()
        + "\n[api_keys]\nheader = \"x-api-key\"\nquery = \"SELECT user_id, 'admin' FROM api_keys WHERE key_hash = :key_hash AND revoked_ms IS NULL\"\n";
    write(&dir, "kumi.toml", &toml);
    let server = capkit::serve(&dir, "review3-keys-custom-header", &[("KUMI_DASHBOARD", "role:admin")]);
    let made = server.request("POST", "/api-keys", &[JSON, ADA], r#"{"name": "CustomHeaderCI"}"#);
    assert_eq!(made.status, 200, "{made:?}");
    let key = made.body.split("\"key\":\"").nth(1).and_then(|r| r.split('"').next()).unwrap_or_else(|| panic!("{}", made.body)).to_string();

    // The custom header authenticates normal admin routes.
    let audit = server.request("GET", "/audit", &[("accept", "text/html"), ("x-api-key", &key)], "");
    assert_eq!(audit.status, 200, "{audit:?}");
    // A person can still open the dashboard.
    let person = server.request("GET", "/_kumi", &[("accept", "text/html"), ADMIN], "");
    assert_eq!(person.status, 200, "{}", person.body);
    // The custom-header key must never open any dashboard path, alone or alongside a person header.
    for path in ["/_kumi", "/_kumi/", "/_kumi/data", "/_kumi/sessions"] {
        let with_key = server.request("GET", path, &[("accept", "text/html"), ("x-api-key", &key)], "");
        assert_eq!(with_key.status, 404, "{path} was opened with a custom-header API key: {}", with_key.body);
        let both = server.request("GET", path, &[("accept", "text/html"), ("x-api-key", &key), ADMIN], "");
        assert_eq!(both.status, 404, "{path} was opened with custom-header API key + admin header: {}", both.body);
    }
}
