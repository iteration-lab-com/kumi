//! Schema migrations end to end: `kumi check` holds the migrations and `schema.sql`
//! together, `kumi migrate new` writes the simple changes, and a built binary brings an
//! older database forward when it starts, or refuses to and says why.
use crate::tmpkit;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

fn kumi(dir: &Path, args: &[&str]) -> (bool, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_kumi")).args(args).arg("--dir").arg(dir).output().expect("run kumi");
    (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

const USERS: &str = "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT NOT NULL);\n";
const NOTES: &str = "CREATE TABLE notes (id INTEGER PRIMARY KEY, owner_id INTEGER NOT NULL REFERENCES users (id), body TEXT NOT NULL);\n";
const INDEX: &str = "CREATE INDEX notes_owner ON notes (owner_id);\n";

fn v1() -> String {
    format!("{USERS}{NOTES}{INDEX}")
}

/// The second version of the schema: a new column with a default, and a new table.
fn v2() -> String {
    format!(
        "{USERS}{}{INDEX}CREATE TABLE tags (id INTEGER PRIMARY KEY, name TEXT NOT NULL);\n",
        NOTES.replace("body TEXT NOT NULL", "body TEXT NOT NULL, kind TEXT NOT NULL DEFAULT 'memo'")
    )
}

const KIND: &str = "ALTER TABLE notes ADD COLUMN kind TEXT NOT NULL DEFAULT 'memo';\nUPDATE notes SET kind = 'old';\n";
/// Reads what the migration before it wrote, so it only works in order.
const TAGS: &str = "CREATE TABLE tags (id INTEGER PRIMARY KEY, name TEXT NOT NULL);\nINSERT INTO tags (name) SELECT DISTINCT kind FROM notes;\n";

/// A one-script app in a fresh folder: `POST /notes` adds a note for the caller.
fn app(name: &str) -> PathBuf {
    let dir = tmpkit::own(std::env::temp_dir().join(format!("kumi-migrate-{}-{name}", std::process::id())));
    let _ = std::fs::remove_dir_all(&dir);
    let s = dir.join("scripts/notes/add");
    std::fs::create_dir_all(&s).unwrap();
    std::fs::write(dir.join("kumi.toml"), "name = \"notes\"\n").unwrap();
    std::fs::write(dir.join("schema.sql"), v1()).unwrap();
    std::fs::write(dir.join("seed.sql"), "INSERT INTO users (id, name) VALUES (1, 'Ada');\n").unwrap();
    std::fs::write(
        s.join("spec.toml"),
        r#"kind = "action"
route = "POST /notes"
actor = "user"

[input]
body = { type = "text", max = 100 }

[output]
id = "int"

[effects]
write = ["notes"]

[query.insert]
sql = "INSERT INTO notes (owner_id, body) VALUES (:owner_id, :body)"
args = { owner_id = "int", body = "text" }
returns = "id"

[[example]]
name = "adds a note"
seed = "INSERT INTO users (id, name) VALUES (1, 'Ada')"
input = { body = "hello" }
ok = { id = 1 }
"#,
    )
    .unwrap();
    std::fs::write(
        s.join("body.rs"),
        "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    let id = cx.db.insert(cx.actor.id, &input.body)?;\n    Ok(Output { id })\n}\n",
    )
    .unwrap();
    dir
}

/// Replace the schema and the whole `migrations/` folder. No files means no folder.
fn set(dir: &Path, schema: &str, migrations: &[(&str, &str)]) {
    std::fs::write(dir.join("schema.sql"), schema).unwrap();
    let _ = std::fs::remove_dir_all(dir.join("migrations"));
    if !migrations.is_empty() {
        std::fs::create_dir_all(dir.join("migrations")).unwrap();
    }
    for (name, sql) in migrations {
        std::fs::write(dir.join("migrations").join(name), sql).unwrap();
    }
}

/// The script as the second schema needs it: it writes the new column.
fn use_kind(dir: &Path) {
    let p = dir.join("scripts/notes/add/spec.toml");
    let text = std::fs::read_to_string(&p).unwrap();
    std::fs::write(p, text.replace("(owner_id, body) VALUES (:owner_id, :body)", "(owner_id, body, kind) VALUES (:owner_id, :body, 'new')")).unwrap();
}

fn passes(dir: &Path, what: &str) {
    let (ok, out) = kumi(dir, &["check"]);
    assert!(ok, "{what}: expected the check to pass, got:\n{out}");
}

fn fails(dir: &Path, what: &str, code: &str, needles: &[&str]) {
    let (ok, out) = kumi(dir, &["check"]);
    assert!(!ok, "{what}: expected a failure, got:\n{out}");
    assert!(out.contains(&format!("error[{code}]")), "{what}: expected {code}, got:\n{out}");
    for n in needles {
        assert!(out.contains(n), "{what}: expected the message to mention {n:?}, got:\n{out}");
    }
}

#[test]
fn the_check_holds_migrations_and_schema_together() {
    let dir = app("check");
    let init = format!("{USERS}{NOTES}");
    // Reached in two steps, and written differently: case, spacing and comments do not count.
    set(
        &dir,
        &v1(),
        &[
            (
                "0001_init.sql",
                "create table users (id integer primary key, name text not null);\n-- the notes\ncreate table notes (\n  id integer primary key,\n  owner_id integer not null references users (id),\n  body text not null\n);\n",
            ),
            ("0002_index.sql", INDEX),
        ],
    );
    passes(&dir, "two steps");
    // A column changed by rebuilding the table, with a data change in between.
    set(
        &dir,
        &v1().replace("name TEXT NOT NULL", "name TEXT NOT NULL CHECK (length(name) > 0)"),
        &[
            ("0001_init.sql", &v1()),
            (
                "0002_names.sql",
                "UPDATE users SET name = '?' WHERE name = '';\nCREATE TABLE users_new (id INTEGER PRIMARY KEY, name TEXT NOT NULL CHECK (length(name) > 0));\nINSERT INTO users_new (id, name) SELECT id, name FROM users;\nDROP TABLE users;\nALTER TABLE users_new RENAME TO users;\n",
            ),
        ],
    );
    passes(&dir, "a rebuilt table");

    // A column schema.sql has and no migration adds. The fix carries the statement.
    set(&dir, &v2(), &[("0001_init.sql", &v1()), ("0002_tags.sql", "CREATE TABLE tags (id INTEGER PRIMARY KEY, name TEXT NOT NULL);\n")]);
    fails(
        &dir,
        "missing column",
        "E204",
        &[
            "column `notes.kind` is in schema.sql, but no migration adds it",
            "fix: add it in a new migration: `ALTER TABLE notes ADD COLUMN kind TEXT NOT NULL DEFAULT 'memo';`",
            "1 problem found",
        ],
    );
    // The same column with another type, nullability or default.
    set(&dir, &v1(), &[("0001_init.sql", &v1().replace("body TEXT NOT NULL", "body VARCHAR(100) NOT NULL"))]);
    fails(&dir, "type", "E204", &["column `notes.body` is TEXT in schema.sql and VARCHAR(100) after the migrations", "rebuild `notes`", "1 problem found"]);
    set(&dir, &v1(), &[("0001_init.sql", &v1().replace("body TEXT NOT NULL", "body TEXT"))]);
    fails(&dir, "nullability", "E204", &["column `notes.body` is NOT NULL in schema.sql and nullable after the migrations"]);
    set(&dir, &v1(), &[("0001_init.sql", &v1().replace("body TEXT NOT NULL", "body TEXT NOT NULL DEFAULT ''"))]);
    fails(&dir, "default", "E204", &["column `notes.body` has no default in schema.sql and has DEFAULT '' after the migrations"]);
    // An index only schema.sql has, and one that covers other columns.
    set(&dir, &v1(), &[("0001_init.sql", &init)]);
    fails(
        &dir,
        "missing index",
        "E205",
        &["index `notes_owner` is in schema.sql, but no migration creates it", "`CREATE INDEX notes_owner ON notes (owner_id);`", "1 problem found"],
    );
    set(&dir, &v1(), &[("0001_init.sql", &init), ("0002_index.sql", "CREATE INDEX notes_owner ON notes (owner_id, id);\n")]);
    fails(&dir, "different index", "E205", &["index `notes_owner` is on notes (owner_id) in schema.sql and on notes (owner_id, id) after the migrations"]);
    // A table only the migrations have.
    set(&dir, &v1(), &[("0001_init.sql", &v1()), ("0002_drafts.sql", "CREATE TABLE drafts (id INTEGER PRIMARY KEY);\n")]);
    fails(&dir, "extra table", "E203", &["the migrations create table `drafts`, which is not in schema.sql", "`DROP TABLE drafts;`", "1 problem found"]);
    // What the database only keeps as text: a CHECK, a foreign key's action, a UNIQUE constraint.
    set(&dir, &v1().replace("body TEXT NOT NULL", "body TEXT NOT NULL CHECK (body != '')"), &[("0001_init.sql", &v1())]);
    fails(&dir, "check constraint", "E206", &["table `notes` has CHECK (body != '') in schema.sql, but not after the migrations"]);
    set(&dir, &v1().replace("REFERENCES users (id)", "REFERENCES users (id) ON DELETE CASCADE"), &[("0001_init.sql", &v1())]);
    fails(
        &dir,
        "foreign key",
        "E206",
        &["table `notes` has the foreign key (owner_id) REFERENCES users (id) ON DELETE CASCADE in schema.sql, but not after the migrations"],
    );
    set(&dir, &v1().replace("name TEXT NOT NULL", "name TEXT NOT NULL UNIQUE"), &[("0001_init.sql", &v1())]);
    fails(
        &dir,
        "unique",
        "E205",
        &["table `users` has UNIQUE (name) in schema.sql, but not after the migrations", "CREATE UNIQUE INDEX <name> ON users (name);"],
    );
    // A column added to an existing table comes last; schema.sql has to say the same.
    set(
        &dir,
        &v1().replace(
            "owner_id INTEGER NOT NULL REFERENCES users (id), body TEXT NOT NULL",
            "body TEXT NOT NULL, owner_id INTEGER NOT NULL REFERENCES users (id)",
        ),
        &[("0001_init.sql", &v1())],
    );
    fails(
        &dir,
        "column order",
        "E204",
        &["the columns of `notes` are in a different order: schema.sql has (id, body, owner_id), the migrations give (id, owner_id, body)"],
    );

    // The files themselves.
    set(&dir, &v1(), &[("0001_init.sql", &v1()), ("2_more.sql", "")]);
    fails(&dir, "file name", "E201", &["migrations/2_more.sql: a migration is named NNNN_name.sql"]);
    // The full filename breaks a tie. Mixed padding still sorts numerically.
    set(&dir, &v1(), &[("0002_c_index.sql", INDEX), ("0001_users.sql", USERS), ("0002_b_notes.sql", NOTES)]);
    passes(&dir, "same number, different names");
    set(&dir, &v1(), &[("0002_tables.sql", &init), ("00010_index.sql", INDEX)]);
    passes(&dir, "different number widths");
    set(&dir, &v1(), &[("0001_init.sql", &format!("BEGIN;\n{}COMMIT;\n", v1()))]);
    fails(
        &dir,
        "own transaction",
        "E202",
        &["migrations/0001_init.sql", "statement 1 (`BEGIN`): BEGIN, COMMIT and ROLLBACK are not allowed in a migration", "fix: remove them"],
    );
    set(&dir, &v1(), &[("0001_init.sql", &init), ("0002_index.sql", "CREATE INDEX notes_owner ON notes (owner);\n")]);
    fails(
        &dir,
        "does not run",
        "E202",
        &[
            "migrations/0002_index.sql: does not run on a database built by the migrations before it: statement 1 (`CREATE INDEX notes_owner ON notes (owner)`)",
            "owner",
        ],
    );
    set(
        &dir,
        &v1(),
        &[("0001_init.sql", &v1()), ("0002_orphan.sql", "INSERT INTO notes (owner_id, body) VALUES (5, 'x');\nDELETE FROM notes WHERE id > 1;\n")],
    );
    fails(&dir, "broken reference", "E202", &["migrations/0002_orphan.sql", "leaves a row in `notes` that points at a row of `users` which does not exist"]);
    set(&dir, &v1(), &[("0001_init.sql", &format!("{}-- kumi:baseline abc\n", v1()))]);
    fails(&dir, "baseline mark", "E207", &["migrations/0001_init.sql: has a baseline mark the server would not read"]);
    set(&dir, &v1(), &[]);
    std::fs::create_dir_all(dir.join("migrations")).unwrap();
    fails(&dir, "empty folder", "E201", &["the folder holds no migration", "kumi migrate new init"]);

    // Machine-readable, with the fix.
    set(&dir, &v1(), &[("0001_init.sql", &init)]);
    let (ok, out) = kumi(&dir, &["check", "--json"]);
    assert!(
        !ok && out.contains(r#"{"code":"E205","file":"migrations/","message":"index `notes_owner` is in schema.sql, but no migration creates it","fix":"#),
        "{out}"
    );
    // A pass is remembered, and a change to either side is still seen.
    set(&dir, &v1(), &[("0001_init.sql", &v1())]);
    passes(&dir, "whole schema");
    assert!(dir.join(".kumi/migrations.ok").exists());
    passes(&dir, "whole schema, again");
    std::fs::write(dir.join("migrations/0001_init.sql"), init).unwrap();
    fails(&dir, "after a remembered pass", "E205", &["index `notes_owner`"]);
    let _ = std::fs::remove_dir_all(&dir);
}

fn read(dir: &Path, file: &str) -> String {
    std::fs::read_to_string(dir.join(file)).unwrap_or_else(|e| panic!("{file}: {e}"))
}

#[test]
fn migrate_new_includes_schema_fragments() {
    let dir = app("fragments");
    std::fs::create_dir(dir.join("schema")).unwrap();
    std::fs::write(dir.join("schema/a.sql"), "CREATE TABLE teams(id INTEGER PRIMARY KEY);").unwrap();
    for name in ["init", "more"] {
        if name == "more" {
            std::fs::write(dir.join("schema/b.sql"), "CREATE TABLE members(id INTEGER PRIMARY KEY);").unwrap();
        }
        let (ok, out) = kumi(&dir, &["migrate", "new", name]);
        assert!(ok, "{out}");
    }
    assert!(read(&dir, "migrations/0001_init.sql").contains("teams"));
    assert!(read(&dir, "migrations/0002_more.sql").contains("members"));
    passes(&dir, "fragment history");
}

#[test]
fn migrate_new_writes_the_simple_changes_and_lists_the_rest() {
    let dir = app("new");
    // No history yet: the first migration is schema.sql itself, marked as the baseline.
    let (ok, out) = kumi(&dir, &["migrate", "status"]);
    assert!(ok && out.contains("no migrations/ folder"), "{out}");
    let (ok, out) = kumi(&dir, &["migrate", "new", "init"]);
    assert!(ok && out.contains("created migrations/0001_init.sql"), "{out}");
    let first = read(&dir, "migrations/0001_init.sql");
    assert!(first.contains("-- kumi:baseline ") && first.contains(NOTES.trim_end()), "{first}");
    passes(&dir, "first migration");

    // A new column with a default and a new table are written out.
    std::fs::write(dir.join("schema.sql"), format!("{}CREATE INDEX tags_name ON tags (name);\n", v2())).unwrap();
    let (ok, out) = kumi(&dir, &["migrate", "status"]);
    assert!(!ok && out.contains("column `notes.kind` is in schema.sql") && out.contains("they do not give schema.sql (2 differences)"), "{out}");
    let (ok, out) = kumi(&dir, &["migrate", "new", "kinds_and_tags"]);
    assert!(ok && out.contains("created migrations/0002_kinds_and_tags.sql (3 statements; with it the migrations give schema.sql)"), "{out}");
    let second = read(&dir, "migrations/0002_kinds_and_tags.sql");
    for line in [
        "ALTER TABLE notes ADD COLUMN kind TEXT NOT NULL DEFAULT 'memo';",
        "CREATE TABLE tags (id INTEGER PRIMARY KEY, name TEXT NOT NULL);",
        "CREATE INDEX tags_name ON tags (name);",
    ] {
        assert!(second.lines().any(|l| l == line), "expected the line {line:?} in:\n{second}");
        assert!(out.lines().any(|l| l == line), "the command says what it wrote, {line:?} too:\n{out}");
    }
    assert!(out.ends_with("\nnext: `kumi check`\n") && !out.contains("Written by"), "{out}");
    use_kind(&dir);
    passes(&dir, "after migrate new");
    let (ok, out) = kumi(&dir, &["migrate", "status"]);
    assert!(
        ok && out.contains("0001_init.sql  (baseline")
            && out.contains("0002_kinds_and_tags.sql")
            && out.contains("2 migrations: together they give schema.sql"),
        "{out}"
    );

    // A dropped index and a changed one are written; a change the database cannot make in
    // place is listed, with the rebuild as comments.
    let schema = read(&dir, "schema.sql")
        .replace("CREATE INDEX tags_name ON tags (name);\n", "")
        .replace("ON notes (owner_id)", "ON notes (owner_id, id)")
        .replace("name TEXT NOT NULL);\nCREATE TABLE notes", "name TEXT NOT NULL CHECK (length(name) > 0));\nCREATE TABLE notes");
    std::fs::write(dir.join("schema.sql"), schema).unwrap();
    let (ok, out) = kumi(&dir, &["migrate", "new", "tidy"]);
    assert!(ok && out.contains("3 statements written, 1 difference left for you"), "{out}");
    assert!(out.contains("\n--: DROP TABLE users;\n") && out.ends_with("\nnext: finish what the file lists, then `kumi check`\n"), "{out}");
    let third = read(&dir, "migrations/0003_tidy.sql");
    for line in [
        "DROP INDEX tags_name;",
        "DROP INDEX notes_owner;",
        "CREATE INDEX notes_owner ON notes (owner_id, id);",
        "-- table `users` has CHECK (length(name) > 0) in schema.sql, but not after the migrations",
        "--: CREATE TABLE users_new (id INTEGER PRIMARY KEY, name TEXT NOT NULL CHECK (length(name) > 0));",
        "--: INSERT INTO users_new (id, name) SELECT id, name FROM users;",
        "--: DROP TABLE users;",
        "--: ALTER TABLE users_new RENAME TO users;",
    ] {
        assert!(third.lines().any(|l| l == line), "expected the line {line:?} in:\n{third}");
    }
    assert!(third.contains("tried on an empty database: with it, the migrations give schema.sql for this table"), "{third}");
    fails(&dir, "rebuild still commented", "E206", &["table `users` has CHECK (length(name) > 0) in schema.sql"]);
    // Taking the comment marks off the rebuild settles it.
    let on: String = third.lines().map(|l| format!("{}\n", l.strip_prefix("--: ").unwrap_or(l))).collect();
    std::fs::write(dir.join("migrations/0003_tidy.sql"), on).unwrap();
    passes(&dir, "rebuild uncommented");

    // A column that may have been renamed is not guessed at.
    let schema = read(&dir, "schema.sql").replace("body TEXT NOT NULL", "text TEXT NOT NULL");
    std::fs::write(dir.join("schema.sql"), schema).unwrap();
    let (ok, out) = kumi(&dir, &["migrate", "new", "rename"]);
    assert!(ok && out.contains("0 statements written, 2 differences left"), "{out}");
    let fourth = read(&dir, "migrations/0004_rename.sql");
    assert!(fourth.contains("If `body` was renamed to `text`, write `ALTER TABLE notes RENAME COLUMN body TO text;` instead"), "{fourth}");
    // A new NOT NULL column without a default needs a value for the rows that exist: a rebuild, with a note.
    std::fs::remove_file(dir.join("migrations/0004_rename.sql")).unwrap();
    let schema = read(&dir, "schema.sql")
        .replace("text TEXT NOT NULL", "body TEXT NOT NULL")
        .replace("name TEXT NOT NULL);", "name TEXT NOT NULL, colour TEXT NOT NULL);");
    std::fs::write(dir.join("schema.sql"), schema).unwrap();
    fails(&dir, "not null without default", "E204", &["column `tags.colour` is in schema.sql, but no migration adds it", "it is NOT NULL and has no default"]);
    let (ok, out) = kumi(&dir, &["migrate", "new", "colour"]);
    assert!(ok && out.contains("0 statements written, 1 difference left"), "{out}");
    let fourth = read(&dir, "migrations/0004_colour.sql");
    assert!(
        fourth.contains("note: `colour` is new, NOT NULL and has no default: add it to both lists of the INSERT")
            && fourth.contains("--: INSERT INTO tags_new (id, name) SELECT id, name FROM tags;"),
        "{fourth}"
    );
    // Bad input.
    let (ok, out) = kumi(&dir, &["migrate", "new", "Not A Name"]);
    assert!(!ok && out.contains("usage: kumi migrate new <name>"), "{out}");
    let (ok, out) = kumi(&dir, &["migrate"]);
    assert!(!ok && out.contains("usage: kumi migrate <command>"), "{out}");
    let _ = std::fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------------------------------
// A built binary against a database
// ---------------------------------------------------------------------------------------

fn build(dir: &Path) -> String {
    let (ok, out) = kumi(dir, &["build"]);
    assert!(ok, "{out}");
    out.lines().rev().find(|l| l.contains(".kumi")).unwrap_or_else(|| panic!("no binary path in:\n{out}")).to_string()
}

fn db_path(dir: &Path) -> PathBuf {
    dir.join("data.db")
}

fn command(dir: &Path, binary: &str, env: &[(&str, &str)]) -> Command {
    let mut c = Command::new(binary);
    c.env("KUMI_DEV", "1")
        .env("KUMI_ADDR", "127.0.0.1:0")
        .env("KUMI_DB", db_path(dir))
        .env("KUMI_SEED", dir.join("seed.sql"))
        .env_remove("KUMI_MIGRATE")
        .env_remove("KUMI_BASELINE");
    for (k, v) in env {
        c.env(k, v);
    }
    c
}

struct Server {
    child: Child,
    _out: BufReader<std::process::ChildStdout>,
    addr: String,
    log: PathBuf,
}

impl Server {
    /// What the server wrote to its error output so far.
    fn log(&self) -> String {
        std::fs::read_to_string(&self.log).unwrap_or_default()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Start the app on a port the system picks and wait until it listens.
fn start(dir: &Path, binary: &str, env: &[(&str, &str)]) -> Server {
    // Two servers of one test are started at once: each gets a log of its own.
    static STARTS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let log = dir.join(format!("server-{}.log", STARTS.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
    let mut child = command(dir, binary, env).stdout(Stdio::piped()).stderr(std::fs::File::create(&log).unwrap()).spawn().expect("start the app");
    let mut out = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    out.read_line(&mut line).unwrap();
    if !line.contains("listening on") {
        let _ = child.kill();
        let _ = child.wait();
        panic!("the app did not start: {line:?}\n{}", std::fs::read_to_string(&log).unwrap_or_default());
    }
    let addr = line.trim().rsplit("http://").next().unwrap().to_string();
    Server { child, _out: out, addr, log }
}

/// Start the app expecting it to refuse. Returns what it wrote before it exited.
fn refused(dir: &Path, binary: &str, env: &[(&str, &str)]) -> String {
    let mut child = command(dir, binary, env).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().expect("start the app");
    let started = Instant::now();
    let status = loop {
        if let Some(s) = child.try_wait().unwrap() {
            break s;
        }
        if started.elapsed() > Duration::from_secs(30) {
            let _ = child.kill();
            let _ = child.wait();
            panic!("the app kept running; it should have refused to start");
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let (mut out, mut err) = (String::new(), String::new());
    child.stdout.take().unwrap().read_to_string(&mut out).unwrap();
    child.stderr.take().unwrap().read_to_string(&mut err).unwrap();
    assert!(!status.success(), "expected a refusal, the app exited cleanly:\n{out}{err}");
    assert!(!out.contains("listening on"), "{out}");
    err
}

fn post_note(s: &Server, body: &str) -> (u16, String) {
    let mut c = TcpStream::connect(&s.addr).unwrap();
    let json = format!("{{\"body\":\"{body}\"}}");
    let req = format!(
        "POST /notes HTTP/1.1\r\nhost: {}\r\nconnection: close\r\ncontent-type: application/json\r\nx-kumi-actor: 1:user\r\ncontent-length: {}\r\n\r\n{json}",
        s.addr,
        json.len()
    );
    c.write_all(req.as_bytes()).unwrap();
    let mut text = String::new();
    c.read_to_string(&mut text).unwrap();
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
    (head.split(' ').nth(1).and_then(|x| x.parse().ok()).unwrap_or(0), body.to_string())
}

/// A query's rows as text: columns joined by `|`, rows by `;`.
fn sql(dir: &Path, query: &str) -> String {
    let c = rusqlite::Connection::open(db_path(dir)).unwrap();
    let mut st = c.prepare(query).unwrap_or_else(|e| panic!("{query}: {e}"));
    let n = st.column_count();
    let mut rows = st.query([]).unwrap();
    let mut out = Vec::new();
    while let Some(r) = rows.next().unwrap() {
        let cells: Vec<String> = (0..n)
            .map(|i| match r.get_ref(i).unwrap() {
                rusqlite::types::ValueRef::Null => "NULL".to_string(),
                rusqlite::types::ValueRef::Integer(x) => x.to_string(),
                rusqlite::types::ValueRef::Text(t) => String::from_utf8_lossy(t).into_owned(),
                other => format!("{other:?}"),
            })
            .collect();
        out.push(cells.join("|"));
    }
    out.join(";")
}

const HISTORY: &str = "SELECT name, how FROM kumi_migrations ORDER BY name";

/// A database made by the first version of the app, holding the notes given.
fn first_version(dir: &Path, migrations: &[(&str, &str)], notes: &[&str]) {
    set(dir, &v1(), migrations);
    let s = start(dir, &build(dir), &[]);
    for n in notes {
        let (status, body) = post_note(&s, n);
        assert_eq!(status, 200, "{body}\n{}", s.log());
    }
}

/// The second version: the schema, the script that uses it, and the two migrations to it.
fn second_version(dir: &Path) -> String {
    let init = v1();
    set(dir, &v2(), &[("0001_init.sql", &init), ("0002_kind.sql", KIND), ("0003_tags.sql", TAGS)]);
    use_kind(dir);
    build(dir)
}

#[test]
fn a_start_applies_the_pending_migrations_in_order_and_serves() {
    let dir = app("apply");
    first_version(&dir, &[("0001_init.sql", &v1())], &["first", "second"]);
    // Created from schema.sql, with the one migration recorded as already there.
    assert_eq!(sql(&dir, HISTORY), "0001_init.sql|created");

    // The next version adds a column, changes rows, adds a table filled from that column,
    // and rebuilds `users`, which `notes` points at, from what `kumi migrate new` drafts.
    let binary = second_version(&dir);
    let schema =
        read(&dir, "schema.sql").replace("name TEXT NOT NULL);\nCREATE TABLE notes", "name TEXT NOT NULL CHECK (length(name) > 0));\nCREATE TABLE notes");
    std::fs::write(dir.join("schema.sql"), schema).unwrap();
    let (ok, out) = kumi(&dir, &["migrate", "new", "names"]);
    assert!(ok, "{out}");
    let draft = read(&dir, "migrations/0004_names.sql");
    let on: String = draft.lines().map(|l| format!("{}\n", l.strip_prefix("--: ").unwrap_or(l))).collect();
    std::fs::write(dir.join("migrations/0004_names.sql"), on).unwrap();
    drop(binary);
    let binary = build(&dir);

    let s = start(&dir, &binary, &[]);
    let log = s.log();
    let at = |name: &str| log.find(&format!("applied migration {name}")).unwrap_or_else(|| panic!("{name} was not applied:\n{log}"));
    assert!(at("0002_kind.sql") < at("0003_tags.sql") && at("0003_tags.sql") < at("0004_names.sql"), "{log}");
    assert_eq!(sql(&dir, HISTORY), "0001_init.sql|created;0002_kind.sql|run;0003_tags.sql|run;0004_names.sql|run");
    // The rows came along, the row change ran before the table that reads it, and the
    // rebuilt table kept the rows that others point at.
    assert_eq!(sql(&dir, "SELECT body, kind FROM notes ORDER BY id"), "first|old;second|old");
    assert_eq!(sql(&dir, "SELECT name FROM tags"), "old");
    assert_eq!(sql(&dir, "SELECT id, name FROM users"), "1|Ada");
    assert_eq!(sql(&dir, "PRAGMA foreign_key_check"), "");
    assert!(sql(&dir, "SELECT sql FROM sqlite_master WHERE name = 'users'").contains("CHECK (length(name) > 0)"));
    // The new script runs against the migrated database, with foreign keys enforced again.
    let (status, body) = post_note(&s, "third");
    assert_eq!(status, 200, "{body}\n{}", s.log());
    assert_eq!(sql(&dir, "SELECT kind FROM notes WHERE body = 'third'"), "new");
    drop(s);

    // A second start has nothing to do.
    let s = start(&dir, &binary, &[]);
    assert!(!s.log().contains("applied migration"), "{}", s.log());
    assert_eq!(sql(&dir, "SELECT COUNT(*) FROM kumi_migrations"), "4");
    drop(s);

    // A new database is created from schema.sql: every migration recorded, none run.
    std::fs::remove_file(db_path(&dir)).unwrap();
    for ext in ["-wal", "-shm", "-lock"] {
        let _ = std::fs::remove_file(format!("{}{ext}", db_path(&dir).display()));
    }
    let s = start(&dir, &binary, &[]);
    assert!(!s.log().contains("applied migration"), "{}", s.log());
    assert_eq!(sql(&dir, HISTORY), "0001_init.sql|created;0002_kind.sql|created;0003_tags.sql|created;0004_names.sql|created");
    assert_eq!(sql(&dir, "SELECT COUNT(*) FROM tags"), "0");
    assert_eq!(post_note(&s, "fresh").0, 200);
    drop(s);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_migration_that_fails_is_rolled_back_and_the_server_refuses() {
    let dir = app("fail");
    first_version(&dir, &[("0001_init.sql", &v1())], &["same", "same"]);
    // Fine on an empty database, so the check passes; not on one with two equal notes.
    let unique = "ALTER TABLE notes ADD COLUMN kind TEXT NOT NULL DEFAULT 'memo';\nCREATE UNIQUE INDEX notes_body ON notes (body);\n";
    let schema = format!("{}CREATE UNIQUE INDEX notes_body ON notes (body);\n", v2());
    let tags = "CREATE TABLE tags (id INTEGER PRIMARY KEY, name TEXT NOT NULL);\n";
    set(&dir, &schema, &[("0001_init.sql", &v1()), ("0002_tags.sql", tags), ("0003_unique.sql", unique)]);
    use_kind(&dir);
    let binary = build(&dir);
    let err = refused(&dir, &binary, &[]);
    assert!(err.contains("migration 0003_unique.sql failed on") && err.contains("and was rolled back: UNIQUE constraint failed: notes.body"), "{err}");
    assert!(err.contains("The migrations before it (0002_tags.sql) were applied and stay applied"), "{err}");
    // The statement before the failing one is gone with it; the migration before it stays.
    assert_eq!(sql(&dir, "SELECT name FROM pragma_table_info('notes')"), "id;owner_id;body");
    assert_eq!(sql(&dir, HISTORY), "0001_init.sql|created;0002_tags.sql|run");
    assert_eq!(sql(&dir, "SELECT COUNT(*) FROM notes"), "2");
    // With the cause removed, the same binary finishes the job.
    rusqlite::Connection::open(db_path(&dir)).unwrap().execute("UPDATE notes SET body = 'other' WHERE id = 2", []).unwrap();
    let s = start(&dir, &binary, &[]);
    assert_eq!(sql(&dir, HISTORY), "0001_init.sql|created;0002_tags.sql|run;0003_unique.sql|run");
    drop(s);

    // Rows left pointing at nothing are a failure too: SQLite does not enforce foreign keys
    // while a migration runs, so the whole database is checked before it commits.
    set(&dir, &schema, &[("0001_init.sql", &v1()), ("0002_tags.sql", tags), ("0003_unique.sql", unique), ("0004_purge.sql", "DELETE FROM users;\n")]);
    let err = refused(&dir, &build(&dir), &[]);
    assert!(
        err.contains("migration 0004_purge.sql failed")
            && err.contains("2 rows pointing at a row that does not exist (the first: notes row 1 refers to users)"),
        "{err}"
    );
    assert_eq!(sql(&dir, "SELECT name FROM users"), "Ada");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_applied_migration_that_changed_is_refused() {
    let dir = app("checksum");
    first_version(&dir, &[("0001_init.sql", &v1())], &["one"]);
    let s = start(&dir, &second_version(&dir), &[]);
    assert_eq!(sql(&dir, HISTORY), "0001_init.sql|created;0002_kind.sql|run;0003_tags.sql|run");
    drop(s);
    // The same change written another way is still another file.
    std::fs::write(dir.join("migrations/0002_kind.sql"), KIND.replace("'old'", "'older'")).unwrap();
    let err = refused(&dir, &build(&dir), &[]);
    assert!(err.contains("migration 0002_kind.sql was changed after it was applied to") && err.contains("put the new change in a new migration"), "{err}");
    // So is a database from a newer build than the one being started.
    std::fs::write(dir.join("migrations/0002_kind.sql"), KIND).unwrap();
    std::fs::write(dir.join("schema.sql"), v1()).unwrap();
    std::fs::remove_file(dir.join("migrations/0002_kind.sql")).unwrap();
    std::fs::remove_file(dir.join("migrations/0003_tags.sql")).unwrap();
    let spec = read(&dir, "scripts/notes/add/spec.toml")
        .replace("(owner_id, body, kind) VALUES (:owner_id, :body, 'new')", "(owner_id, body) VALUES (:owner_id, :body)");
    std::fs::write(dir.join("scripts/notes/add/spec.toml"), spec).unwrap();
    let err = refused(&dir, &build(&dir), &[]);
    assert!(err.contains("has applied migration 0002_kind.sql, which this build does not contain"), "{err}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn migrate_off_reports_what_is_pending_and_exits() {
    let dir = app("off");
    first_version(&dir, &[("0001_init.sql", &v1())], &["one"]);
    let binary = second_version(&dir);
    let err = refused(&dir, &binary, &[("KUMI_MIGRATE", "off")]);
    assert!(err.contains("has 2 pending migrations: 0002_kind.sql, 0003_tags.sql. Nothing was applied, because KUMI_MIGRATE=off"), "{err}");
    assert_eq!(sql(&dir, HISTORY), "0001_init.sql|created");
    assert_eq!(sql(&dir, "SELECT name FROM pragma_table_info('notes')"), "id;owner_id;body");
    // Without it they are applied; with it and nothing pending, the server starts.
    drop(start(&dir, &binary, &[]));
    assert_eq!(sql(&dir, HISTORY), "0001_init.sql|created;0002_kind.sql|run;0003_tags.sql|run");
    let s = start(&dir, &binary, &[("KUMI_MIGRATE", "off")]);
    assert_eq!(post_note(&s, "two").0, 200);
    drop(s);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_database_older_than_the_migrations_is_brought_in_by_its_baseline() {
    let dir = app("baseline");
    // An app without migrations creates its database from schema.sql.
    first_version(&dir, &[], &["one"]);
    assert_eq!(sql(&dir, "SELECT COUNT(*) FROM kumi_migrations"), "0");
    // It gets a history: the first migration is the schema.sql that database was created from.
    std::fs::copy(dir.join("schema.sql"), dir.join("old-schema.sql")).unwrap();
    std::fs::write(dir.join("schema.sql"), v2()).unwrap();
    use_kind(&dir);
    let old = dir.join("old-schema.sql");
    let (ok, out) = kumi(&dir, &["migrate", "baseline", old.to_str().unwrap()]);
    assert!(ok && out.contains("created migrations/0001_baseline.sql"), "{out}");
    let (ok, out) = kumi(&dir, &["migrate", "new", "kind_and_tags"]);
    assert!(ok && out.contains("with it the migrations give schema.sql"), "{out}");
    let (ok, out) = kumi(&dir, &["migrate", "baseline", old.to_str().unwrap()]);
    assert!(!ok && out.contains("a baseline can only be the first one"), "{out}");
    let binary = build(&dir);

    // A database created from some other schema.sql is not guessed at...
    let real = sql(&dir, "SELECT value FROM kumi_meta WHERE key = 'schema'");
    let open = || rusqlite::Connection::open(db_path(&dir)).unwrap();
    open().execute("UPDATE kumi_meta SET value = 'somethingelse' WHERE key = 'schema'", []).unwrap();
    let err = refused(&dir, &binary, &[]);
    assert!(err.contains("was created before this app had migrations") && err.contains("KUMI_BASELINE"), "{err}");
    assert_eq!(sql(&dir, "SELECT COUNT(*) FROM kumi_migrations"), "0");
    // ...and one created from the baseline's schema.sql is taken to have it, and gets the rest.
    open().execute("UPDATE kumi_meta SET value = ?1 WHERE key = 'schema'", [&real]).unwrap();
    let s = start(&dir, &binary, &[]);
    let log = s.log();
    assert!(log.contains("already has 0001_baseline.sql; recorded without running") && log.contains("applied migration 0002_kind_and_tags.sql"), "{log}");
    assert_eq!(sql(&dir, HISTORY), "0001_baseline.sql|baseline;0002_kind_and_tags.sql|run");
    assert_eq!(sql(&dir, "SELECT body, kind FROM notes"), "one|memo");
    assert_eq!(post_note(&s, "two").0, 200);
    drop(s);

    // The operator can also say where an unmarked database stands, once.
    open().execute_batch("DELETE FROM kumi_migrations; UPDATE kumi_meta SET value = 'somethingelse' WHERE key = 'schema';").unwrap();
    let err = refused(&dir, &binary, &[("KUMI_BASELINE", "0009_nope.sql")]);
    assert!(err.contains("KUMI_BASELINE=0009_nope.sql names no migration of this build"), "{err}");
    let s = start(&dir, &binary, &[("KUMI_BASELINE", "0002_kind_and_tags.sql")]);
    assert!(s.log().contains("as KUMI_BASELINE says") && !s.log().contains("applied migration"), "{}", s.log());
    assert_eq!(sql(&dir, HISTORY), "0001_baseline.sql|baseline;0002_kind_and_tags.sql|baseline");
    drop(s);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_app_without_migrations_runs_only_against_its_own_schema() {
    let dir = app("none");
    first_version(&dir, &[], &["one"]);
    // The same build starts again and again.
    let s = start(&dir, &build(&dir), &[]);
    assert_eq!(post_note(&s, "two").0, 200);
    drop(s);
    // A changed schema.sql with no migration for it is refused, with the way forward.
    std::fs::write(dir.join("schema.sql"), v2()).unwrap();
    use_kind(&dir);
    let binary = build(&dir);
    let err = refused(&dir, &binary, &[]);
    assert!(
        err.contains("schema.sql changed since")
            && err.contains("this app has no migrations to bring the database along")
            && err.contains("kumi migrate baseline"),
        "{err}"
    );
    // There is no switch that waves it through.
    let err = refused(&dir, &binary, &[("KUMI_SCHEMA", "accept")]);
    assert!(err.contains("schema.sql changed since"), "{err}");
    assert_eq!(sql(&dir, "SELECT name FROM pragma_table_info('notes')"), "id;owner_id;body");
    // An edit that changes no table (a comment) with migrations in place is not a change.
    std::fs::write(dir.join("schema.sql"), v1()).unwrap();
    let spec = read(&dir, "scripts/notes/add/spec.toml")
        .replace("(owner_id, body, kind) VALUES (:owner_id, :body, 'new')", "(owner_id, body) VALUES (:owner_id, :body)");
    std::fs::write(dir.join("scripts/notes/add/spec.toml"), spec).unwrap();
    let (ok, out) = kumi(&dir, &["migrate", "new", "init"]);
    assert!(ok, "{out}");
    drop(start(&dir, &build(&dir), &[]));
    assert_eq!(sql(&dir, HISTORY), "0001_init.sql|baseline");
    std::fs::write(dir.join("schema.sql"), format!("-- the tables\n{}", v1())).unwrap();
    let s = start(&dir, &build(&dir), &[]);
    assert_eq!(post_note(&s, "three").0, 200);
    drop(s);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn two_processes_starting_at_once_apply_each_migration_once() {
    let dir = app("two");
    first_version(&dir, &[("0001_init.sql", &v1())], &["one"]);
    // A migration slow enough for the two starts to meet in it. It leaves no rows behind.
    let slow = "INSERT INTO tags (name) WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 300000) SELECT 'bulk' FROM n;\nDELETE FROM tags WHERE name = 'bulk';\n";
    second_version(&dir);
    std::fs::write(dir.join("migrations/0004_slow.sql"), slow).unwrap();
    let binary = build(&dir);
    let (a, b) = std::thread::scope(|s| {
        let a = s.spawn(|| start(&dir, &binary, &[]));
        let b = s.spawn(|| start(&dir, &binary, &[]));
        (a.join().unwrap(), b.join().unwrap())
    });
    let logs = format!("{}{}", a.log(), b.log());
    for name in ["0002_kind.sql", "0003_tags.sql", "0004_slow.sql"] {
        assert_eq!(logs.matches(&format!("applied migration {name}")).count(), 1, "{logs}");
    }
    assert_eq!(sql(&dir, HISTORY), "0001_init.sql|created;0002_kind.sql|run;0003_tags.sql|run;0004_slow.sql|run");
    assert_eq!(sql(&dir, "SELECT name FROM tags"), "old");
    assert_eq!((post_note(&a, "from a").0, post_note(&b, "from b").0), (200, 200));
    drop((a, b));

    // The same, with the other side held still: while a start waits for the database, someone
    // else applies and records the pending migration. The start must find that and not repeat it.
    let more = "CREATE TABLE more (id INTEGER PRIMARY KEY);\n";
    std::fs::write(dir.join("migrations/0005_more.sql"), more).unwrap();
    std::fs::write(dir.join("schema.sql"), format!("{}{more}", v2())).unwrap();
    let binary = build(&dir);
    let other = rusqlite::Connection::open(db_path(&dir)).unwrap();
    other.execute_batch(&format!("BEGIN IMMEDIATE; {more}")).unwrap();
    other
        .execute("INSERT INTO kumi_migrations (name, checksum, applied_ms, how) VALUES ('0005_more.sql', ?1, 0, 'run')", [kumi_rt::setup::checksum(more)])
        .unwrap();
    let s = std::thread::scope(|scope| {
        let waiting = scope.spawn(|| start(&dir, &binary, &[]));
        std::thread::sleep(Duration::from_millis(400));
        other.execute_batch("COMMIT").unwrap();
        waiting.join().unwrap()
    });
    assert!(!s.log().contains("applied migration"), "{}", s.log());
    assert_eq!(sql(&dir, "SELECT COUNT(*) FROM kumi_migrations WHERE name = '0005_more.sql'"), "1");
    assert_eq!(post_note(&s, "after").0, 200);
    drop(s);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_drafted_rebuild_takes_the_views_on_the_table_along() {
    let dir = app("views");
    let view = "CREATE VIEW names AS SELECT name FROM users;\nCREATE VIEW shouted AS SELECT upper(name) AS name FROM names;\n";
    set(&dir, &format!("{}{view}", v1()), &[("0001_init.sql", &format!("{}{view}", v1()))]);
    passes(&dir, "with views");
    // SQLite refuses to rename a table while a view mentions one that is gone.
    std::fs::write(dir.join("schema.sql"), format!("{}{view}", v1().replace("name TEXT NOT NULL", "name TEXT NOT NULL DEFAULT ''"))).unwrap();
    let (ok, out) = kumi(&dir, &["migrate", "new", "names"]);
    assert!(ok && out.contains("0 statements written, 1 difference left"), "{out}");
    let draft = read(&dir, "migrations/0002_names.sql");
    let lines: Vec<&str> = draft.lines().filter(|l| l.starts_with("--: ")).collect();
    assert_eq!(
        lines,
        [
            "--: DROP VIEW shouted;",
            "--: DROP VIEW names;",
            "--: CREATE TABLE users_new (id INTEGER PRIMARY KEY, name TEXT NOT NULL DEFAULT '');",
            "--: INSERT INTO users_new (id, name) SELECT id, name FROM users;",
            "--: DROP TABLE users;",
            "--: ALTER TABLE users_new RENAME TO users;",
            "--: CREATE VIEW names AS SELECT name FROM users;",
            "--: CREATE VIEW shouted AS SELECT upper(name) AS name FROM names;",
        ],
        "{draft}"
    );
    assert!(draft.contains("tried on an empty database: with it, the migrations give schema.sql for this table"), "{draft}");
    let on: String = draft.lines().map(|l| format!("{}\n", l.strip_prefix("--: ").unwrap_or(l))).collect();
    std::fs::write(dir.join("migrations/0002_names.sql"), on).unwrap();
    passes(&dir, "rebuild with views");
    let _ = std::fs::remove_dir_all(&dir);
}
