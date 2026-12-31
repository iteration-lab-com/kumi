//! The review before the first public release: one test per finding, each the request that
//! got through before its fix, and the promises of `docs/security.md` that had been read in
//! the code and never tried over a socket. One small app, attacked while it runs.
//!
//!   cargo test -p kumi --test security_prelaunch
use crate::pgkit;
use kumi_rt::http::sign_session;
use kumi_rt::run::Actor;
use pgkit::{Server, build_plain, eventually, kumi_bin, tmp, write};
use std::io::{ErrorKind, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::time::{Duration, Instant};

const SECRET: &str = "a secret for the tests before launch";
const DAY_MS: i64 = 86_400_000;

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64
}

/// What every script here is written with: its folder, spec, body and view.
const SCRIPTS: &[(&str, &str, &str, &str)] = &[
    (
        "site/login",
        "kind = \"action\"\nroute = \"POST /login\"\nactor = \"public\"\n[input]\nid = { type = \"int\", min = 1 }\nrole = { type = \"text\", max = 20 }\n[output]\nid = \"int\"\n[effects]\nsession = true\n[[example]]\nname = \"signs in\"\nanonymous = true\ninput = { id = 1, role = \"user\" }\nok = { id = 1 }\n",
        "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    cx.session.sign_in(input.id, &input.role);\n    Ok(Output { id: input.id })\n}\n",
        "",
    ),
    (
        "site/logout",
        "kind = \"action\"\nroute = \"POST /logout\"\nactor = \"user\"\n[input]\n[output]\ndone = \"bool\"\n[effects]\nsession = true\n[[example]]\nname = \"signs out\"\ninput = {}\nok = { done = true }\n",
        "pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> {\n    cx.session.sign_out();\n    Ok(Output { done: true })\n}\n",
        "",
    ),
    (
        "site/end",
        "kind = \"action\"\nroute = \"POST /end\"\nactor = \"role:admin\"\n[input]\nid = { type = \"int\", min = 1 }\n[output]\nid = \"int\"\n[effects]\nsession = true\n[[example]]\nname = \"ends a user's sessions\"\nactor = { id = 9, role = \"admin\" }\ninput = { id = 1 }\nok = { id = 1 }\n",
        "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    cx.session.end_all(input.id);\n    Ok(Output { id: input.id })\n}\n",
        "",
    ),
    // The caller's own rows, live.
    (
        "notes/mine",
        "kind = \"page\"\nroute = \"GET /mine\"\nactor = \"user\"\nwatch = [\"notes.owner_id = actor.id\"]\n[input]\n[output]\nwho = \"int\"\nrole = \"text\"\nnotes = \"rows:mine\"\n[effects]\nread = [\"notes\"]\n[query.mine]\nsql = \"SELECT id, body FROM notes WHERE owner_id = :owner ORDER BY id DESC LIMIT 5\"\nargs = { owner = \"int\" }\nreturns = \"many\"\n[[example]]\nname = \"lists\"\nactor = { id = 7 }\nseed = \"INSERT INTO notes (id, owner_id, body) VALUES (1, 7, 'x'), (2, 8, 'y')\"\ninput = {}\nok = { who = 7 }\n",
        "pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> {\n    let notes = cx.db.mine(cx.actor.id)?;\n    Ok(Output { who: cx.actor.id, role: cx.actor.role.clone(), notes })\n}\n",
        "<ul data-live data-who=\"{{ who }}\">{% for n in notes %}<li id=n{{ n.id }} title=\"{{ n.body }}\" class='{{ n.body }}'>{{ n.body }}</li>{% end %}</ul>\n",
    ),
    (
        "notes/add",
        "kind = \"action\"\nroute = \"POST /notes\"\nactor = \"user\"\n[headers]\n\"Cache-Control\" = \"public, max-age=600\"\n[input]\nbody = { type = \"text\", min = 1, max = 200 }\n[output]\nid = \"int\"\n[errors]\nfull = { status = 409, message = \"No room.\" }\n[effects]\nwrite = [\"notes\"]\n[query.insert]\nsql = \"INSERT INTO notes (owner_id, body) VALUES (:owner, :body)\"\nargs = { owner = \"int\", body = \"text\" }\nreturns = \"id\"\n[[example]]\nname = \"adds\"\nactor = { id = 7 }\ninput = { body = \"hi\" }\nok = { id = 1 }\n[[example]]\nname = \"refuses\"\nactor = { id = 7 }\ninput = { body = \"full\" }\nerr = \"full\"\n",
        "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    let id = cx.db.insert(cx.actor.id, &input.body)?;\n    if input.body == \"full\" {\n        return Err(Error::Full);\n    }\n    Ok(Output { id })\n}\n",
        "",
    ),
    // A page that costs something, for anyone, a few times a minute.
    (
        "notes/count",
        "kind = \"page\"\nroute = \"GET /count\"\nactor = \"public\"\nlimit = \"3/minute per address\"\nwatch = [\"notes\"]\n[input]\n[output]\nn = \"int\"\n[effects]\nread = [\"notes\"]\n[query.n]\nsql = \"SELECT COUNT(*) FROM notes\"\nallow_scan = true\nargs = {}\nreturns = \"scalar:int\"\n[[example]]\nname = \"counts\"\nanonymous = true\ninput = {}\nok = { n = 0 }\n",
        "pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> {\n    Ok(Output { n: cx.db.n()? })\n}\n",
        "<p data-live>{{ n }}</p>\n",
    ),
    (
        "notes/keyed",
        "kind = \"action\"\nroute = \"POST /keyed\"\nactor = \"public\"\nlimit = \"3/minute per key\"\n[input]\n[output]\nok = \"bool\"\n[effects]\n[[example]]\nname = \"answers\"\nanonymous = true\ninput = {}\nok = { ok = true }\n",
        "pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> {\n    let _ = cx;\n    Ok(Output { ok: true })\n}\n",
        "",
    ),
    (
        "notes/say",
        "kind = \"action\"\nroute = \"POST /say\"\nactor = \"public\"\nformat = \"sse\"\nlimit = \"3/minute per address\"\n[input]\ntext = { type = \"text\", max = 200 }\n[output]\ndone = \"bool\"\n[effects]\n[[example]]\nname = \"streams\"\nanonymous = true\ninput = { text = \"hi\" }\nok = { done = true }\n",
        "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    cx.stream.event(\"chat\", &input.text);\n    Ok(Output { done: true })\n}\n",
        "",
    ),
    (
        "notes/order",
        "kind = \"action\"\nroute = \"POST /orders\"\nactor = \"public\"\n[types.Line]\nsku = { type = \"text\", max = 20 }\n[input]\nlines = { type = \"list:Line\", max_items = 5 }\n[output]\nn = \"int\"\n[effects]\n[[example]]\nname = \"counts lines\"\nanonymous = true\ninput = { lines = [{ sku = \"a\" }] }\nok = { n = 1 }\n",
        "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    let _ = cx;\n    Ok(Output { n: input.lines.len() as i64 })\n}\n",
        "",
    ),
    (
        "notes/text",
        "kind = \"page\"\nroute = \"GET /text\"\nactor = \"public\"\n[input]\nid = \"int\"\n[output]\nbody = \"text\"\n[effects]\nread = [\"notes\"]\n[errors]\nmissing = { status = 404, message = \"No such note.\" }\n[query.one]\nsql = \"SELECT body FROM notes WHERE id = :id\"\nargs = { id = \"int\" }\nreturns = \"one?\"\n[[example]]\nname = \"renders\"\nanonymous = true\nseed = \"INSERT INTO notes (id, owner_id, body) VALUES (1, 7, 'x')\"\ninput = { id = 1 }\nok = { body = \"x\" }\n[[example]]\nname = \"has none\"\nanonymous = true\ninput = { id = 1 }\nerr = \"missing\"\n",
        "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    let row = cx.db.one(input.id)?.ok_or(Error::Missing)?;\n    Ok(Output { body: row.body })\n}\n",
        "<article>{{ body | markdown }}</article>\n",
    ),
];

const TOML: &str = "name = \"fort\"\n[api_keys]\nquery = \"SELECT user_id FROM api_keys WHERE key_hash = :key_hash\"\n";

fn write_app(dir: &Path, toml: &str) {
    write(dir, "kumi.toml", toml);
    write(
        dir,
        "schema.sql",
        "CREATE TABLE notes (id INTEGER PRIMARY KEY, owner_id INTEGER NOT NULL, body TEXT NOT NULL);\nCREATE INDEX notes_owner_id ON notes (owner_id);\nCREATE TABLE api_keys (id INTEGER PRIMARY KEY, user_id INTEGER NOT NULL, key_hash TEXT NOT NULL UNIQUE);\n",
    );
    for (id, spec, body, view) in SCRIPTS {
        write(dir, &format!("scripts/{id}/spec.toml"), spec);
        write(dir, &format!("scripts/{id}/body.rs"), body);
        if !view.is_empty() {
            write(dir, &format!("scripts/{id}/view.html"), view);
        }
    }
}

/// The app's binary, built once for all tests in this file.
fn app() -> &'static PathBuf {
    static APP: OnceLock<PathBuf> = OnceLock::new();
    APP.get_or_init(|| {
        let dir = tmp("fort");
        write_app(&dir, TOML);
        build_plain(&dir)
    })
}

/// The app as in production, on a database of its own.
fn serve(name: &str, env: &[(&str, &str)]) -> (Server, PathBuf) {
    let db = tmp(&format!("fort-{name}.db"));
    (serve_on(app(), &db, name, env), db)
}

fn serve_on(binary: &Path, db: &Path, name: &str, env: &[(&str, &str)]) -> Server {
    let mut all = vec![("KUMI_DEV", "0"), ("KUMI_SECRET", SECRET)];
    all.extend_from_slice(env);
    Server::start(binary, db.to_str().unwrap(), &format!("fort-{name}"), &all).unwrap()
}

struct Reply {
    status: u16,
    head: String,
    body: String,
}

impl Reply {
    fn header(&self, name: &str) -> Option<&str> {
        self.head.lines().skip(1).find_map(|l| l.split_once(": ").filter(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v))
    }
}

/// Everything the server says to `bytes`, sent as they are.
fn raw(addr: &str, bytes: &[u8]) -> String {
    let mut c = TcpStream::connect(addr).unwrap();
    c.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    // The server may answer and close before it has read all of it.
    let _ = c.write_all(bytes);
    let _ = c.shutdown(Shutdown::Write);
    let mut all = Vec::new();
    let _ = c.read_to_end(&mut all);
    String::from_utf8_lossy(&all).into_owned()
}

fn request(addr: &str, method: &str, path: &str, headers: &[(&str, &str)], body: &str) -> Reply {
    let mut r = format!("{method} {path} HTTP/1.1\r\nhost: {addr}\r\nconnection: close\r\n");
    if method != "GET" {
        r.push_str(&format!("content-length: {}\r\n", body.len()));
        if !headers.iter().any(|(k, _)| *k == "content-type") {
            r.push_str("content-type: application/json\r\n");
        }
    }
    if !headers.iter().any(|(k, _)| *k == "accept") {
        r.push_str("accept: application/json\r\n");
    }
    for (k, v) in headers {
        r.push_str(&format!("{k}: {v}\r\n"));
    }
    r.push_str("\r\n");
    r.push_str(body);
    let all = raw(addr, r.as_bytes());
    let (head, body) = all.split_once("\r\n\r\n").unwrap_or((&all, ""));
    Reply { status: head.split(' ').nth(1).and_then(|s| s.parse().ok()).unwrap_or(0), head: head.to_string(), body: body.to_string() }
}

/// The cookie of a session of `id` that began at `began`, as a production server names it.
fn cookie(id: i64, role: &str, began: i64) -> String {
    format!("__Host-kumi_session={}", sign_session(SECRET, &Actor::new(id, role), began))
}

fn who(addr: &str, cookie: &str) -> Option<i64> {
    let r = request(addr, "GET", "/mine", &[("cookie", cookie)], "");
    match r.status {
        200 => Some(r.body.split("\"who\":").nth(1).and_then(|t| t.split([',', '}']).next()).and_then(|n| n.parse().ok()).unwrap()),
        401 => None,
        other => panic!("{other}: {}", r.body),
    }
}

/// A minute of the wall clock is a limit's window: do not start counting in its last seconds.
fn not_at_the_end_of_a_minute() {
    let into = now_ms() % 60_000;
    if into > 45_000 {
        std::thread::sleep(Duration::from_millis((60_100 - into) as u64));
    }
}

/// A WebSocket client, by hand, so that it can send what a real one would not.
struct Ws(TcpStream);

impl Ws {
    fn open(addr: &str, headers: &[(&str, &str)]) -> Ws {
        let mut c = TcpStream::connect(addr).unwrap();
        c.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        let mut r = format!(
            "GET /_kumi/ws HTTP/1.1\r\nhost: {addr}\r\nupgrade: websocket\r\nconnection: Upgrade\r\nsec-websocket-key: dGhlIHNhbXBsZSBub25jZQ==\r\nsec-websocket-version: 13\r\n"
        );
        for (k, v) in headers {
            r.push_str(&format!("{k}: {v}\r\n"));
        }
        r.push_str("\r\n");
        c.write_all(r.as_bytes()).unwrap();
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") {
            let mut b = [0u8];
            c.read_exact(&mut b).unwrap();
            head.push(b[0]);
        }
        assert!(head.starts_with(b"HTTP/1.1 101 "), "{}", String::from_utf8_lossy(&head));
        Ws(c)
    }
    fn frame(&mut self, first: u8, payload: &[u8]) {
        let mut f = vec![first];
        match payload.len() {
            n @ 0..126 => f.push(0x80 | n as u8),
            n => {
                f.push(0x80 | 126);
                f.extend_from_slice(&(n as u16).to_be_bytes());
            }
        }
        // A mask of zeros: the payload as it is.
        f.extend_from_slice(&[0; 4]);
        f.extend_from_slice(payload);
        self.0.write_all(&f).unwrap();
    }
    fn send(&mut self, text: &str) {
        self.frame(0x81, text.as_bytes());
    }
    /// The next text the server sends; `None` when it closes, and when it says nothing in `within`.
    fn text(&mut self, within: Duration) -> Result<String, &'static str> {
        loop {
            self.0.set_read_timeout(Some(within)).unwrap();
            let mut h = [0u8; 2];
            if let Err(e) = self.0.read_exact(&mut h) {
                return Err(if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) { "silent" } else { "closed" });
            }
            let len = match h[1] & 0x7f {
                126 => {
                    let mut b = [0u8; 2];
                    self.0.read_exact(&mut b).unwrap();
                    u16::from_be_bytes(b) as usize
                }
                n => n as usize,
            };
            let mut p = vec![0u8; len];
            self.0.read_exact(&mut p).unwrap();
            match h[0] & 0x0f {
                1 => return Ok(String::from_utf8(p).unwrap()),
                8 => return Err("closed"),
                _ => {}
            }
        }
    }
    fn sub(&mut self, id: &str, path: &str) -> String {
        self.send(&format!(r#"{{"op":"sub","id":"{id}","path":"{path}"}}"#));
        self.text(Duration::from_secs(10)).expect("an answer to a subscription")
    }
}

const SOON: Duration = Duration::from_secs(5);
/// Long enough for a push that should not come to have come.
const QUIET: Duration = Duration::from_millis(400);

// ---- 1. The request reader ------------------------------------------------------------------

/// One request whose body is a form field with a hundred thousand steps in its name ended
/// the whole process with a stack overflow, without a session.
#[test]
fn a_form_field_nested_thousands_deep_is_refused_and_the_server_lives() {
    let (s, _db) = serve("deep", &[]);
    let form = ("content-type", "application/x-www-form-urlencoded");
    for name in [format!("lines[0]{}", ".a".repeat(200_000)), format!("lines{}", "[0]".repeat(150_000))] {
        let r = request(&s.addr, "POST", "/orders", &[form], &format!("{name}=1"));
        assert_eq!((r.status, r.body.contains("\"error\":\"invalid\"")), (422, true), "{}: {}", r.status, r.body);
    }
    let r = request(&s.addr, "POST", "/orders", &[form], "lines[0].sku=a&lines[1].sku=b");
    assert_eq!((r.status, r.body.as_str()), (200, r#"{"n":2}"#));
}

/// Two readers of one byte stream must not disagree about where a request ends: whatever a
/// proxy in front could read differently is refused, and what follows it is never answered.
#[test]
fn a_request_with_two_readings_is_refused_and_what_follows_it_is_never_run() {
    let (s, _db) = serve("smuggle", &[]);
    let next = "GET /health HTTP/1.1\r\nhost: x\r\nconnection: close\r\n\r\n";
    let post = "POST /orders HTTP/1.1\r\nhost: x\r\ncontent-type: application/json\r\n";
    let body = r#"{"lines":[]}"#;
    let n = body.len();
    for (what, bad) in [
        ("both lengths", format!("{post}content-length: {n}\r\ntransfer-encoding: chunked\r\n\r\n0\r\n\r\n")),
        ("both, the other way", format!("{post}transfer-encoding: chunked\r\ncontent-length: {n}\r\n\r\n0\r\n\r\n")),
        ("two lengths", format!("{post}content-length: {n}\r\ncontent-length: 0\r\n\r\n{body}")),
        ("a list of lengths", format!("{post}content-length: {n}, 0\r\n\r\n{body}")),
        ("a signed length", format!("{post}content-length: +{n}\r\n\r\n{body}")),
        ("a hex length", format!("{post}content-length: 0x{n:x}\r\n\r\n{body}")),
        ("a space before the colon", format!("{post}content-length : {n}\r\n\r\n{body}")),
        ("a folded header", format!("{post}x-a: b\r\n content-length: 0\r\ncontent-length: {n}\r\n\r\n{body}")),
        ("a zero byte", format!("{post}x-a: b\0c\r\ncontent-length: {n}\r\n\r\n{body}")),
        ("a lone return in a value", format!("{post}x-a: b\rcontent-length: 0\r\ncontent-length: {n}\r\n\r\n{body}")),
        ("a disguised encoding", format!("{post}transfer-encoding: xchunked\r\n\r\n0\r\n\r\n")),
        ("an encoding twice", format!("{post}transfer-encoding: chunked\r\ntransfer-encoding: identity\r\n\r\n0\r\n\r\n")),
        ("a chunk size that is none", format!("{post}transfer-encoding: chunked\r\n\r\n-1\r\n\r\n0\r\n\r\n")),
        ("a chunk size past any number", format!("{post}transfer-encoding: chunked\r\n\r\nfffffffffffffffff\r\n\r\n0\r\n\r\n")),
        ("a chunk longer than it says", format!("{post}transfer-encoding: chunked\r\n\r\n1\r\nabc\r\n0\r\n\r\n")),
    ] {
        let said = raw(&s.addr, format!("{bad}{next}").as_bytes());
        let status = said.split(' ').nth(1).unwrap_or("none");
        assert!(matches!(status, "400" | "411" | "413" | "501"), "{what}: {said}");
        assert_eq!(said.matches("HTTP/1.1 ").count(), 1, "{what}: what followed was answered too: {said}");
    }
    // The same two requests, written properly, are two answers.
    let said = raw(&s.addr, format!("{post}content-length: {n}\r\n\r\n{body}{next}").as_bytes());
    assert_eq!(said.matches("HTTP/1.1 200").count(), 2, "{said}");
}

/// A path that comes over a socket names what the same path names in a request, or nothing.
#[test]
fn a_subscription_reads_a_path_as_a_request_does() {
    let (s, _db) = serve("ws-paths", &[]);
    let mut ws = Ws::open(&s.addr, &[]);
    for (i, path) in ["/%63ount", "/text/../count", "/text/%2e%2e/count", "/text%2fcount", "//count", "/count%00", "/count"].iter().enumerate() {
        let asked = request(&s.addr, "GET", path, &[("x-forwarded-for", "203.0.113.50"), ("x-n", &i.to_string())], "").status;
        let said = ws.sub(&format!("p{i}"), path);
        assert_eq!(asked == 200, said.contains("\"op\":\"data\""), "{path}: {asked}, {said}");
        assert!(asked == 200 || said.contains(&format!("\"status\":{asked}")), "{path}: {asked}, {said}");
    }
}

/// Buffers and decoded text are kept from one request of a connection to the next: nothing
/// of one may show in another, whatever their lengths and escapes.
#[test]
fn a_kept_connection_carries_nothing_from_one_request_into_the_next() {
    let (s, _db) = serve("kept", &[]);
    let mut c = TcpStream::connect(&s.addr).unwrap();
    c.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let ada = cookie(1, "user", now_ms());
    let mut ask = |head: &str, body: &str| -> (u16, String) {
        c.write_all(format!("{head}\r\nhost: x\r\naccept: application/json\r\ncontent-length: {}\r\n\r\n{body}", body.len()).as_bytes()).unwrap();
        let mut got = Vec::new();
        let mut buf = [0u8; 4096];
        loop {
            let n = c.read(&mut buf).unwrap();
            assert!(n > 0, "the connection was closed");
            got.extend_from_slice(&buf[..n]);
            let text = String::from_utf8_lossy(&got);
            if let Some((head, rest)) = text.split_once("\r\n\r\n") {
                let len: usize = head.lines().find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length: ").and_then(|n| n.parse().ok())).unwrap_or(0);
                if rest.len() >= len {
                    return (head.split(' ').nth(1).unwrap().parse().unwrap(), rest.to_string());
                }
            }
        }
    };
    let json = "\r\ncontent-type: application/json";
    let long = "z".repeat(150);
    for round in 0..3 {
        let (status, _) = ask(&format!("POST /%6eotes HTTP/1.1\r\ncookie: {ada}{json}"), &format!(r#"{{"body":"secret {long}"}}"#));
        assert_eq!(status, 200, "{round}");
        // No cookie, no body, a shorter path: nobody, with nothing.
        let (status, body) = ask("GET /mine HTTP/1.1", "");
        assert!(status == 401 && !body.contains("secret"), "{status} {body}");
        let (status, body) = ask(&format!("POST /notes HTTP/1.1\r\ncookie: {ada}{json}"), "{}");
        assert!(status == 422 && !body.contains(&long), "{status} {body}");
        let (status, body) = ask("GET /%6dine?a=%41%42 HTTP/1.1", "");
        assert!(status == 401 && !body.contains("secret"), "{status} {body}");
        let (status, body) = ask(&format!("GET /m%69ne HTTP/1.1\r\ncookie: {ada}"), "");
        assert!(status == 200 && body.contains("\"who\":1"), "{status} {body}");
    }
}

#[test]
fn no_path_leaves_the_static_files_and_switched_off_tools_are_not_there() {
    let (s, _db) = serve("paths", &[]);
    for path in [
        "/static/../kumi.toml",
        "/static/..%2fkumi.toml",
        "/static/%2e%2e/kumi.toml",
        "/static/%2e%2e%2f%2e%2e%2fetc/passwd",
        "/static/..%5ckumi.toml",
        "/static//etc/passwd",
        "/static/%00",
        "/static/x%00.css",
        "/_kumi/files/../../etc/passwd",
        "/_kumi/files/%2e%2e%2fetc%2fpasswd",
    ] {
        let r = request(&s.addr, "GET", path, &[], "");
        assert!(matches!(r.status, 400 | 404), "{path}: {} {}", r.status, r.body);
    }
    // The dashboard is not part of this build, whoever asks and whatever the setting says.
    let (on, _db2) = serve("paths-on", &[("KUMI_DASHBOARD", "off")]);
    let admin = cookie(3, "admin", now_ms());
    for path in ["/_kumi", "/_kumi/", "/_kumi/jobs", "/_kumi/sessions", "/_kumi/tables/notes", "/_kumi/scripts", "/%5fkumi/", "/_kumi/replay"] {
        for addr in [&s.addr, &on.addr] {
            for (method, body) in [("GET", ""), ("POST", "{}")] {
                let r = request(addr, method, path, &[("cookie", &admin), ("x-kumi-actor", "3:admin")], body);
                assert!(matches!(r.status, 404 | 405), "{method} {path}: {} {}", r.status, r.body);
            }
        }
    }
}

// ---- 2. What reaches a page -----------------------------------------------------------------

/// Text of a caller, in every place a page may print it.
#[test]
fn a_callers_text_stays_text_in_a_tag_between_quotes_and_in_markdown() {
    let (s, _db) = serve("escape", &[]);
    let ada = cookie(1, "user", now_ms());
    let bad = r#"\"><img src=x onerror=alert(1)>' onmouseover='x' </li></script><!--<script>&lt;"#;
    let r = request(&s.addr, "POST", "/notes", &[("cookie", &ada)], &format!(r#"{{"body":"{bad}"}}"#));
    assert_eq!(r.status, 200, "{}", r.body);
    let page = request(&s.addr, "GET", "/mine", &[("cookie", &ada), ("accept", "text/html")], "").body;
    let safe = "&quot;&gt;&lt;img src=x onerror=alert(1)&gt;&#39; onmouseover=&#39;x&#39; &lt;/li&gt;&lt;/script&gt;&lt;!--&lt;script&gt;&amp;lt;";
    assert!(page.contains(&format!("<li id=n1 title=\"{safe}\" class='{safe}'>{safe}</li>")), "{page}");
    let note = |body: &str| -> String {
        let r = request(&s.addr, "POST", "/notes", &[("cookie", &ada)], &format!(r#"{{"body":"{body}"}}"#));
        let id: String = r.body.chars().filter(char::is_ascii_digit).collect();
        request(&s.addr, "GET", &format!("/text?id={id}"), &[("accept", "text/html")], "").body
    };
    for body in [
        "[a](javascript:alert(1))",
        "[a](JaVaScRiPt:alert(1))",
        "[a](data:text/html,<script>alert(1)</script>)",
        "[a](//evil.example/x)",
        r"[a](/\\evil.example)",
        "<script>alert(1)</script>",
        r#"[a](/x\" onclick=\"alert(1))"#,
        r#"```x\" onclick=\"alert(1)\n```"#,
    ] {
        let page = note(body);
        let article = page.split("<article>").nth(1).and_then(|p| p.split("</article>").next()).unwrap();
        let marks = article.replace("&lt;", "").replace("&quot;", "");
        assert!(
            !marks.contains("<script") && !marks.contains("href") && !marks.contains("onclick=\"") && !article.contains("language-x&"),
            "{body}: {article}"
        );
    }
}

/// `cx.stream` with a caller's text in it: a browser ends a line of a stream at a lone
/// carriage return too, so that text could send an event of its own.
#[test]
fn a_streamed_text_cannot_begin_an_event_of_its_own() {
    let (s, _db) = serve("sse", &[]);
    let r = request(&s.addr, "POST", "/say", &[], r#"{"text":"hi\revent: admin\rdata: owned\r\r"}"#);
    assert_eq!(r.status, 200, "{}{}", r.head, r.body);
    // Lines as a browser counts them, without the chunks' own.
    let lines: Vec<&str> = r.body.split("\r\n").flat_map(|l| l.split(['\r', '\n'])).collect();
    assert!(lines.contains(&"event: chat") && lines.contains(&"data: event: admin"), "{lines:?}");
    assert!(!lines.contains(&"event: admin") && !lines.contains(&"data: owned"), "{lines:?}");
}

#[test]
fn a_text_without_quotes_around_it_is_refused_by_the_check() {
    let dir = tmp("bare");
    write_app(&dir, TOML);
    let check = |view: &str| {
        write(&dir, "scripts/notes/text/view.html", view);
        let out = std::process::Command::new(kumi_bin()).args(["check", "--dir"]).arg(&dir).output().unwrap();
        (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
    };
    for (view, why) in [
        ("<a title={{ body }}>x</a>", "is printed as an attribute's value without quotes"),
        ("<a href=/a/{{ body }}>x</a>", "is printed as an attribute's value without quotes"),
        ("<a title=\"{{ body | markdown }}\">x</a>", "is printed inside a tag"),
        ("<p>{{ body | json_str }}</p>", "is printed between tags"),
    ] {
        let (ok, out) = check(view);
        assert!(!ok && out.contains("error[E020] scripts/notes/text/view.html") && out.contains(why), "{view}: {out}");
    }
    for view in
        ["<a title=\"{{ body }}\" href=/a/{{ body | url }}>{{ body }}</a>", "<script type=\"application/ld+json\">{\"a\": {{ body | json_str }}}</script>"]
    {
        let (ok, out) = check(view);
        assert!(ok, "{view}: {out}");
    }
}

// ---- 3. Who is calling ----------------------------------------------------------------------

/// A page of another origin can open a WebSocket here, and the browser sends the cookie.
#[test]
fn a_socket_opened_by_another_origins_page_is_nobodys() {
    let (s, _db) = serve("origin", &[]);
    let ada = cookie(1, "user", now_ms());
    let own = format!("http://{}", s.addr);
    for (origin, known) in
        [(None, true), (Some(own.as_str()), true), (Some("https://evil.example"), false), (Some("null"), false), (Some("http://127.0.0.1:1"), false)]
    {
        let mut headers = vec![("cookie", ada.as_str())];
        headers.extend(origin.map(|o| ("origin", o)));
        let mut ws = Ws::open(&s.addr, &headers);
        let said = ws.sub("a", "/mine");
        assert_eq!(said.contains("\"who\":1"), known, "{origin:?}: {said}");
        assert_eq!(said.contains("\"status\":401"), !known, "{origin:?}: {said}");
    }
}

#[test]
fn signing_out_closes_the_sockets_opened_with_the_session() {
    let (s, _db) = serve("out", &[]);
    let (ada, bob, admin) = (cookie(1, "user", now_ms()), cookie(2, "user", now_ms()), cookie(9, "admin", now_ms()));
    let mut hers = Ws::open(&s.addr, &[("cookie", &ada)]);
    let mut his = Ws::open(&s.addr, &[("cookie", &bob)]);
    assert!(hers.sub("a", "/mine").contains("\"who\":1") && his.sub("a", "/mine").contains("\"who\":2"));
    assert_eq!(request(&s.addr, "POST", "/logout", &[("cookie", &ada)], "{}").status, 200);
    assert_eq!(hers.text(SOON), Err("closed"), "the socket outlived the session");
    // Nobody else's.
    assert_eq!(request(&s.addr, "POST", "/notes", &[("cookie", &bob)], r#"{"body":"still here"}"#).status, 200);
    assert!(his.text(SOON).unwrap().contains("still here"));
    // Sessions ended by someone else close them too.
    assert_eq!(request(&s.addr, "POST", "/end", &[("cookie", &admin)], r#"{"id":2}"#).status, 200);
    assert_eq!(his.text(SOON), Err("closed"));
    assert_eq!(who(&s.addr, &bob), None);
}

/// Requests that share a snapshot of the database, while sessions are ended under them: a
/// caller whose sessions ended before a request was sent is nobody, and an answer is always
/// about the one who asked.
#[test]
fn an_ended_session_and_another_callers_rows_never_show_through_a_shared_snapshot() {
    let (s, _db) = serve("rounds", &[]);
    let admin = cookie(9, "admin", now_ms());
    let stop = AtomicBool::new(false);
    std::thread::scope(|scope| {
        // Four connections that keep the server's threads in rounds, each asking as two people.
        for t in 0..4i64 {
            let (addr, stop) = (&s.addr, &stop);
            scope.spawn(move || {
                let (a, b) = (100 + t, 200 + t);
                let (ca, cb) = (cookie(a, "user", now_ms()), cookie(b, "user", now_ms()));
                for (c, id) in [(&ca, a), (&cb, b)] {
                    let r = request(addr, "POST", "/notes", &[("cookie", c)], &format!(r#"{{"body":"of {id}"}}"#));
                    assert_eq!(r.status, 200, "{}", r.body);
                }
                let one = |c: &str, close: &str| format!("GET /mine HTTP/1.1\r\nhost: x\r\naccept: application/json\r\ncookie: {c}\r\n{close}\r\n");
                while !stop.load(SeqCst) {
                    let said = raw(addr, format!("{}{}{}", one(&ca, ""), one(&cb, ""), one(&ca, "connection: close\r\n")).as_bytes());
                    let answers: Vec<&str> = said.split("HTTP/1.1 ").skip(1).collect();
                    assert_eq!(answers.len(), 3, "{said}");
                    for (answer, id) in answers.iter().zip([a, b, a]) {
                        assert!(
                            answer.starts_with("200") && answer.contains(&format!("\"who\":{id},")) && answer.contains(&format!("of {id}\"")),
                            "{id}: {answer}"
                        );
                        assert_eq!(answer.matches("\"of ").count() + answer.matches("of ").count(), 2, "{id} was shown someone else's row: {answer}");
                    }
                    // Pace fresh TCP connections slightly so macOS does not exhaust ephemeral ports.
                    std::thread::sleep(Duration::from_millis(3));
                }
            });
        }
        let done = Instant::now() + Duration::from_secs(4);
        let mut rounds = 0;
        while Instant::now() < done {
            let mine = cookie(50, "user", now_ms());
            assert_eq!(who(&s.addr, &mine), Some(50));
            assert_eq!(request(&s.addr, "POST", "/end", &[("cookie", &admin)], r#"{"id":50}"#).status, 200);
            for _ in 0..5 {
                assert_eq!(who(&s.addr, &mine), None, "an ended session counted, round {rounds}");
            }
            // The next session begins after the end of the last.
            std::thread::sleep(Duration::from_millis(3));
            rounds += 1;
        }
        stop.store(true, SeqCst);
        assert!(rounds > 20, "only {rounds} rounds");
    });
}

/// The time a session began was worked out from its end and today's `max_age`: with a
/// shorter one set, sessions that had been ended counted again.
#[test]
fn a_shorter_max_age_brings_no_ended_session_back() {
    let dir = tmp("fort-short");
    write_app(&dir, &format!("{TOML}\n[sessions]\nmax_age = 86400\n"));
    let short = build_plain(&dir);
    let (s, db) = serve("age", &[]);
    let (old, admin) = (cookie(1, "user", now_ms() - 3_600_000), cookie(9, "admin", now_ms()));
    let older = cookie(2, "user", now_ms() - 2 * DAY_MS);
    assert_eq!((who(&s.addr, &old), who(&s.addr, &older)), (Some(1), Some(2)));
    assert_eq!(request(&s.addr, "POST", "/end", &[("cookie", &admin)], r#"{"id":1}"#).status, 200);
    assert_eq!(who(&s.addr, &old), None);
    drop(s);
    let s = serve_on(&short, &db, "age-short", &[]);
    assert_eq!(who(&s.addr, &old), None, "the ended session is back");
    // The shorter time holds for sessions given out before it, and new ones count.
    assert_eq!(who(&s.addr, &older), None, "a session of two days ago under a max_age of one");
    let r = request(&s.addr, "POST", "/login", &[], r#"{"id":1,"role":"user"}"#);
    let new = r.header("set-cookie").and_then(|c| c.split(';').next()).unwrap().to_string();
    assert_eq!(who(&s.addr, &new), Some(1), "{new}");
    // And back again: the session of the shorter setting still ends when it was to end.
    drop(s);
    let s = serve_on(app(), &db, "age-long", &[]);
    assert_eq!((who(&s.addr, &old), who(&s.addr, &new)), (None, Some(1)));
}

#[test]
fn a_frame_that_breaks_the_protocol_ends_the_socket() {
    let (s, _db) = serve("frames", &[]);
    for (what, first, len) in [("a reserved bit", 0xC1u8, 10), ("a long ping", 0x89, 126), ("a long close", 0x88, 200), ("a fragment", 0x01, 5)] {
        let mut ws = Ws::open(&s.addr, &[]);
        ws.frame(first, &vec![b' '; len]);
        assert_eq!(ws.text(SOON), Err("closed"), "{what}");
    }
    let mut ws = Ws::open(&s.addr, &[]);
    ws.frame(0x89, &[b' '; 125]);
    ws.send(r#"{"op":"ping"}"#);
    assert_eq!(ws.text(SOON).as_deref(), Ok(r#"{"op":"pong"}"#));
    // A path is read as a request's is.
    assert!(ws.sub("a", "/%6dine").contains("\"status\":401"));
    for path in ["/x/../mine", "/mine%2f", "//mine", "/mine%00"] {
        assert!(ws.sub("a", path).contains("\"status\":400"), "{path}");
    }
}

// ---- 4. What one caller may cost ------------------------------------------------------------

#[test]
fn a_limit_holds_however_the_page_is_asked_for() {
    let (s, _db) = serve("limits", &[]);
    not_at_the_end_of_a_minute();
    let from = |ip: &'static str| ("x-forwarded-for", ip);
    // Over a socket: the fourth subscription is refused, on another socket too, and is not
    // served later as a push.
    let mut ws = Ws::open(&s.addr, &[from("203.0.113.1")]);
    for i in 0..3 {
        assert!(ws.sub(&format!("s{i}"), "/count").contains("\"op\":\"data\""), "{i}");
    }
    for _ in 0..2 {
        let mut ws = Ws::open(&s.addr, &[from("203.0.113.1")]);
        let said = ws.sub("over", "/count");
        assert!(said.contains("\"status\":429"), "{said}");
        let ada = cookie(1, "user", now_ms());
        assert_eq!(request(&s.addr, "POST", "/notes", &[("cookie", &ada)], r#"{"body":"x"}"#).status, 200);
        assert_eq!(ws.text(QUIET), Err("silent"));
    }
    assert_eq!(request(&s.addr, "GET", "/count", &[from("203.0.113.1")], "").status, 429);
    // Pushes to what was given out are the server's doing, and go on.
    assert!(ws.text(SOON).unwrap().contains("\"n\":"));
    // Someone else behind the same proxy has a count of their own.
    assert!(Ws::open(&s.addr, &[from("203.0.113.2")]).sub("a", "/count").contains("\"op\":\"data\""));
    // As a stream: as many as there may be page loads, beside them.
    let stream = |ip: &'static str| {
        let mut c = TcpStream::connect(&s.addr).unwrap();
        c.set_read_timeout(Some(SOON)).unwrap();
        c.write_all(format!("GET /count HTTP/1.1\r\nhost: x\r\naccept: text/event-stream\r\nx-forwarded-for: {ip}\r\n\r\n").as_bytes()).unwrap();
        let mut b = [0u8; 12];
        c.read_exact(&mut b).unwrap();
        String::from_utf8_lossy(&b[9..]).into_owned()
    };
    for i in 0..3 {
        assert_eq!(request(&s.addr, "GET", "/count", &[from("203.0.113.3")], "").status, 200, "{i}");
        assert_eq!(stream("203.0.113.3"), "200", "{i}");
    }
    assert_eq!((stream("203.0.113.3").as_str(), request(&s.addr, "GET", "/count", &[from("203.0.113.3")], "").status), ("429", 429));
    // A streaming action knows where its caller is.
    for (ip, status) in [("203.0.113.4", 200), ("203.0.113.4", 200), ("203.0.113.4", 200), ("203.0.113.4", 429), ("203.0.113.5", 200)] {
        assert_eq!(request(&s.addr, "POST", "/say", &[from(ip)], r#"{"text":"hi"}"#).status, status, "{ip}");
    }
    // One IPv6 network is one caller; an IPv4 address is one however it is written.
    for (ip, status) in [
        ("2001:db8:1:1::1", 200),
        ("2001:db8:1:1::2", 200),
        ("2001:db8:1:1:ffff::3", 200),
        ("2001:db8:1:1::4", 429),
        ("2001:db8:1:2::1", 200),
        ("203.0.113.6", 200),
        ("::ffff:203.0.113.6", 200),
        ("::ffff:cb00:7106", 200),
        ("203.0.113.6", 429),
        ("203.0.113.7", 200),
    ] {
        assert_eq!(request(&s.addr, "GET", "/count", &[from(ip)], "").status, status, "{ip}");
    }
}

#[test]
fn a_made_up_key_is_counted_by_address_and_a_real_one_by_itself() {
    let (s, db) = serve("keys", &[]);
    let c = rusqlite::Connection::open(&db).unwrap();
    c.busy_timeout(SOON).unwrap();
    for (i, key) in ["real-one", "real-two"].iter().enumerate() {
        c.execute("INSERT INTO api_keys (user_id, key_hash) VALUES (?1, ?2)", rusqlite::params![i as i64 + 1, kumi_rt::sha::sha256_hex(key)]).unwrap();
    }
    not_at_the_end_of_a_minute();
    let ask = |key: &str| request(&s.addr, "POST", "/keyed", &[("authorization", &format!("Bearer {key}")), ("x-forwarded-for", "203.0.113.9")], "{}").status;
    let made_up: Vec<u16> = (0..5).map(|i| ask(&format!("nobodys-{i}"))).collect();
    assert_eq!(made_up[3..], [429, 429], "{made_up:?}");
    // Whoever has a key is counted by it, also from an address that is over.
    for key in ["real-one", "real-two"] {
        let real: Vec<u16> = (0..4).map(|_| ask(key)).collect();
        assert_eq!(real, [200, 200, 200, 429], "{key}");
    }
}

/// An error is not kept by a cache in front because its script lets its answers be kept.
#[test]
fn a_refused_write_carries_no_cache_header() {
    let (s, _db) = serve("headers", &[]);
    let ada = cookie(1, "user", now_ms());
    let ok = request(&s.addr, "POST", "/notes", &[("cookie", &ada)], r#"{"body":"x"}"#);
    assert_eq!((ok.status, ok.header("cache-control")), (200, Some("public, max-age=600")), "{}", ok.head);
    // Alone, and with others at the same moment: writes that arrive together share a
    // transaction, and are answered by another part of the server.
    std::thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| {
                for _ in 0..25 {
                    for (cookie, body, status) in [(ada.as_str(), r#"{"body":"full"}"#, 409), (&ada, "{}", 422), ("x=1", r#"{"body":"x"}"#, 401)] {
                        let r = request(&s.addr, "POST", "/notes", &[("cookie", cookie)], body);
                        assert_eq!(r.status, status, "{}", r.body);
                        assert!(!r.header("cache-control").unwrap_or("").contains("public"), "{status}: {}", r.head);
                    }
                }
            });
        }
    });
}

/// Writes that share a transaction: one that is refused takes only its own rows back, and
/// every caller is told about their own.
#[test]
fn writes_that_share_a_transaction_answer_and_roll_back_each_for_itself() {
    let (s, db) = serve("batch", &[]);
    std::thread::scope(|scope| {
        for t in 1..=8i64 {
            let addr = &s.addr;
            scope.spawn(move || {
                let me = cookie(t, "user", now_ms());
                for i in 0..40 {
                    let (body, want) = if (i + t) % 3 == 0 { ("full".to_string(), 409) } else { (format!("{t}-{i}"), 200) };
                    let r = request(addr, "POST", "/notes", &[("cookie", &me)], &format!(r#"{{"body":"{body}"}}"#));
                    assert_eq!(r.status, want, "{}", r.body);
                }
            });
        }
    });
    let c = rusqlite::Connection::open(&db).unwrap();
    let int = |sql: &str| c.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap();
    let kept: i64 = (1..=8i64).map(|t| (0..40).filter(|i| (i + t) % 3 != 0).count() as i64).sum();
    assert_eq!(int("SELECT COUNT(*) FROM notes"), kept);
    assert_eq!(int("SELECT COUNT(*) FROM notes WHERE body = 'full' OR body NOT LIKE owner_id || '-%'"), 0);
    eventually(
        "the server still writes",
        5,
        || request(&s.addr, "POST", "/notes", &[("cookie", &cookie(1, "user", now_ms()))], r#"{"body":"1-x"}"#).status == 200,
        String::new,
    );
}
