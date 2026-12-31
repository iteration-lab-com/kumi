//! The second review before the first public release, one test per finding: server readiness,
//! isolation of SQLite requests, what a caller may keep open, what seals a page, and what the
//! apps for a person's own machine do with an address or a name a page gives them.
mod pgkit;
mod tmpkit;
use pgkit::{JSON, Server, build_plain, request, script, tmp, write};
use std::io::{ErrorKind, Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::time::{Duration, Instant};

fn app() -> (PathBuf, PathBuf) {
    let dir = tmp("actor-rounds");
    write(&dir, "kumi.toml", "name = \"rounds\"\n");
    write(&dir, "schema.sql", "CREATE TABLE counters (id INTEGER PRIMARY KEY, n INTEGER NOT NULL);");
    script(
        &dir,
        "web/change",
        r#"
kind = "action"
route = "POST /change"
actor = "user"
[input]
delta = { type = "int", min = -1, max = 10 }
[output]
n = "int"
[errors]
refused = 409
[effects]
write = ["counters"]
[query.bump]
sql = "UPDATE counters SET n = n + :delta WHERE id = :id RETURNING n"
args = { delta = "int", id = "int" }
returns = "scalar:int"
[[example]]
name = "raises"
actor = { id = 1 }
seed = "INSERT INTO counters VALUES (1, 0)"
input = { delta = 2 }
ok = { n = 2 }
[[example]]
name = "refuses"
actor = { id = 1 }
seed = "INSERT INTO counters VALUES (1, 0)"
input = { delta = -1 }
err = "refused"
"#,
        r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let n = cx.db.bump(input.delta, cx.actor.id)?;
    if input.delta < 0 { return Err(Error::Refused); }
    Ok(Output { n })
}
"#,
    );
    script(
        &dir,
        "web/value",
        r#"
kind = "page"
route = "GET /value"
actor = "user"
[input]
[output]
n = "int"
[effects]
read = ["counters"]
[query.value]
sql = "SELECT n FROM counters WHERE id = :id"
args = { id = "int" }
returns = "scalar:int"
[[example]]
name = "reads"
actor = { id = 1 }
seed = "INSERT INTO counters VALUES (1, 5)"
input = {}
ok = { n = 5 }
"#,
        "pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> { Ok(Output { n: cx.db.value(cx.actor.id)? }) }",
    );
    write(&dir, "scripts/web/value/view.html", "<p>{{ n }}</p>");
    let binary = build_plain(&dir);
    (dir, binary)
}

fn fixture() -> &'static (PathBuf, PathBuf) {
    static APP: std::sync::OnceLock<(PathBuf, PathBuf)> = std::sync::OnceLock::new();
    APP.get_or_init(app)
}

#[cfg(target_os = "linux")]
#[test]
fn the_listening_line_follows_shutdown_setup() {
    use std::io::{BufRead, BufReader};
    use std::process::{Command, Stdio};

    let (dir, binary) = fixture();
    let mut child = Command::new(binary)
        .env("KUMI_DEV", "1")
        .env("KUMI_ADDR", "127.0.0.1:0")
        .env("KUMI_DB", dir.join("ready.db"))
        .env_remove("KUMI_SEED")
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    // Read the first line directly. Waiting for a successful request first hides the race.
    let mut line = String::new();
    let read = BufReader::new(child.stdout.take().unwrap()).read_line(&mut line);
    let status = std::fs::read_to_string(format!("/proc/{}/status", child.id()));
    let _ = child.kill();
    child.wait().unwrap();
    read.unwrap();
    assert!(line.contains("listening on http://"), "{line}");
    // Linux reports caught signals as a bit mask, starting with signal 1 in bit 0.
    let status = status.unwrap();
    let caught = status.lines().find_map(|l| l.strip_prefix("SigCgt:")).unwrap();
    let mask = u64::from_str_radix(caught.trim(), 16).unwrap();
    const SIGTERM: u32 = 15;
    assert_ne!(mask & (1 << (SIGTERM - 1)), 0, "SIGTERM still has its default action at readiness");
}

#[test]
fn each_actor_reads_only_their_own_committed_changes() {
    let (dir, binary) = fixture();
    let db = dir.join("rounds.db");
    let s = Server::start(binary, db.to_str().unwrap(), "actor-rounds", &[("KUMI_CONCURRENCY", "2")]).unwrap();
    let c = rusqlite::Connection::open(db).unwrap();
    const ACTORS: usize = 8;
    for id in 1..=ACTORS {
        c.execute("INSERT INTO counters VALUES (?1, ?1 * 1000)", [id as i64]).unwrap();
    }
    let start = std::sync::Barrier::new(ACTORS);
    std::thread::scope(|scope| {
        for id in 1..=ACTORS {
            let (addr, start) = (&s.addr, &start);
            scope.spawn(move || {
                let actor = format!("{id}:user");
                let headers = [JSON, ("accept", "application/json"), ("x-kumi-actor", actor.as_str())];
                let mut n = id * 1000;
                start.wait();
                for turn in 0..24 {
                    let refused = (turn + id) % 3 == 0;
                    let delta = if refused { -1 } else { id as i64 };
                    let (status, head, body) = request(addr, "POST", "/change", &headers, &format!(r#"{{"delta":{delta}}}"#));
                    assert_eq!(status, if refused { 409 } else { 200 }, "{body}");
                    assert!(!head.to_ascii_lowercase().contains("\r\nset-cookie:"));
                    if !refused {
                        n += id;
                        assert_eq!(body, format!(r#"{{"n":{n}}}"#));
                    }
                    // A fresh connection may land on any reader, including one just used by another actor.
                    let (status, _, body) = request(addr, "GET", "/value", &headers, "");
                    assert_eq!(status, 200, "{body}");
                    assert_eq!(body, format!(r#"{{"n":{n}}}"#));
                }
            });
        }
    });
}

// ---- What a caller may keep open ------------------------------------------------------------

const KEY: &str = "key-one-1111";

/// Pages a caller can hold open, in an app that takes API keys and JSON Web Tokens.
fn held() -> &'static PathBuf {
    static APP: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    APP.get_or_init(|| {
        let dir = tmp("held-open");
        write(
            &dir,
            "kumi.toml",
            "name = \"held\"\n\n[api_keys]\nquery = \"SELECT user_id, role, name, scope FROM keys WHERE key_hash = :key_hash\"\n\n[jwt]\njwks_url_env = \"TEST_JWKS_URL\"\nissuer_env = \"TEST_ISSUER\"\noptional = true\n",
        );
        write(
            &dir,
            "schema.sql",
            "CREATE TABLE keys (id INTEGER PRIMARY KEY, user_id INTEGER NOT NULL, role TEXT NOT NULL, name TEXT NOT NULL, scope TEXT NOT NULL, key_hash TEXT NOT NULL UNIQUE);\nCREATE TABLE notes (id INTEGER PRIMARY KEY, body TEXT NOT NULL);\n",
        );
        script(
            &dir,
            "web/me",
            "kind = \"page\"\nroute = \"GET /me\"\nactor = \"user\"\nwatch = [\"notes\"]\n[input]\n[output]\nrole = \"text\"\nnotes = \"int\"\n[effects]\nread = [\"notes\"]\n[query.count]\nsql = \"SELECT COUNT(*) FROM notes\"\nallow_scan = true\nargs = {}\nreturns = \"scalar:int\"\n[[example]]\nname = \"says who\"\nactor = { id = 1 }\ninput = {}\nok = { role = \"user\", notes = 0 }\n",
            "pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> {\n    Ok(Output { role: cx.actor.role.clone(), notes: cx.db.count()? })\n}\n",
        );
        write(&dir, "scripts/web/me/view.html", "<p data-live>{{ role }} {{ notes }}</p>\n");
        // Says what the key may do, and never names who is calling.
        script(
            &dir,
            "web/scoped",
            "kind = \"page\"\nroute = \"GET /scoped\"\nactor = \"user\"\nwatch = [\"notes\"]\n[input]\n[output]\nscope = \"text\"\nnotes = \"int\"\n[effects]\nread = [\"notes\"]\n[query.count]\nsql = \"SELECT COUNT(*) FROM notes\"\nallow_scan = true\nargs = {}\nreturns = \"scalar:int\"\n[[example]]\nname = \"a session may do everything\"\nactor = { id = 1 }\ninput = {}\nok = { scope = \"everything\", notes = 0 }\n",
            "pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> {\n    let scope = match &cx.api_key {\n        Some(key) => key.scope.clone(),\n        None => \"everything\".to_string(),\n    };\n    Ok(Output { scope, notes: cx.db.count()? })\n}\n",
        );
        write(&dir, "scripts/web/scoped/view.html", "<p data-live>may {{ scope }} {{ notes }}</p>\n");
        script(
            &dir,
            "web/note",
            "kind = \"action\"\nroute = \"POST /notes\"\nactor = \"user\"\n[input]\n[output]\nid = \"int\"\n[effects]\nwrite = [\"notes\"]\n[query.add]\nsql = \"INSERT INTO notes (body) VALUES ('x') RETURNING id\"\nargs = {}\nreturns = \"scalar:int\"\n[[example]]\nname = \"adds\"\nactor = { id = 1 }\ninput = {}\nok = { id = 1 }\n",
            "pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> {\n    Ok(Output { id: cx.db.add()? })\n}\n",
        );
        script(
            &dir,
            "web/big",
            "kind = \"page\"\nroute = \"GET /big\"\nactor = \"public\"\n[input]\n[output]\nn = \"int\"\ntext = \"text\"\n[effects]\n[[example]]\nname = \"is long\"\nanonymous = true\ninput = {}\nok = { n = 400000 }\n",
            "pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> {\n    let _ = cx;\n    Ok(Output { n: 400_000, text: \"x\".repeat(400_000) })\n}\n",
        );
        write(&dir, "scripts/web/big/view.html", "<p>{{ text }}</p>\n");
        build_plain(&dir)
    })
}

fn start_held(name: &str, env: &[(&str, &str)]) -> (Server, PathBuf) {
    let db = tmp(&format!("held-{name}.db"));
    let s = Server::start(held(), db.to_str().unwrap(), &format!("held-{name}"), env).unwrap();
    let c = rusqlite::Connection::open(&db).unwrap();
    c.execute("INSERT INTO keys VALUES (7, 1, 'admin', 'mac', 'write', ?1)", [kumi_rt::sha::sha256_hex(KEY)]).unwrap();
    (s, db)
}

fn sql(db: &std::path::Path, statement: &str) {
    rusqlite::Connection::open(db).unwrap().execute(statement, []).unwrap();
}

/// A page as a live stream, opened with `header` (a line with its line end). Returns once it is open.
fn stream_as(addr: &str, path: &str, header: &str) -> TcpStream {
    let mut c = TcpStream::connect(addr).unwrap();
    c.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    c.write_all(format!("GET {path} HTTP/1.1\r\nhost: {addr}\r\naccept: text/event-stream\r\n{header}\r\n").as_bytes()).unwrap();
    let mut got = Vec::new();
    while !got.ends_with(b": open\n\n") {
        let mut b = [0u8];
        assert_eq!(c.read(&mut b).unwrap_or(0), 1, "the stream did not open: {}", String::from_utf8_lossy(&got));
        got.push(b[0]);
    }
    c
}

/// `/me` as a live stream, opened with a bearer token.
fn stream(addr: &str, token: &str) -> TcpStream {
    stream_as(addr, "/me", &format!("authorization: Bearer {token}\r\n"))
}

/// What `c` is sent until it has `what`, or until nothing more comes for ten seconds.
fn told(c: &mut TcpStream, what: &str) -> String {
    c.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let (mut got, mut buf) = (Vec::new(), [0u8; 4096]);
    while !String::from_utf8_lossy(&got).contains(what) {
        match c.read(&mut buf) {
            Ok(n) if n > 0 => got.extend_from_slice(&buf[..n]),
            _ => break,
        }
    }
    String::from_utf8_lossy(&got).into_owned()
}

/// Whether the server ends `c` within `within`, whatever it sends before that.
fn ends(c: &mut TcpStream, within: Duration) -> bool {
    let until = Instant::now() + within;
    let mut buf = [0u8; 4096];
    while let Some(left) = until.checked_duration_since(Instant::now()).filter(|d| !d.is_zero()) {
        c.set_read_timeout(Some(left)).unwrap();
        match c.read(&mut buf) {
            Ok(0) => return true,
            Ok(_) => {}
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => return false,
            Err(_) => return true,
        }
    }
    false
}

/// A WebSocket at `/_kumi/ws`, opened with `header` (empty, or a line with its line end).
fn socket(addr: &str, header: &str) -> TcpStream {
    let mut c = TcpStream::connect(addr).unwrap();
    c.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    c.write_all(
        format!("GET /_kumi/ws HTTP/1.1\r\nhost: {addr}\r\nupgrade: websocket\r\nconnection: Upgrade\r\nsec-websocket-key: dGhlIHNhbXBsZSBub25jZQ==\r\nsec-websocket-version: 13\r\n{header}\r\n")
            .as_bytes(),
    )
    .unwrap();
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        let mut b = [0u8];
        c.read_exact(&mut b).unwrap();
        head.push(b[0]);
    }
    assert!(head.starts_with(b"HTTP/1.1 101 "), "{}", String::from_utf8_lossy(&head));
    c
}

fn send(c: &mut TcpStream, text: &str) {
    assert!(text.len() < 126);
    let mut f = vec![0x81, 0x80 | text.len() as u8, 0, 0, 0, 0];
    f.extend_from_slice(text.as_bytes());
    c.write_all(&f).unwrap();
}

/// The next message of a WebSocket.
fn message(c: &mut TcpStream) -> Vec<u8> {
    let mut h = [0u8; 2];
    c.read_exact(&mut h).unwrap();
    let len = match h[1] {
        126 => {
            let mut n = [0u8; 2];
            c.read_exact(&mut n).unwrap();
            u16::from_be_bytes(n) as usize
        }
        127 => {
            let mut n = [0u8; 8];
            c.read_exact(&mut n).unwrap();
            u64::from_be_bytes(n) as usize
        }
        n => n as usize,
    };
    let mut p = vec![0u8; len];
    c.read_exact(&mut p).unwrap();
    p
}

/// A key's row says what the key may do. A page held open with it is held as what the row
/// said, so a change of the row ends it, as taking the key back does.
#[test]
fn a_live_page_ends_when_its_keys_role_scope_or_user_changes() {
    let (s, db) = start_held("key-row", &[]);
    let header = format!("authorization: Bearer {KEY}\r\n");
    let soon = Duration::from_secs(10);
    let (mut kept, mut ws) = (stream(&s.addr, KEY), socket(&s.addr, &header));
    assert!(!ends(&mut kept, Duration::from_secs(4)), "a stream whose key did not change ended");
    for change in ["role = 'user'", "scope = 'read'", "user_id = 2"] {
        sql(&db, &format!("UPDATE keys SET {change} WHERE id = 7"));
        assert!(ends(&mut kept, soon), "a live stream went on as what its key was before {change}");
        assert!(ends(&mut ws, soon), "a WebSocket went on as what its key was before {change}");
        // Opened again, it is what the key is now.
        (kept, ws) = (stream(&s.addr, KEY), socket(&s.addr, &header));
    }
    // A socket that names its key in a message is held to it too.
    let mut late = socket(&s.addr, "");
    send(&mut late, &format!(r#"{{"op":"auth","token":"{KEY}"}}"#));
    assert!(String::from_utf8_lossy(&message(&mut late)).contains("auth_ok"));
    sql(&db, "UPDATE keys SET role = 'guest' WHERE id = 7");
    assert!(ends(&mut late, soon), "a WebSocket that signed in with a key kept the key's old role");
}

/// A page that shows more to a session than to a key asks `cx.api_key`. In a live stream
/// there never was one, so what a key with a narrow scope was pushed was what a session sees.
/// And two callers of one user and role share no render when what they may do differs.
#[test]
fn a_live_page_is_pushed_what_its_keys_scope_shows() {
    let (s, db) = start_held("scope", &[]);
    let c = rusqlite::Connection::open(&db).unwrap();
    c.execute("INSERT INTO keys VALUES (8, 1, 'admin', 'mac', 'read', ?1)", [kumi_rt::sha::sha256_hex("key-two-2222")]).unwrap();
    let mut open =
        [("write", KEY), ("read", "key-two-2222")].map(|(scope, key)| (scope, stream_as(&s.addr, "/scoped", &format!("authorization: Bearer {key}\r\n"))));
    let mut person = stream_as(&s.addr, "/scoped", "x-kumi-actor: 1:admin\r\n");
    let (status, _, body) = request(&s.addr, "POST", "/notes", &[JSON, ("x-kumi-actor", "2:user")], "{}");
    assert_eq!(status, 200, "{body}");
    for (scope, c) in &mut open {
        let got = told(c, "may ");
        assert!(got.contains(&format!("may {scope} 1")), "a key whose scope is {scope} was pushed: {got}");
    }
    let got = told(&mut person, "may ");
    assert!(got.contains("may everything 1"), "{got}");
}

fn b64url(bytes: &[u8]) -> String {
    kumi_rt::files::base64_encode(bytes).replace('+', "-").replace('/', "_").trim_end_matches('=').to_string()
}

fn openssl(args: &[&str]) -> Vec<u8> {
    let out = pgkit::tool("openssl").args(args).output().expect("openssl");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    out.stdout
}

/// A token stops being one at its `exp`, and so does what was opened with it.
#[test]
fn a_live_page_ends_when_its_token_expires() {
    let dir = tmp("held-token");
    std::fs::create_dir_all(&dir).unwrap();
    let (key, input) = (dir.join("rsa.pem"), dir.join("in"));
    let (key, input) = (key.to_str().unwrap(), input.to_str().unwrap());
    openssl(&["genpkey", "-algorithm", "RSA", "-pkeyopt", "rsa_keygen_bits:2048", "-out", key]);
    let modulus = String::from_utf8(openssl(&["rsa", "-in", key, "-modulus", "-noout"])).unwrap();
    let hex = modulus.trim().strip_prefix("Modulus=").unwrap();
    let n: Vec<u8> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
    let jwks = format!(r#"{{"keys":[{{"kty":"RSA","use":"sig","alg":"RS256","kid":"k","n":"{}","e":"AQAB"}}]}}"#, b64url(&n));
    let issuer = "https://auth.example.com";
    let now = || std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    let token = |exp: u64| {
        let claims = format!(r#"{{"sub":"u1","iss":"{issuer}","exp":{exp}}}"#);
        let signed = format!("{}.{}", b64url(br#"{"alg":"RS256","typ":"JWT","kid":"k"}"#), b64url(claims.as_bytes()));
        std::fs::write(input, &signed).unwrap();
        format!("{signed}.{}", b64url(&openssl(&["dgst", "-sha256", "-sign", key, input])))
    };
    // The keys of the issuer, on a port the system picks. The thread ends with the test binary.
    let keys = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/jwks.json", keys.local_addr().unwrap());
    std::thread::spawn(move || {
        for mut c in keys.incoming().flatten() {
            let _ = c.read(&mut [0u8; 2048]);
            let _ = c.write_all(
                format!("HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{jwks}", jwks.len()).as_bytes(),
            );
        }
    });
    let (s, _db) = start_held("token", &[("TEST_JWKS_URL", &url), ("TEST_ISSUER", issuer)]);
    // Fetches the issuer's keys, so that the short token below is not spent waiting for them.
    let mut long = stream(&s.addr, &token(now() + 600));
    let mut short = stream(&s.addr, &token(now() + 4));
    assert!(ends(&mut short, Duration::from_secs(12)), "a live stream went on after the token it was opened with had expired");
    assert!(!ends(&mut long, Duration::from_millis(500)), "a live stream ended before its token did");
}

/// What a subscription was last sent is remembered to send only what changed. Remembering
/// the page itself let one visitor who is nobody hold 64 copies of the largest page there is
/// on every socket, outside every limit on memory.
#[cfg(target_os = "linux")]
#[test]
fn a_socket_full_of_subscriptions_holds_no_copy_of_what_it_was_sent() {
    let (s, _db) = start_held("subs", &[]);
    let resident = || {
        let status = std::fs::read_to_string(format!("/proc/{}/status", s.child.id())).unwrap();
        let line = status.lines().find_map(|l| l.strip_prefix("VmRSS:")).unwrap();
        line.trim().trim_end_matches(" kB").trim().parse::<usize>().unwrap() / 1024
    };
    let fill = |subs: usize| {
        let mut c = socket(&s.addr, "");
        for i in 0..subs {
            send(&mut c, &format!(r#"{{"op":"sub","id":"{i}","path":"/big"}}"#));
            assert!(message(&mut c).len() > 400_000);
        }
        c
    };
    let _first = fill(1);
    let before = resident();
    let _full: Vec<TcpStream> = (0..4).map(|_| fill(64)).collect();
    let grew = resident().saturating_sub(before);
    // 4 sockets, 64 subscriptions, 400 kB: 98 MB when each kept its page.
    assert!(grew < 40, "four sockets with 64 subscriptions each hold {grew} MB");
    eprintln!("four sockets with 64 subscriptions to a page of 400 kB: {grew} MB");
}

// ---- What seals a page ----------------------------------------------------------------------

/// An action that fails shows its `form` page again in its own answer, which carries the
/// action's headers and not the page's: a sandboxed page would be shown without its seal.
#[test]
fn a_sandboxed_page_is_no_actions_form() {
    let dir = tmp("sealed-form");
    write(&dir, "kumi.toml", "name = \"sealed\"\n");
    write(&dir, "schema.sql", "CREATE TABLE docs (id INTEGER PRIMARY KEY, html TEXT NOT NULL);\n");
    script(
        &dir,
        "docs/raw",
        "kind = \"page\"\nroute = \"GET /docs/raw\"\nactor = \"public\"\nsandbox = true\n[input]\nhtml = { type = \"text?\", max = 80 }\n[output]\nhtml = \"text\"\n[effects]\n[[example]]\nname = \"shows\"\nanonymous = true\ninput = {}\nok = { html = \"\" }\n",
        "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    let _ = cx;\n    Ok(Output { html: input.html.unwrap_or_default() })\n}\n",
    );
    write(&dir, "scripts/docs/raw/view.html", "<iframe srcdoc=\"{{ html }}\"></iframe>\n");
    let action = |form: &str| {
        script(
            &dir,
            "docs/save",
            &format!(
                "kind = \"action\"\nroute = \"POST /docs\"\nactor = \"public\"\n{form}[input]\nhtml = {{ type = \"text\", max = 80 }}\n[output]\nok = \"bool\"\n[errors]\nrefused = 409\n[effects]\n[[example]]\nname = \"refuses\"\nanonymous = true\ninput = {{ html = \"x\" }}\nerr = \"refused\"\n"
            ),
            "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    let _ = (cx, input);\n    Err(Error::Refused)\n}\n",
        );
    };
    action("form = \"docs/raw\"\n");
    let (ok, out) = pgkit::kumi(&dir, &["check"]);
    assert!(!ok && out.contains("error[E047]") && out.contains("docs/raw") && out.contains("fix:"), "{out}");
    action("");
    let (ok, out) = pgkit::kumi(&dir, &["check"]);
    assert!(ok, "{out}");
}

/// `/_kumi/ui.js` puts the pages it fetches into the page that is open. A sandboxed one is
/// sealed by the headers of its own answer: inside another page it would run as the app.
#[test]
fn a_sandboxed_page_is_never_put_into_another_page() {
    const SCRIPT: &str = r#"
const assert = require('assert');
const listeners = {};
const el = (tag, attrs) => ({
  nodeType: 1, tagName: tag, nodeName: tag, attrs: { ...attrs }, childNodes: [], id: '', html: 'own',
  get attributes() { return Object.entries(this.attrs).map(([name, value]) => ({ name, value })); },
  getAttribute(k) { return k in this.attrs ? this.attrs[k] : null; },
  hasAttribute(k) { return k in this.attrs; },
  setAttribute(k, v) { this.attrs[k] = v; },
  removeAttribute(k) { delete this.attrs[k]; },
  closest(s) { return s === '[data-nav]' || s === 'a[href]' && tag === 'A' || s === '[data-action]' && 'data-action' in this.attrs ? this : null; },
  querySelectorAll() { return []; },
  set innerHTML(v) { this.html = v; },
  get innerHTML() { return this.html; },
});
const link = el('A', { href: '/docs/raw' });
const button = el('BUTTON', { 'data-action': 'GET /docs/raw', 'data-swap': 'inner' });
const body = el('BODY', {});
globalThis.location = { href: 'http://localhost/', origin: 'http://localhost', pathname: '/', search: '', hash: '' };
globalThis.history = { pushState() {}, replaceState() {} };
globalThis.window = globalThis;
globalThis.addEventListener = (k, f) => { listeners['win:' + k] = f; };
globalThis.scrollTo = () => {};
globalThis.document = {
  readyState: 'complete', body, title: '',
  querySelector: () => null, querySelectorAll: () => [], getElementById: () => null,
  addEventListener: (k, f) => { (listeners[k] ||= []).push(f); }, dispatchEvent() {},
};
globalThis.DOMParser = class {
  parseFromString(text) {
    const src = el('BODY', { 'data-from': text });
    src.html = text;
    return { body: src, title: '', querySelector: () => null, querySelectorAll: () => [], getElementById: () => null };
  }
};
let policy = null;
globalThis.fetch = async url => ({
  ok: true, url: 'http://localhost' + url, text: async () => 'fetched',
  headers: { get: k => k === 'content-type' ? 'text/html; charset=utf-8' : k === 'content-security-policy' ? policy : null },
});
const errors = [];
console.error = m => errors.push(String(m));
eval(process.env.UI_JS);
const settle = () => new Promise(r => setTimeout(r, 5));
const click = async target => {
  for (const f of listeners.click) f({ target, button: 0, preventDefault() {} });
  await settle();
};
(async () => {
  for (const sealed of ['sandbox', "default-src 'none'; sandbox allow-scripts", "default-src 'self', sandbox"]) {
    policy = sealed;
    location.href = 'http://localhost/';
    await click(link);
    assert.strictEqual(body.getAttribute('data-from'), null, 'a link put a page with "' + sealed + '" into this one');
    assert.strictEqual(location.href, '/docs/raw', 'the browser was not sent to the page itself');
    await click(button);
    assert.strictEqual(button.html, 'own', 'a data-action put a page with "' + sealed + '" into this one');
    assert.ok(errors.pop().includes('/docs/raw'));
  }
  // Any other page goes in, whatever a source in its policy is called.
  policy = "default-src 'self'; frame-src https://sandbox.example.com";
  await click(button);
  assert.strictEqual(button.html, 'fetched');
  location.href = 'http://localhost/';
  await click(link);
  assert.strictEqual(body.getAttribute('data-from'), 'fetched');
  console.log('ok');
})().catch(e => { process.stdout.write(String(e)); process.exit(1); });
"#;
    let out = match std::process::Command::new("node").arg("-e").arg(SCRIPT).env("UI_JS", kumi_rt::ui::UI_JS).output() {
        Ok(out) => out,
        Err(e) => {
            println!("skipped: node not found ({e})");
            return;
        }
    };
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "ok", "{}", String::from_utf8_lossy(&out.stderr));
}

// ---- The apps for a person's own machine ----------------------------------------------------

/// An app with a sandboxed page, and its native project for `target` (`desktop windows`).
/// Each call makes its own folders: two tests that ask for the same project run at once.
fn native(target: [&str; 2], config: &str) -> PathBuf {
    static MADE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let tag = format!("native-{}-{}", target[1], MADE.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
    let dir = tmp(&tag);
    write(&dir, "kumi.toml", &format!("name = \"team_room\"\n\n{config}"));
    write(&dir, "schema.sql", "CREATE TABLE docs (id INTEGER PRIMARY KEY, html TEXT NOT NULL);\n");
    let body = "pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> {\n    let _ = cx;\n    Ok(Output {})\n}\n";
    // Each page: its id, route and what else its spec says.
    for (id, route, more) in [
        ("home/index", "GET /", ""),
        ("docs/raw", "GET /docs/:id/raw", "sandbox = true\n"),
        ("docs/own", "GET /own", "[headers]\n\"Content-Security-Policy\" = \"default-src 'none'; sandbox\"\n"),
    ] {
        let input = if route.contains(":id") { ("id = \"int\"\n", "id = 1") } else { ("", "") };
        script(
            &dir,
            id,
            &format!(
                "kind = \"page\"\nroute = \"{route}\"\nactor = \"public\"\n{more}[input]\n{}[output]\n[effects]\n[[example]]\nname = \"shows\"\nanonymous = true\ninput = {{ {} }}\nok = {{}}\n",
                input.0, input.1
            ),
            body,
        );
        write(&dir, &format!("scripts/{id}/view.html"), "<p>x</p>\n");
    }
    let out = tmp(&format!("{tag}-out"));
    let (ok, said) = pgkit::kumi(&dir, &[target[0], target[1], "--out", out.to_str().unwrap()]);
    assert!(ok, "{said}");
    out
}

const DESKTOP: &str = "[desktop]\nmode = \"remote\"\nurl = \"https://team.example.com\"\nid = \"com.example.team-room\"\nname = \"Team Room\"\ndomains = [\"login.example.net\"]\n";
const MOBILE: &str = "[mobile]\nurl = \"https://team.example.com\"\nid = \"com.example.teamroom\"\nname = \"Team Room\"\noffline = true\n";

fn text(dir: &std::path::Path, file: &str) -> String {
    std::fs::read_to_string(dir.join(file)).unwrap_or_else(|e| panic!("{file}: {e}"))
}

/// A link and a file name are a page's own words. `&` in an address used to end the command
/// that opened it and begin another, and a typographic quote closed the string in PowerShell
/// that the name was written into.
#[test]
fn nothing_a_page_says_is_part_of_a_command_on_windows() {
    let shell = text(&native(["desktop", "windows"], DESKTOP), "src/generated/shell.rs");
    assert!(!shell.contains("Command::new(\"cmd\")"), "an address goes through a command line");
    assert!(shell.contains("ShellExecuteW(") && shell.contains("windows_api::open(url);"));
    // The one script that is put together holds a choice of two constants and nothing else.
    for (at, _) in shell.match_indices("format!(\"Add-Type") {
        let line = shell[at..].lines().next().unwrap().replace("{{", "").replace("}}", "");
        assert_eq!(line.matches('{').count(), line.matches("{multi}").count(), "{line}");
    }
    assert!(shell.contains("$d.FileName=$env:KUMI_SAVE_NAME;") && shell.contains(".env(\"KUMI_SAVE_NAME\", name)"));
    // The secrets of the app's data were made from the clock and the process id.
    assert!(shell.contains("ProcessPrng(") && !shell.contains("SystemTime"), "secrets are made of something that can be guessed");
}

/// The function `name` of a generated file, from `fn` to the brace that closes it.
fn function<'a>(source: &'a str, name: &str) -> &'a str {
    let at = source.find(&format!("fn {name}(")).unwrap_or_else(|| panic!("no function {name}"));
    let end = source[at..].find("\n}\n").unwrap() + 3;
    &source[at..at + end]
}

/// The bridge, its key and the values the app stored are for the app's own page. The script
/// that makes it is run on every page the window shows, and by WebView2 in every frame.
#[test]
fn the_bridge_is_for_the_apps_own_page_and_no_other() {
    const PAGES: &str = r#"
const assert = require('assert');
const vm = require('vm');
const script = require('fs').readFileSync(process.argv[1], 'utf8');
const bridge = (origin, address, framed) => {
  const w = { location: { origin: address }, origin, URL, document: { documentElement: null, addEventListener() {} }, addEventListener() {}, navigator: {} };
  w.window = w;
  w.top = framed ? {} : w;
  vm.runInNewContext(script, w);
  return w.kumiNative ? w.kumiNative.platform : 'none';
};
const app = 'https://team.example.com';
assert.strictEqual(bridge(app, app, false), 'windows', 'the app itself lost its bridge');
assert.strictEqual(bridge(app, app, true), 'none', 'a frame got the bridge');
assert.strictEqual(bridge('null', app, false), 'none', 'a sandboxed page got the bridge');
assert.strictEqual(bridge('https://login.example.net', 'https://login.example.net', false), 'none', 'a host of [desktop] domains got the bridge');
console.log('ok');
"#;
    let project = native(["desktop", "windows"], DESKTOP);
    let shell = text(&project, "src/generated/shell.rs");
    // The page a message comes from is looked at again when it arrives, and before an answer.
    assert!(shell.contains("if !at.is_empty() && !on_origin(&req.uri().to_string(), &at) {"));
    assert!(shell.contains("if !_keep_webview.url().is_ok_and(|now| on_origin(&now, &origin)) {"));

    // The shell's own functions, in a program that a machine without WebView2 can run.
    let mut program = format!("#[path = {:?}]\nmod config;\nuse config::Mode;\nuse std::path::{{Path, PathBuf}};\n", project.join("src/generated/config.rs"));
    for name in ["json_escape", "kv_load_json", "shortcuts_js", "bridge_init_script", "file_name", "free_path"] {
        program.push_str(function(&shell, name));
    }
    program.push_str(
        r#"fn main() {
    let dir = PathBuf::from(std::env::args().nth(1).unwrap());
    std::fs::write(dir.join("page.js"), bridge_init_script(&dir, "the-key", "https://team.example.com")).unwrap();
    for (given, name) in [("report.pdf", "report.pdf"), ("../../.bashrc", ".bashrc"), ("..", "download"), ("C:\\Users\\a\\b.txt", "b.txt"), ("x.txt:evil", "x.txt_evil"), ("a\nb", "a_b"), ("", "download")] {
        assert_eq!(file_name(given), name, "{given:?}");
    }
    // A download never writes over what is there.
    std::fs::write(dir.join("tool.exe"), "mine").unwrap();
    assert_eq!(free_path(&dir, "tool.exe"), dir.join("tool (1).exe"));
    std::fs::write(dir.join("tool (1).exe"), "mine").unwrap();
    assert_eq!(free_path(&dir, "tool.exe"), dir.join("tool (2).exe"));
    assert_eq!(free_path(&dir, "new.exe"), dir.join("new.exe"));
}
"#,
    );
    write(&project, "probe/main.rs", &program);
    let probe = project.join("probe");
    let rustc = std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
    let built = pgkit::tool(rustc.to_str().unwrap())
        .args(["--edition", "2024", "-Adead_code", "-o"])
        .arg(probe.join("probe"))
        .arg(probe.join("main.rs"))
        .output()
        .unwrap();
    assert!(built.status.success(), "{}", String::from_utf8_lossy(&built.stderr));
    let ran = std::process::Command::new(probe.join("probe")).arg(&probe).output().unwrap();
    assert!(ran.status.success(), "{}", String::from_utf8_lossy(&ran.stderr));
    match std::process::Command::new("node").arg("-e").arg(PAGES).arg(probe.join("page.js")).output() {
        Ok(out) => assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "ok", "{}", String::from_utf8_lossy(&out.stderr)),
        Err(e) => println!("skipped: node not found ({e})"),
    }

    // The Mac's shell asks the system where a message comes from.
    let project = native(["desktop", "macos"], DESKTOP);
    let sources: String = walk(&project).iter().filter(|p| p.extension().is_some_and(|e| e == "swift")).map(|p| std::fs::read_to_string(p).unwrap()).collect();
    assert!(sources.contains("guard isApp(message.frameInfo, DesktopShell.shared.baseURL),"));
    assert!(sources.contains("guard let now = webView?.url, DesktopShell.shared.isApp(now) else { return }"));
    assert!(!sources.contains("decisionHandler(.cancel)\n            NSWorkspace.shared.open(url)"), "a link opens a program of any scheme");
}

fn walk(dir: &std::path::Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        if e.path().is_dir() { found.extend(walk(&e.path())) } else { found.push(e.path()) }
    }
    found
}

/// What seals a page is in the headers of its answer. The phone apps keep a copy of a page to
/// show without a network, and a copy has no headers: it came back as a page of the app.
#[test]
fn a_phone_keeps_no_copy_of_a_sandboxed_page_and_gives_it_no_bridge() {
    let android = native(["mobile", "android"], MOBILE);
    let find = |dir: &std::path::Path, name: &str| std::fs::read_to_string(walk(dir).into_iter().find(|p| p.ends_with(name)).unwrap()).unwrap();
    let routes = find(&android, "generated/Routes.kt");
    let sealed = &routes[routes.find("fun isSealed(url: String)").expect("Android does not know its sealed pages")..];
    assert!(sealed.contains("parts.size == 3 && parts[0] == \"docs\" && parts[2] == \"raw\" -> true"), "{sealed}");
    assert!(sealed.contains("parts.size == 1 && parts[0] == \"own\" -> true") && sealed.contains("parts.size == 0 -> false"), "{sealed}");
    let shell = find(&android, "generated/Shell.kt");
    assert!(function_kt(&shell, "injectHooks").contains("if (Page.isSealed(shown)) return"));
    assert!(shell.contains("if (Page.isSealed(shown)) {") && shell.contains("!modal && !Page.isSealed(url)) OfflineCache.load("));

    let ios = native(["mobile", "ios"], MOBILE);
    let routes = find(&ios, "Generated/Routes.swift");
    let sealed = &routes[routes.find("static func isSealed(").expect("iOS does not know its sealed pages")..];
    assert!(sealed.contains("parts.count == 3, parts[0] == \"docs\", parts[2] == \"raw\" { return true }"), "{sealed}");
    let shell = find(&ios, "Generated/Shell.swift");
    assert!(shell.contains("&& !sealed,\n") && shell.contains("!Page.isSealed(loaded)") && shell.contains("!Page.isSealed(parent.screen.url), let cached"));
    let bridge = find(&ios, "Generated/Bridge.swift");
    assert!(bridge.contains("guard isApp(message.frameInfo, URL(string: AppConfig.baseURL)) else { return }"));
}

fn function_kt<'a>(source: &'a str, name: &str) -> &'a str {
    let at = source.find(&format!("fun {name}(")).unwrap();
    &source[at..at + source[at..].find("\n    }\n").unwrap()]
}
