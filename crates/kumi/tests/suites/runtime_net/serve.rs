//! Builds the example app and talks to the running binary over HTTP.
use crate::tmpkit;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::process::{Child, Command, Stdio};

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

fn start(name: &str) -> Server {
    let app = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/invoicing").canonicalize().unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_kumi")).arg("build").arg("--dir").arg(&app).output().expect("run kumi build");
    assert!(out.status.success(), "{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let binary = String::from_utf8_lossy(&out.stdout).lines().last().unwrap().to_string();
    let db = tmpkit::own(std::env::temp_dir().join(format!("kumi-serve-{}-{name}.db", std::process::id())));
    let _ = std::fs::remove_file(&db);
    let mut child = Command::new(binary)
        .env("KUMI_DEV", "1")
        .env("KUMI_ADDR", "127.0.0.1:0")
        .env("KUMI_DB", &db)
        .env("KUMI_SEED", app.join("seed.sql"))
        .stdout(Stdio::piped())
        .spawn()
        .expect("start the app");
    let mut line = String::new();
    let mut out = BufReader::new(child.stdout.take().unwrap());
    out.read_line(&mut line).unwrap();
    let addr = line.trim().rsplit("http://").next().unwrap().to_string();
    assert!(line.contains("listening on"), "unexpected first line: {line}");
    Server { child, _out: out, addr, db }
}

/// One request on its own connection. Returns (status, headers, body).
fn request(s: &Server, method: &str, path: &str, headers: &[(&str, &str)], body: &str) -> (u16, String, String) {
    let mut c = TcpStream::connect(&s.addr).unwrap();
    let mut req = format!("{method} {path} HTTP/1.1\r\nhost: {}\r\nconnection: close\r\ncontent-length: {}\r\n", s.addr, body.len());
    for (k, v) in headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    req.push_str("\r\n");
    req.push_str(body);
    c.write_all(req.as_bytes()).unwrap();
    let mut text = String::new();
    c.read_to_string(&mut text).unwrap();
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
    let status = head.split(' ').nth(1).and_then(|x| x.parse().ok()).unwrap_or(0);
    (status, head.to_string(), body.to_string())
}

const JSON: (&str, &str) = ("content-type", "application/json");
const ADA: (&str, &str) = ("x-kumi-actor", "1:user");

#[test]
fn the_example_app_serves_requests() {
    let s = start("basic");
    // Routing, the session cookie, and the built-in errors.
    let (status, head, body) = request(&s, "POST", "/login", &[JSON], r#"{"email":"ada@example.com","password":"invoicing-demo"}"#);
    assert_eq!(status, 200, "{head}\n{body}");
    assert!(head.contains("set-cookie: kumi_session=") && body.contains(r#""user_id":1"#), "{head}\n{body}");
    assert_eq!(request(&s, "GET", "/nope", &[], "").0, 404);
    assert_eq!(request(&s, "DELETE", "/login", &[], "").0, 405);
    assert_eq!(request(&s, "GET", "/invoices/1", &[("accept", "application/json")], "").0, 401);
    // A signed-out browser is sent to the login page.
    let (status, head, _) = request(&s, "GET", "/invoices/1", &[("accept", "text/html")], "");
    assert!(status == 303 && head.contains("location: /login"), "{head}");
    // A page as HTML and as JSON; ownership.
    let (status, _, body) = request(&s, "GET", "/invoices/1", &[ADA, ("accept", "text/html")], "");
    assert!(status == 200 && body.contains("Invoice #1") && body.contains("1,500.00"), "{body}");
    let (status, _, body) = request(&s, "GET", "/invoices/1", &[ADA, ("accept", "application/json")], "");
    assert!(status == 200 && body.contains(r#""total":150000"#), "{body}");
    assert_eq!(request(&s, "GET", "/invoices/3", &[ADA, ("accept", "application/json")], "").0, 404);
    // An action, its declared error, input rules, and a form post from a browser.
    let (status, _, body) = request(&s, "POST", "/invoices/1/send", &[ADA, JSON], "");
    assert!(status == 200 && body.contains(r#""status":"sent""#), "{body}");
    let (status, _, body) = request(&s, "POST", "/invoices/1/send", &[ADA, JSON], "");
    assert!(status == 409 && body.contains(r#""error":"not_a_draft""#), "{body}");
    let (status, _, body) = request(&s, "POST", "/invoices", &[ADA, JSON], r#"{"customer_id":"x"}"#);
    assert!(status == 422 && body.contains("customer_id: must be a whole number"), "{body}");
    let form = [ADA, ("accept", "text/html"), ("content-type", "application/x-www-form-urlencoded")];
    let (status, head, _) = request(&s, "POST", "/customers", &form, "name=Acme+%26+Sons&email=pay%40acme.example");
    assert!(status == 303 && head.contains("location: /customers"), "{head}");
    // Static files, and limits.
    let (status, head, _) = request(&s, "GET", "/static/app.css", &[], "");
    assert!(status == 200 && head.contains("content-type: text/css"), "{head}");
    let big = "x".repeat(20_000);
    assert_eq!(request(&s, "GET", "/login", &[("cookie", &big)], "").0, 200);
    let huge = "x".repeat(70_000);
    assert_eq!(request(&s, "GET", "/login", &[("cookie", &huge)], "").0, 431);
}

#[test]
fn a_live_page_is_pushed_only_when_its_rows_change() {
    let s = start("live");
    let mut c = TcpStream::connect(&s.addr).unwrap();
    c.write_all(format!("GET /invoices/1 HTTP/1.1\r\nhost: {}\r\naccept: text/event-stream\r\nx-kumi-actor: 1:user\r\n\r\n", s.addr).as_bytes()).unwrap();
    c.set_read_timeout(Some(std::time::Duration::from_millis(1500))).unwrap();
    let mut r = BufReader::new(c);
    let mut seen = String::new();
    let read_some = |r: &mut BufReader<TcpStream>, seen: &mut String| {
        let mut buf = [0u8; 16384];
        while let Ok(n) = r.read(&mut buf) {
            if n == 0 {
                break;
            }
            seen.push_str(&String::from_utf8_lossy(&buf[..n]));
            if seen.contains("event: html") {
                break;
            }
        }
    };
    // A write to another invoice must not wake this page.
    assert_eq!(request(&s, "POST", "/invoices", &[ADA, JSON], r#"{"customer_id":2}"#).0, 200);
    read_some(&mut r, &mut seen);
    assert!(seen.contains("text/event-stream") && !seen.contains("event: html"), "{seen}");
    // A write to this invoice must.
    assert_eq!(request(&s, "POST", "/invoices/1/send", &[ADA, JSON], "").0, 200);
    read_some(&mut r, &mut seen);
    assert!(seen.contains("event: html") && seen.contains("sent"), "{seen}");
}
