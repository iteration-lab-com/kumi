//! What the server refuses, bounds and ends, against running binaries: who gets a live
//! stream and for how long, paths and input a proxy or the database could read differently,
//! the development header, and scripts that run past their deadline.
//!
//! Most cases run the example app. The ones that need a script that sleeps, a public live
//! page or a page that stops rendering use a small app written here by hand, which this test
//! binary serves itself (`serve_probe`).
use crate::tmpkit;
use kumi_rt::db::{Conn, Val};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

struct Server {
    child: Child,
    addr: String,
    db: PathBuf,
    /// Where the server's standard error goes.
    log: PathBuf,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        for ext in ["", "-wal", "-shm", "-lock"] {
            let _ = std::fs::remove_file(format!("{}{ext}", self.db.display()));
        }
        let _ = std::fs::remove_file(&self.log);
    }
}

fn app_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/invoicing").canonicalize().unwrap()
}

/// The example app's binary, built once for all tests in this file.
fn binary() -> &'static str {
    static BIN: OnceLock<String> = OnceLock::new();
    BIN.get_or_init(|| {
        let out = Command::new(env!("CARGO_BIN_EXE_kumi")).arg("build").arg("--dir").arg(app_dir()).output().expect("run kumi build");
        assert!(out.status.success(), "{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).lines().last().unwrap().to_string()
    })
}

/// Start a server on a port the system picks and wait until it listens.
fn launch(mut cmd: Command, name: &str, env: &[(&str, &str)]) -> Server {
    let db = tmpkit::own(std::env::temp_dir().join(format!("kumi-hardening-{}-{name}.db", std::process::id())));
    let log = tmpkit::own(std::env::temp_dir().join(format!("kumi-hardening-{}-{name}.log", std::process::id())));
    for ext in ["", "-wal", "-shm", "-lock"] {
        let _ = std::fs::remove_file(format!("{}{ext}", db.display()));
    }
    cmd.env("KUMI_DEV", "1").env("KUMI_ADDR", "127.0.0.1:0").env("KUMI_DB", &db);
    for (k, v) in env {
        cmd.env(k, v);
    }
    let mut child = cmd.stdout(Stdio::piped()).stderr(std::fs::File::create(&log).unwrap()).spawn().expect("start the app");
    let out = BufReader::new(child.stdout.take().unwrap());
    let (tx, lines) = std::sync::mpsc::channel();
    // Keeps reading so the app can keep writing to its stdout.
    std::thread::spawn(move || {
        for line in out.lines().map_while(Result::ok) {
            let _ = tx.send(line);
        }
    });
    let until = Instant::now() + Duration::from_secs(30);
    loop {
        match lines.recv_timeout(until.saturating_duration_since(Instant::now())) {
            Ok(line) if line.contains("listening on http://") => {
                let addr = line.trim().rsplit("http://").next().unwrap().to_string();
                return Server { child, addr, db, log };
            }
            Ok(_) => {}
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                panic!("the server did not start: {}", std::fs::read_to_string(&log).unwrap_or_default());
            }
        }
    }
}

/// Start the example app. `max_files` lowers its open-file limit first.
fn start_with(name: &str, env: &[(&str, &str)], max_files: Option<u32>) -> Server {
    let mut cmd = match max_files {
        Some(n) => {
            let mut c = Command::new("sh");
            c.arg("-c").arg(format!("ulimit -n {n} && exec \"$0\"")).arg(binary());
            c
        }
        None => Command::new(binary()),
    };
    cmd.env("KUMI_SEED", app_dir().join("seed.sql"));
    launch(cmd, name, env)
}

fn start(name: &str, env: &[(&str, &str)]) -> Server {
    start_with(name, env, None)
}

impl Server {
    fn connect(&self) -> TcpStream {
        let c = TcpStream::connect(&self.addr).unwrap();
        c.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        c
    }
    /// Send raw bytes on a new connection and return everything the server sends until it closes.
    fn raw(&self, bytes: &[u8]) -> String {
        let mut c = self.connect();
        c.write_all(bytes).unwrap();
        read_to_close(&mut c)
    }
    /// One request on its own connection, under a loopback host name: the whole response.
    fn request(&self, method: &str, target: &str, headers: &str, body: &str) -> String {
        self.raw(
            format!("{method} {target} HTTP/1.1\r\nhost: localhost\r\nconnection: close\r\ncontent-length: {}\r\n{headers}\r\n{body}", body.len()).as_bytes(),
        )
    }
    /// Ask for a live page as a stream. Returns the connection and the response head (with
    /// whatever arrived along with it).
    fn stream(&self, target: &str, headers: &str) -> (TcpStream, String) {
        let mut c = self.connect();
        c.write_all(format!("GET {target} HTTP/1.1\r\nhost: localhost\r\naccept: text/event-stream\r\n{headers}\r\n").as_bytes()).unwrap();
        let head = read_until(&mut c, "\r\n\r\n");
        (c, head)
    }
    /// A stream that must be accepted. Its first line, the comment that says it is open, is read here.
    fn open(&self, target: &str, headers: &str) -> TcpStream {
        let (mut c, mut head) = self.stream(target, headers);
        assert!(head.starts_with("HTTP/1.1 200 OK") && head.contains("text/event-stream"), "{target}: {head}");
        if !head.ends_with("\r\n\r\n: open\n\n") {
            head += &read_until(&mut c, ": open\n\n");
        }
        assert!(head.ends_with("\r\n\r\n: open\n\n"), "{target}: a stream says that it is open, and nothing more: {head:?}");
        c
    }
    fn log(&self) -> String {
        std::fs::read_to_string(&self.log).unwrap_or_default()
    }
    /// A second connection to the app's SQLite database.
    fn db(&self) -> kumi_rt::sqlite::Sqlite {
        kumi_rt::sqlite::Sqlite::open(&self.db.to_string_lossy()).expect("open the app's database")
    }
}

fn int(c: &mut dyn Conn, sql: &str) -> i64 {
    match c.query(sql, &[]).unwrap_or_else(|e| panic!("{sql}: {e}")).first().and_then(|r| r.first()) {
        Some(Val::Int(n)) => *n,
        other => panic!("{sql}: expected a number, got {other:?}"),
    }
}

/// Everything until the server closes the connection (or stops sending for the read timeout).
fn read_to_close(c: &mut TcpStream) -> String {
    let mut all = Vec::new();
    let mut buf = [0u8; 16384];
    loop {
        match c.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => all.extend_from_slice(&buf[..n]),
        }
    }
    String::from_utf8_lossy(&all).into_owned()
}

/// Read until `needle` has arrived (or the connection ends). Returns what was read.
fn read_until(c: &mut TcpStream, needle: &str) -> String {
    let mut all = Vec::new();
    let mut buf = [0u8; 16384];
    while !String::from_utf8_lossy(&all).contains(needle) {
        match c.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => all.extend_from_slice(&buf[..n]),
        }
    }
    String::from_utf8_lossy(&all).into_owned()
}

/// What arrives within `wait`, without waiting for the connection to end.
fn read_for(c: &mut TcpStream, wait: Duration) -> String {
    let until = Instant::now() + wait;
    let mut all = Vec::new();
    let mut buf = [0u8; 16384];
    while let Some(left) = until.checked_duration_since(Instant::now()).filter(|d| !d.is_zero()) {
        c.set_read_timeout(Some(left)).unwrap();
        match c.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => all.extend_from_slice(&buf[..n]),
            Err(_) => break,
        }
    }
    c.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    String::from_utf8_lossy(&all).into_owned()
}

/// How long until the server closes the connection, and what it sent before. `None` when it
/// is still open after `within`.
fn closed_within(c: &mut TcpStream, within: Duration) -> Option<(Duration, String)> {
    let t = Instant::now();
    let mut all = Vec::new();
    let mut buf = [0u8; 4096];
    while let Some(left) = within.checked_sub(t.elapsed()).filter(|d| !d.is_zero()) {
        c.set_read_timeout(Some(left)).unwrap();
        match c.read(&mut buf) {
            Ok(0) => return Some((t.elapsed(), String::from_utf8_lossy(&all).into_owned())),
            Ok(n) => all.extend_from_slice(&buf[..n]),
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => return None,
            Err(_) => return Some((t.elapsed(), String::from_utf8_lossy(&all).into_owned())),
        }
    }
    None
}

fn status(response: &str) -> u16 {
    response.strip_prefix("HTTP/1.1 ").and_then(|r| r.get(..3)).and_then(|s| s.parse().ok()).unwrap_or(0)
}

fn eventually(what: &str, secs: u64, mut check: impl FnMut() -> bool) {
    let until = Instant::now() + Duration::from_secs(secs);
    while !check() {
        assert!(Instant::now() < until, "timed out waiting until {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

const ADA: &str = "x-kumi-actor: 1:user\r\n";
const GRACE: &str = "x-kumi-actor: 2:user\r\n";
const JSON: &str = "content-type: application/json\r\n";

/// Add a line to one of Ada's draft invoices: a write its live page watches.
fn add_line(s: &Server, invoice: u32) {
    let all = s.request("POST", &format!("/invoices/{invoice}/lines"), &format!("{ADA}{JSON}"), r#"{"description":"More","quantity":1,"unit_price":100}"#);
    assert_eq!(status(&all), 200, "{all}");
}

// ---------------------------------------------------------------- live streams

#[test]
fn a_live_stream_is_given_only_to_a_caller_the_page_accepts() {
    let s = start("auth", &[]);
    // The listener, and what the server keeps for itself.
    #[cfg(target_os = "linux")]
    let sockets = || {
        let fds = std::fs::read_dir(format!("/proc/{}/fd", s.child.id())).unwrap();
        fds.flatten().filter(|f| std::fs::read_link(f.path()).is_ok_and(|to| to.to_string_lossy().starts_with("socket:"))).count()
    };
    #[cfg(target_os = "linux")]
    let at_start = sockets();
    // Nobody signed in: the page needs a user, so there is no stream. Before, there was one.
    let (_c, head) = s.stream("/invoices/1", "connection: close\r\n");
    assert!(status(&head) == 401 && !head.contains("text/event-stream"), "{head}");
    assert!(
        s.raw(b"GET /invoices/1 HTTP/1.1\r\nhost: localhost\r\nconnection: close\r\naccept: text/event-stream\r\n\r\n").contains(r#""error":"unauthorized""#)
    );
    // Signed in, but the invoice is someone else's: the script's own answer.
    let (_c, head) = s.stream("/invoices/1", &format!("{GRACE}connection: close\r\n"));
    assert_eq!(status(&head), 404, "{head}");
    // Input that breaks a rule, and a row that is not there (which would never have fired).
    assert_eq!(status(&s.stream("/invoices/0", &format!("{ADA}connection: close\r\n")).1), 422);
    assert_eq!(status(&s.stream("/invoices/999999999", &format!("{ADA}connection: close\r\n")).1), 404);
    // HEAD says what a GET would, and opens nothing.
    let all = s.raw(b"HEAD /invoices/1 HTTP/1.1\r\nhost: localhost\r\nconnection: close\r\naccept: text/event-stream\r\n\r\n");
    assert!(status(&all) == 401 && all.ends_with("\r\n\r\n"), "{all}");
    // A stream is asked for without a body: one that comes with a megabyte to hold on to is refused.
    let body = "x".repeat(100_000);
    let all = s.raw(
        format!(
            "GET /invoices/1 HTTP/1.1\r\nhost: localhost\r\nconnection: close\r\naccept: text/event-stream\r\n{ADA}content-length: {}\r\n\r\n{body}",
            body.len()
        )
        .as_bytes(),
    );
    assert_eq!(status(&all), 400, "{}", &all[..all.len().min(300)]);

    // The owner gets the stream. After the line that says it is open, nothing is sent until
    // something changes, and then the page is.
    let mut mine = s.open("/invoices/1", ADA);
    assert_eq!(read_for(&mut mine, Duration::from_millis(400)), "");
    add_line(&s, 1);
    assert!(read_until(&mut mine, "\n\n").contains("event: html\ndata: "));
    // None of the refused requests left a stream behind.
    #[cfg(target_os = "linux")]
    {
        let now = sockets();
        assert!(now <= at_start + 1, "one stream more than the {at_start} sockets of an idle server, not {now}");
    }
}

#[cfg(target_os = "linux")]
#[test]
fn live_streams_cannot_use_up_the_room_for_ordinary_connections() {
    // 160 descriptors: 80 are kept for the database and the server's own files, and of the
    // other 80 a quarter is for live streams. Before, streams could take all 80.
    let s = start_with("budget", &[("KUMI_MAX_LIVE_PER_CALLER", "off")], Some(160));
    let mut streams = Vec::new();
    let refused = loop {
        let (c, head) = s.stream("/invoices/1", &format!("{ADA}connection: close\r\n"));
        if status(&head) != 200 || streams.len() > 100 {
            break head;
        }
        streams.push(c);
    };
    assert_eq!(streams.len(), 20, "{refused}");
    assert!(status(&refused) == 503 && refused.contains("retry-after: 5"), "{refused}");
    assert!(read_to_close(&mut s.stream("/invoices/1", &format!("{ADA}connection: close\r\n")).0).is_empty());
    // With every stream taken, forty connections in the middle of a request are all held, and
    // one more request is served.
    let mut busy: Vec<TcpStream> = (0..40)
        .map(|_| {
            let mut c = s.connect();
            c.write_all(b"POST /login HTTP/1.1\r\nhost: localhost\r\ncontent-length: 10\r\n\r\n12345").unwrap();
            c
        })
        .collect();
    std::thread::sleep(Duration::from_millis(500));
    for c in &mut busy {
        c.set_read_timeout(Some(Duration::from_millis(20))).unwrap();
        let mut buf = [0u8; 64];
        let got = c.read(&mut buf);
        assert!(got.is_err(), "a connection was turned away: {:?}", got.map(|n| String::from_utf8_lossy(&buf[..n]).into_owned()));
    }
    assert_eq!(status(&s.request("GET", "/static/app.css", "", "")), 200);
    // The streams still work.
    add_line(&s, 1);
    assert!(read_until(&mut streams[19], "\n\n").contains("event: html"));
    // A stream that is given up makes room for another.
    streams.truncate(10);
    eventually("a closed stream's place is free again", 5, || status(&s.stream("/invoices/1", &format!("{ADA}connection: close\r\n")).1) == 200);
}

#[test]
fn one_caller_gets_a_bounded_number_of_live_streams() {
    let s = start("percaller", &[("KUMI_MAX_LIVE_PER_CALLER", "3"), ("KUMI_MAX_LIVE", "5")]);
    let mut ada: Vec<TcpStream> = (0..3).map(|_| s.open("/invoices/1", ADA)).collect();
    // Ada's fourth is refused; that is her limit, not the server's.
    let (mut c, head) = s.stream("/invoices/2", &format!("{ADA}connection: close\r\n"));
    let all = head + &read_to_close(&mut c);
    assert!(status(&all) == 429 && all.contains(r#""error":"too_many_live_pages_per_caller""#) && all.contains("retry-after: 5"), "{all}");
    // Grace has her own count, until the server as a whole is full.
    let _grace: Vec<TcpStream> = (0..2).map(|_| s.open("/invoices/3", GRACE)).collect();
    let (mut c, head) = s.stream("/invoices/3", &format!("{GRACE}connection: close\r\n"));
    let all = head + &read_to_close(&mut c);
    assert!(status(&all) == 503 && all.contains(r#""error":"too_many_live_pages""#), "{all}");
    // The page itself still loads for both.
    assert_eq!(status(&s.request("GET", "/invoices/1", &format!("{ADA}accept: text/html\r\n"), "")), 200);
    // When one of Ada's goes away she may open another.
    ada.pop();
    ada.pop();
    eventually("Ada has room again", 5, || status(&s.stream("/invoices/2", &format!("{ADA}connection: close\r\n")).1) == 200);
}

#[test]
fn a_live_stream_ends_after_its_lifetime_and_opening_it_again_is_cheap() {
    let s = start("lifetime", &[("KUMI_LIVE_LIFETIME", "2"), ("KUMI_CALL_LOG", "1")]);
    let mut c = s.open("/invoices/1", ADA);
    // Before, a stream had no end. Now the server closes it, telling the client not to wait long.
    let (after, sent) = closed_within(&mut c, Duration::from_secs(8)).expect("the stream must end");
    assert!(after >= Duration::from_millis(1500) && after <= Duration::from_secs(5), "{after:?}");
    assert_eq!(sent, "retry: 1000\n\n");
    // Opening it again: one run of the page, a head, the line that says it is open, and silence. No page is sent along.
    let t = Instant::now();
    let mut c = s.open("/invoices/1", ADA);
    assert!(t.elapsed() < Duration::from_secs(1), "{:?}", t.elapsed());
    assert_eq!(read_for(&mut c, Duration::from_millis(300)), "");
    // It works like the first, and ends like the first.
    add_line(&s, 1);
    assert!(read_until(&mut c, "\n\n").contains("event: html"));
    assert!(closed_within(&mut c, Duration::from_secs(8)).is_some());
    // Each opening ran the page once, and the change rendered it once.
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(int(&mut s.db(), "SELECT COUNT(*) FROM kumi_calls WHERE script = 'invoices/show'"), 3);
}

#[test]
fn a_stream_ends_when_its_actor_signs_out_or_the_session_runs_out() {
    let s = start("signout", &[]);
    let login = s.request("POST", "/login", JSON, r#"{"email":"ada@example.com","password":"invoicing-demo"}"#);
    let cookie = login.lines().find_map(|l| l.strip_prefix("set-cookie: ")).and_then(|c| c.split(';').next()).expect("a session cookie").to_string();
    let as_ada = format!("cookie: {cookie}\r\n");
    let mut first = s.open("/invoices/1", &as_ada);
    let mut second = s.open("/invoices/2", &as_ada);
    let mut grace = s.open("/invoices/3", GRACE);
    assert_eq!(read_for(&mut first, Duration::from_millis(300)), "");
    // Signing out ends every stream opened as that actor, and nobody else's.
    assert_eq!(status(&s.request("POST", "/logout", &format!("{as_ada}{JSON}"), "{}")), 200);
    assert!(closed_within(&mut first, Duration::from_secs(4)).is_some(), "a stream outlived its sign-out");
    assert!(closed_within(&mut second, Duration::from_secs(4)).is_some());
    assert!(closed_within(&mut grace, Duration::from_millis(1500)).is_none());

    // A session that runs out ends its stream too. The cookie is signed here with the secret
    // development mode uses, to run out in three seconds.
    let until = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64 + 3000;
    let body = format!("1.user.{until}");
    let signed = format!("{body}.{}", kumi_rt::sha::hex(&kumi_rt::sha::hmac(b"dev-secret-not-for-production", body.as_bytes())));
    let mut c = s.open("/invoices/1", &format!("cookie: kumi_session={signed}\r\n"));
    let (after, _) = closed_within(&mut c, Duration::from_secs(8)).expect("the stream outlived its session");
    assert!(after >= Duration::from_secs(2), "{after:?}");
    // And it cannot be opened again with that cookie.
    assert_eq!(status(&s.stream("/invoices/1", &format!("cookie: kumi_session={signed}\r\nconnection: close\r\n")).1), 401);
}

#[test]
fn streams_that_show_the_same_page_share_one_render_however_they_were_asked_for() {
    let s = start("samepage", &[("KUMI_CALL_LOG", "1")]);
    // Twelve streams on one invoice, each with a query string of its own that the page does not read.
    let mut streams: Vec<TcpStream> = (0..12).map(|i| s.open(&format!("/invoices/1?junk={i}&also={}", "x".repeat(i)), ADA)).collect();
    let mut other = s.open("/invoices/2", ADA);
    let shown = |s: &Server| {
        // The call log is written about a second after a call.
        std::thread::sleep(Duration::from_millis(1600));
        int(&mut s.db(), "SELECT COUNT(*) FROM kumi_calls WHERE script = 'invoices/show'")
    };
    let before = shown(&s);
    add_line(&s, 1);
    let pages: Vec<String> = streams.iter_mut().map(|c| read_until(c, "\n\n")).collect();
    assert!(pages.iter().all(|p| p.contains("event: html") && p == &pages[0]), "every stream gets the same page");
    // One render for all twelve. Before, it was twelve: one per query string.
    assert_eq!(shown(&s) - before, 1);
    assert_eq!(before, 13, "and one run for each stream when it was opened");
    // A stream with another input is another page, and was not touched.
    assert_eq!(read_for(&mut other, Duration::from_millis(200)), "");
}

// ---------------------------------------------------------------- paths and input

#[test]
fn a_path_means_the_same_to_a_proxy_and_to_the_server() {
    let s = start("paths", &[]);
    let get =
        |target: &str, headers: &str| status(&s.raw(format!("GET {target} HTTP/1.1\r\nhost: localhost\r\nconnection: close\r\n{headers}\r\n").as_bytes()));
    assert_eq!(get("/static/app.css", ""), 200);
    assert_eq!(get("/invoices/1", ADA), 200);
    assert_eq!(get("/_kumi/data", ""), 200, "the dashboard is open under KUMI_DEV on a loopback address");
    // An escaped slash is not a path separator: none of these reach what the plain path reaches.
    for target in ["/static%2Fapp.css", "/static%2fapp.css", "/invoices%2F1", "/_kumi%2Fdata", "/_kumi%2F", "/%2Fstatic/app.css"] {
        assert_eq!(get(target, ADA), 400, "{target}");
    }
    // Neither is anything else a proxy and the server could read differently.
    for target in [
        "/static%5Capp.css",
        "/static\\app.css",
        "/static/app.css%00",
        "/static/%00/app.css",
        "/invoices/../static/app.css",
        "/invoices/%2e%2e/static/app.css",
        "/static/./app.css",
        "//static/app.css",
        "/static//app.css",
        "/static/app.css#x",
        "/static/app%zz.css",
        "/static/app.css%",
    ] {
        assert_eq!(get(target, ADA), 400, "{target}");
    }
    // A whole URL as the target: the path begins right after the host, never later, and the
    // host is the one the request is for.
    let whole = |target: &str, host: &str| status(&s.raw(format!("GET {target} HTTP/1.1\r\nhost: {host}\r\nconnection: close\r\n\r\n").as_bytes()));
    assert_eq!(whole("http://localhost/static/app.css", "localhost"), 200);
    assert_eq!(whole("http://localhost?next=/static/app.css", "localhost"), get("/", ""), "the path is /, not what the query string holds");
    assert_ne!(get("/", ""), 200);
    assert_eq!(whole("http://localhost#/static/app.css", "localhost"), 400);
    assert_eq!(whole("http://elsewhere.example/static/app.css", "localhost"), 400);
    assert_eq!(whole("http://localhost/static%2Fapp.css", "localhost"), 400);
    assert_eq!(whole("*", "localhost"), 400);
    // What is escaped inside one segment still arrives decoded, and the server is unharmed.
    assert_eq!(get("/static/app%2Ecss", ""), 200);
    assert_eq!(get("/static/app.css", ""), 200);
}

#[test]
fn text_input_with_a_zero_byte_or_a_control_character_is_invalid() {
    let s = start("zero", &[]);
    let create = |headers: &str, body: &str| s.request("POST", "/customers", &format!("{ADA}{headers}"), body);
    let form = "content-type: application/x-www-form-urlencoded\r\n";
    // Before, these were stored (and on PostgreSQL a database error, a 500 and a log line each).
    for body in [
        r#"{"name":"Zero\u0000Byte","email":"z@example.com"}"#,
        r#"{"name":"Bell\u0007","email":"z@example.com"}"#,
        r#"{"name":"ok","email":"a\u0000@example.com"}"#,
    ] {
        let all = create(JSON, body);
        assert!(status(&all) == 422 && all.contains(r#""error":"invalid""#), "{body}: {all}");
    }
    for body in ["name=Zero%00Byte&email=z%40example.com", "name=Esc%1B&email=z%40example.com"] {
        let all = create(form, body);
        assert!(status(&all) == 422 && all.contains(r#""error":"invalid""#), "{body}: {all}");
    }
    // The same field in a query string.
    let all = s.request("POST", "/customers?name=Q%00&email=q%40example.com", ADA, "");
    assert!(status(&all) == 422 && all.contains(r#""detail":"name: must be text""#), "{all}");
    assert_eq!(int(&mut s.db(), "SELECT COUNT(*) FROM customers WHERE owner_id = 1"), 2, "nothing was stored");
    assert!(!s.log().contains("\"source\":\"database\""), "{}", s.log());
    // Tab and line breaks are text.
    let all = create(JSON, r#"{"name":"Two\tWords\nTwo lines","email":"t@example.com"}"#);
    assert_eq!(status(&all), 200, "{all}");
    let all = create(form, "name=Form%09Tab&email=f%40example.com");
    assert_eq!(status(&all), 200, "{all}");
    // A form of a megabyte of empty fields is refused as a whole, not turned into half a million strings.
    let all = create(form, &"a&".repeat(400_000));
    assert!(status(&all) == 400 && all.contains("more than 1000 fields"), "{}", &all[..all.len().min(400)]);
}

#[test]
fn a_request_that_cannot_be_read_is_a_bad_request_not_an_invalid_field() {
    let s = start("unreadable", &[]);
    let create = |body: &str| s.request("POST", "/customers", &format!("{ADA}{JSON}"), body);
    // Cut off in the middle: this is not about any field, and no field is named.
    let all = create(r#"{"name":"#);
    assert!(status(&all) == 400 && all.contains(r#""error":"bad_request""#) && all.contains("the request body is not valid JSON"), "{all}");
    let all = create(r#"["name"]"#);
    assert!(status(&all) == 400 && all.contains("the request body must be a JSON object"), "{all}");
    // A body that can be read with a field that is wrong stays what it was.
    let all = create(r#"{"name":7,"email":"a@example.com"}"#);
    assert!(status(&all) == 422 && all.contains(r#""error":"invalid""#), "{all}");
    assert_eq!(int(&mut s.db(), "SELECT COUNT(*) FROM customers WHERE owner_id = 1"), 2, "nothing was stored");
}

#[test]
fn the_development_header_needs_a_loopback_host_name() {
    let s = start("devheader", &[]);
    let page = |host: &str| {
        status(&s.raw(format!("GET /invoices/1 HTTP/1.1\r\nhost: {host}\r\nconnection: close\r\naccept: application/json\r\n{ADA}\r\n").as_bytes()))
    };
    let port = s.addr.rsplit(':').next().unwrap();
    for host in ["localhost", &format!("localhost:{port}"), &format!("127.0.0.1:{port}"), &format!("[::1]:{port}")] {
        assert_eq!(page(host), 200, "{host}");
    }
    // A page on another site that points a name of its own at 127.0.0.1 reaches this server
    // under that name. Before, the header made it any actor it liked.
    for host in ["attacker.example", &format!("attacker.example:{port}"), "localhost.attacker.example", &format!("127.0.0.1.attacker.example:{port}"), "t"] {
        assert_eq!(page(host), 401, "{host}");
    }
    // The same for a write and for a live stream.
    let all = s.raw(
        format!(
            "POST /customers HTTP/1.1\r\nhost: attacker.example\r\nconnection: close\r\n{JSON}{ADA}content-length: 40\r\n\r\n{}",
            r#"{"name":"Mallory","email":"m@e.example"}"#
        )
        .as_bytes(),
    );
    assert_eq!(status(&all), 401, "{all}");
    let all = s.raw(format!("GET /invoices/1 HTTP/1.1\r\nhost: attacker.example\r\nconnection: close\r\naccept: text/event-stream\r\n{ADA}\r\n").as_bytes());
    assert_eq!(status(&all), 401, "{all}");
    // A session cookie is not affected: it works under whatever name the app is served.
    let login = s.raw(
        format!(
            "POST /login HTTP/1.1\r\nhost: app.example\r\nconnection: close\r\n{JSON}content-length: 55\r\n\r\n{}",
            r#"{"email":"ada@example.com","password":"invoicing-demo"}"#
        )
        .as_bytes(),
    );
    let cookie = login.lines().find_map(|l| l.strip_prefix("set-cookie: ")).and_then(|c| c.split(';').next()).expect("a session cookie").to_string();
    let all =
        s.raw(format!("GET /invoices/1 HTTP/1.1\r\nhost: app.example\r\nconnection: close\r\naccept: application/json\r\ncookie: {cookie}\r\n\r\n").as_bytes());
    assert_eq!(status(&all), 200, "{all}");
}

#[test]
fn pages_say_where_forms_may_post_and_what_the_base_address_is() {
    let s = start("csp", &[]);
    let all = s.request("GET", "/login", "accept: text/html\r\n", "");
    let policy = all.lines().find_map(|l| l.strip_prefix("content-security-policy: ")).unwrap_or_default();
    assert!(policy.contains("default-src 'self'") && policy.contains("base-uri 'none'") && policy.contains("form-action 'self'"), "{all}");
}

// ---------------------------------------------------------------- the probe app

/// A small app with hand-written handlers, for what the example app has no script for.
mod probe {
    use kumi_rt::http::{Fields, Req, Resp};
    use kumi_rt::run::{Actor, Env};
    use kumi_rt::server::{App, Handled, Route, Seg};
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// How often the feed page was rendered.
    static FEEDS: AtomicUsize = AtomicUsize::new(0);

    fn done(status: u16, body: String, code: Option<&'static str>) -> Handled {
        let resp = if body.starts_with('<') { Resp::html(status, body) } else { Resp::json(status, body) };
        Handled { resp, session: None, cookies: Vec::new(), queued: false, code }
    }

    fn param(req: &Req, name: &str) -> i64 {
        req.params.iter().find(|(k, _)| *k == name).and_then(|(_, v)| v.parse().ok()).unwrap_or(0)
    }

    /// Sleep in the middle of a transaction: `write` says whether it is a write transaction
    /// that stores a note before and after the sleep.
    fn sleep(env: &mut Env, ms: i64, write: bool) -> Handled {
        let run = (|| {
            env.conn.begin(write)?;
            if write {
                env.conn.exec("INSERT INTO notes (body) VALUES ('before the sleep')", &[])?;
            } else {
                env.conn.query("SELECT COUNT(*) FROM notes", &[])?;
            }
            std::thread::sleep(std::time::Duration::from_millis(ms as u64));
            if write {
                env.conn.exec("INSERT INTO notes (body) VALUES ('after the sleep')", &[])?;
            } else {
                env.conn.query("SELECT COUNT(*) FROM notes", &[])?;
            }
            env.conn.commit()
        })();
        match run {
            Ok(()) => done(200, format!("{{\"slept\":{ms}}}"), None),
            Err(e) => {
                let _ = env.conn.rollback();
                done(500, format!("{{\"error\":\"internal\",\"detail\":{:?}}}", e.0), Some("internal"))
            }
        }
    }

    fn nap(env: &mut Env, req: &Req, _actor: Option<Actor>) -> Handled {
        sleep(env, param(req, "ms"), false)
    }

    fn slow_write(env: &mut Env, req: &Req, _actor: Option<Actor>) -> Handled {
        sleep(env, param(req, "ms"), true)
    }

    fn fast(_env: &mut Env, _req: &Req, _actor: Option<Actor>) -> Handled {
        done(200, format!("{{\"feeds\":{}}}", FEEDS.load(Ordering::SeqCst)), None)
    }

    fn add(env: &mut Env, req: &Req, _actor: Option<Actor>) -> Handled {
        let body = Fields::from_req(req).ok().and_then(|f| f.text("body").ok().flatten()).unwrap_or_default();
        let stored = (|| {
            env.conn.begin(true)?;
            if body == "touch" {
                // A change to the table that changes nothing a page shows: every note is written again as it is.
                env.conn.exec("UPDATE notes SET body = body", &[])?;
            } else {
                env.conn.exec("INSERT INTO notes (body) VALUES (?1)", &[kumi_rt::db::Val::from(body.as_str())])?;
            }
            env.conn.commit()
        })();
        match stored {
            Ok(()) => done(200, "{\"added\":true}".into(), None),
            Err(_) => {
                let _ = env.conn.rollback();
                done(500, "{\"error\":\"internal\"}".into(), Some("internal"))
            }
        }
    }

    /// A public live page: how many notes there are, with one text input. It stops rendering
    /// once a note says `closed`.
    fn feed(env: &mut Env, req: &Req, _actor: Option<Actor>) -> Handled {
        let tag = match Fields::from_req(req).map_err(|_| ()).and_then(|f| f.text("tag").map_err(|_| ())) {
            Ok(tag) => tag.unwrap_or_default(),
            Err(()) => return done(422, "{\"error\":\"invalid\"}".into(), Some("invalid")),
        };
        FEEDS.fetch_add(1, Ordering::SeqCst);
        let read = (|| {
            env.conn.begin(false)?;
            let rows = env.conn.query("SELECT COUNT(*), COALESCE(SUM(body = 'closed'), 0) FROM notes", &[])?;
            env.conn.commit()?;
            Ok::<_, kumi_rt::db::DbError>(rows)
        })();
        match read.as_deref() {
            Ok([row]) if row[1] == kumi_rt::db::Val::Int(0) => done(200, format!("<main data-live>{:?} notes for {tag}</main>", row[0]), None),
            Ok(_) => done(404, "{\"error\":\"not_found\"}".into(), Some("not_found")),
            Err(_) => {
                let _ = env.conn.rollback();
                done(500, "{\"error\":\"internal\"}".into(), Some("internal"))
            }
        }
    }

    /// A live page for admins only.
    fn board(env: &mut Env, req: &Req, actor: Option<Actor>) -> Handled {
        match actor {
            None => done(401, "{\"error\":\"unauthorized\"}".into(), Some("unauthorized")),
            Some(a) if a.role != "admin" => done(403, "{\"error\":\"forbidden\"}".into(), Some("forbidden")),
            Some(_) => feed(env, req, None),
        }
    }

    /// A live page for admins and editors that shows every caller with the same role the
    /// same, and is long enough for a change to be worth a patch.
    fn wall(env: &mut Env, _req: &Req, actor: Option<Actor>) -> Handled {
        let role = match actor {
            None => return done(401, "{\"error\":\"unauthorized\"}".into(), Some("unauthorized")),
            Some(a) if a.role != "admin" && a.role != "editor" => return done(403, "{\"error\":\"forbidden\"}".into(), Some("forbidden")),
            Some(a) => a.role,
        };
        FEEDS.fetch_add(1, Ordering::SeqCst);
        // For the test of a write that lands while the page is being rendered: the render
        // has begun (it is counted) and takes this long before it reads.
        if let Some(ms) = std::env::var("KUMI_HARDENING_WALL_NAP").ok().and_then(|v| v.parse().ok()) {
            std::thread::sleep(std::time::Duration::from_millis(ms));
        }
        let read = (|| {
            env.conn.begin(false)?;
            let rows = env.conn.query("SELECT COUNT(*), COALESCE(SUM(body = 'closed'), 0), COALESCE(MAX(body), '') FROM notes", &[])?;
            env.conn.commit()?;
            Ok::<_, kumi_rt::db::DbError>(rows)
        })();
        match read.as_deref() {
            Ok([row]) if row[1] == kumi_rt::db::Val::Int(0) => {
                let last = if let kumi_rt::db::Val::Text(t) = &row[2] { t.to_string() } else { String::new() };
                // For the test of a page too large to be kept: this many more rows.
                let more = std::env::var("KUMI_HARDENING_WALL_ROWS").ok().and_then(|v| v.parse().ok()).unwrap_or(0);
                let rows: String = (0..20 + more).map(|i| format!("<li>row {i}</li>\n")).collect();
                done(200, format!("<main data-live>\n<h1>for every {role}</h1>\n<p>{:?} notes</p>\n<ul>\n{rows}</ul>\n<p>{last}</p>\n</main>\n", row[0]), None)
            }
            Ok(_) => done(404, "{\"error\":\"not_found\"}".into(), Some("not_found")),
            Err(_) => {
                let _ = env.conn.rollback();
                done(500, "{\"error\":\"internal\"}".into(), Some("internal"))
            }
        }
    }

    fn notes(_req: &Req, _actor: Option<&Actor>) -> Vec<String> {
        vec!["notes".to_string()]
    }

    pub static APP: App = App {
        name: "probe",
        database: "sqlite",
        schema: "CREATE TABLE notes (id INTEGER PRIMARY KEY, body TEXT NOT NULL);",
        migrations: &[],
        routes: &[
            Route {
                method: "GET",
                path: &[Seg::Lit("nap"), Seg::Param("ms")],
                script: "probe/nap",
                actor: "public",
                doc: "",
                handle: nap,
                live: None,
                shared: false,
            },
            Route {
                method: "POST",
                path: &[Seg::Lit("slow"), Seg::Param("ms")],
                script: "probe/slow_write",
                actor: "public",
                doc: "",
                handle: slow_write,
                live: None,
                shared: false,
            },
            Route { method: "GET", path: &[Seg::Lit("fast")], script: "probe/fast", actor: "public", doc: "", handle: fast, live: None, shared: false },
            Route { method: "POST", path: &[Seg::Lit("notes")], script: "probe/add", actor: "public", doc: "", handle: add, live: None, shared: false },
            Route { method: "GET", path: &[Seg::Lit("feed")], script: "probe/feed", actor: "public", doc: "", handle: feed, live: Some(notes), shared: false },
            Route {
                method: "GET",
                path: &[Seg::Lit("board")],
                script: "probe/board",
                actor: "role:admin",
                doc: "",
                handle: board,
                live: Some(notes),
                shared: false,
            },
            Route {
                method: "GET",
                path: &[Seg::Lit("wall")],
                script: "probe/wall",
                actor: "role:admin|editor",
                doc: "",
                handle: wall,
                live: Some(notes),
                shared: true,
            },
        ],
        jobs: &[],
        watch: &[("notes", &[])],
        statics: &[],
        error_page: None,
    };
}

/// Not a test of its own: the probe tests start this test binary again with
/// `KUMI_HARDENING_SERVE` set, and then this function is the server.
#[test]
#[ignore = "the server side of the probe app"]
fn serve_probe() {
    if std::env::var("KUMI_HARDENING_SERVE").is_ok()
        && let Err(e) = kumi_rt::server::serve(&probe::APP)
    {
        eprintln!("serve: {e}");
        std::process::exit(1);
    }
}

fn start_probe(name: &str, env: &[(&str, &str)]) -> Server {
    let mut cmd = Command::new(std::env::current_exe().unwrap());
    cmd.args(["--exact", "hardening::serve_probe", "--ignored", "--nocapture"]).env("KUMI_HARDENING_SERVE", "1").env_remove("KUMI_SEED");
    launch(cmd, name, env)
}

/// How often the probe's feed page has been rendered.
fn feeds(s: &Server) -> i64 {
    let all = s.request("GET", "/fast", "", "");
    all.rsplit("\"feeds\":").next().and_then(|n| n.trim_end_matches('}').parse().ok()).unwrap_or_else(|| panic!("{all}"))
}

fn add_note(s: &Server, body: &str) {
    let all = s.request("POST", "/notes", JSON, &format!("{{\"body\":{body:?}}}"));
    assert_eq!(status(&all), 200, "{all}");
}

#[test]
fn a_call_that_runs_past_the_deadline_is_answered_and_does_not_commit() {
    let s = start_probe("deadline", &[("KUMI_RUN_TIMEOUT", "1"), ("KUMI_CONCURRENCY", "2"), ("KUMI_MAX_ABANDONED", "2")]);
    assert_eq!(status(&s.request("GET", "/nap/10", "", "")), 200);
    // A write that sleeps for three seconds in the middle. Before, the client waited the
    // three seconds and got a 200. Now it is told after about one, and nothing is stored.
    let t = Instant::now();
    let all = s.request("POST", "/slow/3000", "", "");
    let took = t.elapsed();
    assert!(status(&all) == 504 && all.contains(r#""error":"run_timeout""#) && all.contains("connection: close"), "{all}");
    assert!(took >= Duration::from_millis(900) && took < Duration::from_millis(2800), "{took:?}");
    // A browser gets a page instead of JSON.
    let page = s.request("POST", "/slow/2500", "accept: text/html\r\n", "");
    assert!(status(&page) == 504 && page.contains("<h1") && page.contains("Nothing was saved"), "{page}");
    // Both scripts have returned by now, into a connection that refused the rest of their work.
    std::thread::sleep(Duration::from_millis(2600));
    assert_eq!(int(&mut s.db(), "SELECT COUNT(*) FROM notes"), 0, "an abandoned call must not commit");
    let log = s.log();
    let lines: Vec<&str> = log.lines().filter(|l| l.contains("still running after")).collect();
    assert_eq!(lines.len(), 2, "one line per abandoned call: {log}");
    assert!(lines.iter().all(|l| l.contains("\"script\":\"probe/slow_write\"") && l.contains("KUMI_RUN_TIMEOUT")), "{log}");
    // The server is none the worse: the same script runs again, and its write is stored.
    assert_eq!(status(&s.request("POST", "/slow/10", "", "")), 200);
    assert_eq!(int(&mut s.db(), "SELECT COUNT(*) FROM notes"), 2);
}

#[test]
fn scripts_that_hang_do_not_take_the_server_down() {
    let s = start_probe("hang", &[("KUMI_RUN_TIMEOUT", "1"), ("KUMI_CONCURRENCY", "2"), ("KUMI_MAX_ABANDONED", "2")]);
    // Two calls that will sleep for seven seconds take both slots.
    let stuck: Vec<TcpStream> = (0..2)
        .map(|_| {
            let mut c = s.connect();
            c.write_all(b"GET /nap/7000 HTTP/1.1\r\nhost: localhost\r\nconnection: close\r\n\r\n").unwrap();
            c
        })
        .collect();
    let began = Instant::now();
    std::thread::sleep(Duration::from_millis(2600));
    // Both have been abandoned, so their slots are free: another script answers at once.
    // Before, it waited behind them until they were done.
    let t = Instant::now();
    assert_eq!(status(&s.request("GET", "/fast", "", "")), 200);
    assert!(t.elapsed() < Duration::from_millis(700), "{:?}", t.elapsed());
    for mut c in stuck {
        let all = read_to_close(&mut c);
        assert!(status(&all) == 504 && all.contains(r#""error":"run_timeout""#), "{all}");
    }
    // Two abandoned calls to that script are still out, which is the most allowed: a third
    // is refused at once instead of joining them.
    let t = Instant::now();
    let all = s.request("GET", "/nap/7000", "", "");
    assert!(status(&all) == 503 && all.contains(r#""error":"script_stuck""#) && all.contains("retry-after: 30"), "{all}");
    assert!(t.elapsed() < Duration::from_millis(500), "{:?}", t.elapsed());
    assert_eq!(status(&s.request("GET", "/fast", "", "")), 200);
    assert!(began.elapsed() < Duration::from_secs(6), "the test must look before the sleepers return");
    // When they have returned, the script may be called again.
    eventually("the abandoned calls came back", 8, || status(&s.request("GET", "/nap/10", "", "")) == 200);
    assert_eq!(s.log().lines().filter(|l| l.contains("still running after")).count(), 2, "{}", s.log());
}

#[test]
fn a_public_live_page_is_bounded_per_address_and_shares_renders_by_input() {
    let s = start_probe("public", &[("KUMI_MAX_LIVE_PER_CALLER", "3")]);
    // Three streams from this address, each asking for the same page in its own words.
    let mut mine: Vec<TcpStream> = ["/feed?tag=a", "/feed?tag=a&x=1", "/feed?y=2&tag=a"].iter().map(|t| s.open(t, "")).collect();
    let (mut c, head) = s.stream("/feed?tag=a", "connection: close\r\n");
    let all = head + &read_to_close(&mut c);
    assert!(status(&all) == 429 && all.contains("too_many_live_pages_per_caller"), "{all}");
    // A proxy on this machine says who it is asking for: those callers have their own count.
    let via = |addr: &str| format!("x-forwarded-for: 203.0.113.50, {addr}\r\n");
    let mut theirs: Vec<TcpStream> = (0..3).map(|_| s.open("/feed?tag=b", &via("198.51.100.7"))).collect();
    assert_eq!(status(&s.stream("/feed?tag=b", &format!("{}connection: close\r\n", via("198.51.100.7"))).1), 429);
    let _third = s.open("/feed?tag=b", &via("198.51.100.8"));
    // One write: one render for the three streams with tag a, one for the four with tag b.
    let before = feeds(&s);
    add_note(&s, "first");
    for c in mine.iter_mut().chain(theirs.iter_mut()) {
        assert!(read_until(c, "\n\n").contains("data: <main data-live>Int(1) notes for "));
    }
    assert_eq!(feeds(&s) - before, 2);
    // A zero byte in the input never gets as far as a stream.
    assert_eq!(status(&s.stream("/feed?tag=%00", &format!("{}connection: close\r\n", via("198.51.100.9"))).1), 422);
}

#[test]
fn a_stream_ends_when_its_page_stops_rendering_and_a_role_is_checked_first() {
    let s = start_probe("ends", &[]);
    // The page for admins: nobody, and a user, get its error instead of a stream.
    assert_eq!(status(&s.stream("/board", "connection: close\r\n").1), 401);
    assert_eq!(status(&s.stream("/board", "x-kumi-actor: 5:user\r\nconnection: close\r\n").1), 403);
    let mut admin = s.open("/board", "x-kumi-actor: 9:admin\r\n");
    let mut public = s.open("/feed", "");
    add_note(&s, "one");
    assert!(read_until(&mut admin, "\n\n").contains("Int(1) notes"));
    assert!(read_until(&mut public, "\n\n").contains("Int(1) notes"));
    // From here the page answers 404: the streams end instead of staying open on a page that is gone.
    add_note(&s, "closed");
    assert!(closed_within(&mut admin, Duration::from_secs(4)).is_some());
    assert!(closed_within(&mut public, Duration::from_secs(4)).is_some());
    assert_eq!(status(&s.stream("/feed", "connection: close\r\n").1), 404);
}

// ---------------------------------------------------------------- the client

/// The script a live page loads, run in Node with stand-ins for the page, `EventSource` and
/// `fetch`. Skipped, saying so, when Node is not installed.
#[test]
fn the_live_client_catches_up_after_opening_and_opens_a_refused_stream_again() {
    const HARNESS: &str = r#"
const assert = require('assert');
let swaps = 0, html = '<p>old</p>';
const live = { get innerHTML() { return html; }, set innerHTML(v) { html = v; swaps++; } };
globalThis.document = { querySelector: (q) => (q === '[data-live]' ? live : null) };
globalThis.location = { pathname: '/invoices/1', search: '?a=1' };
globalThis.DOMParser = class {
  parseFromString(text) {
    const m = /<main data-live>([\s\S]*)<\/main>/.exec(text);
    return { querySelector: () => (m ? { innerHTML: m[1] } : null) };
  }
};
const sources = [];
globalThis.EventSource = class {
  constructor(url) { this.url = url; this.readyState = 0; this.handlers = {}; sources.push(this); }
  addEventListener(name, f) { this.handlers[name] = f; }
};
const fetches = [];
globalThis.fetch = (url, options) => new Promise((resolve, reject) => fetches.push({ url, options, resolve, reject }));
const timers = [];
globalThis.setTimeout = (f, ms) => { timers.push({ f, ms }); };
const page = (inner, more) => Object.assign({ ok: true, redirected: false, text: async () => `<html><main data-live>${inner}</main></html>` }, more);
const settle = () => new Promise((r) => setImmediate(r));

(async () => {
  eval(process.env.LIVE_JS);
  // One stream, for the page's own address.
  assert.strictEqual(sources.length, 1);
  assert.strictEqual(sources[0].url, '/invoices/1?a=1');
  assert.strictEqual(fetches.length, 0);

  // When the stream is open, the page is fetched once: it may have changed before the stream existed.
  sources[0].readyState = 1;
  sources[0].onopen();
  assert.strictEqual(fetches.length, 1);
  assert.strictEqual(fetches[0].url, '/invoices/1?a=1');
  assert.strictEqual(fetches[0].options.headers.accept, 'text/html');
  fetches[0].resolve(page('<p>changed meanwhile</p>'));
  await settle();
  assert.strictEqual(html, '<p>changed meanwhile</p>');

  // A push swaps the content; the same content again swaps nothing.
  sources[0].handlers.html({ data: '<html><main data-live><p>pushed</p></main></html>' });
  assert.strictEqual(html, '<p>pushed</p>');
  const before = swaps;
  sources[0].handlers.html({ data: '<html><main data-live><p>pushed</p></main></html>' });
  assert.strictEqual(swaps, before);

  // The browser opens an ended stream again by itself. The page is fetched again, and a push
  // that arrives while that fetch is under way is newer than it and wins.
  sources[0].onerror();
  assert.strictEqual(timers.length, 0, 'while the browser is reconnecting there is nothing to do');
  sources[0].onopen();
  assert.strictEqual(fetches.length, 2);
  sources[0].handlers.html({ data: '<html><main data-live><p>newest</p></main></html>' });
  fetches[1].resolve(page('<p>older than the push</p>'));
  await settle();
  assert.strictEqual(html, '<p>newest</p>');
  // A fetch that fails, or lands on another page, changes nothing.
  sources[0].onopen();
  fetches[2].reject(new Error('offline'));
  sources[0].onopen();
  fetches[3].resolve(page('<p>the login page</p>', { redirected: true }));
  await settle();
  assert.strictEqual(html, '<p>newest</p>');

  // A refused stream: the browser gives up. If the page still loads, a new stream is opened
  // after a pause, and the pause doubles while it keeps being refused.
  sources[0].readyState = 2;
  sources[0].onerror();
  assert.strictEqual(fetches.length, 5);
  fetches[4].resolve(page('<p>newest</p>'));
  await settle();
  assert.deepStrictEqual(timers.map((t) => t.ms), [1000]);
  timers[0].f();
  assert.strictEqual(sources.length, 2);
  sources[1].readyState = 2;
  sources[1].onerror();
  fetches[5].reject(new Error('the server is restarting'));
  await settle();
  assert.deepStrictEqual(timers.map((t) => t.ms), [1000, 2000]);
  timers[1].f();
  // Once a stream opens, the pause starts over.
  sources[2].readyState = 1;
  sources[2].onopen();
  fetches[6].resolve(page('<p>newest</p>'));
  await settle();
  sources[2].readyState = 2;
  sources[2].onerror();
  fetches[7].resolve(page('<p>newest</p>'));
  await settle();
  assert.deepStrictEqual(timers.map((t) => t.ms), [1000, 2000, 1000]);
  // If the page no longer loads for this caller (signed out: the login page comes back), it stops.
  timers[2].f();
  sources[3].readyState = 2;
  sources[3].onerror();
  fetches[8].resolve(page('<p>the login page</p>', { redirected: true }));
  await settle();
  assert.strictEqual(timers.length, 3);
  assert.strictEqual(sources.length, 4);
  console.log('ok');
})().catch((e) => { console.error(e); process.exit(1); });
"#;
    let run = Command::new("node").arg("-e").arg(HARNESS).env("LIVE_JS", kumi_rt::live::LIVE_JS).output();
    let out = match run {
        Ok(out) => out,
        Err(e) => {
            println!("skipped: Node is not installed, so the live client was not run ({e})");
            return;
        }
    };
    assert!(
        out.status.success() && String::from_utf8_lossy(&out.stdout).trim() == "ok",
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    // The server hands out exactly this script.
    let s = start("client", &[]);
    let all = s.request("GET", "/_kumi/live.js", "", "");
    assert!(status(&all) == 200 && all.ends_with(kumi_rt::live::LIVE_JS), "{all}");
}

#[test]
fn a_blank_value_is_a_field_left_out_in_a_form_and_a_value_in_json() {
    // The note of a new invoice may be left out; when given it is trimmed and must not be blank.
    let s = start("blank", &[]);
    let form = "content-type: application/x-www-form-urlencoded\r\naccept: application/json\r\n";
    let notes = |s: &Server| s.db().query("SELECT COALESCE(note, '<none>') FROM invoices ORDER BY id DESC LIMIT 1", &[]).unwrap();
    // A form cannot leave a field out: an empty one, and one of only spaces, is no note.
    for body in ["customer_id=1&note=", "customer_id=1&note=+++", "customer_id=1"] {
        let all = s.request("POST", "/invoices", &format!("{ADA}{form}"), body);
        assert_eq!(status(&all), 200, "{body}: {all}");
        assert_eq!(notes(&s), [[Val::Text("<none>".into())]], "{body}");
    }
    let all = s.request("POST", "/invoices", &format!("{ADA}{form}"), "customer_id=1&note=++kept++");
    assert_eq!(status(&all), 200, "{all}");
    assert_eq!(notes(&s), [[Val::Text("kept".into())]]);
    // JSON can leave it out, so a string that is there is a value: blank is refused, not ignored.
    let before = int(&mut s.db(), "SELECT COUNT(*) FROM invoices");
    for body in [r#"{"customer_id":1,"note":""}"#, r#"{"customer_id":1,"note":"   "}"#] {
        let all = s.request("POST", "/invoices", &format!("{ADA}{JSON}"), body);
        assert!(status(&all) == 422 && all.contains("note: must not be empty"), "{body}: {all}");
    }
    assert_eq!(int(&mut s.db(), "SELECT COUNT(*) FROM invoices"), before);
    for body in [r#"{"customer_id":1}"#, r#"{"customer_id":1,"note":null}"#] {
        let all = s.request("POST", "/invoices", &format!("{ADA}{JSON}"), body);
        assert_eq!(status(&all), 200, "{body}: {all}");
        assert_eq!(notes(&s), [[Val::Text("<none>".into())]], "{body}");
    }
}

// ---------------------------------------------------------------- one render for many, and patches

/// The data of one server-sent event: its `data:` lines joined with line feeds.
fn event_data(event: &str, name: &str) -> String {
    let body = event.rsplit_once(&format!("event: {name}\n")).unwrap_or_else(|| panic!("no {name} event in {event:?}")).1;
    let lines: Vec<&str> = body.trim_end_matches('\n').split('\n').map(|l| l.strip_prefix("data: ").unwrap_or_else(|| panic!("{l:?} in {event:?}"))).collect();
    lines.join("\n")
}

/// What the client script does with the data of a `patch` event.
fn apply_patch(page: &str, data: &str) -> String {
    let (old, d): (Vec<u16>, Vec<u16>) = (page.encode_utf16().collect(), data.encode_utf16().collect());
    let (mut out, mut kept, mut x) = (Vec::new(), 0, 0);
    while x < d.len() {
        let y = x + d[x..].iter().position(|c| *c == 10).unwrap();
        let n: Vec<usize> = String::from_utf16(&d[x..y]).unwrap().split(' ').map(|n| n.parse().unwrap()).collect();
        out.extend_from_slice(&old[kept..n[0]]);
        out.extend_from_slice(&d[y + 1..y + 1 + n[2]]);
        kept = n[0] + n[1];
        x = y + n[2] + 2;
    }
    out.extend_from_slice(&old[kept..]);
    String::from_utf16(&out).unwrap()
}

#[test]
fn a_page_that_shows_every_caller_the_same_is_rendered_once_for_all_who_watch_it() {
    let s = start_probe("wall", &[]);
    // Every caller is checked when their stream opens, whoever else is watching already.
    let mut admins: Vec<TcpStream> = (1..=3).map(|id| s.open("/wall", &format!("x-kumi-actor: {id}:admin\r\n"))).collect();
    assert_eq!(status(&s.stream("/wall", "connection: close\r\n").1), 401);
    assert_eq!(status(&s.stream("/wall", "x-kumi-actor: 5:user\r\nconnection: close\r\n").1), 403);
    let mut editor = s.open("/wall", "x-kumi-actor: 4:editor\r\n");
    // The page for admins only is not marked as the same for everyone: one render per caller.
    let mut boards: Vec<TcpStream> = (8..=9).map(|id| s.open("/board", &format!("x-kumi-actor: {id}:admin\r\n"))).collect();
    let opened = feeds(&s);
    assert_eq!(opened, 6, "each stream ran its page once to be let in");

    // One write. Three admins share one render, the editor has their own (another role is
    // another answer to "may this caller see it"), and the two on /board have one each.
    add_note(&s, "first");
    let mut pages: Vec<String> = admins.iter_mut().map(|c| event_data(&read_until(c, "\n\n"), "html")).collect();
    assert!(pages[0].contains("<h1>for every admin</h1>\n<p>Int(1) notes</p>") && pages.iter().all(|p| p == &pages[0]), "{pages:?}");
    let mut editors = event_data(&read_until(&mut editor, "\n\n"), "html");
    assert!(editors.contains("<h1>for every editor</h1>\n<p>Int(1) notes</p>"), "{editors}");
    for c in &mut boards {
        assert!(read_until(c, "\n\n").contains("Int(1) notes"));
    }
    assert_eq!(feeds(&s) - opened, 4);

    // The first push on a stream is the whole page. From then on a stream is sent what changed.
    add_note(&s, "second");
    for (c, page) in admins.iter_mut().zip(&mut pages) {
        let event = read_until(c, "\n\n");
        assert!(event.ends_with("event: patch\ndata: 45 12 12\ndata: Int(2) notes\ndata: 386 5 6\ndata: second\n\n"), "{event:?}");
        *page = apply_patch(page, &event_data(&event, "patch"));
    }
    editors = apply_patch(&editors, &event_data(&read_until(&mut editor, "\n\n"), "patch"));
    // Someone who starts watching now holds nothing yet: their first push is the whole page,
    // while the others get the patch from the same render.
    let mut late = s.open("/wall", "x-kumi-actor: 7:admin\r\n");
    let before = feeds(&s);
    add_note(&s, "third");
    let whole = event_data(&read_until(&mut late, "\n\n"), "html");
    for (c, page) in admins.iter_mut().zip(&mut pages) {
        *page = apply_patch(page, &event_data(&read_until(c, "\n\n"), "patch"));
        assert_eq!(page, &whole);
    }
    editors = apply_patch(&editors, &event_data(&read_until(&mut editor, "\n\n"), "patch"));
    assert_eq!(editors, whole.replace("every admin", "every editor"));
    assert_eq!(feeds(&s) - before, 4, "one render for the four admins, one for the editor, one each for the two on /board");
    // What a page load returns is what the streams hold.
    let loaded = s.request("GET", "/wall", "x-kumi-actor: 1:admin\r\n", "");
    assert_eq!(loaded.split_once("\r\n\r\n").unwrap().1, whole);

    // When the page stops rendering, every stream that shared the render ends.
    for c in &mut boards {
        read_until(c, "\n\n");
        read_until(c, "\n\n");
    }
    add_note(&s, "closed");
    for c in admins.iter_mut().chain([&mut editor, &mut late]).chain(&mut boards) {
        assert!(closed_within(c, Duration::from_secs(4)).is_some());
    }
}

#[test]
fn a_round_too_large_for_one_thread_reaches_every_watcher_all_the_same() {
    let s = start_probe("many", &[]);
    // Enough watchers of one shared page that its frames are written by several threads,
    // and enough pages per caller that they are rendered by several.
    let mut wall: Vec<TcpStream> = (0..150).map(|i| s.open("/wall", &format!("x-kumi-actor: {}:admin\r\n", 100 + i))).collect();
    let mut boards: Vec<TcpStream> = (0..12).map(|i| s.open("/board", &format!("x-kumi-actor: {}:admin\r\n", 300 + i))).collect();
    let opened = feeds(&s);
    for (round, note) in ["first", "second", "third"].into_iter().enumerate() {
        add_note(&s, note);
        let events: Vec<String> = wall.iter_mut().map(|c| read_until(c, "\n\n")).collect();
        let kind = if round == 0 { "event: html\n" } else { "event: patch\n" };
        assert!(events[0].starts_with(kind) && events[0].contains(note), "{}", events[0]);
        assert!(events.iter().all(|e| e == &events[0]), "every watcher is sent the same bytes");
        for c in &mut boards {
            assert!(read_until(c, "\n\n").contains(&format!("Int({}) notes", round + 1)));
        }
        // One render for the 150, one for each of the 12.
        assert_eq!(feeds(&s) - opened, 13 * (round as i64 + 1));
    }
    // Nothing more arrives, and every stream is still open.
    for c in wall.iter_mut().chain(&mut boards) {
        assert_eq!(read_for(c, Duration::from_millis(5)), "");
    }
}

/// One event of a stream at a time, however many arrive together. `None` when the stream goes quiet.
fn next_event(c: &mut TcpStream, buf: &mut String) -> Option<String> {
    loop {
        if let Some(at) = buf.find("\n\n") {
            let event: String = buf.drain(..at + 2).collect();
            return Some(event);
        }
        let mut more = read_for(c, Duration::from_millis(200));
        if more.is_empty() {
            more = read_for(c, Duration::from_secs(5));
        }
        if more.is_empty() {
            return None;
        }
        buf.push_str(&more);
    }
}

/// Wait until the probe's pages have been rendered `n` times in all.
fn rendered(s: &Server, n: i64) {
    let until = Instant::now() + Duration::from_secs(10);
    while feeds(s) < n {
        assert!(Instant::now() < until, "the page was rendered {} times, not {n}", feeds(s));
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_change_a_page_watches_and_does_not_show_sends_nothing() {
    let s = start_probe("same", &[]);
    let mut c = s.open("/wall", "x-kumi-actor: 1:admin\r\n");
    add_note(&s, "first");
    let page = event_data(&read_until(&mut c, "\n\n"), "html");
    let renders = feeds(&s);
    // Every note is written again as it is: the table changed, the page did not. The page is
    // rendered to find that out, and the stream, which holds that page, is sent nothing.
    for round in 1..=3 {
        add_note(&s, "touch");
        rendered(&s, renders + round);
        assert_eq!(read_for(&mut c, Duration::from_millis(150)), "", "round {round}");
    }
    assert_eq!(feeds(&s) - renders, 3);
    // Someone who starts watching now holds nothing: the next render, though it changes
    // nothing either, is sent to them whole, and to nobody else.
    let mut late = s.open("/wall", "x-kumi-actor: 2:admin\r\n");
    let before = feeds(&s);
    add_note(&s, "touch");
    assert_eq!(event_data(&read_until(&mut late, "\n\n"), "html"), page);
    assert_eq!(feeds(&s) - before, 1);
    assert_eq!(read_for(&mut c, Duration::from_millis(150)), "");
    let loaded = s.request("GET", "/wall", "x-kumi-actor: 1:admin\r\n", "");
    assert_eq!(loaded.split_once("\r\n\r\n").unwrap().1, page);
    // A change that shows is a patch again, against the page both streams hold.
    add_note(&s, "second");
    for stream in [&mut c, &mut late] {
        let event = read_until(stream, "\n\n");
        assert!(event.starts_with("event: patch\ndata: ") && apply_patch(&page, &event_data(&event, "patch")).contains("Int(2) notes"), "{event:?}");
    }
}

/// The same where the page is not kept for patches (it is larger than `KUMI_LIVE_MEMORY`
/// allows): every push is then a whole page, and a render that changes nothing is known by
/// the page's checksum.
#[test]
fn a_page_that_is_not_kept_is_not_sent_again_unchanged_either() {
    // A megabyte may be kept; the page is about a megabyte and a half.
    let s = start_probe("unkept", &[("KUMI_LIVE_MEMORY", "1"), ("KUMI_HARDENING_WALL_ROWS", "80000")]);
    let mut c = s.open("/wall", "x-kumi-actor: 1:admin\r\n");
    add_note(&s, "first");
    let mut buf = String::new();
    let page = event_data(&next_event(&mut c, &mut buf).expect("the first push"), "html");
    let renders = feeds(&s);
    for round in 1..=2 {
        add_note(&s, "touch");
        rendered(&s, renders + round);
        assert_eq!(format!("{buf}{}", read_for(&mut c, Duration::from_millis(150))), "", "round {round}");
    }
    assert!(page.len() > 1_200_000, "{}", page.len());
    add_note(&s, "second");
    // Not a patch: there is no page to make one against.
    let next = event_data(&next_event(&mut c, &mut buf).expect("a push for the second note"), "html");
    assert!(next != page && next.len() > 1_200_000 && next.contains("Int(2) notes"));
}

/// A stream whose page does not change is kept open as a quiet one is: a comment line every
/// twenty seconds, also while the page is rendered again and again for changes it does not show.
#[test]
fn a_stream_that_is_sent_nothing_for_a_long_time_stays_open() {
    let s = start_probe("quiet", &[]);
    let mut c = s.open("/wall", "x-kumi-actor: 1:admin\r\n");
    add_note(&s, "first");
    let page = event_data(&read_until(&mut c, "\n\n"), "html");
    let (renders, started) = (feeds(&s), Instant::now());
    let mut got = String::new();
    let mut touches = 0;
    while started.elapsed() < Duration::from_millis(22_500) {
        add_note(&s, "touch");
        touches += 1;
        rendered(&s, renders + touches);
        got.push_str(&read_for(&mut c, Duration::from_millis(1500)));
    }
    assert_eq!(got, ": ping\n\n", "after {touches} renders that changed nothing");
    // Still open, and the next change that shows arrives as a patch against the same page.
    add_note(&s, "second");
    let event = read_until(&mut c, "\n\n");
    assert!(event.starts_with("event: patch\ndata: ") && apply_patch(&page, &event_data(&event, "patch")).contains("Int(2) notes"), "{event:?}");
}

/// A write that is committed while a render is on its way. The render reads after the commit,
/// so the write is on the page it makes; the write's own change is published after its commit,
/// which is after the page's version was read, so the page is rendered once more and comes
/// out the same. That second render sends nothing. Here the render is slow enough for the
/// crossing to happen every time.
///
/// The order "commit, then publish" is what makes this the only outcome of that crossing:
/// published first, a render could read before the commit and the change would never be
/// pushed. One render too many, which nobody is sent, is the price of never losing a push.
#[test]
fn a_write_that_lands_while_a_page_is_rendered_is_on_that_page_and_nothing_follows() {
    let s = start_probe("crossing", &[("KUMI_HARDENING_WALL_NAP", "400")]);
    let mut c = s.open("/wall", "x-kumi-actor: 1:admin\r\n");
    let opened = feeds(&s);
    // The first write, on a connection that is not waited for: whichever thread renders the
    // page for it (the streamer, or the writer's own), the test goes on while it does.
    let mut first = s.connect();
    let body = "{\"body\":\"first\"}";
    first.write_all(format!("POST /notes HTTP/1.1\r\nhost: localhost\r\n{JSON}content-length: {}\r\n\r\n{body}", body.len()).as_bytes()).unwrap();
    // The render for that write has begun, and has not read yet.
    rendered(&s, opened + 1);
    add_note(&s, "second");
    let mut buf = String::new();
    // The one push holds both writes.
    let pushed = next_event(&mut c, &mut buf).expect("a push for the first write");
    let page = event_data(&pushed, "html");
    assert!(page.contains("<p>Int(2) notes</p>") && page.contains("<p>second</p>"), "{page}");
    // The second write's own render: the page again, unchanged, and nothing on the stream.
    rendered(&s, opened + 2);
    assert_eq!(format!("{buf}{}", read_for(&mut c, Duration::from_millis(900))), "");
    assert_eq!(feeds(&s) - opened, 2, "one render per write, the second for nothing new");
    let renders = feeds(&s);
    let loaded = s.request("GET", "/wall", "x-kumi-actor: 1:admin\r\n", "");
    assert_eq!(loaded.split_once("\r\n\r\n").unwrap().1, page);
    assert_eq!(feeds(&s) - renders, 1);
    assert!(read_until(&mut first, "{\"added\":true}").starts_with("HTTP/1.1 200"));
}

#[test]
fn writers_at_once_never_take_a_watcher_back_and_no_change_is_lost() {
    let s = start_probe("order", &[]);
    let mut watchers: Vec<TcpStream> = (0..6).map(|i| s.open("/wall", &format!("x-kumi-actor: {}:admin\r\n", 50 + i))).collect();
    let mut alone = s.open("/board", "x-kumi-actor: 60:admin\r\n");
    // Eight connections, each adding notes as fast as it is answered.
    const WRITERS: usize = 8;
    const EACH: usize = 25;
    let writers: Vec<_> = (0..WRITERS)
        .map(|_| {
            let mut c = s.connect();
            std::thread::spawn(move || {
                for _ in 0..EACH {
                    let body = "{\"body\":\"n\"}";
                    c.write_all(format!("POST /notes HTTP/1.1\r\nhost: localhost\r\n{JSON}content-length: {}\r\n\r\n{body}", body.len()).as_bytes()).unwrap();
                    assert!(read_until(&mut c, "{\"added\":true}").starts_with("HTTP/1.1 200"));
                }
            })
        })
        .collect();
    for w in writers {
        w.join().unwrap();
    }
    let total = (WRITERS * EACH) as i64;
    let count = |page: &str| -> i64 {
        page.split("Int(").nth(1).and_then(|rest| rest.split(')').next()).and_then(|n| n.parse().ok()).unwrap_or_else(|| panic!("{page}"))
    };
    // What a stream was sent, for a failure to explain itself: each push as its kind and the
    // number of notes the page shows after it, and when the last one came.
    let written = Instant::now();
    let told = |what: &str, i: usize, pushes: &[String], extra: &str| -> String {
        format!(
            "{what}\nwatcher {i}, {:?} after the last write was answered, was sent {} pushes: {}\nand after them: {extra:?}",
            written.elapsed(),
            pushes.len(),
            pushes.join(" ")
        )
    };
    // Every watcher of the shared page: the first push is a page, every later one a patch
    // against it, the number of notes never goes down, and the last state is all of them.
    for (i, c) in watchers.iter_mut().enumerate() {
        let (mut page, mut seen, mut events, mut buf) = (String::new(), 0, 0, String::new());
        let mut pushes: Vec<String> = Vec::new();
        while seen < total {
            let Some(event) = next_event(c, &mut buf) else {
                panic!("{}", told(&format!("watcher {i} was left at {seen} of {total} notes after {events} pushes"), i, &pushes, &buf))
            };
            let kind = event.lines().find_map(|l| l.strip_prefix("event: ")).unwrap_or("?").to_string();
            assert_eq!(
                kind == "html",
                events == 0,
                "{}",
                told(&format!("the first push is a page and the later ones are patches: {event:?}"), i, &pushes, &buf)
            );
            page = if events == 0 { event_data(&event, "html") } else { apply_patch(&page, &event_data(&event, "patch")) };
            let now = count(&page);
            pushes.push(format!("{kind}:{now}"));
            // Every push shows more than the one before: never an older state, never the same one again.
            assert!(now > seen && now <= total, "{}", told(&format!("watcher {i} went from {seen} notes to {now}"), i, &pushes, &buf));
            (seen, events) = (now, events + 1);
        }
        assert!(events as i64 <= total, "{}", told("more pushes than writes", i, &pushes, &buf));
        let loaded = s.request("GET", "/wall", &format!("x-kumi-actor: {}:admin\r\n", 50 + i), "");
        assert_eq!(loaded.split_once("\r\n\r\n").unwrap().1, page, "{}", told("the last state is not what the page shows now", i, &pushes, &buf));
        // Nothing follows the last state: a render that leaves the page as the stream holds
        // it (a write that was committed while the render before was on its way is on that
        // page already) sends nothing.
        let after = format!("{buf}{}", read_for(c, Duration::from_millis(5)));
        assert!(after.is_empty(), "{}", told("something was sent after the last state", i, &pushes, &after));
    }
    // The same for a page that is rendered for one caller.
    let (mut page, mut seen, mut buf) = (String::new(), 0, String::new());
    let mut pushes: Vec<String> = Vec::new();
    while seen < total {
        let Some(event) = next_event(&mut alone, &mut buf) else {
            panic!("{}", told(&format!("the page for one caller was left at {seen} of {total} notes"), 99, &pushes, &buf))
        };
        let kind = event.lines().find_map(|l| l.strip_prefix("event: ")).unwrap_or("?").to_string();
        page = if kind == "html" { event_data(&event, "html") } else { apply_patch(&page, &event_data(&event, "patch")) };
        let now = count(&page);
        pushes.push(format!("{kind}:{now}"));
        assert!(now > seen && now <= total, "{}", told(&format!("the page for one caller went from {seen} notes to {now}"), 99, &pushes, &buf));
        seen = now;
    }
    let after = format!("{buf}{}", read_for(&mut alone, Duration::from_millis(5)));
    assert!(after.is_empty(), "{}", told("something was sent to the one caller after the last state", 99, &pushes, &after));
}

#[test]
fn a_generated_live_page_pushes_the_whole_page_first_and_patches_after() {
    let s = start("patches", &[]);
    let load = |s: &Server| {
        let all = s.request("GET", "/invoices/1", &format!("{ADA}accept: text/html\r\n"), "");
        all.split_once("\r\n\r\n").unwrap().1.to_string()
    };
    let mut c = s.open("/invoices/1", ADA);
    add_line(&s, 1);
    let mut page = event_data(&read_until(&mut c, "\n\n"), "html");
    assert_eq!(page, load(&s));
    for _ in 0..3 {
        add_line(&s, 1);
        let event = read_until(&mut c, "\n\n");
        assert!(event.len() < page.len() / 2, "a patch, not the page: {event}");
        page = apply_patch(&page, &event_data(&event, "patch"));
        assert_eq!(page, load(&s));
    }
}

/// The patches the server makes, applied by the script a live page loads, in Node.
#[test]
fn the_live_client_applies_the_patches_the_server_makes() {
    use kumi_rt::live::{page_frame, patch_frame};
    let rows = |change: &dyn Fn(usize) -> String| (0..30).map(change).collect::<String>();
    let plain = |i: usize| format!("<li>row {i}</li>\n");
    let doc = |title: &str, top: &str, rows: &str| {
        format!("<html><head><title>{title}</title></head><body><main data-live>\n<p>{top}</p>\n<ul>\n{rows}</ul>\n</main></body></html>\n")
    };
    let pages = [
        doc("Rows", "caf\u{e9} \u{1f600}", &rows(&plain)),
        // Two rows far apart. The title is as it was.
        doc("Rows", "caf\u{e9} \u{1f600}", &rows(&|i| if i == 3 || i == 20 { format!("<li class=\"new\">row {i}, changed</li>\n") } else { plain(i) })),
        // Characters that a browser counts as two, before and inside what changes; and the
        // title changes with the page, as one made from the page's data does.
        doc("Rows \u{1f680} 7", "caf\u{e9} \u{1f600}\u{1f600} pi\u{f9}", &rows(&|i| if i == 7 { "<li>\u{1f680} seven</li>\n".to_string() } else { plain(i) })),
        // A row more, with a line end inside its text.
        doc(
            "Rows \u{1f680} 7",
            "caf\u{e9} \u{1f600}\u{1f600} pi\u{f9}",
            &rows(&|i| if i == 7 { "<li>\u{1f680} seven</li>\n<li>two\nlines</li>\n".to_string() } else { plain(i) }),
        ),
        // The same again: something the page watches changed, nothing it shows.
        doc(
            "Rows \u{1f680} 7",
            "caf\u{e9} \u{1f600}\u{1f600} pi\u{f9}",
            &rows(&|i| if i == 7 { "<li>\u{1f680} seven</li>\n<li>two\nlines</li>\n".to_string() } else { plain(i) }),
        ),
        // Another page altogether, which has no title: the tab keeps the one it has.
        "<html><main data-live><p>gone</p></main></html>".to_string(),
    ];
    // The tab's title after each page, and how often the script may have set it: when the
    // first page arrived and when the title changed, not with every push.
    let titles = ["Rows", "Rows", "Rows \u{1f680} 7", "Rows \u{1f680} 7", "Rows \u{1f680} 7", "Rows \u{1f680} 7"];
    const TITLE_SETS: usize = 2;
    // A patch carries the title only when the title changed.
    let first_patch = String::from_utf8(patch_frame(&pages[0], &pages[1]).unwrap()).unwrap();
    let title_patch = String::from_utf8(patch_frame(&pages[1], &pages[2]).unwrap()).unwrap();
    assert!(!first_patch.contains("Rows") && title_patch.contains("Rows \u{1f680} 7"), "{first_patch}\n{title_patch}");
    let data = |frame: Vec<u8>, name: &str| event_data(&String::from_utf8(frame).unwrap(), name);
    let mut steps = format!("[[\"html\",{:?},0]", "");
    steps.clear();
    let mut step = |name: &str, data: String, want: &str, title: &str| {
        let (mut d, mut w, mut t) = (String::new(), String::new(), String::new());
        kumi_rt::json::str_into(&mut d, &data);
        kumi_rt::json::str_into(&mut w, want);
        kumi_rt::json::str_into(&mut t, title);
        steps.push_str(&format!("[\"{name}\",{d},{w},{t}],"));
    };
    step("html", data(page_frame(&pages[0]), "html"), &pages[0], titles[0]);
    for (i, pair) in pages.windows(2).enumerate() {
        match patch_frame(&pair[0], &pair[1]) {
            Some(frame) => {
                assert!(i < 4 && frame.len() < 200, "{i}: {}", String::from_utf8_lossy(&frame));
                step("patch", data(frame, "patch"), &pair[1], titles[i + 1]);
            }
            None => {
                assert_eq!(i, 4);
                step("html", data(page_frame(&pair[1]), "html"), &pair[1], titles[i + 1]);
            }
        }
    }
    const HARNESS: &str = r#"
const assert = require('assert');
let parsed = null;
const live = { innerHTML: '' };
let title = '', titleSets = 0;
globalThis.document = { querySelector: () => live, get title() { return title; }, set title(t) { titleSets++; title = t; } };
globalThis.location = { pathname: '/p', search: '' };
// A document as far as the script looks at it: its title and whether it has one, and the live element.
globalThis.DOMParser = class {
  parseFromString(text) {
    parsed = text;
    const found = /<title>([^<]*)<\/title>/.exec(text);
    return { title: found ? found[1] : '', querySelector: (what) => (what === 'head>title' ? (found ? {} : null) : { innerHTML: text }) };
  }
};
let source;
globalThis.EventSource = class { constructor() { this.handlers = {}; source = this; } addEventListener(name, f) { this.handlers[name] = f; } };
globalThis.fetch = () => new Promise(() => {});
eval(process.env.LIVE_JS);
const steps = JSON.parse(process.env.STEPS);
steps.forEach(([name, data, want, wantTitle], i) => {
  source.handlers[name]({ data });
  assert.strictEqual(parsed, want, `step ${i} (${name})`);
  assert.strictEqual(live.innerHTML, want);
  assert.strictEqual(title, wantTitle, `the tab's title after step ${i} (${name})`);
});
console.log('ok ' + steps.length + ' ' + titleSets);
"#;
    let steps = format!("[{}]", steps.trim_end_matches(','));
    let out = match Command::new("node").arg("-e").arg(HARNESS).env("LIVE_JS", kumi_rt::live::LIVE_JS).env("STEPS", steps).output() {
        Ok(out) => out,
        Err(e) => {
            println!("skipped: Node is not installed, so the live client was not run ({e})");
            return;
        }
    };
    assert!(
        out.status.success() && String::from_utf8_lossy(&out.stdout).trim() == format!("ok 6 {TITLE_SETS}"),
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        kumi_rt::live::LIVE_JS.len() < 4096,
        "the script a live page loads stays under 4 KB (< 2 KB gzip) with DOM morphing and asset hot-swap: {}",
        kumi_rt::live::LIVE_JS.len()
    );
}
