//! Helpers for the capability tests: a small app in a fresh folder, and the example app
//! running as a built binary.
#![allow(dead_code)]
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

pub fn kumi(dir: &Path, args: &[&str]) -> (bool, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_kumi")).args(args).arg("--dir").arg(dir).output().expect("run kumi");
    (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

pub fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap()
}

/// An app named `notes` with one table, in a fresh folder, holding `files` (path, text).
pub fn app(name: &str, files: &[(&str, &str)]) -> PathBuf {
    static SEQ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("kumi-cap-{}-{seq}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("kumi.toml"), "name = \"notes\"\n").unwrap();
    std::fs::write(dir.join("schema.sql"), "CREATE TABLE notes (id INTEGER PRIMARY KEY, owner_id INTEGER NOT NULL, body TEXT NOT NULL);\n").unwrap();
    for (path, text) in files {
        let p = dir.join(path);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }
    dir
}

pub struct Server {
    child: Child,
    /// Kept open so the app can keep writing to its stdout.
    _out: BufReader<std::process::ChildStdout>,
    pub addr: String,
    pub db: PathBuf,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        for ext in ["", "-wal", "-shm", "-lock"] {
            let _ = std::fs::remove_file(format!("{}{ext}", self.db.display()));
        }
        // The files the app kept beside its database go with it.
        let _ = std::fs::remove_dir_all(format!("{}.files", self.db.display()));
    }
}

#[derive(Debug)]
pub struct Answer {
    pub status: u16,
    /// The status line and the headers, as sent.
    pub head: String,
    pub body: String,
    /// The body's bytes, for answers that are not text.
    pub bytes: Vec<u8>,
}

impl Answer {
    /// The value of a header, by its lower-case name.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.head.lines().skip(1).find_map(|l| l.split_once(": ").filter(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v))
    }
    /// `name=value` of the session cookie this answer set.
    pub fn cookie(&self) -> String {
        self.header("set-cookie").and_then(|c| c.split(';').next()).expect("a session cookie").to_string()
    }
}

fn build(app: &Path) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_kumi")).arg("build").arg("--dir").arg(app).output().expect("run kumi build");
    assert!(out.status.success(), "{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).lines().last().unwrap().to_string()
}

fn command(app: &Path, name: &str, env: &[(&str, &str)]) -> (Command, PathBuf) {
    static SEQ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let binary = build(app);
    let db = std::env::temp_dir().join(format!("kumi-cap-{}-{seq}-{name}.db", std::process::id()));
    for ext in ["", "-wal", "-shm", "-lock"] {
        let _ = std::fs::remove_file(format!("{}{ext}", db.display()));
    }
    let mut c = Command::new(binary);
    c.env("KUMI_DEV", "1").env("KUMI_ADDR", "127.0.0.1:0").env("KUMI_DB", &db).env_remove("KUMI_PASSWORD_COST");
    if app.join("seed.sql").exists() {
        c.env("KUMI_SEED", app.join("seed.sql"));
    }
    for (k, v) in env {
        c.env(k, v);
    }
    (c, db)
}

/// Build the app in `dir` and run it on a database of its own, with `env` set.
pub fn serve(dir: &Path, name: &str, env: &[(&str, &str)]) -> Server {
    let (mut c, db) = command(dir, name, env);
    let mut child = c.stdout(Stdio::piped()).spawn().expect("start the app");
    let mut line = String::new();
    let mut out = BufReader::new(child.stdout.take().unwrap());
    out.read_line(&mut line).unwrap();
    assert!(line.contains("listening on"), "unexpected first line: {line}");
    let addr = line.trim().rsplit("http://").next().unwrap().to_string();
    Server { child, _out: out, addr, db }
}

/// The invoicing example, built and running with its seed.
pub fn serve_example(name: &str, env: &[(&str, &str)]) -> Server {
    serve(&repo().join("examples/invoicing"), name, env)
}

/// Start the example with settings it must refuse, and return what it said.
pub fn start_example_expecting_failure(name: &str, env: &[(&str, &str)]) -> String {
    let (mut c, db) = command(&repo().join("examples/invoicing"), name, env);
    let out = c.output().expect("start the app");
    let _ = std::fs::remove_file(db);
    assert!(!out.status.success(), "the server started");
    format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))
}

pub const JSON: (&str, &str) = ("content-type", "application/json");
pub const ADA: (&str, &str) = ("x-kumi-actor", "1:user");

impl Server {
    /// One request on its own connection.
    pub fn request(&self, method: &str, path: &str, headers: &[(&str, &str)], body: &str) -> Answer {
        let mut c = TcpStream::connect(&self.addr).unwrap();
        let mut req = format!("{method} {path} HTTP/1.1\r\nhost: {}\r\nconnection: close\r\ncontent-length: {}\r\n", self.addr, body.len());
        for (k, v) in headers.iter().filter(|(_, v)| !v.is_empty()) {
            req.push_str(&format!("{k}: {v}\r\n"));
        }
        req.push_str("\r\n");
        req.push_str(body);
        c.write_all(req.as_bytes()).unwrap();
        let mut all = Vec::new();
        c.read_to_end(&mut all).unwrap();
        let at = all.windows(4).position(|w| w == b"\r\n\r\n").unwrap_or(all.len());
        let head = String::from_utf8_lossy(&all[..at]).to_string();
        let bytes = all.get(at + 4..).unwrap_or(&[]).to_vec();
        let status = head.split(' ').nth(1).and_then(|x| x.parse().ok()).unwrap_or(0);
        Answer { status, head, body: String::from_utf8_lossy(&bytes).to_string(), bytes }
    }
    /// One text value read from the server's SQLite database.
    pub fn sql_text(&self, sql: &str) -> String {
        let c = rusqlite::Connection::open(&self.db).unwrap();
        c.query_row(sql, [], |r| r.get::<_, String>(0)).unwrap()
    }
    pub fn sql_int(&self, sql: &str) -> i64 {
        let c = rusqlite::Connection::open(&self.db).unwrap();
        c.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap()
    }
}
