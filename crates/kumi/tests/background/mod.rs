//! Shared by the tests of scheduled jobs and the call log: a small app built in a temp folder,
//! its server, one HTTP request, and a look into its database.
#![allow(dead_code)]
// `pub`: a test file that needs the helper itself takes this copy (`use ...::*`), since the
// same file loaded as two modules would keep two lists of what to remove.
pub(crate) use crate::tmpkit;
use kumi_rt::db::{Conn, Val};
use kumi_rt::sqlite::Sqlite;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

pub fn kumi(dir: &Path, args: &[&str]) -> (bool, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_kumi")).args(args).arg("--dir").arg(dir).output().expect("run kumi");
    (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

pub fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64
}

fn script(dir: &Path, id: &str, spec: &str, body: &str, view: Option<&str>) {
    let s = dir.join("scripts").join(id);
    std::fs::create_dir_all(&s).unwrap();
    std::fs::write(s.join("spec.toml"), spec).unwrap();
    std::fs::write(s.join("body.rs"), body).unwrap();
    if let Some(v) = view {
        std::fs::write(s.join("view.html"), v).unwrap();
    }
}

/// An app folder that is deleted when the test ends.
pub struct AppDir(pub PathBuf);

impl Drop for AppDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Write the app: notes you can add and list, a script that panics on one input, a job on
/// `tick_schedule` that stores the time of each run, and a job that always fails.
pub fn app(name: &str, tick_schedule: &str) -> AppDir {
    static SEQ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = tmpkit::own(std::env::temp_dir().join(format!("kumi-bg-{}-{seq}-{name}", std::process::id())));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("kumi.toml"), "name = \"bg\"\n").unwrap();
    std::fs::write(
        dir.join("schema.sql"),
        "CREATE TABLE notes (id INTEGER PRIMARY KEY, owner_id INTEGER NOT NULL, body TEXT NOT NULL);\nCREATE INDEX notes_owner ON notes (owner_id);\nCREATE TABLE ticks (id INTEGER PRIMARY KEY, at_ms INTEGER NOT NULL);\n",
    )
    .unwrap();
    script(
        &dir,
        "notes/add",
        r#"kind = "action"
route = "POST /notes"
actor = "user"

[input]
body = { type = "text", max = 20 }

[output]
id = "int"

[errors]
banned = 409

[effects]
write = ["notes"]

[query.insert]
sql = "INSERT INTO notes (owner_id, body) VALUES (:owner_id, :body)"
args = { owner_id = "int", body = "text" }
returns = "id"

[[example]]
name = "adds a note"
input = { body = "hello" }
ok = { id = 1 }

[[example]]
name = "refuses spam"
input = { body = "spam" }
err = "banned"
"#,
        "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    if input.body == \"spam\" {\n        return Err(Error::Banned);\n    }\n    let id = cx.db.insert(cx.actor.id, &input.body)?;\n    Ok(Output { id })\n}\n",
        None,
    );
    script(
        &dir,
        "notes/list",
        r#"kind = "page"
route = "GET /notes"
actor = "user"

[output]
notes = "rows:mine"

[effects]
read = ["notes"]

[query.mine]
sql = "SELECT id, body FROM notes WHERE owner_id = :owner_id ORDER BY id"
args = { owner_id = "int" }
returns = "many"

[[example]]
name = "lists nothing at first"
ok = { notes = 0 }
"#,
        "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    let _ = input;\n    let notes = cx.db.mine(cx.actor.id)?;\n    Ok(Output { notes })\n}\n",
        Some("<ul>{% for n in notes %}<li>{{ n.body }}</li>{% end %}</ul>\n"),
    );
    script(
        &dir,
        "notes/boom",
        r#"kind = "action"
route = "POST /boom"
actor = "public"

[input]
key = { type = "text", max = 20 }

[output]
n = "int"

[[example]]
name = "is fine with most keys"
input = { key = "a" }
ok = { n = 0 }
"#,
        "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    let _ = cx.now;\n    let empty: Vec<i64> = Vec::new();\n    // Indexing past the end panics: the one way a body can.\n    let n = if input.key == \"boom\" { empty[3] } else { 0 };\n    Ok(Output { n })\n}\n",
        None,
    );
    script(
        &dir,
        "ticks/tick",
        &format!(
            r#"kind = "job"
schedule = "{tick_schedule}"

[output]
id = "int"

[effects]
write = ["ticks"]

[query.insert]
sql = "INSERT INTO ticks (at_ms) VALUES (:now)"
args = {{ now = "int" }}
returns = "id"

[[example]]
name = "stores the time"
ok = {{ id = 1 }}
db = [{{ sql = "SELECT COUNT(*) FROM ticks", is = 1 }}]
"#
        ),
        "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    let _ = input;\n    let id = cx.db.insert(cx.now)?;\n    Ok(Output { id })\n}\n",
        None,
    );
    script(
        &dir,
        "ticks/fail",
        r#"kind = "job"

[output]
done = "bool"

[errors]
nope = 409

[[example]]
name = "always fails"
err = "nope"
"#,
        "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    let _ = (cx.now, input);\n    Err(Error::Nope)\n}\n",
        None,
    );
    script(
        &dir,
        "ticks/kick",
        r#"kind = "action"
route = "POST /kick"
actor = "public"

[output]
queued = "bool"

[effects]
jobs = ["ticks/fail"]

[[example]]
name = "queues the failing job"
ok = { queued = true }
jobs = 1
"#,
        "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    let _ = input;\n    cx.jobs.ticks_fail(0);\n    Ok(Output { queued: true })\n}\n",
        None,
    );
    AppDir(dir)
}

/// Build the app's server binary and return its path.
pub fn build(app: &AppDir) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_kumi")).arg("build").arg("--dir").arg(&app.0).output().expect("run kumi build");
    assert!(out.status.success(), "{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    // The path is the last line of stdout. On a machine's first build stderr has lines too.
    String::from_utf8_lossy(&out.stdout).lines().last().unwrap().to_string()
}

pub struct Server {
    child: Child,
    /// Kept open so the app can keep writing to its stdout.
    _out: BufReader<std::process::ChildStdout>,
    pub addr: String,
    /// What the server wrote to stderr goes to this file.
    pub log: PathBuf,
}

impl Server {
    pub fn pid(&self) -> u32 {
        self.child.id()
    }
    pub fn stop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
    /// Close our end of a piped stderr, so the server's writes to it fail from now on.
    pub fn close_stderr(&mut self) {
        drop(self.child.stderr.take());
    }
    /// What the server has written to stderr so far.
    pub fn stderr(&self) -> String {
        std::fs::read_to_string(&self.log).unwrap_or_default()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Start the server on a port the system picks, with its database inside the app folder. `stderr` is where its
/// log goes; `None` sends it to a file next to the database.
pub fn start(app: &AppDir, binary: &str, env: &[(&str, &str)], stderr: Option<Stdio>) -> Server {
    let log = app.0.join("stderr.log");
    let err = stderr.unwrap_or_else(|| std::fs::OpenOptions::new().create(true).append(true).open(&log).unwrap().into());
    let mut child = Command::new(binary)
        .env_remove("KUMI_CALL_LOG")
        .env_remove("KUMI_CALL_LOG_ROWS")
        .env("KUMI_DEV", "1")
        .env("KUMI_ADDR", "127.0.0.1:0")
        .env("KUMI_DB", db_path(app))
        .envs(env.iter().copied())
        .stdout(Stdio::piped())
        .stderr(err)
        .spawn()
        .expect("start the app");
    let mut line = String::new();
    let mut out = BufReader::new(child.stdout.take().unwrap());
    out.read_line(&mut line).unwrap();
    assert!(line.contains("listening on"), "unexpected first line: {line:?}\n{}", std::fs::read_to_string(&log).unwrap_or_default());
    let addr = line.trim().rsplit("http://").next().unwrap().to_string();
    Server { child, _out: out, addr, log }
}

pub fn db_path(app: &AppDir) -> PathBuf {
    app.0.join("bg.db")
}

/// A second connection to the app's database, for looking at what the server stored.
pub fn db(app: &AppDir) -> Sqlite {
    Sqlite::open(&db_path(app).to_string_lossy()).expect("open the app's database")
}

/// The first column of the first row, as an integer.
pub fn int(c: &mut Sqlite, sql: &str) -> i64 {
    match c.query(sql, &[]).unwrap_or_else(|e| panic!("{sql}: {e}")).first().and_then(|r| r.first()) {
        Some(Val::Int(n)) => *n,
        other => panic!("{sql}: expected a number, got {other:?}"),
    }
}

/// One request on its own connection. Returns (status, body).
pub fn request(s: &Server, method: &str, path: &str, headers: &[(&str, &str)], body: &str) -> (u16, String) {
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
    (head.split(' ').nth(1).and_then(|x| x.parse().ok()).unwrap_or(0), body.to_string())
}

pub const JSON: (&str, &str) = ("content-type", "application/json");
pub const ADA: (&str, &str) = ("x-kumi-actor", "7:user");

/// Wait until `check` holds, looking every 50 ms, and fail with `what` after `secs`.
pub fn eventually(what: &str, secs: u64, mut check: impl FnMut() -> bool) {
    let until = Instant::now() + Duration::from_secs(secs);
    while !check() {
        assert!(Instant::now() < until, "timed out waiting until {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}
