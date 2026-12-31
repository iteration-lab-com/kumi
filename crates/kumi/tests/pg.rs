//! `database = "postgres"` end to end, through the `kumi` binary and against a real server.
//!
//! One test function lets kumi create its own private PostgreSQL server in a temporary
//! folder, runs every case below against it, and has `kumi clean` remove it again (a guard
//! removes it when a case fails). It skips, saying so, when PostgreSQL is not installed.
//!
//!   cargo test -p kumi --test pg -- --nocapture
//!   KUMI_PG_CASE=effects cargo test -p kumi --test pg     # cases whose name contains "effects"
//!
//! No port is fixed: `kumi` picks its server's, and an app listens where the system puts it.
// Tables of cases pair a name with a function; a type alias for each would hide what a row is.
#![allow(clippy::type_complexity)]
mod tmpkit;
use kumi_rt::db::{Conn, Val};
use kumi_rt::postgres::{Config, PgConn};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

// ---------------------------------------------------------------- the server kumi runs

/// Where this test's private server lives, and the settings every `kumi` call gets.
struct Pg {
    dir: PathBuf,
}

impl Pg {
    fn kumi(&self, dir: &Path, args: &[&str]) -> (bool, String) {
        self.kumi_with(dir, args, &[])
    }

    fn kumi_with(&self, dir: &Path, args: &[&str], env: &[(&str, &str)]) -> (bool, String) {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_kumi"));
        cmd.args(args).arg("--dir").arg(dir).env("KUMI_PG_DIR", &self.dir).env_remove("KUMI_PG_PORT").env_remove("KUMI_PG");
        for (k, v) in env {
            cmd.env(k, v);
        }
        let out = cmd.output().expect("run kumi");
        (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
    }

    /// The port the server listens on. `kumi` picks a free one when it starts the server
    /// and keeps it in a file next to the data.
    fn port(&self) -> u16 {
        let file = self.dir.join("port");
        std::fs::read_to_string(&file).ok().and_then(|p| p.trim().parse().ok()).unwrap_or_else(|| panic!("no port in {}", file.display()))
    }

    fn url(&self) -> String {
        let (ok, out) = self.kumi(Path::new("."), &["pg", "url"]);
        assert!(ok, "{out}");
        out.lines().last().unwrap_or_default().trim().to_string()
    }

    /// A connection of the test's own, with `schema` as its search path when one is given.
    fn connect(&self, schema: Option<&str>) -> PgConn {
        let url = match schema {
            Some(s) => format!("{}?options=-c%20search_path%3D{s}", self.url()),
            None => self.url(),
        };
        PgConn::connect(&Config::parse(&url).unwrap()).expect("connect to the test server")
    }

    /// The URL of `schema` for an app that is given a role of its own, as `docs/deploy.md` says
    /// to give a deployed app: no superuser, owner of that schema and of nothing else. Both
    /// are made if they are not there, so that a second start finds the first one's rows.
    fn role_db(&self, schema: &str) -> String {
        let role = format!("app_{schema}");
        self.connect(None)
            .batch(&format!(
                "DO $$ BEGIN IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = '{role}') THEN \
                 CREATE ROLE {role} LOGIN PASSWORD 'for-the-test-only' NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS; END IF; END $$; \
                 CREATE SCHEMA IF NOT EXISTS {schema} AUTHORIZATION {role}; ALTER ROLE {role} SET search_path = {schema}"
            ))
            .unwrap_or_else(|e| panic!("cannot make the role and schema {schema} for the app: {e}"));
        format!("postgres://{role}:for-the-test-only@127.0.0.1:{}/postgres?options=-c%20search_path%3D{schema}", self.port())
    }
}

impl Drop for Pg {
    fn drop(&mut self) {
        // The normal end is `kumi clean` in the last case; this is for a case that failed.
        if self.dir.exists() {
            let _ = self.kumi(Path::new("."), &["pg", "stop"]);
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }
}

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap()
}

fn tmp(name: &str) -> PathBuf {
    let dir = tmpkit::own(std::env::temp_dir().join(format!("kumi-pgtest-{}-{name}", std::process::id())));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

fn int(c: &mut PgConn, sql: &str) -> i64 {
    match c.query(sql, &[]).unwrap_or_else(|e| panic!("{sql}: {e}")).first().and_then(|r| r.first()) {
        Some(Val::Int(n)) => *n,
        other => panic!("{sql}: expected one integer, got {other:?}"),
    }
}

// ---------------------------------------------------------------- a small app

const SPEC: &str = "scripts/notes/add/spec.toml";
const SCHEMA: &str = "schema.sql";

/// A one-script Postgres app in a fresh folder. `edit` may change the files before the check.
fn app(name: &str, edit: impl FnOnce(&Path)) -> PathBuf {
    let dir = tmp(name);
    let s = dir.join("scripts/notes/add");
    std::fs::create_dir_all(&s).unwrap();
    std::fs::write(dir.join("kumi.toml"), "name = \"notes\"\ndatabase = \"postgres\"\n").unwrap();
    std::fs::write(
        dir.join(SCHEMA),
        "CREATE TABLE notes (\n  id BIGINT GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY,\n  owner_id BIGINT NOT NULL,\n  body TEXT NOT NULL,\n  rank INTEGER,\n  pinned BOOLEAN NOT NULL DEFAULT false,\n  created TIMESTAMPTZ NOT NULL DEFAULT now(),\n  stamp UUID,\n  addr INET\n);\nCREATE INDEX notes_owner ON notes (owner_id, id);\nCREATE TABLE tags (id BIGINT GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY, note_id BIGINT NOT NULL REFERENCES notes (id), name TEXT NOT NULL);\n",
    )
    .unwrap();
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
sql = "INSERT INTO notes (owner_id, body) VALUES (:owner_id, :body) RETURNING id"
args = { owner_id = "int", body = "text" }
returns = "id"

[[example]]
name = "adds a note"
seed = "INSERT INTO notes (id, owner_id, body) VALUES (1, 9, 'seeded with an id of its own')"
input = { body = "hello" }
ok = { id = 2 }
db = [{ sql = "SELECT COUNT(*) FROM notes WHERE owner_id = 1", is = 1 }]
"#,
    )
    .unwrap();
    std::fs::write(
        s.join("body.rs"),
        "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    let id = cx.db.insert(cx.actor.id, &input.body)?;\n    Ok(Output { id })\n}\n",
    )
    .unwrap();
    edit(&dir);
    dir
}

fn replace(dir: &Path, file: &str, from: &str, to: &str) {
    let p = dir.join(file);
    let text = std::fs::read_to_string(&p).unwrap();
    assert!(text.contains(from), "{file} does not contain {from:?}");
    std::fs::write(p, text.replace(from, to)).unwrap();
}

/// Put another query into the base script, in front of its example.
fn add_query(dir: &Path, name: &str, sql: &str, rest: &str) {
    replace(dir, SPEC, "[[example]]", &format!("[query.{name}]\nsql = \"{sql}\"\n{rest}\n\n[[example]]"));
}

fn expect(pg: &Pg, name: &str, code: &str, needles: &[&str], edit: impl FnOnce(&Path)) {
    let dir = app(name, edit);
    let (ok, out) = pg.kumi(&dir, &["check"]);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(!ok, "{name}: expected a failure, got:\n{out}");
    assert!(out.contains(code), "{name}: expected {code}, got:\n{out}");
    for needle in needles {
        assert!(out.contains(needle), "{name}: expected the message to mention {needle:?}, got:\n{out}");
    }
}

// ---------------------------------------------------------------- cases: the checker

fn the_base_app_passes_and_caches(pg: &Pg) {
    let dir = app("base", |_| {});
    let (ok, out) = pg.kumi(&dir, &["test"]);
    // The example seeds a row with id 1 and expects the script's row to get id 2: the
    // sequence was moved past the seeded id.
    assert!(ok && out.contains("2 tests passed"), "{out}");
    let (ok, out) = pg.kumi(&dir, &["test"]);
    assert!(ok && out.contains("0 shards run, 1 unchanged"), "second run should reuse the result:\n{out}");
    let (ok, out) = pg.kumi(&dir, &["show", "notes/add"]);
    assert!(ok && out.contains("cx.db.insert(owner_id: i64, body: &str) -> Result<i64, DbError>"), "{out}");
    // Results are remembered per query: with nothing changed, the check does not need the
    // server. Stopped, it stays stopped.
    let (ok, out) = pg.kumi(Path::new("."), &["pg", "stop"]);
    assert!(ok, "{out}");
    let (ok, out) = pg.kumi(&dir, &["check"]);
    assert!(ok, "a check with nothing changed failed without the server:\n{out}");
    let (_, status) = pg.kumi(Path::new("."), &["pg", "status"]);
    assert!(status.contains("stopped"), "a check with nothing changed started the server:\n{status}");
    // They are remembered for the server they came from. Another server is asked, whatever is remembered.
    let (ok, out) = pg.kumi_with(&dir, &["check"], &[("KUMI_PG", "postgres://nobody@127.0.0.1:1/none")]);
    assert!(!ok && out.contains("E108") && out.contains("cannot reach the PostgreSQL server KUMI_PG names"), "{out}");
    replace(&dir, SPEC, "VALUES (:owner_id, :body) RETURNING id", "VALUES (:owner_id, :body || '!') RETURNING id");
    let (ok, out) = pg.kumi_with(&dir, &["check"], &[("KUMI_PG", "postgres://nobody@127.0.0.1:1/none")]);
    assert!(!ok && out.contains("E108") && out.contains("cannot reach the PostgreSQL server KUMI_PG names"), "{out}");
    let _ = std::fs::remove_dir_all(&dir);
}

fn column_types_and_nullability_come_from_the_catalog(pg: &Pg) {
    let dir = app("types", |d| {
        add_query(d, "one", "SELECT id, body, rank, pinned FROM notes WHERE id = :id", "args = { id = \"int\" }\nreturns = \"one?\"");
        add_query(
            d,
            "joined",
            "SELECT notes.id, tags.name FROM notes LEFT JOIN tags ON tags.note_id = notes.id WHERE notes.owner_id = :owner_id",
            "args = { owner_id = \"int\" }\nreturns = \"many\"\nallow_scan = true",
        );
        add_query(
            d,
            "kept",
            "INSERT INTO notes (owner_id, body) VALUES (:owner_id, :body) RETURNING id, body, rank",
            "args = { owner_id = \"int\", body = \"text\" }\nreturns = \"one\"",
        );
        add_query(d, "flag", "UPDATE notes SET pinned = :pinned WHERE id = :id", "args = { pinned = \"bool\", id = \"int\" }\nreturns = \"exec\"");
        add_query(d, "sum", "SELECT COALESCE(SUM(rank), 0) FROM notes WHERE owner_id = :owner_id", "args = { owner_id = \"int\" }\nreturns = \"scalar:int\"");
        replace(d, SPEC, "write = [\"notes\"]", "write = [\"notes\"]\nread = [\"tags\"]");
    });
    let (ok, out) = pg.kumi(&dir, &["show", "notes/add"]);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(ok, "{out}");
    // NOT NULL columns are plain, nullable ones optional, INTEGER and BIGINT are `int`, BOOLEAN is `bool`.
    assert!(out.contains("struct OneRow { id: i64, body: String, rank: Option<i64>, pinned: bool }"), "{out}");
    // Behind a LEFT JOIN, only the joined table's columns may be missing.
    assert!(out.contains("struct JoinedRow { id: i64, name: Option<String> }"), "{out}");
    // RETURNING columns are described like selected ones.
    assert!(out.contains("struct KeptRow { id: i64, body: String, rank: Option<i64> }"), "{out}");
    assert!(out.contains("cx.db.flag(pinned: bool, id: i64) -> Result<i64, DbError>"), "{out}");
}

fn sql_mistakes_are_reported(pg: &Pg) {
    // An INSERT whose id is wanted must return it.
    expect(
        pg,
        "e107",
        "E107",
        &["returns = \"id\", but the INSERT returns nothing", "fix: PostgreSQL has no \"last inserted id\": end the statement with RETURNING id"],
        |d| replace(d, SPEC, " RETURNING id", ""),
    );
    expect(pg, "e107b", "E107", &["the first RETURNING column, `body`, is not an integer"], |d| replace(d, SPEC, "RETURNING id", "RETURNING body"));
    expect(pg, "e101", "E101", &["column \"text\" of relation \"notes\" does not exist", "columns: notes(id, owner_id, body"], |d| {
        replace(d, SPEC, "(owner_id, body)", "(owner_id, text)")
    });
    expect(pg, "e101t", "E101", &["relation \"nots\" does not exist", "tables: notes, tags"], |d| replace(d, SPEC, "INTO notes", "INTO nots"));
    expect(pg, "e101u", "E101", &["DROP is not allowed in a script query", "schema changes belong in schema.sql"], |d| {
        replace(d, SPEC, "INSERT INTO notes (owner_id, body) VALUES (:owner_id, :body) RETURNING id", "DROP TABLE notes");
        replace(d, SPEC, "args = { owner_id = \"int\", body = \"text\" }\n", "");
    });
    expect(pg, "e101l", "E101", &["FOR UPDATE and FOR SHARE are not allowed", "SERIALIZABLE"], |d| {
        add_query(d, "locked", "SELECT id FROM notes WHERE id = :id FOR UPDATE", "args = { id = \"int\" }\nreturns = \"one?\"")
    });
    expect(pg, "e101m", "E101", &["a query holds one statement"], |d| {
        add_query(d, "two", "DELETE FROM tags WHERE id = :id; DELETE FROM notes WHERE id = :id", "args = { id = \"int\" }\nreturns = \"exec\"")
    });
    expect(pg, "e102", "E102", &["uses :body, which is not declared"], |d| {
        replace(d, SPEC, "args = { owner_id = \"int\", body = \"text\" }", "args = { owner_id = \"int\" }")
    });
    // What the spec declares for an argument must be what PostgreSQL makes of it.
    expect(pg, "e102t", "E102", &["argument `body` is declared \"int\", but PostgreSQL reads :body as text", "declare body = \"text\""], |d| {
        replace(d, SPEC, "body = \"text\" }", "body = \"int\" }")
    });
    expect(pg, "e102b", "E102", &["argument `pinned` is declared \"int\", but PostgreSQL reads :pinned as boolean"], |d| {
        add_query(d, "flag", "UPDATE notes SET pinned = :pinned WHERE id = :id", "args = { pinned = \"int\", id = \"int\" }\nreturns = \"exec\"")
    });
    // Nullable arguments get a type for IS NULL. The same SQL with a required
    // argument still lacks type context and should suggest an explicit cast.
    let dir = app("nullable_echo", |d| add_query(d, "echo", "SELECT :x IS NULL", "args = { x = \"int?\" }\nreturns = \"scalar:bool\""));
    let (ok, out) = pg.kumi(&dir, &["check"]);
    assert!(ok, "{out}");
    let _ = std::fs::remove_dir_all(&dir);
    expect(pg, "e101p", "E101", &["could not determine data type of parameter", "Cast the parameter"], |d| {
        add_query(d, "echo", "SELECT :x IS NULL", "args = { x = \"int\" }\nreturns = \"scalar:bool\"")
    });
    expect(
        pg,
        "e103",
        "E103",
        &["result column `len` is computed, so its type must be declared", "PostgreSQL returns integer there: add cols = { len = \"int\" }"],
        |d| add_query(d, "n", "SELECT id, LENGTH(body) AS len FROM notes WHERE id = :id", "args = { id = \"int\" }\nreturns = \"one?\""),
    );
    expect(pg, "e103c", "E103", &["cols declares `len` as \"text\", but the query returns integer, which arrives as int"], |d| {
        add_query(d, "n", "SELECT id, LENGTH(body) AS len FROM notes WHERE id = :id", "args = { id = \"int\" }\nreturns = \"one?\"\ncols = { len = \"text\" }")
    });
    // Date, datetime, uuid, json, and float columns are read natively; an inet column still is not.
    expect(pg, "e103u", "E103", &["column `addr` has type inet, which Kumi does not support yet", "addr::text AS addr"], |d| {
        add_query(d, "when", "SELECT id, created, stamp, addr FROM notes WHERE id = :id", "args = { id = \"int\" }\nreturns = \"one?\"")
    });
    expect(pg, "e103s", "E103", &["returns = \"scalar:int\", but the query returns text"], |d| {
        add_query(d, "b", "SELECT body FROM notes WHERE id = :id", "args = { id = \"int\" }\nreturns = \"scalar:int\"")
    });
    expect(pg, "e104", "E104", &["[query.insert] writes table `notes`", "add \"notes\" to effects.write"], |d| {
        replace(d, SPEC, "write = [\"notes\"]", "write = []")
    });
    expect(pg, "e104c", "E104", &["`pg_catalog.pg_class` is not one of the app's tables"], |d| {
        add_query(d, "peek", "SELECT COUNT(*) FROM pg_class", "returns = \"scalar:int\"\nallow_scan = true")
    });
    expect(pg, "e104r", "E104", &["table `kumi_jobs` belongs to the runtime"], |d| {
        add_query(d, "jobs", "SELECT COUNT(*) FROM kumi_jobs", "returns = \"scalar:int\"\nallow_scan = true")
    });
    expect(pg, "e105", "E105", &["effects.read declares `tags`, but no query reads it"], |d| {
        replace(d, SPEC, "write = [\"notes\"]", "write = [\"notes\"]\nread = [\"tags\"]")
    });
    expect(pg, "e108", "E108", &["schema.sql", "does not load", "syntax error"], |d| replace(d, SCHEMA, "CREATE TABLE tags", "CREATE TABEL tags"));
    expect(pg, "e110", "E110", &["invariant `nothing is deleted`: must be a SELECT"], |d| {
        std::fs::write(
            d.join("kumi.toml"),
            "name = \"notes\"\ndatabase = \"postgres\"\n\n[[invariant]]\nname = \"nothing is deleted\"\nsql = \"DELETE FROM notes RETURNING id\"\nis = 0\n",
        )
        .unwrap();
    });
}

fn scans_are_found_whatever_the_row_count(pg: &Pg) {
    let by_body = "args = { body = \"text\" }\nreturns = \"many\"";
    // No index can serve the predicate.
    expect(pg, "e106", "E106", &["[query.by_body]: reads every row of `notes` (Seq Scan)", "add an index to schema.sql"], |d| {
        add_query(d, "by_body", "SELECT id FROM notes WHERE body = :body", by_body)
    });
    // An index walked from end to end is a scan too.
    expect(pg, "e106i", "E106", &["reads every row of `notes`", "the whole of index"], |d| {
        add_query(d, "latest", "SELECT id, body FROM notes ORDER BY id DESC", "returns = \"many\"")
    });
    // So is an index entered anywhere but through its first column.
    expect(pg, "e106s", "E106", &["reads every row of `notes`"], |d| {
        replace(d, SCHEMA, "CREATE TABLE tags", "CREATE INDEX notes_rank_body ON notes (rank, body);\nCREATE TABLE tags");
        add_query(d, "by_body", "SELECT id FROM notes WHERE body = :body", by_body);
    });
    expect(pg, "e106w", "E106", &["[query.unpin]: reads every row of `notes`"], |d| {
        add_query(d, "unpin", "UPDATE notes SET pinned = false WHERE body = :body", "args = { body = \"text\" }\nreturns = \"exec\"")
    });
    // The same queries pass with an index that serves them, with a predicate the existing
    // index serves, and when the scan is allowed. The tables are empty all along.
    let dir = app("scan-ok", |d| {
        replace(d, SCHEMA, "CREATE TABLE tags", "CREATE INDEX notes_body ON notes (body);\nCREATE TABLE tags");
        add_query(d, "by_body", "SELECT id FROM notes WHERE body = :body", by_body);
        add_query(
            d,
            "mine",
            "SELECT id, body FROM notes WHERE owner_id = :owner_id ORDER BY id DESC LIMIT 5",
            "args = { owner_id = \"int\" }\nreturns = \"many\"",
        );
        add_query(d, "all", "SELECT id FROM notes", "returns = \"many\"\nallow_scan = true");
        add_query(
            d,
            "tagged",
            "SELECT notes.id FROM tags JOIN notes ON notes.id = tags.note_id WHERE tags.id = :id",
            "args = { id = \"int\" }\nreturns = \"many\"",
        );
        replace(d, SPEC, "write = [\"notes\"]", "write = [\"notes\"]\nread = [\"tags\"]");
    });
    let (ok, out) = pg.kumi(&dir, &["show", "notes/add"]);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(ok, "{out}");
}

/// Each statement kind, with the tables it must be found to read and to write. The tables:
/// `notes.owner_id` refers to `users`, `tags.note_id` to `notes`. A foreign-key lookup is the
/// database's business and must not count.
const EFFECTS: &[(&str, &str, &[&str], &[&str])] = &[
    ("joined", "SELECT notes.id FROM notes JOIN users ON users.id = notes.owner_id", &["notes", "users"], &[]),
    ("subquery", "SELECT id FROM notes WHERE id IN (SELECT note_id FROM tags WHERE name = 'x')", &["notes", "tags"], &[]),
    ("exists", "SELECT id FROM users WHERE EXISTS (SELECT 1 FROM notes WHERE notes.owner_id = users.id)", &["notes", "users"], &[]),
    ("cte", "WITH recent AS (SELECT id FROM notes) SELECT name FROM tags WHERE note_id IN (SELECT id FROM recent)", &["notes", "tags"], &[]),
    // The planner drops this join (users is joined on its key and not used), yet the statement names the table.
    ("unused_join", "SELECT notes.id FROM notes LEFT JOIN users ON users.id = notes.owner_id", &["notes", "users"], &[]),
    ("never_true", "SELECT id FROM notes WHERE false AND id IN (SELECT note_id FROM tags)", &["notes", "tags"], &[]),
    ("insert_select", "INSERT INTO audit (what) SELECT body FROM notes", &["notes"], &["audit"]),
    // The INSERT checks notes.owner_id against users; that lookup is not a read of users.
    ("insert_values", "INSERT INTO notes (owner_id, body) VALUES (1, 'x')", &[], &["notes"]),
    ("returning", "INSERT INTO notes (owner_id, body) VALUES (1, 'x') RETURNING id, body", &["notes"], &["notes"]),
    ("update_from", "UPDATE notes SET body = users.email FROM users WHERE users.id = notes.owner_id", &["notes", "users"], &["notes"]),
    ("update_sub", "UPDATE notes SET rank = (SELECT COUNT(*) FROM tags WHERE tags.note_id = notes.id)", &["notes", "tags"], &["notes"]),
    ("delete_using", "DELETE FROM tags USING notes WHERE notes.id = tags.note_id AND notes.pinned", &["notes", "tags"], &["tags"]),
    ("delete_all", "DELETE FROM audit", &[], &["audit"]),
    (
        "on_conflict",
        "INSERT INTO tags (note_id, name) VALUES (1, 'x') ON CONFLICT (note_id, name) DO UPDATE SET name = EXCLUDED.name || tags.name",
        &["tags"],
        &["tags"],
    ),
    ("on_conflict_nothing", "INSERT INTO tags (note_id, name) VALUES (1, 'x') ON CONFLICT DO NOTHING", &[], &["tags"]),
    (
        "writing_cte",
        "WITH gone AS (DELETE FROM tags WHERE name = 'x' RETURNING note_id) UPDATE notes SET pinned = false WHERE id IN (SELECT note_id FROM gone)",
        &["notes", "tags"],
        &["notes", "tags"],
    ),
    (
        "cte_insert",
        "WITH moved AS (DELETE FROM audit RETURNING what) INSERT INTO notes (owner_id, body) SELECT 1, what FROM moved",
        &["audit"],
        &["audit", "notes"],
    ),
    ("through_a_view", "SELECT body FROM pinned_notes", &["notes", "pinned_notes"], &[]),
    ("merge", "MERGE INTO audit USING notes ON audit.id = notes.id WHEN NOT MATCHED THEN INSERT (what) VALUES (notes.body)", &["audit", "notes"], &["audit"]),
];

const EFFECTS_SCHEMA: &str = "
CREATE TABLE users (id BIGINT GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY, email TEXT NOT NULL UNIQUE);
CREATE TABLE notes (id BIGINT GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY, owner_id BIGINT NOT NULL REFERENCES users (id), body TEXT NOT NULL, rank BIGINT, pinned BOOLEAN NOT NULL DEFAULT false);
CREATE TABLE tags (id BIGINT GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY, note_id BIGINT NOT NULL REFERENCES notes (id), name TEXT NOT NULL, UNIQUE (note_id, name));
CREATE TABLE audit (id BIGINT GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY, what TEXT NOT NULL);
CREATE VIEW pinned_notes AS SELECT id, body FROM notes WHERE pinned;
";

/// One script per statement. `declare` writes the effects the statement should have;
/// without it every script declares none.
fn effects_app(name: &str, declare: bool) -> PathBuf {
    let dir = tmp(name);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("kumi.toml"), "name = \"fx\"\ndatabase = \"postgres\"\n").unwrap();
    std::fs::write(dir.join(SCHEMA), EFFECTS_SCHEMA).unwrap();
    for (script, sql, reads, writes) in EFFECTS {
        let s = dir.join("scripts/fx").join(script);
        std::fs::create_dir_all(&s).unwrap();
        let list = |tables: Vec<&&str>| tables.iter().map(|t| format!("\"{t}\"")).collect::<Vec<_>>().join(", ");
        // A table that is written needs no entry under read.
        let effects = match declare {
            true => format!("read = [{}]\nwrite = [{}]\n", list(reads.iter().filter(|t| !writes.contains(t)).collect()), list(writes.iter().collect())),
            false => String::new(),
        };
        let returns = if sql.contains("RETURNING id, body") || sql.starts_with("SELECT") || sql.contains(") SELECT name") { "many" } else { "exec" };
        std::fs::write(
            s.join("spec.toml"),
            format!("kind = \"action\"\nroute = \"POST /fx/{script}\"\nactor = \"public\"\n\n[input]\n\n[output]\n\n[effects]\n{effects}\n[query.q]\nsql = \"{sql}\"\nreturns = \"{returns}\"\nallow_scan = true\n\n[[example]]\nname = \"runs\"\ninput = {{}}\nok = {{}}\n"),
        )
        .unwrap();
        std::fs::write(s.join("body.rs"), "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    let _ = (cx, input);\n    Ok(Output {})\n}\n")
            .unwrap();
    }
    dir
}

fn tables_read_and_written_are_derived_for_every_statement_kind(pg: &Pg) {
    // With nothing declared, the checker names every table each statement reads and writes.
    let dir = effects_app("effects", false);
    let (ok, out) = pg.kumi(&dir, &["check", "--json"]);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(!ok, "{out}");
    let mut found: BTreeMap<String, (BTreeSet<String>, BTreeSet<String>)> = BTreeMap::new();
    for line in out.lines().filter(|l| l.starts_with('{')) {
        let j = kumi_rt::json::parse(line).unwrap_or_else(|e| panic!("{e}: {line}"));
        let (code, file, msg) =
            (j.get("code").unwrap().as_str().unwrap(), j.get("file").unwrap().as_str().unwrap(), j.get("message").unwrap().as_str().unwrap());
        assert_eq!(code, "E104", "{line}");
        let script = file.split('/').nth(2).unwrap().to_string();
        let table = msg.split('`').nth(1).unwrap().to_string();
        let entry = found.entry(script).or_default();
        if msg.contains(" writes table ") {
            entry.1.insert(table)
        } else {
            entry.0.insert(table)
        };
    }
    for (script, sql, reads, writes) in EFFECTS {
        let (got_reads, got_writes) = found.get(*script).cloned().unwrap_or_default();
        let want_writes: BTreeSet<String> = writes.iter().map(|t| t.to_string()).collect();
        // A read of a table the script also writes is covered by the write and not reported.
        let want_reads: BTreeSet<String> = reads.iter().filter(|t| !writes.contains(t)).map(|t| t.to_string()).collect();
        assert_eq!((got_reads, got_writes), (want_reads, want_writes), "`{sql}`: (reads, writes)");
    }
    // Declared exactly so, every script passes: nothing is missing and nothing is left over.
    let dir = effects_app("effects-ok", true);
    let (ok, out) = pg.kumi(&dir, &["show", "fx/joined"]);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(ok, "{out}");
}

// ---------------------------------------------------------------- cases: the example app

/// A copy of the Postgres example, so that cases can change it.
fn example_copy(name: &str) -> PathBuf {
    let dir = tmp(name);
    fn copy(from: &Path, to: &Path) {
        std::fs::create_dir_all(to).unwrap();
        for e in std::fs::read_dir(from).unwrap().flatten() {
            let (src, dst) = (e.path(), to.join(e.file_name()));
            if e.file_name() == ".kumi" {
                continue;
            } else if src.is_dir() {
                copy(&src, &dst);
            } else {
                std::fs::copy(&src, &dst).unwrap();
            }
        }
    }
    copy(&repo().join("examples/invoicing-pg"), &dir);
    dir
}

fn the_example_is_up_to_date_and_passes(pg: &Pg) {
    let out = Command::new("python3").arg(repo().join("examples/make-invoicing-pg.py")).arg("--check").output().expect("run python3");
    assert!(out.status.success(), "{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    // Tests run in parallel inside a shard, and many examples expect the first id or an exact
    // row count: they pass only if no test sees another's rows.
    let (ok, out) = pg.kumi(&repo().join("examples/invoicing-pg"), &["test", "--fresh"]);
    assert!(ok && out.contains("139 tests passed (5 shards run, 0 unchanged)"), "{out}");
    // A later run takes a schema that run left instead of creating one. (One shard, one test
    // at a time: it needs exactly one, and at least one is free.)
    let mut c = pg.connect(None);
    let before = int(&mut c, "SELECT COUNT(*) FROM pg_namespace WHERE nspname LIKE 'kumi\\_t\\_%'");
    assert!(before > 0);
    let (ok, out) = pg.kumi_with(&repo().join("examples/invoicing-pg"), &["test", "--fresh", "auth"], &[("RUST_TEST_THREADS", "1")]);
    assert!(ok, "{out}");
    assert_eq!(int(&mut c, "SELECT COUNT(*) FROM pg_namespace WHERE nspname LIKE 'kumi\\_t\\_%'"), before, "the second run created a schema");
}

struct Server {
    child: Child,
    /// Kept open so the app can keep writing to its stdout.
    _out: BufReader<std::process::ChildStdout>,
    addr: String,
    log: PathBuf,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_file(&self.log);
    }
}

/// Build the app in `dir` and start its binary on `schema` of the test server.
fn start(pg: &Pg, dir: &Path, schema: &str, env: &[(&str, &str)]) -> Server {
    let (ok, out) = pg.kumi(dir, &["build"]);
    assert!(ok, "{out}");
    // The path is the last line of standard output; warnings may follow it on standard error.
    let binary = out.lines().rev().find(|l| l.contains(".kumi")).unwrap_or_else(|| panic!("no binary named in:\n{out}")).to_string();
    // The app is given a role of its own that is no superuser and owns its schema only, as a
    // deployed app should be: everything below (pages, live pages, retries, migrations) needs no more.
    let db = pg.role_db(schema);
    let log = tmpkit::own(std::env::temp_dir().join(format!("kumi-pgtest-{}-{schema}.log", std::process::id())));
    let mut cmd = Command::new(binary);
    cmd.env("KUMI_DEV", "1")
        .env("KUMI_ADDR", "127.0.0.1:0")
        .env("KUMI_DB", &db)
        .env("KUMI_SEED", dir.join("seed.sql"))
        // An app that keeps files says where on PostgreSQL. The folder is made when a file is kept.
        .env("KUMI_FILES", tmp(&format!("{schema}-files")))
        .stdout(Stdio::piped())
        .stderr(std::fs::File::create(&log).unwrap());
    for (k, v) in env {
        cmd.env(k, v);
    }
    let mut child = cmd.spawn().expect("start the app");
    let mut line = String::new();
    let mut out = BufReader::new(child.stdout.take().unwrap());
    let read = out.read_line(&mut line);
    if read.is_err() || !line.contains("listening on") {
        // An app that printed something else may still be running, holding its port: stop it
        // before failing, or it outlives the test.
        let _ = child.kill();
        let _ = child.wait();
        let said = std::fs::read_to_string(&log).unwrap_or_default();
        let _ = std::fs::remove_file(&log);
        panic!("the app did not start: unexpected first line {line:?} ({read:?})\n{said}");
    }
    Server { child, _out: out, addr: line.trim().rsplit("http://").next().unwrap().to_string(), log }
}

/// One request on its own connection. Returns (status, headers, body).
fn request(addr: &str, method: &str, path: &str, headers: &[(&str, &str)], body: &str) -> (u16, String, String) {
    let mut c = TcpStream::connect(addr).unwrap();
    let mut req = format!("{method} {path} HTTP/1.1\r\nhost: {addr}\r\nconnection: close\r\ncontent-length: {}\r\n", body.len());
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

/// The request sequence of `tests/serve.rs`, against the binary running on PostgreSQL.
fn the_example_serves_the_same_pages(pg: &Pg) {
    let s = start(pg, &repo().join("examples/invoicing-pg"), "serve_pages", &[]);
    let a = s.addr.as_str();
    let (status, head, body) = request(a, "POST", "/login", &[JSON], r#"{"email":"ada@example.com","password":"invoicing-demo"}"#);
    assert_eq!(status, 200, "{head}\n{body}");
    assert!(head.contains("set-cookie: kumi_session=") && body.contains(r#""user_id":1"#), "{head}\n{body}");
    assert_eq!(request(a, "GET", "/nope", &[], "").0, 404);
    assert_eq!(request(a, "DELETE", "/login", &[], "").0, 405);
    assert_eq!(request(a, "GET", "/invoices/1", &[("accept", "application/json")], "").0, 401);
    let (status, head, _) = request(a, "GET", "/invoices/1", &[("accept", "text/html")], "");
    assert!(status == 303 && head.contains("location: /login"), "{head}");
    let (status, _, body) = request(a, "GET", "/invoices/1", &[ADA, ("accept", "text/html")], "");
    assert!(status == 200 && body.contains("Invoice #1") && body.contains("1,500.00"), "{body}");
    let (status, _, body) = request(a, "GET", "/invoices/1", &[ADA, ("accept", "application/json")], "");
    assert!(status == 200 && body.contains(r#""total":150000"#), "{body}");
    assert_eq!(request(a, "GET", "/invoices/3", &[ADA, ("accept", "application/json")], "").0, 404);
    let (status, _, body) = request(a, "POST", "/invoices/1/send", &[ADA, JSON], "");
    assert!(status == 200 && body.contains(r#""status":"sent""#), "{body}");
    let (status, _, body) = request(a, "POST", "/invoices/1/send", &[ADA, JSON], "");
    assert!(status == 409 && body.contains(r#""error":"not_a_draft""#), "{body}");
    let (status, _, body) = request(a, "POST", "/invoices", &[ADA, JSON], r#"{"customer_id":"x"}"#);
    assert!(status == 422 && body.contains("customer_id: must be a whole number"), "{body}");
    // The seed gave the invoices ids 1 to 3; a new one gets the next.
    let (status, _, body) = request(a, "POST", "/invoices", &[ADA, JSON], r#"{"customer_id":2}"#);
    assert!(status == 200 && body.contains(r#""id":4"#), "{body}");
    let form = [ADA, ("accept", "text/html"), ("content-type", "application/x-www-form-urlencoded")];
    let (status, head, _) = request(a, "POST", "/customers", &form, "name=Acme+%26+Sons&email=pay%40acme.example");
    assert!(status == 303 && head.contains("location: /customers"), "{head}");
    let (status, head, _) = request(a, "GET", "/static/app.css", &[], "");
    assert!(status == 200 && head.contains("content-type: text/css"), "{head}");
    // The job the send queued ran and its mail was delivered, all in the app's schema.
    let mut c = pg.connect(Some("serve_pages"));
    let until = Instant::now() + Duration::from_secs(10);
    while int(&mut c, "SELECT COUNT(*) FROM kumi_outbox WHERE sent_ms IS NOT NULL") == 0 && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(int(&mut c, "SELECT COUNT(*) FROM kumi_outbox WHERE sent_ms IS NOT NULL AND subject LIKE 'Invoice #1 %'"), 1);
    assert_eq!(int(&mut c, "SELECT COUNT(*) FROM kumi_jobs WHERE done_ms IS NULL"), 0);
}

/// Live pages on PostgreSQL get their changes from the database (LISTEN/NOTIFY).
fn a_live_page_is_pushed_only_when_its_rows_change(pg: &Pg) {
    let s = start(pg, &repo().join("examples/invoicing-pg"), "serve_live", &[]);
    let mut c = TcpStream::connect(&s.addr).unwrap();
    c.write_all(format!("GET /invoices/1 HTTP/1.1\r\nhost: {}\r\naccept: text/event-stream\r\nx-kumi-actor: 1:user\r\n\r\n", s.addr).as_bytes()).unwrap();
    c.set_read_timeout(Some(Duration::from_millis(1500))).unwrap();
    let mut r = BufReader::new(c);
    let mut seen = String::new();
    let read_some = |r: &mut BufReader<TcpStream>, seen: &mut String| {
        let mut buf = [0u8; 16384];
        while let Ok(n) = r.read(&mut buf) {
            if n == 0 {
                break;
            }
            seen.push_str(&String::from_utf8_lossy(&buf[..n]));
            if seen.contains("event: html") || seen.contains("event: patch") {
                break;
            }
        }
    };
    // A write to another invoice must not wake this page.
    assert_eq!(request(&s.addr, "POST", "/invoices", &[ADA, JSON], r#"{"customer_id":2}"#).0, 200);
    read_some(&mut r, &mut seen);
    assert!(seen.contains("text/event-stream") && !seen.contains("event: html"), "{seen}");
    // A write to this invoice must.
    assert_eq!(request(&s.addr, "POST", "/invoices/1/send", &[ADA, JSON], "").0, 200);
    read_some(&mut r, &mut seen);
    assert!(seen.contains("event: html") && seen.contains("sent"), "{seen}");
    // So must a change another program commits: the database is the source, not this process.
    seen.clear();
    pg.connect(Some("serve_live")).batch("UPDATE invoices SET note = 'changed from outside' WHERE id = 1").unwrap();
    read_some(&mut r, &mut seen);
    // The second push on the stream: what changed in the page.
    assert!(seen.contains("event: patch") && seen.contains("changed from outside"), "{seen}");
    // A write that changes the row and nothing the page shows (the same text again): the
    // database reports it, the page is rendered, and the stream, which holds that page, is
    // sent nothing.
    seen.clear();
    pg.connect(Some("serve_live")).batch("UPDATE invoices SET note = 'changed from outside' WHERE id = 1").unwrap();
    read_some(&mut r, &mut seen);
    assert_eq!(seen, "", "a push for a page that did not change");
    // The next change that shows is a patch against the page the stream still holds.
    pg.connect(Some("serve_live")).batch("UPDATE invoices SET note = 'changed once more' WHERE id = 1").unwrap();
    read_some(&mut r, &mut seen);
    assert!(seen.starts_with("event: patch") && seen.contains("changed once more") && seen.len() < 400, "{seen}");
}

/// Wait until `n` sessions of the test server are stuck behind a row lock. Asked over a
/// connection of its own: inside a transaction PostgreSQL shows the activity as it was at the
/// first look.
fn wait_for_blocked(pg: &Pg, n: i64) {
    let mut c = pg.connect(None);
    let until = Instant::now() + Duration::from_secs(20);
    while int(&mut c, "SELECT COUNT(*) FROM pg_stat_activity WHERE wait_event_type = 'Lock' AND state = 'active'") < n {
        assert!(Instant::now() < until, "the calls never reached the locked row");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Two calls add a line to the same invoice while a third party holds the invoice's row. All
/// are stopped at that row; when it is released, PostgreSQL refuses both calls, because the
/// row changed after their transactions began (SQLSTATE 40001). Returns their two statuses.
fn collide(pg: &Pg, schema: &str, addr: &str) -> Vec<u16> {
    let mut gate = pg.connect(Some(schema));
    gate.batch("BEGIN; UPDATE invoices SET note = 'held' WHERE id = 1").unwrap();
    let calls: Vec<_> = [100, 250]
        .into_iter()
        .map(|price| {
            let addr = addr.to_string();
            std::thread::spawn(move || {
                request(&addr, "POST", "/invoices/1/lines", &[ADA, JSON], &format!(r#"{{"description":"collide","quantity":1,"unit_price":{price}}}"#)).0
            })
        })
        .collect();
    wait_for_blocked(pg, 2);
    gate.batch("COMMIT").unwrap();
    calls.into_iter().map(|c| c.join().unwrap()).collect()
}

fn calls_that_collide_run_again_and_succeed(pg: &Pg) {
    let app = repo().join("examples/invoicing-pg");
    // Without the retry both calls fail with 503 busy: the collision is real.
    let s = start(pg, &app, "retry_off", &[("KUMI_RETRIES", "0")]);
    assert_eq!(collide(pg, "retry_off", &s.addr), [503, 503]);
    let log = std::fs::read_to_string(&s.log).unwrap();
    assert!(log.contains("SQLSTATE 40001"), "{log}");
    let mut c = pg.connect(Some("retry_off"));
    assert_eq!(int(&mut c, "SELECT COUNT(*) FROM lines WHERE description = 'collide'"), 0);
    drop(s);
    // With it, both succeed, each exactly once, and the total counts both lines.
    let s = start(pg, &app, "retry_on", &[]);
    assert_eq!(collide(pg, "retry_on", &s.addr), [200, 200]);
    let mut c = pg.connect(Some("retry_on"));
    assert_eq!(int(&mut c, "SELECT COUNT(*) FROM lines WHERE description = 'collide'"), 2);
    assert_eq!(int(&mut c, "SELECT total FROM invoices WHERE id = 1"), 150_000 + 100 + 250);
    assert!(!std::fs::read_to_string(&s.log).unwrap().contains("SQLSTATE"), "a call that was run again must not be logged as failed");

    // The job path (a job the database stops in the middle is run again and still counts as
    // one run) is tested in tests/exactly_once.rs, with two servers.
}

fn serve_keeps_its_database_in_a_schema_of_the_server(pg: &Pg) {
    let dir = example_copy("serve");
    let run = |fresh: bool, what: &dyn Fn(&str)| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_kumi"));
        cmd.arg("serve").arg("--dir").arg(&dir).env("KUMI_PG_DIR", &pg.dir).env_remove("KUMI_PG_PORT").env_remove("KUMI_PG");
        cmd.env("KUMI_ADDR", "127.0.0.1:0").stdout(Stdio::piped()).stderr(Stdio::null());
        if fresh {
            cmd.arg("--fresh");
        }
        let mut child = cmd.spawn().expect("kumi serve");
        let mut line = String::new();
        let mut out = BufReader::new(child.stdout.take().unwrap());
        out.read_line(&mut line).unwrap();
        assert!(line.contains("listening on"), "{line:?}");
        what(line.trim().rsplit("http://").next().unwrap());
        // The app has taken the place of `kumi serve`: it is this process, and stopping it
        // stops the app. (Looking for a child of it to stop found none and then waited for good.)
        let _ = child.kill();
        let _ = child.wait();
    };
    let invoice_4 = |addr: &str| request(addr, "GET", "/invoices/4", &[ADA, ("accept", "application/json")], "").0;
    run(false, &|a| {
        assert_eq!(invoice_4(a), 404);
        assert_eq!(request(a, "POST", "/invoices", &[ADA, JSON], r#"{"customer_id":2}"#).0, 200);
        assert_eq!(invoice_4(a), 200);
    });
    // Kept between runs, also when only the seed file changed; rebuilt from the seed on request.
    run(false, &|a| assert_eq!(invoice_4(a), 200));
    run(true, &|a| {
        assert_eq!(invoice_4(a), 404);
        assert_eq!(request(a, "POST", "/invoices", &[ADA, JSON], r#"{"customer_id":2}"#).0, 200);
    });
    let seed = std::fs::read_to_string(dir.join("seed.sql")).unwrap();
    std::fs::write(dir.join("seed.sql"), format!("{seed}\nINSERT INTO users (id, email, name) VALUES (9, 'new@example.com', 'New');\n")).unwrap();
    run(false, &|a| assert_eq!(invoice_4(a), 200));
    run(true, &|a| assert_eq!(invoice_4(a), 404));
    let mut c = pg.connect(None);
    assert_eq!(int(&mut c, "SELECT COUNT(*) FROM pg_namespace WHERE nspname LIKE 'dev\\_invoicing\\_pg\\_%'"), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------- cases: migrations

fn migrations_are_compared_with_the_schema(pg: &Pg) {
    let dir = example_copy("migrate");
    // A table no script uses, so that changing it leaves the scripts alone.
    let settings = "\nCREATE TABLE settings (\n  key TEXT PRIMARY KEY,\n  value TEXT NOT NULL UNIQUE,\n  note TEXT,\n  size BIGINT NOT NULL DEFAULT 1\n);\n";
    std::fs::write(dir.join(SCHEMA), std::fs::read_to_string(dir.join(SCHEMA)).unwrap() + settings).unwrap();
    let (ok, out) = pg.kumi(&dir, &["migrate", "new", "init"]);
    assert!(ok && out.contains("created migrations/0001_init.sql"), "{out}");
    let (ok, out) = pg.kumi(&dir, &["migrate", "status"]);
    assert!(ok && out.contains("1 migration: together they give schema.sql"), "{out}");
    // The database of a first release, created from schema.sql.
    let old = start(pg, &dir, "migrated", &[]);
    assert_eq!(request(&old.addr, "POST", "/invoices", &[ADA, JSON], r#"{"customer_id":2}"#).0, 200);
    drop(old);

    // schema.sql moves on in every way the comparison knows.
    replace(&dir, SCHEMA, "  paid_ms BIGINT\n", "  paid_ms BIGINT,\n  due_ms BIGINT,\n  urgent BOOLEAN NOT NULL DEFAULT false\n");
    replace(&dir, SCHEMA, "CREATE INDEX payments_invoice ON payments (invoice_id);", "CREATE INDEX payments_invoice ON payments (invoice_id, received_ms);");
    replace(
        &dir,
        SCHEMA,
        "  value TEXT NOT NULL UNIQUE,\n  note TEXT,\n  size BIGINT NOT NULL DEFAULT 1\n",
        "  value TEXT,\n  note VARCHAR(200),\n  size BIGINT NOT NULL DEFAULT 2 CHECK (size > 0),\n  owner_id BIGINT REFERENCES users (id)\n",
    );
    let more = "\nCREATE TABLE tags (\n  id BIGINT GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY,\n  invoice_id BIGINT NOT NULL REFERENCES invoices (id) ON DELETE CASCADE,\n  label VARCHAR(40) NOT NULL CHECK (label <> ''),\n  UNIQUE (invoice_id, label)\n);\nCREATE INDEX tags_label ON tags (lower(label));\n";
    std::fs::write(dir.join(SCHEMA), std::fs::read_to_string(dir.join(SCHEMA)).unwrap() + more).unwrap();
    let (ok, out) = pg.kumi(&dir, &["check"]);
    assert!(!ok, "{out}");
    for needle in [
        "error[E203] migrations/: table `tags` is in schema.sql, but no migration creates it",
        "error[E204] migrations/: column `invoices.due_ms` is in schema.sql, but no migration adds it",
        "`ALTER TABLE invoices ADD COLUMN urgent boolean DEFAULT false NOT NULL;`",
        "error[E204] migrations/: column `settings.size` has DEFAULT 2 in schema.sql and has DEFAULT 1 after the migrations",
        "error[E204] migrations/: column `settings.value` is nullable in schema.sql and NOT NULL after the migrations",
        "fix: in a new migration: `ALTER TABLE settings ALTER COLUMN value DROP NOT NULL;`",
        "error[E204] migrations/: column `settings.note` is character varying(200) in schema.sql and text after the migrations",
        "error[E205] migrations/: table `settings` has UNIQUE (value) after the migrations, but not in schema.sql",
        "`ALTER TABLE settings DROP CONSTRAINT settings_value_key;`",
        "error[E205] migrations/: index `payments_invoice` is",
        "error[E206] migrations/: table `settings` has CHECK ((size > 0)) in schema.sql, but not after the migrations",
        "error[E206] migrations/: table `settings` has the foreign key (owner_id) REFERENCES users (id) in schema.sql, but not after the migrations",
    ] {
        assert!(out.contains(needle), "expected {needle:?} in:\n{out}");
    }
    // The tool writes what is safe and leaves the change of type, which can lose data.
    let (ok, out) = pg.kumi(&dir, &["migrate", "new", "more"]);
    assert!(ok && out.contains("1 difference left for you"), "{out}");
    let written = std::fs::read_to_string(dir.join("migrations/0002_more.sql")).unwrap();
    for needle in [
        "CREATE TABLE tags (",
        "ALTER TABLE settings ADD COLUMN owner_id bigint;",
        "ALTER TABLE settings DROP CONSTRAINT settings_value_key;",
        "ALTER TABLE settings ADD CHECK ((size > 0));",
        "ALTER TABLE settings ADD FOREIGN KEY (owner_id) REFERENCES users (id);",
        "DROP INDEX payments_invoice;",
        "-- NOT WRITTEN FOR YOU: 1 difference",
    ] {
        assert!(written.contains(needle), "expected {needle:?} in:\n{written}");
    }
    let (ok, out) = pg.kumi(&dir, &["migrate", "status"]);
    assert!(
        !ok && out.contains("they do not give schema.sql (1 difference)")
            && out.contains("ALTER TABLE settings ALTER COLUMN note TYPE character varying(200);"),
        "{out}"
    );
    std::fs::write(dir.join("migrations/0002_more.sql"), format!("{written}\nALTER TABLE settings ALTER COLUMN note TYPE character varying(200);\n")).unwrap();
    let (ok, out) = pg.kumi(&dir, &["migrate", "status"]);
    assert!(ok && out.contains("2 migrations: together they give schema.sql"), "{out}");

    // What a migration may not do.
    let third = dir.join("migrations/0003_bad.sql");
    for (sql, needle) in [
        ("UPDATE invoices SET urgent = true;\nCOMMIT;\n", "statement 2 (`COMMIT`): BEGIN, COMMIT and ROLLBACK are not allowed in a migration"),
        ("ALTER TABLE kumi_jobs ADD COLUMN note TEXT;\n", "changes the definition of `kumi_jobs`, which belongs to the runtime"),
        ("SET search_path TO public;\n", "SET SEARCH_PATH changes a setting for the whole session"),
        ("INSERT INTO tags (invoice_id, label) VALUES (99, 'orphan');\n", "violates foreign key constraint"),
        ("CREATE TABLE tags (id BIGINT);\n", "statement 1 (`CREATE TABLE tags (id BIGINT)`): relation \"tags\" already exists"),
    ] {
        std::fs::write(&third, sql).unwrap();
        let (ok, out) = pg.kumi(&dir, &["check"]);
        assert!(!ok && out.contains("error[E202] migrations/0003_bad.sql") && out.contains(needle), "expected {needle:?} in:\n{out}");
    }
    std::fs::remove_file(&third).unwrap();
    // A statement body with semicolons of its own is one statement, and changing rows is allowed.
    std::fs::write(&third, "DO $$ BEGIN UPDATE invoices SET urgent = true WHERE total > 100000; UPDATE kumi_jobs SET attempts = 0; END $$;\n").unwrap();
    let (ok, out) = pg.kumi(&dir, &["migrate", "status"]);
    assert!(ok && out.contains("3 migrations: together they give schema.sql"), "{out}");

    // The new build brings the old database along at start.
    let new = start(pg, &dir, "migrated", &[]);
    let log = std::fs::read_to_string(&new.log).unwrap();
    assert!(log.contains("applied migration 0002_more.sql") && log.contains("applied migration 0003_bad.sql"), "{log}");
    let mut c = pg.connect(Some("migrated"));
    assert_eq!(int(&mut c, "SELECT COUNT(*) FROM invoices WHERE urgent"), 1);
    assert_eq!(int(&mut c, "SELECT COUNT(*) FROM invoices WHERE id = 4 AND due_ms IS NULL"), 1);
    assert_eq!(int(&mut c, "SELECT COUNT(*) FROM kumi_migrations"), 3);
    let (status, _, body) = request(&new.addr, "GET", "/invoices/4", &[ADA, ("accept", "application/json")], "");
    assert!(status == 200 && body.contains(r#""id":4"#), "{body}");
    drop(new);
    let _ = std::fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------- cases: the server itself

fn a_server_named_by_kumi_pg_is_used_as_it_is(pg: &Pg) {
    let url = pg.url();
    let elsewhere = tmp("no-server-here");
    let env = [("KUMI_PG", url.as_str()), ("KUMI_PG_DIR", elsewhere.to_str().unwrap())];
    let dir = app("byurl", |_| {});
    let (ok, out) = pg.kumi_with(&dir, &["test"], &env);
    assert!(ok && out.contains("2 tests passed"), "{out}");
    assert!(!elsewhere.exists(), "kumi created a server of its own although KUMI_PG names one");
    let (ok, out) = pg.kumi_with(&dir, &["pg", "status"], &env);
    assert!(ok && out.contains("KUMI_PG is set"), "{out}");
    // `kumi clean` takes out of that server what kumi put there, and nothing else.
    let mut c = pg.connect(None);
    c.batch("CREATE SCHEMA IF NOT EXISTS kept_by_the_user").unwrap();
    assert!(int(&mut c, "SELECT COUNT(*) FROM pg_namespace WHERE nspname LIKE 'kumi\\_%'") > 0);
    let empty_cache = tmp("empty-cache");
    let (ok, out) = pg.kumi_with(&dir, &["clean"], &[env[0], env[1], ("KUMI_CACHE", empty_cache.to_str().unwrap())]);
    assert!(ok, "{out}");
    // (The server named here by URL is kumi's own of this test, which holds the schema of
    // kumi's function for its roles; a server of the user's never gets one.)
    assert_eq!(int(&mut c, "SELECT COUNT(*) FROM pg_namespace WHERE nspname LIKE 'kumi\\_%' AND nspname <> 'kumi_own'"), 0);
    assert_eq!(int(&mut c, "SELECT COUNT(*) FROM pg_namespace WHERE nspname = 'kept_by_the_user'"), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

fn clean_removes_the_server(pg: &Pg) {
    let (ok, out) = pg.kumi(Path::new("."), &["pg", "status"]);
    assert!(ok && out.contains("running in"), "{out}");
    pg.connect(None).batch("CREATE SCHEMA IF NOT EXISTS survives_a_restart").unwrap();
    let port = pg.port();
    let (ok, out) = pg.kumi(Path::new("."), &["pg", "stop"]);
    assert!(ok && out.contains("stopped"), "{out}");
    assert!(TcpStream::connect(("127.0.0.1", port)).is_err(), "the server still listens after `kumi pg stop`");
    // The next command that needs it starts it again, with what it held.
    let mut c = pg.connect(None);
    assert_eq!(int(&mut c, "SELECT COUNT(*) FROM pg_namespace WHERE nspname = 'survives_a_restart'"), 1);
    drop(c);
    let port = pg.port();
    let empty_cache = tmp("empty-cache");
    let (ok, out) = pg.kumi_with(Path::new("."), &["clean"], &[("KUMI_CACHE", empty_cache.to_str().unwrap())]);
    assert!(ok, "{out}");
    assert!(!pg.dir.exists(), "`kumi clean` left {}", pg.dir.display());
    assert!(TcpStream::connect(("127.0.0.1", port)).is_err(), "the server still listens after `kumi clean`");
}

// ---------------------------------------------------------------- cases: production torture

fn partial_expression_and_limit_subplan_indexes(pg: &Pg) {
    let dir = app("partial-expr-limit", |d| {
        std::fs::write(
            d.join(SCHEMA),
            "CREATE TABLE notes (\n\
               id BIGINT GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY,\n\
               owner_id BIGINT NOT NULL,\n\
               body TEXT NOT NULL,\n\
               rank INTEGER,\n\
               pinned BOOLEAN NOT NULL DEFAULT false,\n\
               utc_offset INTEGER NOT NULL DEFAULT 0\n\
             );\n\
             CREATE INDEX notes_owner ON notes (owner_id, id);\n\
             CREATE INDEX notes_pinned_owner ON notes (owner_id, id) WHERE pinned = true;\n\
             CREATE INDEX notes_pinned_rank ON notes (pinned, rank) WHERE pinned = true;\n\
             CREATE INDEX notes_lower_body ON notes (lower(body));\n\
             CREATE TABLE tags (\n\
               id BIGINT GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY,\n\
               note_id BIGINT NOT NULL REFERENCES notes (id),\n\
               name TEXT NOT NULL\n\
             );\n\
             CREATE INDEX tags_note_id ON tags (note_id);\n",
        )
        .unwrap();
        std::fs::write(
            d.join(SPEC),
            r#"kind = "action"
route = "POST /notes/probe"
actor = "public"

[input]
owner_id = "int"
body = { type = "text", max = 100 }
rank = "int"
limit = { type = "int", min = 1, max = 50 }

[output]
pinned_owner_count = "int"
all_pinned_count = "int"
pinned_rank_count = "int"
lower_match_count = "int"
latest_offset_sum = "int"
subplan_tag_sum = "int"
left_join_count = "int"

[effects]
read = ["notes", "tags"]

[query.pinned_by_owner]
sql = "SELECT id, body FROM notes WHERE pinned = true AND owner_id = :owner_id ORDER BY id DESC"
args = { owner_id = "int" }
returns = "many"

[query.all_pinned]
sql = "SELECT id, body FROM notes WHERE pinned = true"
returns = "many"

[query.pinned_by_rank]
sql = "SELECT id, body FROM notes WHERE pinned = true AND rank = :rank"
args = { rank = "int" }
returns = "many"

[query.by_lower_body]
sql = "SELECT id, body FROM notes WHERE lower(body) = lower(:body)"
args = { body = "text" }
returns = "many"

[query.latest_with_offset_col]
sql = "SELECT id, utc_offset FROM notes ORDER BY id DESC LIMIT :limit"
args = { limit = "int" }
returns = "many"

[query.latest_with_subplan]
sql = "SELECT n.id, n.body, (SELECT COUNT(*) FROM tags WHERE tags.note_id = n.id) AS tag_count FROM notes n ORDER BY n.id DESC LIMIT :limit"
args = { limit = "int" }
returns = "many"
cols = { tag_count = "int" }

[query.latest_left_join_tags]
sql = "SELECT notes.id, tags.name FROM notes LEFT JOIN tags ON tags.note_id = notes.id ORDER BY notes.id DESC LIMIT :limit"
args = { limit = "int" }
returns = "many"

[[example]]
name = "partial, expression, utc_offset column, and limit subplan indexes all pass"
seed = """
INSERT INTO notes (id, owner_id, body, rank, pinned, utc_offset) VALUES
  (1, 10, 'Hello World', 5, true, 60),
  (2, 10, 'Draft Note', 5, false, -120),
  (3, 20, 'Pinned Other', 9, true, 180);
INSERT INTO tags (id, note_id, name) VALUES (1, 1, 'alpha'), (2, 1, 'beta'), (3, 3, 'gamma');
"""
input = { owner_id = 10, body = "HELLO WORLD", rank = 5, limit = 2 }
ok = { pinned_owner_count = 1, all_pinned_count = 2, pinned_rank_count = 1, lower_match_count = 1, latest_offset_sum = 60, subplan_tag_sum = 1, left_join_count = 2 }
"#,
        )
        .unwrap();
        std::fs::write(
            d.join("scripts/notes/add/body.rs"),
            r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let pinned_owner_count = cx.db.pinned_by_owner(input.owner_id)?.len() as i64;
    let all_pinned_count = cx.db.all_pinned()?.len() as i64;
    let pinned_rank_count = cx.db.pinned_by_rank(input.rank)?.len() as i64;
    let lower_match_count = cx.db.by_lower_body(&input.body)?.len() as i64;
    let latest_offset_sum: i64 = cx.db.latest_with_offset_col(input.limit)?.iter().map(|r| r.utc_offset).sum();
    let subplan_tag_sum: i64 = cx.db.latest_with_subplan(input.limit)?.iter().map(|r| r.tag_count).sum();
    let left_join_count = cx.db.latest_left_join_tags(input.limit)?.len() as i64;
    Ok(Output {
        pinned_owner_count,
        all_pinned_count,
        pinned_rank_count,
        lower_match_count,
        latest_offset_sum,
        subplan_tag_sum,
        left_join_count,
    })
}
"#,
        )
        .unwrap();
    });
    let (ok, out) = pg.kumi(&dir, &["test"]);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(ok && out.contains("2 tests passed"), "{out}");

    // Unmatched partial predicate (`pinned = false` against `WHERE pinned = true`) must trigger E106.
    expect(pg, "e106-partial-miss", "E106", &["[query.unpinned]: reads every row of `notes`"], |d| {
        replace(d, SCHEMA, "CREATE TABLE tags", "CREATE INDEX notes_pinned_only ON notes (owner_id) WHERE pinned = true;\nCREATE TABLE tags");
        add_query(d, "unpinned", "SELECT id FROM notes WHERE pinned = false", "returns = \"many\"");
    });
    // Unindexed expression (`upper(body)` against `lower(body)` index) must trigger E106.
    expect(pg, "e106-expr-miss", "E106", &["[query.by_upper]: reads every row of `notes`"], |d| {
        replace(d, SCHEMA, "CREATE TABLE tags", "CREATE INDEX notes_lower_body ON notes (lower(body));\nCREATE TABLE tags");
        add_query(d, "by_upper", "SELECT id FROM notes WHERE upper(body) = upper(:body)", "args = { body = \"text\" }\nreturns = \"many\"");
    });
    // A real SQL OFFSET clause still triggers E106.
    expect(pg, "e106-real-offset", "E106", &["[query.paged]: reads every row of `notes`"], |d| {
        add_query(
            d,
            "paged",
            "SELECT id FROM notes ORDER BY id DESC LIMIT :limit OFFSET :skip",
            "args = { limit = \"int\", skip = \"int\" }\nreturns = \"many\"",
        );
    });
    // An unindexed SubPlan inside a bounded LIMIT still triggers E106 on the scanned table (`tags`).
    expect(pg, "e106-bad-subplan", "E106", &["[query.with_tags]: reads every row of `tags`"], |d| {
        add_query(
            d,
            "with_tags",
            "SELECT n.id, (SELECT COUNT(*) FROM tags WHERE tags.note_id = n.id) AS tag_count FROM notes n ORDER BY n.id DESC LIMIT :limit",
            "args = { limit = \"int\" }\nreturns = \"many\"\ncols = { tag_count = \"int\" }",
        );
        replace(d, SPEC, "write = [\"notes\"]", "write = [\"notes\"]\nread = [\"tags\"]");
    });
}

fn typed_arrays_and_nullable_parameter_casts(pg: &Pg) {
    let dir = app("arrays-nullable", |d| {
        std::fs::write(
            d.join(SCHEMA),
            "CREATE TABLE notes (\n\
               id BIGINT GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY,\n\
               owner_id BIGINT NOT NULL,\n\
               body TEXT NOT NULL,\n\
               stamp UUID,\n\
               created_local TIMESTAMP\n\
             );\n\
             CREATE INDEX notes_owner ON notes (owner_id, id);\n\
             CREATE INDEX notes_body ON notes (body);\n\
             CREATE INDEX notes_stamp ON notes (stamp);\n",
        )
        .unwrap();
        std::fs::write(
            d.join(SPEC),
            r#"kind = "action"
route = "POST /notes/arrays"
actor = "public"

[input]
ids = { type = "list:int", max_items = 50 }
stamps = { type = "list:uuid", max_items = 50 }
skip = { type = "list:int", max_items = 50 }
n = { type = "int", min = 0, max = 100 }
ts = "int?"
tag = { type = "text?", max = 100 }

[output]
id_hits = "int"
tricky_text_hits = "int"
empty_text_hits = "int"
uuid_hits = "int"
not_in_hits = "int"
snippet = "text"
ts_out = "int"
tag_missing = "bool"

[effects]
read = ["notes"]

[query.by_ids]
sql = "SELECT id, body FROM notes WHERE id = ANY(:ids) ORDER BY id"
args = { ids = "list:int" }
returns = "many"

[query.by_bodies]
sql = "SELECT id, body FROM notes WHERE body = ANY(:bodies) ORDER BY id"
args = { bodies = "list:text" }
returns = "many"

[query.by_stamps]
sql = "SELECT id, body FROM notes WHERE stamp = ANY(:stamps) ORDER BY id"
args = { stamps = "list:uuid" }
returns = "many"

[query.not_in_ids]
sql = "SELECT id FROM notes WHERE owner_id = :owner_id AND id NOT IN (:skip) ORDER BY id"
args = { owner_id = "int", skip = "list:int" }
returns = "many"

[query.nullable_mixed_int]
sql = "SELECT id, left(body, :n) AS snippet, COALESCE(:ts, 0) AS ts_out, (:tag IS NULL) AS tag_missing FROM notes WHERE id = :id"
args = { n = "int", ts = "int?", tag = "text?", id = "int" }
returns = "one?"
cols = { snippet = "text", ts_out = "int", tag_missing = "bool" }

[[example]]
name = "typed arrays, tricky text elements, and 64-bit nullable casts"
seed = """
INSERT INTO notes (id, owner_id, body, stamp) VALUES
  (1, 7, 'hello world', '550e8400-e29b-41d4-a716-446655440000'),
  (2, 7, '', '550e8400-e29b-41d4-a716-446655440001'),
  (3, 7, 'NULL', NULL),
  (4, 7, 'a,b', NULL),
  (5, 7, 'say "hi" \\ bye', NULL),
  (6, 7, 'æøå', NULL);
"""
input = { ids = [1, 3, 6], stamps = ["550e8400-e29b-41d4-a716-446655440000", "550e8400-e29b-41d4-a716-446655440001"], skip = [2, 4, 5, 6], n = 5, ts = 1700000000000 }
ok = { id_hits = 3, tricky_text_hits = 5, empty_text_hits = 0, uuid_hits = 2, not_in_hits = 2, snippet = "hello", ts_out = 1700000000000, tag_missing = true }

[[example]]
name = "empty arrays and null optional parameter"
seed = """
INSERT INTO notes (id, owner_id, body, stamp) VALUES
  (1, 7, 'hello world', '550e8400-e29b-41d4-a716-446655440000');
"""
input = { ids = [], stamps = [], skip = [], n = 2, tag = "present" }
ok = { id_hits = 0, tricky_text_hits = 0, empty_text_hits = 0, uuid_hits = 0, not_in_hits = 1, snippet = "he", ts_out = 0, tag_missing = false }
"#,
        )
        .unwrap();
        std::fs::write(
            d.join("scripts/notes/add/body.rs"),
            r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let id_hits = cx.db.by_ids(&input.ids)?.len() as i64;
    let tricky: Vec<String> = vec![
        String::new(),
        "NULL".into(),
        "a,b".into(),
        "say \"hi\" \\ bye".into(),
        "æøå".into(),
    ];
    let tricky_text_hits = cx.db.by_bodies(&tricky)?.len() as i64;
    let empty_text_hits = cx.db.by_bodies(&[])?.len() as i64;
    let uuid_hits = cx.db.by_stamps(&input.stamps)?.len() as i64;
    let not_in_hits = cx.db.not_in_ids(7, &input.skip)?.len() as i64;
    let (snippet, ts_out, tag_missing) = match cx.db.nullable_mixed_int(input.n, input.ts, input.tag.as_deref(), 1)? {
        Some(r) => (r.snippet, r.ts_out, r.tag_missing),
        None => (String::new(), input.ts.unwrap_or(0), input.tag.is_none()),
    };
    Ok(Output {
        id_hits,
        tricky_text_hits,
        empty_text_hits,
        uuid_hits,
        not_in_hits,
        snippet,
        ts_out,
        tag_missing,
    })
}
"#,
        )
        .unwrap();
    });
    let (ok, out) = pg.kumi(&dir, &["test"]);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(ok && out.contains("3 tests passed"), "{out}");

    // Mismatched typed array (`list:text` compared to BIGINT column) is rejected by PostgreSQL.
    expect(pg, "e101-array-type-mismatch", "E101", &["operator does not exist: bigint = text"], |d| {
        add_query(d, "bad_any", "SELECT id FROM notes WHERE id = ANY(:ids)", "args = { ids = \"list:text\" }\nreturns = \"many\"");
    });
    // Conflicting array cast (`:x::text[]` followed by `:x::int`) must be caught as E102.
    expect(pg, "e102-conflict-array-cast", "E102", &["cast to both `text[]` and `int`"], |d| {
        add_query(
            d,
            "conflict_arr",
            "SELECT :x::text[] AS a, :x::int AS b",
            "args = { x = \"text\" }\nreturns = \"one\"\ncols = { a = \"text\", b = \"int\" }",
        );
    });
    // Wrong arg type for TIMESTAMP (without time zone) suggests `"datetime"`, not `"text"`.
    expect(pg, "e102-timestamp-suggests-datetime", "E102", &["timestamp without time zone", "declare ts = \"datetime\""], |d| {
        replace(d, SCHEMA, "  addr INET\n", "  addr INET,\n  local_at TIMESTAMP\n");
        add_query(d, "by_ts", "SELECT id FROM notes WHERE local_at = :ts", "args = { ts = \"int\" }\nreturns = \"many\"\nallow_scan = true");
    });
}

fn ctes_window_functions_jsonb_on_conflict_and_triggers(pg: &Pg) {
    let dir = app("cte-win-jsonb-trig", |d| {
        std::fs::write(
            d.join(SCHEMA),
            "CREATE TABLE notes (\n\
               id BIGINT GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY,\n\
               owner_id BIGINT NOT NULL,\n\
               body TEXT NOT NULL,\n\
               score NUMERIC(10, 2) NOT NULL DEFAULT 0.00,\n\
               meta JSONB NOT NULL DEFAULT '{}'::jsonb\n\
             );\n\
             CREATE INDEX notes_owner ON notes (owner_id, id);\n\
             CREATE INDEX notes_meta_gin ON notes USING gin (meta);\n\
             CREATE TABLE tags (\n\
               id BIGINT GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY,\n\
               note_id BIGINT NOT NULL REFERENCES notes (id),\n\
               name TEXT NOT NULL,\n\
               UNIQUE (note_id, name)\n\
             );\n\
             CREATE INDEX tags_note_id ON tags (note_id);\n\
             CREATE TABLE audit_log (\n\
               id BIGINT GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY,\n\
               note_id BIGINT NOT NULL,\n\
               event TEXT NOT NULL\n\
             );\n\
             CREATE FUNCTION log_note_insert() RETURNS trigger LANGUAGE plpgsql AS $$\n\
             BEGIN\n\
               INSERT INTO audit_log (note_id, event) VALUES (NEW.id, 'created');\n\
               RETURN NEW;\n\
             END $$;\n\
             CREATE TRIGGER trg_notes_audit AFTER INSERT ON notes FOR EACH ROW EXECUTE FUNCTION log_note_insert();\n\
             CREATE MATERIALIZED VIEW note_counts AS\n\
               SELECT owner_id, COUNT(*)::bigint AS total FROM notes GROUP BY owner_id WITH NO DATA;\n\
             CREATE UNIQUE INDEX note_counts_owner ON note_counts (owner_id);\n",
        )
        .unwrap();
        std::fs::write(
            d.join(SPEC),
            r#"kind = "action"
route = "POST /notes/complex"
actor = "public"

[input]
owner_id = "int"
body = { type = "text", max = 100 }
tag = { type = "text", max = 100 }
filter = "json"

[output]
note_id = "int"
upserted_id = "int"
cte_rows = "int"
lateral_sum = "int"
top_rank = "int"
jsonb_hits = "int"
matview_total = "int"

[effects]
write = ["notes", "tags", "note_counts"]

[query.insert_note]
sql = "INSERT INTO notes (owner_id, body, score, meta) VALUES (:owner_id, :body, 12.50, '{\"kind\":\"work\",\"priority\":1}'::jsonb) RETURNING id"
args = { owner_id = "int", body = "text" }
returns = "id"

[query.upsert_tag]
sql = "INSERT INTO tags (note_id, name) VALUES (:note_id, :name) ON CONFLICT (note_id, name) DO UPDATE SET name = EXCLUDED.name RETURNING id, note_id, name"
args = { note_id = "int", name = "text" }
returns = "one"

[query.cte_left_join]
sql = "WITH active_tags AS (SELECT note_id, name FROM tags) SELECT notes.id, notes.body, notes.score, active_tags.name FROM notes LEFT JOIN active_tags ON active_tags.note_id = notes.id WHERE notes.owner_id = :owner_id ORDER BY notes.id"
args = { owner_id = "int" }
returns = "many"
cols = { name = "text?" }

[query.lateral_left_join]
sql = "SELECT notes.id, notes.body, agg.tag_count FROM notes LEFT JOIN LATERAL (SELECT COUNT(*)::bigint AS tag_count FROM tags WHERE tags.note_id = notes.id) agg ON true WHERE notes.owner_id = :owner_id ORDER BY notes.id"
args = { owner_id = "int" }
returns = "many"
cols = { tag_count = "int?" }

[query.window_ranked]
sql = "WITH owner_notes AS (SELECT id, owner_id, body FROM notes WHERE owner_id = :owner_id) SELECT id, body, ROW_NUMBER() OVER (PARTITION BY owner_id ORDER BY id DESC) AS rn FROM owner_notes ORDER BY rn"
args = { owner_id = "int" }
returns = "many"
cols = { id = "int", body = "text", rn = "int" }

[query.by_meta]
sql = "SELECT id, meta ->> 'kind' AS kind FROM notes WHERE meta @> :filter::jsonb"
args = { filter = "json" }
returns = "many"
cols = { kind = "text?" }

[query.refresh_counts]
sql = "REFRESH MATERIALIZED VIEW CONCURRENTLY note_counts"
returns = "exec"

[query.get_count]
sql = "SELECT total FROM note_counts WHERE owner_id = :owner_id"
args = { owner_id = "int" }
returns = "scalar:int?"

[[example]]
name = "CTEs, window functions, JSONB GIN, ON CONFLICT RETURNING, triggers, and matview refresh"
seed = """
INSERT INTO notes (id, owner_id, body, score, meta) VALUES (1, 5, 'earlier', 3.25, '{"kind":"personal"}');
"""
input = { owner_id = 5, body = "latest", tag = "urgent", filter = '{"kind":"work"}' }
ok = { note_id = 2, upserted_id = 1, cte_rows = 2, lateral_sum = 1, top_rank = 1, jsonb_hits = 1, matview_total = 2 }
db = [{ sql = "SELECT COUNT(*) FROM audit_log WHERE note_id = 2 AND event = 'created'", is = 1 }]
"#,
        )
        .unwrap();
        std::fs::write(
            d.join("scripts/notes/add/body.rs"),
            r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let note_id = cx.db.insert_note(input.owner_id, &input.body)?;
    let first = cx.db.upsert_tag(note_id, &input.tag)?;
    let second = cx.db.upsert_tag(note_id, &input.tag)?;
    let upserted_id = if first.id == second.id { second.id } else { -1 };
    let cte = cx.db.cte_left_join(input.owner_id)?;
    let lateral = cx.db.lateral_left_join(input.owner_id)?;
    let lateral_sum: i64 = lateral.iter().map(|r| r.tag_count.unwrap_or(0)).sum();
    let ranked = cx.db.window_ranked(input.owner_id)?;
    let top_rank = ranked.first().map(|r| r.rn).unwrap_or(0);
    let jsonb_hits = cx.db.by_meta(&input.filter)?.len() as i64;
    cx.db.refresh_counts()?;
    let matview_total = cx.db.get_count(input.owner_id)?.unwrap_or(0);
    Ok(Output {
        note_id,
        upserted_id,
        cte_rows: cte.len() as i64,
        lateral_sum,
        top_rank,
        jsonb_hits,
        matview_total,
    })
}
"#,
        )
        .unwrap();
    });
    let (ok, shown) = pg.kumi(&dir, &["show", "notes/add"]);
    assert!(ok, "{shown}");
    // Left-side columns of CTE LEFT JOIN and LATERAL LEFT JOIN remain non-nullable.
    assert!(shown.contains("struct CteLeftJoinRow { id: i64, body: String, score: f64, name: Option<String> }"), "{shown}");
    assert!(shown.contains("struct LateralLeftJoinRow { id: i64, body: String, tag_count: Option<i64> }"), "{shown}");
    assert!(shown.contains("struct UpsertTagRow { id: i64, note_id: i64, name: String }"), "{shown}");

    let (ok, out) = pg.kumi(&dir, &["test"]);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(ok && out.contains("2 tests passed"), "{out}");
}

fn schema_fragments_and_collision_tolerant_migrations(pg: &Pg) {
    let dir = tmp("schema-fragments-mig");
    let script_dir = dir.join("scripts/notes/add");
    std::fs::create_dir_all(&script_dir).unwrap();
    std::fs::create_dir_all(dir.join("schema")).unwrap();
    std::fs::create_dir_all(dir.join("migrations")).unwrap();
    std::fs::write(dir.join("kumi.toml"), "name = \"fragapp\"\ndatabase = \"postgres\"\n").unwrap();
    std::fs::write(dir.join("seed.sql"), "").unwrap();

    // Base schema + two modular `schema/*.sql` fragments.
    std::fs::write(
        dir.join(SCHEMA),
        "CREATE TABLE notes (\n\
           id BIGINT GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY,\n\
           owner_id BIGINT NOT NULL,\n\
           body TEXT NOT NULL,\n\
           slug TEXT NOT NULL DEFAULT ''\n\
         );\n\
         CREATE INDEX notes_owner ON notes (owner_id, id);\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("schema/01_projects.sql"),
        "CREATE TABLE projects (\n\
           id BIGINT GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY,\n\
           owner_id BIGINT NOT NULL,\n\
           title TEXT NOT NULL,\n\
           archived BOOLEAN NOT NULL DEFAULT false\n\
         );\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("schema/02_indexes.sql"),
        "CREATE INDEX projects_active_owner ON projects (owner_id, id) WHERE archived = false;\n\
         CREATE INDEX notes_lower_slug ON notes (lower(slug));\n",
    )
    .unwrap();

    // Collision-tolerant migrations: two parallel branches both chose prefix `0002_`.
    std::fs::write(
        dir.join("migrations/0001_init.sql"),
        "CREATE TABLE notes (\n\
           id BIGINT GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY,\n\
           owner_id BIGINT NOT NULL,\n\
           body TEXT NOT NULL\n\
         );\n\
         CREATE INDEX notes_owner ON notes (owner_id, id);\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("migrations/0002_add_projects.sql"),
        "CREATE TABLE projects (\n\
           id BIGINT GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY,\n\
           owner_id BIGINT NOT NULL,\n\
           title TEXT NOT NULL,\n\
           archived BOOLEAN NOT NULL DEFAULT false\n\
         );\n\
         CREATE INDEX projects_active_owner ON projects (owner_id, id) WHERE archived = false;\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("migrations/0002_add_slug_index.sql"),
        "ALTER TABLE notes ADD COLUMN slug TEXT NOT NULL DEFAULT '';\n\
         CREATE INDEX notes_lower_slug ON notes (lower(slug));\n",
    )
    .unwrap();

    std::fs::write(
        script_dir.join("spec.toml"),
        r#"kind = "action"
route = "POST /notes"
actor = "public"

[input]
owner_id = "int"
title = { type = "text", max = 100 }
slug = { type = "text", max = 100 }

[output]
project_id = "int"
active_count = "int"
slug_hits = "int"

[effects]
write = ["notes", "projects"]

[query.add_project]
sql = "INSERT INTO projects (owner_id, title) VALUES (:owner_id, :title) RETURNING id"
args = { owner_id = "int", title = "text" }
returns = "id"

[query.add_note]
sql = "INSERT INTO notes (owner_id, body, slug) VALUES (:owner_id, :body, :slug) RETURNING id"
args = { owner_id = "int", body = "text", slug = "text" }
returns = "id"

[query.active_projects]
sql = "SELECT id, title FROM projects WHERE archived = false AND owner_id = :owner_id ORDER BY id DESC"
args = { owner_id = "int" }
returns = "many"

[query.by_slug]
sql = "SELECT id FROM notes WHERE lower(slug) = lower(:slug)"
args = { slug = "text" }
returns = "many"

[[example]]
name = "creates project and note across schema fragments"
input = { owner_id = 3, title = "Alpha", slug = "Launch-Day" }
ok = { project_id = 1, active_count = 1, slug_hits = 1 }
"#,
    )
    .unwrap();
    std::fs::write(
        script_dir.join("body.rs"),
        r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let project_id = cx.db.add_project(input.owner_id, &input.title)?;
    let _ = cx.db.add_note(input.owner_id, &input.title, &input.slug)?;
    let active_count = cx.db.active_projects(input.owner_id)?.len() as i64;
    let slug_hits = cx.db.by_slug(&input.slug.to_uppercase())?.len() as i64;
    Ok(Output { project_id, active_count, slug_hits })
}
"#,
    )
    .unwrap();

    let (ok, out) = pg.kumi(&dir, &["migrate", "status"]);
    assert!(ok && out.contains("3 migrations: together they give schema.sql"), "{out}");
    let (ok, out) = pg.kumi(&dir, &["test"]);
    assert!(ok && out.contains("2 tests passed"), "{out}");

    // Boot the compiled binary on a fresh role schema: all 3 migrations apply cleanly.
    let srv = start(pg, &dir, "fragments_mig", &[]);
    let (status, _, body) = request(&srv.addr, "POST", "/notes", &[JSON], r#"{"owner_id":3,"title":"Beta","slug":"Hello-PG"}"#);
    assert!(status == 200 && body.contains(r#""project_id":1"#) && body.contains(r#""slug_hits":1"#), "{status} {body}");
    let mut c = pg.connect(Some("fragments_mig"));
    assert_eq!(int(&mut c, "SELECT COUNT(*) FROM kumi_migrations"), 3);
    drop(srv);
    let _ = std::fs::remove_dir_all(&dir);
}

fn concurrent_transactions_pool_isolation_and_deadlock_retry(pg: &Pg) {
    let dir = tmp("concurrent-pool-tx");
    let transfer_dir = dir.join("scripts/bank/transfer");
    let total_dir = dir.join("scripts/bank/total");
    std::fs::create_dir_all(&transfer_dir).unwrap();
    std::fs::create_dir_all(&total_dir).unwrap();
    std::fs::write(dir.join("kumi.toml"), "name = \"bank\"\ndatabase = \"postgres\"\n").unwrap();
    std::fs::write(
        dir.join(SCHEMA),
        "CREATE TABLE accounts (\n\
           id BIGINT PRIMARY KEY,\n\
           balance BIGINT NOT NULL CHECK (balance >= 0)\n\
         );\n",
    )
    .unwrap();
    std::fs::write(dir.join("seed.sql"), "INSERT INTO accounts (id, balance) VALUES (1, 1000), (2, 1000);\n").unwrap();
    std::fs::write(
        transfer_dir.join("spec.toml"),
        r#"kind = "action"
route = "POST /transfer"
actor = "public"

[input]
from_id = { type = "int", min = 1, max = 10 }
to_id = { type = "int", min = 1, max = 10 }
amount = { type = "int", min = 1, max = 500 }

[output]
from_balance = "int"
to_balance = "int"

[errors]
insufficient = 409
not_found = 404

[effects]
write = ["accounts"]

[query.debit]
sql = "UPDATE accounts SET balance = balance - :amount WHERE id = :id AND balance >= :amount RETURNING balance"
args = { amount = "int", id = "int" }
returns = "scalar:int?"

[query.credit]
sql = "UPDATE accounts SET balance = balance + :amount WHERE id = :id RETURNING balance"
args = { amount = "int", id = "int" }
returns = "scalar:int?"

[[example]]
name = "moves funds atomically"
seed = "INSERT INTO accounts (id, balance) VALUES (1, 1000), (2, 1000)"
input = { from_id = 1, to_id = 2, amount = 25 }
ok = { from_balance = 975, to_balance = 1025 }

[[example]]
name = "rejects insufficient balance"
seed = "INSERT INTO accounts (id, balance) VALUES (1, 10), (2, 1000)"
input = { from_id = 1, to_id = 2, amount = 25 }
err = "insufficient"

[[example]]
name = "rejects missing recipient"
seed = "INSERT INTO accounts (id, balance) VALUES (1, 1000)"
input = { from_id = 1, to_id = 9, amount = 25 }
err = "not_found"
"#,
    )
    .unwrap();
    std::fs::write(
        transfer_dir.join("body.rs"),
        r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let Some(from_balance) = cx.db.debit(input.amount, input.from_id)? else {
        return Err(Error::Insufficient);
    };
    let Some(to_balance) = cx.db.credit(input.amount, input.to_id)? else {
        return Err(Error::NotFound);
    };
    Ok(Output { from_balance, to_balance })
}
"#,
    )
    .unwrap();
    std::fs::write(
        total_dir.join("spec.toml"),
        r#"kind = "page"
route = "GET /total"
actor = "public"
title = "Total"

[input]

[output]
a = "int"
b = "int"
total = "int"

[effects]
read = ["accounts"]

[query.one]
sql = "SELECT balance FROM accounts WHERE id = :id"
args = { id = "int" }
returns = "scalar:int?"

[[example]]
name = "reads consistent snapshot"
seed = "INSERT INTO accounts (id, balance) VALUES (1, 1000), (2, 1000)"
input = {}
ok = { a = 1000, b = 1000, total = 2000 }
"#,
    )
    .unwrap();
    std::fs::write(total_dir.join("view.html"), "<p>{{ total }}</p>\n").unwrap();
    std::fs::write(
        total_dir.join("body.rs"),
        r#"pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> {
    let a = cx.db.one(1)?.unwrap_or(0);
    let b = cx.db.one(2)?.unwrap_or(0);
    Ok(Output { a, b, total: a + b })
}
"#,
    )
    .unwrap();

    let (ok, out) = pg.kumi(&dir, &["test"]);
    assert!(ok && out.contains("tests passed") && !out.contains("0 tests passed"), "{out}");

    let srv = start(pg, &dir, "concurrent_bank", &[]);
    // Two barrier-synchronized waves of 8 opposing transfers (16 total) + 6 concurrent readers.
    // 8 concurrent writers on the same 2 rows guarantees real PostgreSQL 40001/40P01 collisions
    // while staying well inside the default `KUMI_RETRIES = 12` retry budget.
    for wave in 0..2usize {
        let writers = 8usize;
        let readers = 6usize;
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(writers + readers));
        let mut handles = Vec::new();
        for i in 0..writers {
            let addr = srv.addr.clone();
            let b = barrier.clone();
            handles.push(std::thread::spawn(move || {
                b.wait();
                let payload = if i % 2 == 0 { r#"{"from_id":1,"to_id":2,"amount":10}"# } else { r#"{"from_id":2,"to_id":1,"amount":5}"# };
                let (status, _, body) = request(&addr, "POST", "/transfer", &[JSON], payload);
                assert_eq!(status, 200, "wave {wave} transfer {i} failed: {body}");
            }));
        }
        for r in 0..readers {
            let addr = srv.addr.clone();
            let b = barrier.clone();
            handles.push(std::thread::spawn(move || {
                b.wait();
                for iter in 0..5 {
                    let (status, _, body) = request(&addr, "GET", "/total", &[("accept", "application/json")], "");
                    assert!(status == 200 && body.contains(r#""total":2000"#), "wave {wave} reader {r} iter {iter} saw torn total: {status} {body}");
                }
            }));
        }
        for h in handles {
            h.join().unwrap();
        }
    }

    let mut c = pg.connect(Some("concurrent_bank"));
    // Across 2 waves: 8 transfers of 10 from 1->2 (-80) and 8 transfers of 5 from 2->1 (+40) => (960, 1040).
    assert_eq!(int(&mut c, "SELECT balance FROM accounts WHERE id = 1"), 960);
    assert_eq!(int(&mut c, "SELECT balance FROM accounts WHERE id = 2"), 1040);
    assert_eq!(int(&mut c, "SELECT SUM(balance)::bigint FROM accounts"), 2000);
    drop(srv);
    let _ = std::fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------- the tests

#[test]
fn postgres() {
    let pg = Pg { dir: tmp("server") };
    // The first command that needs the server creates it.
    let started = Instant::now();
    let (ok, out) = pg.kumi(Path::new("."), &["pg", "url"]);
    if !ok && out.contains("no PostgreSQL installation was found") {
        println!("skipped: PostgreSQL is not installed, so `database = \"postgres\"` was not tested ({})", out.lines().next().unwrap_or_default());
        return;
    }
    assert!(ok && out.contains("creating a private PostgreSQL server"), "{out}");
    println!("server created and started in {} ms", started.elapsed().as_millis());
    // Whoever else is on this machine cannot get in: the server asks for a password.
    let open = Config::parse(&format!("postgres://kumi@127.0.0.1:{}/postgres", pg.port())).unwrap();
    assert!(PgConn::connect(&open).is_err_and(|e| e.0.contains("password")), "the server let a connection in without a password");

    let cases: &[(&str, fn(&Pg))] = &[
        ("the_base_app_passes_and_caches", the_base_app_passes_and_caches),
        ("column_types_and_nullability_come_from_the_catalog", column_types_and_nullability_come_from_the_catalog),
        ("sql_mistakes_are_reported", sql_mistakes_are_reported),
        ("scans_are_found_whatever_the_row_count", scans_are_found_whatever_the_row_count),
        ("tables_read_and_written_are_derived_for_every_statement_kind", tables_read_and_written_are_derived_for_every_statement_kind),
        ("the_example_is_up_to_date_and_passes", the_example_is_up_to_date_and_passes),
        ("the_example_serves_the_same_pages", the_example_serves_the_same_pages),
        ("a_live_page_is_pushed_only_when_its_rows_change", a_live_page_is_pushed_only_when_its_rows_change),
        ("calls_that_collide_run_again_and_succeed", calls_that_collide_run_again_and_succeed),
        ("serve_keeps_its_database_in_a_schema_of_the_server", serve_keeps_its_database_in_a_schema_of_the_server),
        ("migrations_are_compared_with_the_schema", migrations_are_compared_with_the_schema),
        ("partial_expression_and_limit_subplan_indexes", partial_expression_and_limit_subplan_indexes),
        ("typed_arrays_and_nullable_parameter_casts", typed_arrays_and_nullable_parameter_casts),
        ("ctes_window_functions_jsonb_on_conflict_and_triggers", ctes_window_functions_jsonb_on_conflict_and_triggers),
        ("schema_fragments_and_collision_tolerant_migrations", schema_fragments_and_collision_tolerant_migrations),
        ("concurrent_transactions_pool_isolation_and_deadlock_retry", concurrent_transactions_pool_isolation_and_deadlock_retry),
        ("a_server_named_by_kumi_pg_is_used_as_it_is", a_server_named_by_kumi_pg_is_used_as_it_is),
        ("clean_removes_the_server", clean_removes_the_server),
    ];
    let only = std::env::var("KUMI_PG_CASE").ok();
    for (name, case) in cases {
        if only.as_deref().is_some_and(|o| !name.contains(o)) {
            continue;
        }
        let t = Instant::now();
        case(&pg);
        println!("ok {name} ({} ms)", t.elapsed().as_millis());
    }
}

#[test]
fn without_postgresql_the_check_says_what_to_install() {
    let nowhere = tmp("nowhere");
    let dir = app("uninstalled", |_| {});
    let out = Command::new(env!("CARGO_BIN_EXE_kumi"))
        .args(["check", "--dir"])
        .arg(&dir)
        .env("KUMI_PG_DIR", &nowhere)
        .env("KUMI_PG_BIN", nowhere.join("bin"))
        .env_remove("KUMI_PG")
        .output()
        .expect("run kumi");
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&nowhere);
    assert!(!out.status.success(), "{text}");
    assert!(text.contains("error[E108] kumi.toml: this app uses PostgreSQL, and no PostgreSQL installation was found"), "{text}");
    assert!(
        text.contains("fix: install PostgreSQL 16 or newer") && text.contains("sudo apt install postgresql") && text.contains("KUMI_PG=postgres://"),
        "{text}"
    );
}
