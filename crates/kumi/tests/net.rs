//! The connection layer against a running binary: what it does with requests that are
//! pipelined, malformed, ambiguous, too large, too slow or abandoned, and with more
//! connections than it allows.
use crate::tmpkit;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

struct Server {
    child: Child,
    /// Kept open so the app can keep writing to its stdout.
    _out: BufReader<std::process::ChildStdout>,
    addr: String,
    db: std::path::PathBuf,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        for ext in ["", "-wal", "-shm", "-lock"] {
            let _ = std::fs::remove_file(format!("{}{ext}", self.db.display()));
        }
    }
}

fn app_dir() -> std::path::PathBuf {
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

/// Start the example app with extra environment. `max_files` lowers its open-file limit first.
fn start_with(name: &str, env: &[(&str, &str)], max_files: Option<u32>) -> Server {
    let db = tmpkit::own(std::env::temp_dir().join(format!("kumi-net-{}-{name}.db", std::process::id())));
    for ext in ["", "-wal", "-shm", "-lock"] {
        let _ = std::fs::remove_file(format!("{}{ext}", db.display()));
    }
    let mut cmd = match max_files {
        Some(n) => {
            let mut c = Command::new("sh");
            c.arg("-c").arg(format!("ulimit -n {n} && exec \"$0\"")).arg(binary());
            c
        }
        None => Command::new(binary()),
    };
    cmd.env("KUMI_DEV", "1").env("KUMI_ADDR", "127.0.0.1:0").env("KUMI_DB", &db).env("KUMI_SEED", app_dir().join("seed.sql"));
    for (k, v) in env {
        cmd.env(k, v);
    }
    let mut child = cmd.stdout(Stdio::piped()).stderr(Stdio::null()).spawn().expect("start the app");
    let mut line = String::new();
    let mut out = BufReader::new(child.stdout.take().unwrap());
    out.read_line(&mut line).unwrap();
    assert!(line.contains("listening on"), "unexpected first line: {line}");
    let addr = line.trim().rsplit("http://").next().unwrap().to_string();
    Server { child, _out: out, addr, db }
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
    /// One ordinary request on its own connection: the status.
    fn get(&self, path: &str) -> u16 {
        status(&self.raw(format!("GET {path} HTTP/1.1\r\nhost: t\r\nconnection: close\r\n\r\n").as_bytes()))
    }
    /// (threads, open sockets) of the server process. Database files are not counted: the
    /// pool of database connections grows with use and is meant to stay.
    #[cfg(target_os = "linux")]
    fn usage(&self) -> (usize, usize) {
        let pid = self.child.id();
        let status = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap();
        let threads = status.lines().find_map(|l| l.strip_prefix("Threads:")).unwrap().trim().parse().unwrap();
        let fds = std::fs::read_dir(format!("/proc/{pid}/fd")).unwrap();
        let sockets = fds.flatten().filter(|f| std::fs::read_link(f.path()).is_ok_and(|to| to.to_string_lossy().starts_with("socket:"))).count();
        (threads, sockets)
    }
    /// The same on macOS, which has no `/proc`: asked of `ps` and `lsof`.
    #[cfg(target_os = "macos")]
    fn usage(&self) -> (usize, usize) {
        let pid = self.child.id().to_string();
        let run = |tool: &str, args: &[&str]| {
            let out = Command::new(tool).args(args).output().unwrap_or_else(|e| panic!("run {tool}: {e}"));
            String::from_utf8_lossy(&out.stdout).into_owned()
        };
        // A header and one line per thread.
        let threads = run("ps", &["-M", "-p", &pid]).lines().count().saturating_sub(1);
        // One `t<type>` line per open file.
        let sockets = run("lsof", &["-a", "-p", &pid, "-n", "-P", "-F", "t"]).lines().filter(|l| matches!(*l, "tIPv4" | "tIPv6" | "tunix")).count();
        (threads, sockets)
    }
    /// Wait until the process is back at (or below) a thread and socket count.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    /// The usage once it has not changed for `still`, or what it is after `within`.
    fn settled(&self, still: Duration, within: Duration) -> (usize, usize) {
        let t = Instant::now();
        let mut last = self.usage();
        let mut since = Instant::now();
        loop {
            std::thread::sleep(Duration::from_millis(50));
            let now = self.usage();
            if now != last {
                last = now;
                since = Instant::now();
            }
            if since.elapsed() >= still || t.elapsed() > within {
                return last;
            }
        }
    }

    fn settles_at(&self, want: (usize, usize), within: Duration) -> bool {
        let t = Instant::now();
        loop {
            let now = self.usage();
            if now.0 <= want.0 && now.1 <= want.1 {
                return true;
            }
            if t.elapsed() > within {
                eprintln!("still at {now:?}, wanted {want:?}");
                return false;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

/// Everything until the server closes the connection (or stops sending for 20 s).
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

/// One response with a Content-Length, read off a connection that stays open: (head, body).
fn read_one(c: &mut TcpStream) -> (String, String) {
    let mut all = Vec::new();
    let mut byte = [0u8; 1];
    while !all.ends_with(b"\r\n\r\n") {
        match c.read(&mut byte) {
            Ok(1) => all.push(byte[0]),
            _ => return (String::from_utf8_lossy(&all).into_owned(), String::new()),
        }
    }
    let head = String::from_utf8_lossy(&all).into_owned();
    let len: usize = header(&head, "content-length").and_then(|v| v.parse().ok()).unwrap_or(0);
    let mut body = vec![0u8; len];
    c.read_exact(&mut body).unwrap();
    (head, String::from_utf8_lossy(&body).into_owned())
}

fn status(response: &str) -> u16 {
    response.strip_prefix("HTTP/1.1 ").and_then(|r| r.get(..3)).and_then(|s| s.parse().ok()).unwrap_or(0)
}

fn header<'a>(head: &'a str, name: &str) -> Option<&'a str> {
    head.lines().find_map(|l| l.split_once(": ").filter(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.trim()))
}

/// The status of every response in a stream of them.
fn statuses(stream: &str) -> Vec<u16> {
    stream.match_indices("HTTP/1.1 ").filter_map(|(i, _)| stream.get(i + 9..i + 12)?.parse().ok()).collect()
}

/// True when the server has closed the connection without sending anything more.
fn closed_quietly(c: &mut TcpStream, within: Duration) -> bool {
    c.set_read_timeout(Some(within)).unwrap();
    let mut buf = [0u8; 64];
    matches!(c.read(&mut buf), Ok(0))
}

const LOGIN: &str = r#"{"email":"ada@example.com","password":"invoicing-demo"}"#;

#[test]
fn pipelined_requests_are_answered_in_order() {
    let s = start("pipeline", &[]);
    // Three requests in one write, the last one split across two.
    let mut c = s.connect();
    let login = format!("POST /login HTTP/1.1\r\nhost: t\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{LOGIN}", LOGIN.len());
    c.write_all(format!("GET /static/app.css HTTP/1.1\r\nhost: t\r\n\r\n{login}GET /nope HTTP/1.1\r\nhost: t\r\n\r\nGET /static/app.css HT").as_bytes())
        .unwrap();
    let (head, css) = read_one(&mut c);
    assert!(status(&head) == 200 && header(&head, "content-type") == Some("text/css") && css.contains('{'), "{head}");
    assert!(header(&head, "date").is_some_and(|d| d.ends_with(" GMT")), "{head}");
    let (head, body) = read_one(&mut c);
    assert!(status(&head) == 200 && body.contains(r#""user_id":1"#), "{head}{body}");
    let (head, body) = read_one(&mut c);
    assert!(status(&head) == 404 && body.contains("not_found"), "{head}{body}");
    c.write_all(b"TP/1.1\r\nhost: t\r\nconnection: close\r\n\r\n").unwrap();
    let rest = read_to_close(&mut c);
    assert!(status(&rest) == 200 && rest.contains("connection: close") && rest.ends_with(&css), "{rest}");

    // A hundred small requests in one write come back as a hundred answers, in order.
    let mut burst = String::new();
    for i in 0..100 {
        burst.push_str(&format!(
            "GET /{} HTTP/1.1\r\nhost: t\r\n{}\r\n",
            if i % 2 == 0 { "static/app.css" } else { "nope" },
            if i == 99 { "connection: close\r\n" } else { "" }
        ));
    }
    let got = statuses(&s.raw(burst.as_bytes()));
    assert_eq!(got.len(), 100);
    assert!(got.iter().enumerate().all(|(i, st)| *st == if i % 2 == 0 { 200 } else { 404 }), "{got:?}");
}

#[test]
fn head_expect_and_old_clients() {
    let s = start("head", &[("KUMI_MAX_BODY", "1000")]);
    // HEAD: the headers of the GET, no body, and the connection stays usable.
    let mut c = s.connect();
    c.write_all(b"HEAD /static/app.css HTTP/1.1\r\nhost: t\r\n\r\nGET /static/app.css HTTP/1.1\r\nhost: t\r\nconnection: close\r\n\r\n").unwrap();
    let all = read_to_close(&mut c);
    let (first, second) = all.split_once("\r\n\r\n").unwrap();
    let len: usize = header(first, "content-length").unwrap().parse().unwrap();
    assert!(status(first) == 200 && len > 0, "{first}");
    assert!(second.starts_with("HTTP/1.1 200"), "a HEAD response must have no body: {second}");
    assert_eq!(second.split_once("\r\n\r\n").unwrap().1.len(), len);
    // HEAD on a live page does not open a stream.
    let all = s.raw(b"HEAD /invoices/1 HTTP/1.1\r\nhost: localhost\r\naccept: text/event-stream\r\nx-kumi-actor: 1:user\r\n\r\n");
    assert!(status(&all) == 200 && all.ends_with("\r\n\r\n"), "{all}");

    // Expect: 100-continue. The body is sent only after the server says to go on.
    let mut c = s.connect();
    c.write_all(
        format!("POST /login HTTP/1.1\r\nhost: t\r\ncontent-type: application/json\r\ncontent-length: {}\r\nexpect: 100-continue\r\n\r\n", LOGIN.len())
            .as_bytes(),
    )
    .unwrap();
    let mut go = [0u8; 25];
    c.read_exact(&mut go).unwrap();
    assert_eq!(&go, b"HTTP/1.1 100 Continue\r\n\r\n");
    c.write_all(LOGIN.as_bytes()).unwrap();
    let (head, body) = read_one(&mut c);
    assert!(status(&head) == 200 && body.contains(r#""user_id":1"#), "{head}{body}");
    // A body the server will not take is refused before the client sends it.
    let all = s.raw(b"POST /login HTTP/1.1\r\nhost: t\r\ncontent-length: 5000\r\nexpect: 100-continue\r\n\r\n");
    assert!(status(&all) == 413 && !all.contains("100 Continue") && all.contains("connection: close"), "{all}");
    let all = s.raw(b"POST /login HTTP/1.1\r\nhost: t\r\ncontent-length: 2\r\nexpect: a-pony\r\n\r\n{}");
    assert_eq!(status(&all), 417, "{all}");

    // HTTP/1.0: answered, then closed, with or without a Host header.
    let all = s.raw(b"GET /static/app.css HTTP/1.0\r\n\r\n");
    assert!(status(&all) == 200 && all.contains("connection: close"), "{all}");
    // An empty line before a request (some clients send one after a POST body) is skipped.
    assert_eq!(status(&s.raw(b"\r\n\r\nGET /static/app.css HTTP/1.1\r\nhost: t\r\nconnection: close\r\n\r\n")), 200);
    // A whole URL as the target, as a forward proxy sends it.
    assert_eq!(status(&s.raw(b"GET http://t/static/app.css HTTP/1.1\r\nhost: t\r\nconnection: close\r\n\r\n")), 200);
}

#[test]
fn ambiguous_and_malformed_requests_are_refused_and_never_run_a_second_request() {
    let s = start("smuggle", &[]);
    // Each case is followed on the same connection by a request that must NOT be answered:
    // if the server disagreed with a proxy about where the first request ends, that second
    // request is the smuggled one.
    let trailer = "GET /static/app.css HTTP/1.1\r\nhost: t\r\n\r\n";
    let cases: &[(&str, u16)] = &[
        ("POST /login HTTP/1.1\r\nhost: t\r\ncontent-length: 4\r\ncontent-length: 44\r\n\r\nabcd", 400),
        ("POST /login HTTP/1.1\r\nhost: t\r\ncontent-length: 4\r\ncontent-length: 4\r\n\r\nabcd", 400),
        ("POST /login HTTP/1.1\r\nhost: t\r\ncontent-length: 4, 4\r\n\r\nabcd", 400),
        ("POST /login HTTP/1.1\r\nhost: t\r\ncontent-length: +4\r\n\r\nabcd", 400),
        ("POST /login HTTP/1.1\r\nhost: t\r\ncontent-length: 4\r\ntransfer-encoding: chunked\r\n\r\n0\r\n\r\n", 400),
        ("POST /login HTTP/1.1\r\nhost: t\r\ntransfer-encoding: chunked\r\ncontent-length: 4\r\n\r\n0\r\n\r\n", 400),
        ("POST /login HTTP/1.1\r\nhost: t\r\ntransfer-encoding: chunked\r\ntransfer-encoding: identity\r\n\r\n0\r\n\r\n", 501),
        ("POST /login HTTP/1.1\r\nhost: t\r\ntransfer-encoding: gzip\r\n\r\n0\r\n\r\n", 501),
        ("POST /login HTTP/1.1\r\nhost: t\r\ntransfer-encoding : chunked\r\n\r\n0\r\n\r\n", 400),
        ("POST /login HTTP/1.1\r\nhost: t\r\n transfer-encoding: chunked\r\n\r\n0\r\n\r\n", 400),
        ("POST /login HTTP/1.1\r\nhost: t\r\nx: y\r\n\tcontent-length: 4\r\n\r\nabcd", 400),
        ("POST /login HTTP/1.1\r\nhost: t\r\ntransfer-encoding: chunked\r\n\r\n4\nabcd\r\n0\r\n\r\n", 400),
        ("POST /login HTTP/1.1\r\nhost: t\r\ntransfer-encoding: chunked\r\n\r\n4\r\nabcdef\r\n0\r\n\r\n", 400),
        ("GET /static/app.css HTTP/1.1\nhost: t\n\n", 400),
        ("GET /static/app.css HTTP/1.1\r\nhost: t\r\nhost: evil\r\n\r\n", 400),
        ("GET /static/app.css HTTP/1.1\r\n\r\n", 400),
        ("GET /static/app.css HTTP/1.1\r\nhost: t\r\nx-a: b\0c\r\n\r\n", 400),
        ("GET /static/app.css HTTP/3\r\nhost: t\r\n\r\n", 505),
        ("GET /static/app.css\r\nhost: t\r\n\r\n", 400),
        ("GET /static/app.css  HTTP/1.1\r\nhost: t\r\n\r\n", 400),
        ("get-me-a-page\r\n\r\n", 400),
        ("\0\0\0\0\r\n\r\n", 400),
        ("{\"json\":\"instead of http\"}\r\n\r\n", 400),
    ];
    for (bad, want) in cases {
        let all = s.raw(format!("{bad}{trailer}").as_bytes());
        assert_eq!(statuses(&all), vec![*want], "{bad:?} -> {all}");
        assert!(all.contains("connection: close") && all.contains(r#"{"error":""#), "{bad:?} -> {all}");
    }
    // TLS sent to the plain port, and other bytes that never form a head.
    let all = s.raw(b"\x16\x03\x01\x02\x00\x01\x00\x01\xfc\x03\x03\n\n");
    assert_eq!(statuses(&all), vec![400], "{all}");
    // The server is unharmed.
    assert_eq!(s.get("/static/app.css"), 200);
}

#[test]
fn chunked_bodies_and_size_limits() {
    let s = start("limits", &[("KUMI_MAX_BODY", "2000")]);
    // A chunked body, sent in pieces, with an extension and a trailer.
    let mut c = s.connect();
    c.write_all(b"POST /login HTTP/1.1\r\nhost: t\r\ncontent-type: application/json\r\ntransfer-encoding: chunked\r\n\r\n9\r\n{\"email\":\r\n").unwrap();
    std::thread::sleep(Duration::from_millis(50));
    c.write_all(b"2e;note=x\r\n\"ada@example.com\",\"password\":\"invoicing-demo\"}\r\n0\r\nx-checksum: 1\r\n\r\nGET /nope HTTP/1.1\r\nhost: t\r\nconnection: close\r\n\r\n").unwrap();
    let all = read_to_close(&mut c);
    assert!(statuses(&all) == [200, 404] && all.contains(r#""user_id":1"#), "{all}");
    // Over the body limit: by Content-Length, and chunked (where the size is only known as it arrives).
    let all = s.raw(b"POST /login HTTP/1.1\r\nhost: t\r\ncontent-length: 2001\r\n\r\n");
    assert!(statuses(&all) == [413] && all.contains("payload_too_large"), "{all}");
    let mut c = s.connect();
    c.write_all(b"POST /login HTTP/1.1\r\nhost: t\r\ntransfer-encoding: chunked\r\n\r\n").unwrap();
    let chunk = format!("3e8\r\n{}\r\n", "x".repeat(1000));
    for _ in 0..3 {
        let _ = c.write_all(chunk.as_bytes());
    }
    assert_eq!(statuses(&read_to_close(&mut c)), vec![413]);
    // A body at the limit is fine (and then fails validation, which is the app's business).
    let body = format!(r#"{{"email":"{}"}}"#, "a".repeat(1988));
    assert_eq!(body.len(), 2000);
    let all = s.raw(
        format!("POST /login HTTP/1.1\r\nhost: t\r\ncontent-type: application/json\r\nconnection: close\r\ncontent-length: 2000\r\n\r\n{body}").as_bytes(),
    );
    assert_eq!(statuses(&all), vec![422], "{all}");

    // The request line and the headers have their own limits.
    let all = s.raw(format!("GET /{} HTTP/1.1\r\nhost: t\r\n\r\n", "a".repeat(9000)).as_bytes());
    assert!(statuses(&all) == [414] && all.contains("uri_too_long"), "{all}");
    let all = s.raw(format!("GET /static/app.css HTTP/1.1\r\nhost: t\r\n{}\r\n", "x-a: b\r\n".repeat(150)).as_bytes());
    assert_eq!(statuses(&all), vec![431], "{all}");
    let all = s.raw(format!("GET /static/app.css HTTP/1.1\r\nhost: t\r\nx-big: {}\r\n\r\n", "v".repeat(70_000)).as_bytes());
    assert!(statuses(&all) == [431] && all.contains("headers_too_large"), "{all}");
    // Headers that never end are cut off at the same limit, without waiting for the rest.
    let mut c = s.connect();
    c.write_all(b"GET /static/app.css HTTP/1.1\r\nhost: t\r\n").unwrap();
    let line = format!("x-more: {}\r\n", "m".repeat(1000));
    for _ in 0..80 {
        if c.write_all(line.as_bytes()).is_err() {
            break;
        }
    }
    assert_eq!(statuses(&read_to_close(&mut c)), vec![431]);
    // A header block just under the limit is accepted.
    let all = s.raw(format!("GET /static/app.css HTTP/1.1\r\nhost: t\r\nconnection: close\r\nx-big: {}\r\n\r\n", "v".repeat(60_000)).as_bytes());
    assert_eq!(statuses(&all), vec![200]);
}

#[test]
fn bodies_shorter_or_longer_than_declared() {
    let s = start("bodies", &[("KUMI_REQUEST_TIMEOUT", "2")]);
    // Longer than declared: the declared part is the request, the rest is read as the next
    // request, which it is not.
    let extra = format!(
        "POST /login HTTP/1.1\r\nhost: t\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{LOGIN}THIS IS NOT A REQUEST\r\n\r\n",
        LOGIN.len()
    );
    let all = s.raw(extra.as_bytes());
    assert!(statuses(&all) == [200, 400] && all.contains(r#""user_id":1"#), "{all}");
    // Shorter than declared, and the client then waits: 408 once the request has taken too long.
    let t = Instant::now();
    let mut c = s.connect();
    c.write_all(b"POST /login HTTP/1.1\r\nhost: t\r\ncontent-type: application/json\r\ncontent-length: 100\r\n\r\n{\"email\":").unwrap();
    let all = read_to_close(&mut c);
    assert!(statuses(&all) == [408] && all.contains("request_timeout") && all.contains("connection: close"), "{all}");
    // Deadlines are checked once a second, to the millisecond.
    assert!(t.elapsed() >= Duration::from_millis(1900) && t.elapsed() < Duration::from_secs(6), "{:?}", t.elapsed());
    // Shorter than declared, and the client hangs up: nothing runs, nothing is left behind.
    let mut c = s.connect();
    c.write_all(b"POST /login HTTP/1.1\r\nhost: t\r\ncontent-type: application/json\r\ncontent-length: 100\r\n\r\n{\"email\":").unwrap();
    c.shutdown(Shutdown::Write).unwrap();
    assert_eq!(read_to_close(&mut c), "");
    // The same for a head that stops halfway and one that arrives a byte at a time, too slowly.
    let t = Instant::now();
    let mut c = s.connect();
    c.write_all(b"GET /static/app.css HTTP/1.1\r\nhost: t\r\n").unwrap();
    assert_eq!(statuses(&read_to_close(&mut c)), vec![408]);
    assert!(t.elapsed() < Duration::from_secs(6), "{:?}", t.elapsed());
    let t = Instant::now();
    let mut c = s.connect();
    let mut sent_all = true;
    for b in b"GET /static/app.css HTTP/1.1\r\nhost: t\r\nx-slow: 1\r\nx-slower: 2\r\n\r\n" {
        if c.write_all(&[*b]).is_err() {
            sent_all = false;
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let all = read_to_close(&mut c);
    assert!(statuses(&all) == [408] || !sent_all, "{all}");
    assert!(t.elapsed() < Duration::from_secs(8), "{:?}", t.elapsed());
    assert_eq!(s.get("/static/app.css"), 200);
}

#[test]
fn idle_connections_time_out_quietly() {
    let s = start("idle", &[("KUMI_IDLE_TIMEOUT", "1")]);
    // After a request: closed with no bytes, because no request was in progress.
    let mut c = s.connect();
    c.write_all(b"GET /static/app.css HTTP/1.1\r\nhost: t\r\n\r\n").unwrap();
    assert_eq!(status(&read_one(&mut c).0), 200);
    let t = Instant::now();
    assert!(closed_quietly(&mut c, Duration::from_secs(5)));
    assert!(t.elapsed() >= Duration::from_millis(900), "{:?}", t.elapsed());
    // Connected and never sent anything: the same.
    let mut c = s.connect();
    assert!(closed_quietly(&mut c, Duration::from_secs(5)));
    // A connection that keeps making requests is not idle.
    let mut c = s.connect();
    for _ in 0..6 {
        c.write_all(b"GET /static/app.css HTTP/1.1\r\nhost: t\r\n\r\n").unwrap();
        assert_eq!(status(&read_one(&mut c).0), 200);
        std::thread::sleep(Duration::from_millis(400));
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn clients_that_vanish_leave_nothing_behind() {
    let s = start("vanish", &[]);
    assert_eq!(s.get("/static/app.css"), 200);
    let page = "GET /invoices/1 HTTP/1.1\r\nhost: localhost\r\naccept: text/html\r\nx-kumi-actor: 1:user\r\n\r\n";
    assert_eq!(
        status(&s.raw(
            "GET /invoices/1 HTTP/1.1\r\nhost: localhost\r\nconnection: close\r\naccept: text/html\r\nx-kumi-actor: 1:user\r\n\r\n".to_string().as_bytes()
        )),
        200
    );
    // The server's standing threads are not all up the moment it listens: the one that
    // checkpoints starts with the first write, and on a busy machine that can come seconds
    // after the first request is answered. So the quiet state is read once the counts have
    // stood still for two seconds, not at once.
    let quiet = s.settled(Duration::from_secs(2), Duration::from_secs(30));
    for round in 0..20 {
        // Mid-head, mid-body, and with a response (and more requests) on the way.
        let mut c = s.connect();
        c.write_all(b"GET /static/app.css HTTP/1.1\r\nho").unwrap();
        drop(c);
        let mut c = s.connect();
        c.write_all(b"POST /login HTTP/1.1\r\nhost: t\r\ncontent-length: 500\r\n\r\n{").unwrap();
        drop(c);
        let mut c = s.connect();
        c.write_all(page.repeat(50).as_bytes()).unwrap();
        if round % 2 == 0 {
            let _ = c.read(&mut [0u8; 10]);
        }
        drop(c);
    }
    // Up to 30 s: on a machine busy with other builds the sixty dropped connections were seen to
    // take longer than 5 s to be noticed. The check returns as soon as the server is quiet.
    assert!(s.settles_at(quiet, Duration::from_secs(30)));
    assert_eq!(s.get("/static/app.css"), 200);
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn a_live_page_client_that_disconnects_frees_its_stream() {
    let s = start("livegone", &[]);
    let open = |id: u32| {
        let mut c = s.connect();
        c.write_all(format!("GET /invoices/{id} HTTP/1.1\r\nhost: localhost\r\naccept: text/event-stream\r\nx-kumi-actor: 1:user\r\n\r\n").as_bytes()).unwrap();
        let head = read_until(&mut c, "\r\n\r\n");
        assert!(head.starts_with("HTTP/1.1 200 OK") && head.contains("text/event-stream"), "{head}");
        c
    };
    let send_invoice = |id: u32| {
        s.raw(format!("POST /invoices/{id}/send HTTP/1.1\r\nhost: localhost\r\nconnection: close\r\ncontent-type: application/json\r\nx-kumi-actor: 1:user\r\ncontent-length: 0\r\n\r\n").as_bytes())
    };
    // The first stream starts the streamer thread and the first write opens the database
    // connection that later requests reuse; measure with both in place.
    let keep = open(2);
    assert_eq!(status(&send_invoice(3)), 404, "invoice 3 belongs to someone else");
    std::thread::sleep(Duration::from_millis(200));
    let (threads, fds) = s.usage();
    // Thirty live pages: thirty more sockets, and not one more thread.
    let mut clients: Vec<TcpStream> = (0..30).map(|_| open(1)).collect();
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(s.usage(), (threads, fds + 30));
    // They leave: by closing, and one by vanishing after a change was pushed to it.
    let mut last = clients.pop().unwrap();
    drop(clients);
    // A stream nothing is written to is looked at when its ping is due, every 20 seconds:
    // that, and the second between two sweeps, is how long a closed one may stay. (One that
    // was written to in the last two seconds is looked at by the next sweep.)
    assert!(s.settles_at((threads, fds + 1), Duration::from_secs(26)), "closed streams must be dropped");
    // The stream that stayed was silent for as long: it got the line that keeps proxies
    // from closing it, and is still there for what comes next.
    let mut keep = keep;
    assert!(read_until(&mut keep, ": ping\n\n").contains(": ping\n\n"));
    assert_eq!(status(&send_invoice(1)), 200);
    assert!(read_until(&mut last, "event: html").contains("event: html"));
    // The first committed write with a job may lazily start the worker and its persistent job
    // runner thread (at most +2 threads), and the closed stream's fd must still return to baseline.
    drop(last);
    // It was written to a moment ago, so a sweep looks at it; had it left later, it would
    // be looked at after twenty seconds of silence.
    let deadline = Instant::now() + Duration::from_secs(26);
    let mut settled = false;
    while Instant::now() < deadline {
        let (t, f) = s.usage();
        if f == fds && t <= threads + 2 {
            settled = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(settled, "still at {:?}, wanted (<= {}, {fds})", s.usage(), threads + 2);
    // The stream that stayed still gets its page pushed.
    assert_eq!(status(&send_invoice(2)), 409, "invoice 2 is already sent in the seed");
    let all = s.raw(b"POST /invoices/2/payments HTTP/1.1\r\nhost: localhost\r\nconnection: close\r\ncontent-type: application/json\r\nx-kumi-actor: 1:user\r\ncontent-length: 14\r\n\r\n{\"amount\":100}");
    assert_eq!(status(&all), 200, "{all}");
    assert!(read_until(&mut keep, "event: html").contains("event: html"));
}

#[test]
fn at_the_connection_limit_idle_connections_make_room_and_busy_ones_mean_503() {
    let s = start("limit", &[("KUMI_MAX_CONNECTIONS", "4")]);
    // Four connections that are in the middle of a request.
    let busy: Vec<TcpStream> = (0..4)
        .map(|_| {
            let mut c = s.connect();
            c.write_all(b"POST /login HTTP/1.1\r\nhost: t\r\ncontent-length: 10\r\n\r\n12345").unwrap();
            c
        })
        .collect();
    std::thread::sleep(Duration::from_millis(200));
    for _ in 0..3 {
        let all = s.raw(b"GET /static/app.css HTTP/1.1\r\nhost: t\r\n\r\n");
        assert_eq!(statuses(&all), vec![503], "{all}");
        assert!(all.contains("retry-after: 1") && all.contains("connection: close") && all.contains(r#""error":"too_many_connections""#), "{all}");
    }
    drop(busy);
    std::thread::sleep(Duration::from_millis(300));
    // Three connections that are only being kept open, and one that is busy. A fifth client
    // is served, and the connection that has been idle the longest pays for it.
    let mut idle: Vec<TcpStream> = (0..3)
        .map(|_| {
            let mut c = s.connect();
            c.write_all(b"GET /static/app.css HTTP/1.1\r\nhost: t\r\n\r\n").unwrap();
            let (head, _) = read_one(&mut c);
            assert!(status(&head) == 200 && !head.contains("connection: close"), "{head}");
            std::thread::sleep(Duration::from_millis(30));
            c
        })
        .collect();
    let mut busy = s.connect();
    busy.write_all(b"POST /login HTTP/1.1\r\nhost: t\r\ncontent-length: 10\r\n\r\n12345").unwrap();
    // A connection that went quiet only a moment ago is not taken for idle: it may be between
    // two requests. So right now there is no room, and a second later there is.
    assert_eq!(s.get("/static/app.css"), 503);
    std::thread::sleep(Duration::from_millis(1100));
    assert_eq!(s.get("/static/app.css"), 200);
    assert!(closed_quietly(&mut idle[0], Duration::from_secs(2)), "the longest-idle connection is closed");
    // The newest of them still works. With the server this close to its limit the answer
    // says the connection will not be kept.
    let c = &mut idle[2];
    c.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    c.write_all(b"GET /static/app.css HTTP/1.1\r\nhost: t\r\n\r\n").unwrap();
    assert_eq!(status(&read_one(c).0), 200);
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn a_low_open_file_limit_lowers_the_connection_limit_instead_of_breaking_the_server() {
    // 64 descriptors: half are kept for the database and the server's own files.
    let s = start_with("fds", &[], Some(64));
    let mut all: Vec<TcpStream> = (0..60)
        .map(|_| {
            let mut c = s.connect();
            c.write_all(b"POST /login HTTP/1.1\r\nhost: t\r\ncontent-length: 10\r\n\r\n12345").unwrap();
            c
        })
        .collect();
    std::thread::sleep(Duration::from_secs(1));
    // Each connection is either held, waiting for the rest of its body, or was turned away
    // with a 503. With this few descriptors only some of the refused sockets can be held
    // long enough for the 503 to be sure to arrive; the others may see a reset instead.
    let mut held = Vec::new();
    let (mut answered, mut reset) = (0, 0);
    for mut c in all.drain(..) {
        // macOS refuses to set an option on a connection that was reset.
        if c.set_read_timeout(Some(Duration::from_millis(50))).is_err() {
            reset += 1;
            continue;
        }
        let mut buf = [0u8; 512];
        match c.read(&mut buf) {
            Ok(n) if n > 0 => {
                assert!(String::from_utf8_lossy(&buf[..n]).starts_with("HTTP/1.1 503"), "{}", String::from_utf8_lossy(&buf[..n]));
                answered += 1;
            }
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => held.push(c),
            _ => reset += 1,
        }
    }
    // None of the 32 that got in was closed to make room for a later one.
    assert_eq!((held.len(), answered + reset), (32, 28), "answered {answered}, reset {reset}");
    assert!(answered >= 8, "answered {answered}, reset {reset}");
    // With every allowed connection busy, a page that needs the database still works once one frees up.
    held.truncate(20);
    std::thread::sleep(Duration::from_millis(300));
    let all = s.raw(b"GET /invoices/1 HTTP/1.1\r\nhost: localhost\r\nconnection: close\r\naccept: application/json\r\nx-kumi-actor: 1:user\r\n\r\n");
    assert!(status(&all) == 200 && all.contains(r#""total":150000"#), "{all}");
}

#[cfg(unix)]
#[test]
fn sigterm_drains_in_flight_requests_closes_idle_and_exits_cleanly() {
    let mut s = start("sigterm", &[("KUMI_SHUTDOWN_TIMEOUT", "5")]);
    // 1. An idle keep-alive connection (already completed one request).
    let mut idle = s.connect();
    idle.write_all(b"GET /static/app.css HTTP/1.1\r\nhost: t\r\n\r\n").unwrap();
    let (head, _) = read_one(&mut idle);
    assert_eq!(status(&head), 200);
    // 2. An in-flight POST whose headers arrived, body arrives right after SIGTERM.
    let mut inflight = s.connect();
    let body = LOGIN.as_bytes();
    inflight
        .write_all(format!("POST /login HTTP/1.1\r\nhost: t\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n", body.len()).as_bytes())
        .unwrap();
    inflight.write_all(&body[..10]).unwrap();
    std::thread::sleep(Duration::from_millis(50));
    // Send SIGTERM to the running server.
    let pid = s.child.id().to_string();
    assert!(Command::new("kill").args(["-TERM", &pid]).status().unwrap().success());
    std::thread::sleep(Duration::from_millis(80));
    // Idle keep-alive connection is closed immediately on SIGTERM.
    let mut probe = [0u8; 16];
    idle.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    assert_eq!(idle.read(&mut probe).unwrap_or(0), 0, "idle socket should close on SIGTERM");
    // New connections are refused once the listener drops.
    assert!(TcpStream::connect(&s.addr).is_err(), "new connections must be refused during shutdown");
    // Finishing the in-flight request gets its full 200 OK response with connection: close!
    inflight.write_all(&body[10..]).unwrap();
    let reply = read_to_close(&mut inflight);
    assert!(status(&reply) == 200 && reply.contains(r#""user_id":1"#) && reply.contains("connection: close"), "{reply}");
    // Server exits cleanly with exit status 0 well before the 5 s shutdown timeout.
    let deadline = Instant::now() + Duration::from_secs(3);
    let exit = loop {
        if let Some(st) = s.child.try_wait().unwrap() {
            break st;
        }
        assert!(Instant::now() < deadline, "server did not exit cleanly after draining");
        std::thread::sleep(Duration::from_millis(20));
    };
    assert!(exit.success(), "expected clean exit status 0 on SIGTERM, got {exit:?}");
}
