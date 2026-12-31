//! Many clients writing at once through the running example app: every write is answered,
//! none is lost, and what the database holds is what the answers said.
use crate::tmpkit;
use kumi_rt::db::{Conn, Val};
use std::collections::BTreeSet;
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
    let db = tmpkit::own(std::env::temp_dir().join(format!("kumi-writes-{}-{name}.db", std::process::id())));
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

/// A client that keeps its connection, as a proxy does.
struct Client {
    addr: String,
    stream: BufReader<TcpStream>,
}

impl Client {
    fn new(s: &Server) -> Client {
        Client { addr: s.addr.clone(), stream: BufReader::new(TcpStream::connect(&s.addr).unwrap()) }
    }
    /// One request as Ada, asking for JSON. Returns (status, body).
    fn request(&mut self, method: &str, path: &str, body: &str) -> (u16, String) {
        let req = format!(
            "{method} {path} HTTP/1.1\r\nhost: {}\r\nx-kumi-actor: 1:user\r\naccept: application/json\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{body}",
            self.addr,
            body.len()
        );
        self.stream.get_mut().write_all(req.as_bytes()).unwrap();
        let (mut status, mut length, mut line) = (0, 0, String::new());
        loop {
            line.clear();
            assert!(self.stream.read_line(&mut line).unwrap() > 0, "the server closed the connection");
            if line.starts_with("HTTP/1.1 ") {
                status = line.split(' ').nth(1).and_then(|x| x.parse().ok()).unwrap_or(0);
            } else if let Some(n) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                length = n.trim().parse().unwrap();
            } else if line == "\r\n" {
                break;
            }
        }
        let mut body = vec![0; length];
        self.stream.read_exact(&mut body).unwrap();
        (status, String::from_utf8(body).unwrap())
    }
}

/// The integer after `"name":` in a JSON body.
fn field(body: &str, name: &str) -> i64 {
    let at = body.find(&format!("\"{name}\":")).unwrap_or_else(|| panic!("no {name} in {body}")) + name.len() + 3;
    body[at..].chars().take_while(|c| c.is_ascii_digit()).collect::<String>().parse().unwrap()
}

fn int(c: &mut dyn Conn, sql: &str) -> i64 {
    match c.query(sql, &[]).unwrap().first().and_then(|r| r.first()) {
        Some(Val::Int(n)) => *n,
        other => panic!("{sql}: {other:?}"),
    }
}

#[test]
fn concurrent_writers_are_all_answered_and_the_database_holds_what_they_were_told() {
    const WRITERS: usize = 12;
    const LINES: usize = 40;
    let s = start("many");
    let mut setup = Client::new(&s);
    let invoices: Vec<i64> = (0..WRITERS)
        .map(|_| {
            let (status, body) = setup.request("POST", "/invoices", r#"{"customer_id":1}"#);
            assert_eq!(status, 200, "{body}");
            field(&body, "id")
        })
        .collect();
    let done = std::sync::atomic::AtomicBool::new(false);
    let (s, done) = (&s, &done);
    let answers: Vec<Vec<(i64, i64)>> = std::thread::scope(|scope| {
        // Readers the whole time: a page with several queries, which never waits for a writer.
        let readers: Vec<_> = (0..4)
            .map(|_| {
                scope.spawn(|| {
                    let (mut c, mut pages) = (Client::new(s), 0);
                    while !done.load(std::sync::atomic::Ordering::Acquire) {
                        let (status, body) = c.request("GET", "/invoices/1", "");
                        assert!(status == 200 && body.contains(r#""total":150000"#), "{status} {body}");
                        pages += 1;
                    }
                    pages
                })
            })
            .collect();
        let writers: Vec<_> = invoices
            .iter()
            .map(|&invoice| {
                scope.spawn(move || {
                    let mut c = Client::new(s);
                    (1..=LINES as i64)
                        .map(|n| {
                            let line = format!(r#"{{"description":"Line {n}","quantity":{n},"unit_price":100}}"#);
                            let (status, body) = c.request("POST", &format!("/invoices/{invoice}/lines"), &line);
                            assert_eq!(status, 200, "{body}");
                            assert_eq!(field(&body, "id"), invoice);
                            (field(&body, "line_id"), field(&body, "total"))
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        let answers = writers.into_iter().map(|w| w.join().unwrap()).collect();
        done.store(true, std::sync::atomic::Ordering::Release);
        for r in readers {
            assert!(r.join().unwrap() > 0);
        }
        answers
    });
    // Each writer saw its own invoice grow by exactly its own lines, in order: the total a
    // call returned is the total its own transaction left behind.
    for told in &answers {
        let mut sum = 0;
        for (n, (_, total)) in told.iter().enumerate() {
            sum += (n as i64 + 1) * 100;
            assert_eq!(*total, sum);
        }
    }
    let ids: BTreeSet<i64> = answers.iter().flatten().map(|(id, _)| *id).collect();
    assert_eq!(ids.len(), WRITERS * LINES, "two calls were given the same line id");
    let mut db = kumi_rt::sqlite::Sqlite::open(&s.db.to_string_lossy()).unwrap();
    assert_eq!(int(&mut db, "SELECT COUNT(*) FROM lines"), 4 + (WRITERS * LINES) as i64);
    assert_eq!(
        int(
            &mut db,
            "SELECT COUNT(*) FROM invoices i WHERE i.id > 3 AND i.total != (SELECT COALESCE(SUM(quantity * unit_price), 0) FROM lines WHERE invoice_id = i.id)"
        ),
        0
    );
    assert_eq!(int(&mut db, "SELECT COUNT(*) FROM invoices WHERE id > 3 AND total = 82000"), WRITERS as i64);
}
