//! End-to-end regression tests for Wave 1 P0 runtime safety fixes:
//! - SQLite batched fast-write + `KUMI_RATELIMIT_STORE=db` must never self-deadlock.
//! - WebSockets must enforce `KUMI_MAX_LIVE` / `KUMI_MAX_LIVE_PER_CALLER` admission limits,
//!   absolute session cookie expiry, and periodic API-key revocation revalidation.
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

fn kumi() -> &'static str {
    env!("CARGO_BIN_EXE_kumi")
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

struct TempDir(PathBuf);
impl TempDir {
    fn new(tag: &str) -> Self {
        let p = std::env::temp_dir().join(format!("kumi-wave1-{tag}-{}-{}", std::process::id(), kumi_rt::run::now_ms()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        TempDir(p)
    }
    fn path(&self) -> &Path {
        &self.0
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct ChildGuard(Child);
impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn wait_ready(port: u16) {
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(15) {
        if let Ok(mut s) = TcpStream::connect(("127.0.0.1", port)) {
            let _ = s.set_read_timeout(Some(Duration::from_millis(500)));
            let _ = s.write_all(format!("GET /_kumi/health HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n").as_bytes());
            let mut buf = String::new();
            let _ = s.read_to_string(&mut buf);
            if buf.starts_with("HTTP/1.1 200 ") {
                return;
            }
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    panic!("server on port {port} did not become ready in time");
}

fn http_raw(port: u16, req: &str) -> String {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    s.write_all(req.as_bytes()).unwrap();
    let mut out = String::new();
    s.read_to_string(&mut out).unwrap();
    out
}

fn status_code(resp: &str) -> u16 {
    resp.lines().next().and_then(|l| l.split_whitespace().nth(1)).and_then(|s| s.parse().ok()).unwrap_or(0)
}

fn write_file(base: &Path, rel: &str, content: &str) {
    let p = base.join(rel);
    if let Some(parent) = p.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(p, content).unwrap();
}

#[test]
fn sqlite_batched_fast_write_with_db_ratelimit_does_not_deadlock() {
    let dir = TempDir::new("fast-write-rl");
    let root = dir.path();

    write_file(
        root,
        "kumi.toml",
        r#"name = "rl_batch"
format = 1
schema = "schema.sql"
"#,
    );
    write_file(
        root,
        "schema.sql",
        r#"CREATE TABLE notes (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  body TEXT NOT NULL
);
"#,
    );
    write_file(
        root,
        "scripts/notes/add/spec.toml",
        r#"kind = "action"
route = "POST /notes"
actor = "public"
limit = "1000/minute per address"

[input]
body = { type = "text", min = 1, max = 100 }

[output]
id = "int"

[effects]
write = ["notes"]

[query.insert]
sql = "INSERT INTO notes (body) VALUES (:body)"
args = { body = "text" }
returns = "id"

[[example]]
name = "adds note"
input = { body = "hello" }
ok = {}
"#,
    );
    write_file(
        root,
        "scripts/notes/add/body.rs",
        r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let id = cx.db.insert(&input.body)?;
    Ok(Output { id })
}
"#,
    );
    write_file(
        root,
        "scripts/notes/tight/spec.toml",
        r#"kind = "action"
route = "POST /tight"
actor = "public"
limit = "6/minute per address"

[input]
body = { type = "text", min = 1, max = 100 }

[output]
id = "int"

[effects]
write = ["notes"]

[query.insert]
sql = "INSERT INTO notes (body) VALUES (:body)"
args = { body = "text" }
returns = "id"

[[example]]
name = "adds tight note"
input = { body = "hello" }
ok = {}
"#,
    );
    write_file(
        root,
        "scripts/notes/tight/body.rs",
        r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let id = cx.db.insert(&input.body)?;
    Ok(Output { id })
}
"#,
    );

    let out = Command::new(kumi()).arg("build").current_dir(root).output().unwrap();
    assert!(out.status.success(), "build failed:\n{}\n{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));

    let port = free_port();
    let db = root.join("app.db");
    let stderr_log = root.join("stderr.log");
    let stderr_file = std::fs::File::create(&stderr_log).unwrap();
    let _child = ChildGuard(
        Command::new(root.join(".kumi/dev/rl_batch"))
            .env("KUMI_ADDR", format!("127.0.0.1:{port}"))
            .env("KUMI_DB", &db)
            .env("KUMI_BASELINE", root.join("schema.sql"))
            .env("KUMI_SECRET", "wave1-secret-0123456789abcdef0123456789")
            .env("KUMI_RATELIMIT_STORE", "db")
            .stdout(Stdio::null())
            .stderr(Stdio::from(stderr_file))
            .spawn()
            .unwrap(),
    );
    wait_ready(port);

    // 1. Concurrent burst across 8 threads (32 fast-writes) must batch cleanly without deadlocking.
    let started = Instant::now();
    let barrier = Arc::new(std::sync::Barrier::new(8));
    let mut handles = Vec::new();
    for t in 0..8 {
        let b = barrier.clone();
        handles.push(std::thread::spawn(move || {
            b.wait();
            let mut statuses = Vec::new();
            for i in 0..4 {
                let body = format!(r#"{{"body":"t{t}-i{i}"}}"#);
                let req = format!(
                    "POST /notes HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAccept: application/json\r\nContent-Type: application/json\r\nX-Forwarded-For: 198.51.100.10\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                statuses.push(status_code(&http_raw(port, &req)));
            }
            statuses
        }));
    }
    let all: Vec<u16> = handles.into_iter().flat_map(|h| h.join().unwrap()).collect();
    let elapsed = started.elapsed();
    let stderr_txt = std::fs::read_to_string(&stderr_log).unwrap_or_default();
    assert!(all.iter().all(|&s| s == 200), "expected all 200, got {all:?}\nstderr:\n{stderr_txt}");
    assert!(elapsed < Duration::from_secs(4), "fast-write + db rate-limit burst took {elapsed:?} (likely deadlocked)");
    assert!(!stderr_txt.contains("database is locked"), "stderr saw database is locked:\n{stderr_txt}");

    // 2. Concurrent burst against a 6/minute DB-backed limit must enforce 429 cleanly with zero deadlock.
    let started2 = Instant::now();
    let barrier2 = Arc::new(std::sync::Barrier::new(4));
    let mut handles2 = Vec::new();
    for t in 0..4 {
        let b = barrier2.clone();
        handles2.push(std::thread::spawn(move || {
            b.wait();
            let mut statuses = Vec::new();
            for i in 0..3 {
                let body = format!(r#"{{"body":"tight-{t}-{i}"}}"#);
                let req = format!(
                    "POST /tight HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAccept: application/json\r\nContent-Type: application/json\r\nX-Forwarded-For: 198.51.100.99\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                statuses.push(status_code(&http_raw(port, &req)));
            }
            statuses
        }));
    }
    let tight: Vec<u16> = handles2.into_iter().flat_map(|h| h.join().unwrap()).collect();
    let ok_count = tight.iter().filter(|&&s| s == 200).count();
    let rl_count = tight.iter().filter(|&&s| s == 429).count();
    assert_eq!(ok_count + rl_count, 12, "unexpected statuses: {tight:?}");
    assert!(ok_count <= 6 && rl_count >= 6, "expected <=6 ok and >=6 rate-limited, got {tight:?}");
    assert!(started2.elapsed() < Duration::from_secs(4), "tight burst took {:?}", started2.elapsed());
}

fn ws_handshake(port: u16, extra_headers: &str) -> (String, TcpStream) {
    let mut sock = TcpStream::connect(("127.0.0.1", port)).unwrap();
    sock.set_read_timeout(Some(Duration::from_secs(6))).unwrap();
    let req = format!(
        "GET /_kumi/ws HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n{extra_headers}\r\n"
    );
    sock.write_all(req.as_bytes()).unwrap();
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        sock.read_exact(&mut byte).unwrap();
        head.push(byte[0]);
    }
    (String::from_utf8_lossy(&head).into_owned(), sock)
}

fn send_ws_text(sock: &mut TcpStream, text: &str) {
    let b = text.as_bytes();
    let mask = [0x11u8, 0x22, 0x33, 0x44];
    let mut frame = Vec::with_capacity(b.len() + 10);
    frame.push(0x81);
    if b.len() < 126 {
        frame.push(0x80 | (b.len() as u8));
    } else {
        frame.push(0x80 | 126);
        frame.extend_from_slice(&(b.len() as u16).to_be_bytes());
    }
    frame.extend_from_slice(&mask);
    for (i, &c) in b.iter().enumerate() {
        frame.push(c ^ mask[i & 3]);
    }
    sock.write_all(&frame).unwrap();
    sock.flush().unwrap();
}

/// Read next server frame opcode + payload. Returns `None` on clean EOF.
fn read_ws_frame(sock: &mut TcpStream) -> Option<(u8, Vec<u8>)> {
    let mut h = [0u8; 2];
    match sock.read_exact(&mut h) {
        Ok(()) => {}
        Err(e) if matches!(e.kind(), std::io::ErrorKind::UnexpectedEof | std::io::ErrorKind::ConnectionReset) => return None,
        Err(e) => panic!("unexpected ws read error: {e}"),
    }
    let op = h[0] & 0x0F;
    let len7 = (h[1] & 0x7F) as usize;
    let len = if len7 < 126 {
        len7
    } else if len7 == 126 {
        let mut ext = [0u8; 2];
        sock.read_exact(&mut ext).unwrap();
        u16::from_be_bytes(ext) as usize
    } else {
        let mut ext = [0u8; 8];
        sock.read_exact(&mut ext).unwrap();
        u64::from_be_bytes(ext) as usize
    };
    let mut buf = vec![0u8; len];
    if len > 0 {
        sock.read_exact(&mut buf).unwrap();
    }
    Some((op, buf))
}

#[test]
fn ws_enforces_admission_limits_session_expiry_and_api_key_revocation() {
    let dir = TempDir::new("ws-safety");
    let root = dir.path();
    let secret = "ws-safety-secret-0123456789abcdef012345";

    write_file(
        root,
        "kumi.toml",
        r#"name = "ws_safe"
format = 1
schema = "schema.sql"

[api_keys]
query = "SELECT user_id, role, id FROM api_keys WHERE key_hash = :key_hash"
"#,
    );
    write_file(
        root,
        "schema.sql",
        r#"CREATE TABLE api_keys (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  user_id INTEGER NOT NULL,
  role TEXT NOT NULL,
  key_hash TEXT NOT NULL UNIQUE
);
CREATE TABLE notes (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  body TEXT NOT NULL
);
"#,
    );
    write_file(
        root,
        "scripts/notes/list/spec.toml",
        r#"kind = "page"
route = "GET /notes"
actor = "public"
live = true

[output]
count = "int"

[effects]
read = ["notes"]

[query.count]
sql = "SELECT COUNT(*) FROM notes"
returns = "scalar:int"
allow_scan = true

[[example]]
name = "counts notes"
input = {}
ok = { count = 0 }
"#,
    );
    write_file(root, "scripts/notes/list/view.html", "<main data-live><p>{{ count }}</p></main>\n");
    write_file(
        root,
        "scripts/notes/list/body.rs",
        r#"pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> {
    let count = cx.db.count()?;
    Ok(Output { count })
}
"#,
    );
    write_file(
        root,
        "scripts/notes/secret/spec.toml",
        r#"kind = "page"
route = "GET /secret"
actor = "user"
live = true

[output]
actor_id = "int"

[effects]
read = ["notes"]

[query.count]
sql = "SELECT COUNT(*) FROM notes"
returns = "scalar:int"
allow_scan = true

[[example]]
name = "returns actor id"
actor = { id = 1, role = "user" }
input = {}
ok = { actor_id = 1 }
"#,
    );
    write_file(root, "scripts/notes/secret/view.html", "<main data-live><p>{{ actor_id }}</p></main>\n");
    write_file(
        root,
        "scripts/notes/secret/body.rs",
        r#"pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> {
    let _ = cx.db.count()?;
    Ok(Output { actor_id: cx.actor.id })
}
"#,
    );
    write_file(
        root,
        "scripts/keys/seed/spec.toml",
        r#"kind = "action"
route = "POST /keys/seed"
actor = "public"

[input]
hash = { type = "text", min = 1, max = 128 }

[output]
ok = "bool"

[effects]
write = ["api_keys"]

[query.insert]
sql = "INSERT INTO api_keys (user_id, role, key_hash) VALUES (7, 'user', :hash)"
args = { hash = "text" }
returns = "id"

[[example]]
name = "seeds key"
input = { hash = "abc" }
ok = { ok = true }
"#,
    );
    write_file(
        root,
        "scripts/keys/seed/body.rs",
        r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = cx.db.insert(&input.hash)?;
    Ok(Output { ok: true })
}
"#,
    );
    write_file(
        root,
        "scripts/keys/revoke/spec.toml",
        r#"kind = "action"
route = "POST /keys/revoke"
actor = "public"

[output]
ok = "bool"

[effects]
write = ["api_keys"]

[query.clear]
sql = "DELETE FROM api_keys"
returns = "exec"
allow_scan = true

[[example]]
name = "revokes keys"
input = {}
ok = { ok = true }
"#,
    );
    write_file(
        root,
        "scripts/keys/revoke/body.rs",
        r#"pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> {
    let _ = cx.db.clear()?;
    Ok(Output { ok: true })
}
"#,
    );

    let out = Command::new(kumi()).arg("build").current_dir(root).output().unwrap();
    assert!(out.status.success(), "build failed:\n{}\n{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));

    let port = free_port();
    let db = root.join("app.db");
    let _child = ChildGuard(
        Command::new(root.join(".kumi/dev/ws_safe"))
            .env("KUMI_ADDR", format!("127.0.0.1:{port}"))
            .env("KUMI_DB", &db)
            .env("KUMI_BASELINE", root.join("schema.sql"))
            .env("KUMI_SECRET", secret)
            .env("KUMI_DEV", "1")
            .env("KUMI_MAX_LIVE", "2")
            .env("KUMI_MAX_LIVE_PER_CALLER", "1")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    wait_ready(port);

    // 1. Admission limits: per-caller (429) and global max_live (503), then release on drop.
    let (h1, s1) = ws_handshake(port, "X-Forwarded-For: 198.51.100.1\r\n");
    assert!(h1.starts_with("HTTP/1.1 101 "), "first WS should succeed: {h1}");

    let (h2, _s2) = ws_handshake(port, "X-Forwarded-For: 198.51.100.1\r\n");
    assert!(h2.starts_with("HTTP/1.1 429 "), "second WS from same caller must be 429: {h2}");

    let (h3, s3) = ws_handshake(port, "X-Forwarded-For: 198.51.100.2\r\n");
    assert!(h3.starts_with("HTTP/1.1 101 "), "second distinct caller should succeed: {h3}");

    let (h4, _s4) = ws_handshake(port, "X-Forwarded-For: 198.51.100.3\r\n");
    assert!(h4.starts_with("HTTP/1.1 503 "), "third WS must hit KUMI_MAX_LIVE=2 (503): {h4}");

    drop(s1);
    drop(s3);
    // Wait briefly for server reader threads to see EOF and release permits.
    let mut reopened = false;
    for _ in 0..40 {
        let (h5, _s5) = ws_handshake(port, "X-Forwarded-For: 198.51.100.3\r\n");
        if h5.starts_with("HTTP/1.1 101 ") {
            reopened = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(reopened, "closing WS connections must release KUMI_MAX_LIVE permits");
    std::thread::sleep(Duration::from_millis(100));

    // 2. Session cookie absolute expiry must close the WS promptly.
    let exp_ms = kumi_rt::run::now_ms() + 1200;
    let body = format!("42.user.{exp_ms}");
    let sig = kumi_rt::sha::hmac_sha256_hex(secret, &body);
    let cookie = format!("{body}.{sig}");
    let (hs_sess, mut ws_sess) = ws_handshake(port, &format!("Cookie: kumi_session={cookie}\r\n"));
    assert!(hs_sess.starts_with("HTTP/1.1 101 "), "session WS handshake failed: {hs_sess}");
    send_ws_text(&mut ws_sess, r#"{"op":"sub","id":"s1","path":"/secret"}"#);
    let (op, payload) = read_ws_frame(&mut ws_sess).expect("expected initial data frame");
    assert_eq!(op, 0x01);
    let msg = String::from_utf8(payload).unwrap();
    assert!(msg.contains(r#""actor_id":42"#), "expected actor 42 data: {msg}");

    let expiry_start = Instant::now();
    ws_sess.set_read_timeout(Some(Duration::from_secs(4))).unwrap();
    let closed = loop {
        match read_ws_frame(&mut ws_sess) {
            None => break true,
            Some((0x08, _)) => break true,
            Some((0x09, _)) => {}
            Some((other, _)) => panic!("unexpected frame opcode {other:#x} while awaiting session expiry"),
        }
    };
    assert!(closed && expiry_start.elapsed() < Duration::from_secs(4), "WS must close promptly on session expiry");

    // 3. API-key revocation must close an open WS on periodic revalidation (~3s).
    let raw_key = "kk_test_wave1_revocation_token_0123456789";
    let key_hash = kumi_rt::sha::sha256_hex(raw_key);
    let seed_body = format!(r#"{{"hash":"{key_hash}"}}"#);
    let seed_resp = http_raw(
        port,
        &format!(
            "POST /keys/seed HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAccept: application/json\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{seed_body}",
            seed_body.len()
        ),
    );
    assert_eq!(status_code(&seed_resp), 200, "seed key failed: {seed_resp}");

    let (hs_key, mut ws_key) = ws_handshake(port, &format!("Authorization: Bearer {raw_key}\r\n"));
    assert!(hs_key.starts_with("HTTP/1.1 101 "), "api key WS handshake failed: {hs_key}");
    send_ws_text(&mut ws_key, r#"{"op":"sub","id":"k1","path":"/secret"}"#);
    let (op, payload) = read_ws_frame(&mut ws_key).expect("expected initial api-key data frame");
    assert_eq!(op, 0x01);
    let msg = String::from_utf8(payload).unwrap();
    assert!(msg.contains(r#""actor_id":7"#), "expected actor 7 data: {msg}");

    // A socket that signs in after the upgrade counts against the same
    // actor limit. Repeating the current identity needs no second slot.
    let auth = format!(r#"{{"op":"auth","token":"{raw_key}"}}"#);
    send_ws_text(&mut ws_key, &auth);
    let (op, payload) = read_ws_frame(&mut ws_key).unwrap();
    assert_eq!(op, 0x01);
    assert!(String::from_utf8(payload).unwrap().contains(r#""authenticated":true"#));
    let (op, _) = read_ws_frame(&mut ws_key).expect("subscription refreshed after authentication");
    assert_eq!(op, 0x01);
    let (head, mut anonymous) = ws_handshake(port, "X-Forwarded-For: 198.51.100.4\r\n");
    assert!(head.starts_with("HTTP/1.1 101 "), "{head}");
    send_ws_text(&mut anonymous, &auth);
    let (op, _) = read_ws_frame(&mut anonymous).expect("the actor already has its one socket");
    assert_eq!(op, 0x08, "a change of identity must respect the per-caller limit");

    let revoke_resp = http_raw(
        port,
        &format!(
            "POST /keys/revoke HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAccept: application/json\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}"
        ),
    );
    assert_eq!(status_code(&revoke_resp), 200, "revoke key failed: {revoke_resp}");

    let revoke_start = Instant::now();
    ws_key.set_read_timeout(Some(Duration::from_secs(6))).unwrap();
    let closed = loop {
        match read_ws_frame(&mut ws_key) {
            None => break true,
            Some((0x08, _)) => break true,
            Some((0x09, _)) => {}
            Some((other, _)) => panic!("unexpected frame opcode {other:#x} while awaiting api-key revocation"),
        }
    };
    assert!(closed && revoke_start.elapsed() < Duration::from_secs(6), "WS must close promptly after API key revocation");
}
