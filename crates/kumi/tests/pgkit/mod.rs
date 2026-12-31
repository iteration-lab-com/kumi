//! Shared by the end-to-end tests that need a PostgreSQL server: kumi's own private server
//! in a temporary folder, a way to run `kumi` against it, built apps started as server
//! processes with their output kept, and one HTTP request.
//!
//! No port is fixed: `kumi` picks its server's, and an app listens where the system puts it.
#![allow(dead_code)]
// `pub`: a test file that needs the helper itself takes this copy (`use ...::*`), since the
// same file loaded as two modules would keep two lists of what to remove.
pub(crate) use crate::tmpkit;
use kumi_rt::db::{Conn, Val};
use kumi_rt::postgres::{Config, PgConn};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// Where this test's private server lives, and the settings every `kumi` call gets.
pub struct Pg {
    pub dir: PathBuf,
}

/// The `kumi` binary under test. `KUMI_TEST_BIN` names another build, to see a test fail
/// against the code before a fix.
pub fn kumi_bin() -> PathBuf {
    std::env::var_os("KUMI_TEST_BIN").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(env!("CARGO_BIN_EXE_kumi")))
}

impl Pg {
    /// `None`, with a line saying so, when PostgreSQL is not installed.
    pub fn start(tag: &str) -> Option<Pg> {
        let pg = Pg { dir: tmp(&format!("{tag}-server")) };
        let (ok, out) = pg.kumi(Path::new("."), &["pg", "url"]);
        if !ok && out.contains("no PostgreSQL installation was found") {
            println!("skipped: PostgreSQL is not installed, so this was not tested against a server");
            return None;
        }
        assert!(ok, "{out}");
        Some(pg)
    }

    pub fn kumi(&self, dir: &Path, args: &[&str]) -> (bool, String) {
        self.kumi_with(dir, args, &[])
    }

    pub fn kumi_with(&self, dir: &Path, args: &[&str], env: &[(&str, &str)]) -> (bool, String) {
        let mut cmd = Command::new(kumi_bin());
        cmd.args(args).arg("--dir").arg(dir).env("KUMI_PG_DIR", &self.dir).env_remove("KUMI_PG_PORT").env_remove("KUMI_PG");
        for (k, v) in env {
            cmd.env(k, v);
        }
        let out = cmd.output().expect("run kumi");
        (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
    }

    /// The port the server listens on. `kumi` picks a free one when it starts the server
    /// and keeps it in a file next to the data.
    pub fn port(&self) -> u16 {
        let file = self.dir.join("port");
        std::fs::read_to_string(&file).ok().and_then(|p| p.trim().parse().ok()).unwrap_or_else(|| panic!("no port in {}", file.display()))
    }

    pub fn url(&self) -> String {
        let (ok, out) = self.kumi(Path::new("."), &["pg", "url"]);
        assert!(ok, "{out}");
        out.lines().last().unwrap_or_default().trim().to_string()
    }

    /// The URL of `schema` in the test server: one app's database.
    pub fn db(&self, schema: &str) -> String {
        format!("{}?options=-c%20search_path%3D{schema}", self.url())
    }

    /// The URL of `schema` for an app that is given a role of its own, as `docs/deploy.md` says
    /// to give a deployed app: no superuser, no right to make roles or databases, owner of that
    /// schema and of nothing else. With `fresh` the schema is made anew; without, it and the
    /// role are made only if they are not there, so that a second start finds the first one's rows.
    pub fn role_db(&self, schema: &str, fresh: bool) -> String {
        let role = format!("app_{schema}");
        let mut admin = self.connect(None);
        if fresh {
            admin.batch(&format!("DROP SCHEMA IF EXISTS {schema} CASCADE")).unwrap();
        }
        admin
            .batch(&format!(
                "DO $$ BEGIN IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = '{role}') THEN \
                 CREATE ROLE {role} LOGIN PASSWORD 'for-the-test-only' NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS; END IF; END $$; \
                 CREATE SCHEMA IF NOT EXISTS {schema} AUTHORIZATION {role}; ALTER ROLE {role} SET search_path = {schema}"
            ))
            .unwrap_or_else(|e| panic!("cannot make the role and schema {schema} for the app: {e}"));
        format!("postgres://{role}:for-the-test-only@127.0.0.1:{}/postgres?options=-c%20search_path%3D{schema}", self.port())
    }

    /// `role_db` with a new, empty schema.
    pub fn plain_db(&self, schema: &str) -> String {
        self.role_db(schema, true)
    }

    /// A connection of the test's own, with `schema` as its search path when one is given.
    pub fn connect(&self, schema: Option<&str>) -> PgConn {
        let url = match schema {
            Some(s) => self.db(s),
            None => self.url(),
        };
        PgConn::connect(&Config::parse(&url).unwrap()).expect("connect to the test server")
    }

    /// A new, empty schema of that name.
    pub fn schema(&self, name: &str) {
        self.connect(None).batch(&format!("DROP SCHEMA IF EXISTS {name} CASCADE; CREATE SCHEMA {name}")).unwrap();
    }
}

impl Drop for Pg {
    fn drop(&mut self) {
        let _ = self.kumi(Path::new("."), &["pg", "stop"]);
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// A port that was free a moment ago, for the few places that must name one before
/// anything listens there (a settings file that holds an address). The system picks it and
/// it is let go again, so someone else can take it first: whoever uses it must be ready to
/// ask again. Everything that can listens on port 0 instead and says where it ended up.
pub fn free_port() -> u16 {
    TcpListener::bind(("127.0.0.1", 0)).and_then(|l| l.local_addr()).map(|a| a.port()).expect("a free port")
}

pub fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap()
}

/// A path in the temp folder that belongs to this test process, with nothing at it.
pub fn tmp(name: &str) -> PathBuf {
    let dir = tmpkit::own(std::env::temp_dir().join(format!("kumi-kit-{}-{name}", std::process::id())));
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_file(&dir);
    dir
}

/// A program from outside the suite, with a temp folder this test binary owns (`tmpkit::tool`).
pub fn tool(program: impl AsRef<std::ffi::OsStr>) -> Command {
    tmpkit::tool(program)
}

pub fn write(dir: &Path, file: &str, text: &str) {
    let path = dir.join(file);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// A script folder: `id` is `<shard>/<name>`.
pub fn script(dir: &Path, id: &str, spec: &str, body: &str) {
    write(dir, &format!("scripts/{id}/spec.toml"), spec);
    write(dir, &format!("scripts/{id}/body.rs"), body);
}

pub fn int(c: &mut dyn Conn, sql: &str) -> i64 {
    match c.query(sql, &[]).unwrap_or_else(|e| panic!("{sql}: {e}")).first().and_then(|r| r.first()) {
        Some(Val::Int(n)) => *n,
        other => panic!("{sql}: expected one integer, got {other:?}"),
    }
}

pub fn text(c: &mut dyn Conn, sql: &str) -> String {
    match c.query(sql, &[]).unwrap_or_else(|e| panic!("{sql}: {e}")).first().and_then(|r| r.first()) {
        Some(Val::Text(s)) => s.clone(),
        Some(Val::Int(n)) => n.to_string(),
        other => panic!("{sql}: expected one value, got {other:?}"),
    }
}

/// Wait until `done` is true, or fail with `what` and what `context` returns.
pub fn eventually(what: &str, secs: u64, mut done: impl FnMut() -> bool, context: impl Fn() -> String) {
    let until = Instant::now() + Duration::from_secs(secs);
    while !done() {
        assert!(Instant::now() < until, "timed out after {secs} s waiting until {what}\n{}", context());
        std::thread::sleep(Duration::from_millis(25));
    }
}

/// `kumi build` in `dir`; the path of the binary.
pub fn build(pg: &Pg, dir: &Path) -> PathBuf {
    let (ok, out) = pg.kumi(dir, &["build"]);
    assert!(ok, "{out}");
    PathBuf::from(out.lines().rev().find(|l| l.contains(".kumi")).unwrap_or_else(|| panic!("no binary named in:\n{out}")))
}

/// A built app running as a server process. Its standard output (the mail it "sends" with
/// `KUMI_MAIL=log`) and its log (standard error) are kept in files.
#[derive(Debug)]
pub struct Server {
    pub child: Child,
    pub addr: String,
    pub out: PathBuf,
    pub log: PathBuf,
}

impl Server {
    /// Start `binary` with `db` as its database. Returns once it is listening, or `Err` with
    /// what it printed when it exits first.
    pub fn start(binary: &Path, db: &str, tag: &str, env: &[(&str, &str)]) -> Result<Server, String> {
        let mut s = Server::spawn(binary, db, tag, env);
        s.wait_listening().map(|()| s)
    }

    /// Start it without waiting for it to listen.
    pub fn spawn(binary: &Path, db: &str, tag: &str, env: &[(&str, &str)]) -> Server {
        let (out, log) = (tmp(&format!("{tag}.out")), tmp(&format!("{tag}.log")));
        let mut cmd = Command::new(binary);
        cmd.env("KUMI_DEV", "1")
            .env("KUMI_ADDR", "127.0.0.1:0")
            .env("KUMI_DB", db)
            .env_remove("KUMI_SEED")
            .env_remove("KUMI_MAX_BODY")
            .env_remove("KUMI_BASELINE")
            .env_remove("KUMI_MIGRATE")
            .stdin(Stdio::null())
            .stdout(std::fs::File::create(&out).unwrap())
            .stderr(std::fs::File::create(&log).unwrap());
        for (k, v) in env {
            cmd.env(k, v);
        }
        let child = cmd.spawn().expect("start the app");
        // The system picks the port: `wait_listening` reads the address the app prints.
        Server { child, addr: String::new(), out, log }
    }

    pub fn wait_listening(&mut self) -> Result<(), String> {
        let until = Instant::now() + Duration::from_secs(60);
        loop {
            if let Some(addr) =
                self.stdout().lines().find_map(|l| l.contains("listening on http://").then(|| l.trim().rsplit("http://").next().unwrap().to_string()))
                && TcpStream::connect(&addr).is_ok()
            {
                self.addr = addr;
                return Ok(());
            }
            if let Ok(Some(status)) = self.child.try_wait() {
                return Err(format!("the app exited ({status}) before listening:\n{}{}", self.stdout(), self.log()));
            }
            assert!(Instant::now() < until, "the app neither listened nor exited:\n{}", self.log());
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    pub fn stdout(&self) -> String {
        std::fs::read_to_string(&self.out).unwrap_or_default()
    }

    pub fn log(&self) -> String {
        std::fs::read_to_string(&self.log).unwrap_or_default()
    }

    /// Stop the process the hard way (SIGKILL), as a crash would.
    pub fn kill(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.kill();
        let _ = std::fs::remove_file(&self.out);
        let _ = std::fs::remove_file(&self.log);
    }
}

/// One request on its own connection. Returns (status, headers, body).
pub fn request(addr: &str, method: &str, path: &str, headers: &[(&str, &str)], body: &str) -> (u16, String, String) {
    let mut c = TcpStream::connect(addr).unwrap();
    let mut req = format!("{method} {path} HTTP/1.1\r\nhost: {addr}\r\nconnection: close\r\ncontent-length: {}\r\n", body.len());
    for (k, v) in headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    req.push_str("\r\n");
    req.push_str(body);
    c.write_all(req.as_bytes()).unwrap();
    let mut text = String::new();
    let _ = c.read_to_string(&mut text);
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
    let status = head.split(' ').nth(1).and_then(|x| x.parse().ok()).unwrap_or(0);
    (status, head.to_string(), body.to_string())
}

pub const JSON: (&str, &str) = ("content-type", "application/json");
pub const ADA: (&str, &str) = ("x-kumi-actor", "1:user");

/// `kumi` for an app that needs no PostgreSQL server.
pub fn kumi(dir: &Path, args: &[&str]) -> (bool, String) {
    let out = Command::new(kumi_bin()).args(args).arg("--dir").arg(dir).output().expect("run kumi");
    (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

/// `kumi build` for such an app; the path of the binary.
pub fn build_plain(dir: &Path) -> PathBuf {
    let (ok, out) = kumi(dir, &["build"]);
    assert!(ok, "{out}");
    PathBuf::from(out.lines().rev().find(|l| l.contains(".kumi")).unwrap_or_else(|| panic!("no binary named in:\n{out}")))
}
