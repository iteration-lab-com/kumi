//! What a server's start does to its database, through built binaries: two processes starting
//! at the same moment, a database that has tables but no history, `KUMI_MIGRATE=off`,
//! a first start that fails, a database made by an earlier version of the runtime, and
//! sequences after a migration that brought rows with ids.
//!
//!   cargo test -p kumi --test start -- --nocapture
//!
//! The PostgreSQL cases run against kumi's own server in a temporary folder and are skipped,
//! saying so, when PostgreSQL is not installed.
use crate::pgkit;
use kumi_rt::db::{Conn, Val};
use kumi_rt::sqlite::Sqlite;
use pgkit::*;
use std::path::{Path, PathBuf};

const SCHEMA_1: &str =
    "CREATE TABLE notes (id INTEGER PRIMARY KEY, owner_id INTEGER NOT NULL, body TEXT NOT NULL);\nCREATE INDEX notes_owner ON notes (owner_id);\n";
const ADD_PINNED: &str = "ALTER TABLE notes ADD COLUMN pinned INTEGER NOT NULL DEFAULT 0;\n";

/// A one-page SQLite app. `migrations` says how many of its two migrations the folder holds.
fn sqlite_app(name: &str, migrations: usize) -> PathBuf {
    let dir = tmp(name);
    write(&dir, "kumi.toml", "name = \"start\"\n");
    let schema =
        if migrations == 2 { SCHEMA_1.replace("body TEXT NOT NULL)", "body TEXT NOT NULL, pinned INTEGER NOT NULL DEFAULT 0)") } else { SCHEMA_1.to_string() };
    write(&dir, "schema.sql", &schema);
    script(
        &dir,
        "notes/count",
        "kind = \"page\"\nroute = \"GET /count\"\nactor = \"public\"\n\n[input]\n\n[output]\nn = \"int\"\n\n[effects]\nread = [\"notes\"]\n\n[query.n]\nsql = \"SELECT COUNT(*) FROM notes\"\nreturns = \"scalar:int\"\nallow_scan = true\n\n[[example]]\nname = \"counts\"\ninput = {}\nok = { n = 0 }\n",
        "pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> {\n    Ok(Output { n: cx.db.n()? })\n}\n",
    );
    write(&dir, "scripts/notes/count/view.html", "<p>{{ n }}</p>\n");
    if migrations >= 1 {
        // The first migration is the first schema, marked as the baseline of databases created from it.
        write(&dir, "migrations/0001_init.sql", &format!("-- kumi:baseline {}\n{SCHEMA_1}", kumi_rt::sha::hex(&kumi_rt::sha::sha256(SCHEMA_1.as_bytes()))));
    }
    if migrations == 2 {
        write(&dir, "migrations/0002_pinned.sql", ADD_PINNED);
    }
    dir
}

fn tables(db: &Path) -> Vec<String> {
    let mut c = Sqlite::open(db.to_str().unwrap()).unwrap();
    c.query("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name", &[])
        .unwrap()
        .into_iter()
        .map(|r| if let Val::Text(t) = &r[0] { t.clone() } else { String::new() })
        .collect()
}

fn rows(db: &Path, sql: &str) -> Vec<Vec<Val>> {
    Sqlite::open(db.to_str().unwrap()).unwrap().query(sql, &[]).unwrap()
}

fn texts(db: &Path, sql: &str) -> Vec<String> {
    rows(db, sql).iter().map(|r| r.iter().map(|v| if let Val::Text(t) = v { t.clone() } else { format!("{v:?}") }).collect::<Vec<_>>().join(" ")).collect()
}

/// Start the binary on the SQLite file `db`. `Ok` is the running server, `Err` what it printed before it gave up.
fn start(binary: &Path, db: &Path, env: &[(&str, &str)]) -> Result<Server, String> {
    Server::start(binary, db.to_str().unwrap(), &format!("start-{}", db.file_name().unwrap().to_string_lossy()), env)
}

#[test]
fn earlier_parallel_migration_is_applied_exactly_once() {
    let dir = sqlite_app("parallel-history", 2);
    let db = dir.join("parallel.db");
    drop(start(&build_plain(&dir), &db, &[]).unwrap());
    let sql = "CREATE TABLE audit(id INTEGER PRIMARY KEY);";
    write(&dir, "schema/audit.sql", sql);
    write(&dir, "migrations/0002_audit.sql", sql);
    let binary = build_plain(&dir);
    for _ in 0..2 {
        drop(start(&binary, &db, &[]).unwrap());
        assert!(tables(&db).contains(&"audit".to_string()));
        assert_eq!(texts(&db, "SELECT name FROM kumi_migrations ORDER BY name"), ["0001_init.sql", "0002_audit.sql", "0002_pinned.sql"]);
    }
}

#[test]
fn a_database_with_tables_but_no_history_is_adopted_only_when_told_what_it_has() {
    let dir = sqlite_app("adopt", 2);
    let binary = build_plain(&dir);
    // Someone loaded the first schema by hand (or restored a backup without the runtime's tables).
    let db = dir.join("byhand.db");
    Sqlite::open(db.to_str().unwrap()).unwrap().batch(&format!("{SCHEMA_1}INSERT INTO notes (owner_id, body) VALUES (1, 'kept');")).unwrap();

    // Not guessed at, and nothing is left behind by the refusal.
    let e = start(&binary, &db, &[]).unwrap_err();
    assert!(e.contains("already has tables (notes)") && e.contains("Nothing was changed"), "{e}");
    assert!(
        e.contains("KUMI_BASELINE=<the last migration it already has>")
            && e.contains("0001_init.sql, 0002_pinned.sql")
            && e.contains("KUMI_BASELINE=schema.sql"),
        "{e}"
    );
    assert_eq!(tables(&db), ["notes"], "a refused start must not leave the runtime's tables behind");
    // A name that is no migration is refused too.
    let e = start(&binary, &db, &[("KUMI_BASELINE", "0009_nope.sql")]).unwrap_err();
    assert!(e.contains("names no migration of this build") && e.contains("0001_init.sql, 0002_pinned.sql"), "{e}");
    // Recording what it has is a change, which KUMI_MIGRATE=off does not allow.
    let e = start(&binary, &db, &[("KUMI_BASELINE", "0001_init.sql"), ("KUMI_MIGRATE", "off")]).unwrap_err();
    assert!(e.contains("KUMI_MIGRATE=off") && e.contains("nothing was changed"), "{e}");
    assert_eq!(tables(&db), ["notes"]);

    // Told that it has the first migration, the server records that and applies the rest.
    let s = start(&binary, &db, &[("KUMI_BASELINE", "0001_init.sql")]).unwrap();
    let log = s.log();
    assert!(log.contains("is taken to have everything up to and including 0001_init.sql") && log.contains("applied migration 0002_pinned.sql"), "{log}");
    assert_eq!(texts(&db, "SELECT name, how FROM kumi_migrations ORDER BY name"), ["0001_init.sql baseline", "0002_pinned.sql run"]);
    assert_eq!(rows(&db, "SELECT body, pinned FROM notes"), vec![vec![Val::Text("kept".into()), Val::Int(0)]]);
    assert_eq!(request(&s.addr, "GET", "/count", &[("accept", "application/json")], "").2, r#"{"n":1}"#);
    drop(s);
    // From then on it is an ordinary database, and the variable is ignored with a word.
    let s = start(&binary, &db, &[("KUMI_BASELINE", "0001_init.sql")]).unwrap();
    assert!(s.log().contains("KUMI_BASELINE is ignored"), "{}", s.log());
    drop(s);

    // A database that already matches schema.sql: say so, and nothing is run.
    let full = dir.join("full.db");
    Sqlite::open(full.to_str().unwrap()).unwrap().batch(&std::fs::read_to_string(dir.join("schema.sql")).unwrap()).unwrap();
    let s = start(&binary, &full, &[("KUMI_BASELINE", "schema.sql")]).unwrap();
    assert!(!s.log().contains("applied migration"), "{}", s.log());
    assert_eq!(texts(&full, "SELECT name, how FROM kumi_migrations ORDER BY name"), ["0001_init.sql baseline", "0002_pinned.sql baseline"]);
    drop(s);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn migrate_off_writes_nothing_to_a_database_that_exists() {
    // A database created by a build that had no migrations yet.
    let v0 = sqlite_app("off-v0", 0);
    let db = v0.join("app.db");
    drop(start(&build_plain(&v0), &db, &[]).unwrap());
    assert!(!tables(&db).contains(&"kumi_migrations".to_string()) || rows(&db, "SELECT 1 FROM kumi_migrations").is_empty());
    let before = std::fs::read(&db).unwrap();
    // The next build has the first migration, whose baseline is that schema: the server would
    // record it as already there. With KUMI_MIGRATE=off it says so and records nothing.
    let v1 = sqlite_app("off-v1", 1);
    let binary = build_plain(&v1);
    let e = start(&binary, &db, &[("KUMI_MIGRATE", "off")]).unwrap_err();
    assert!(e.contains("0001_init.sql would be recorded as already there") && e.contains("Nothing was changed, because KUMI_MIGRATE=off"), "{e}");
    assert!(
        rows(&db, "SELECT COUNT(*) FROM sqlite_master WHERE name = 'kumi_migrations'") == vec![vec![Val::Int(0)]]
            || rows(&db, "SELECT 1 FROM kumi_migrations").is_empty()
    );
    assert_eq!(std::fs::read(&db).unwrap(), before, "the database file is byte for byte what it was");
    // Without it the record is made, once; afterwards `off` has nothing to object to.
    let s = start(&binary, &db, &[]).unwrap();
    assert!(s.log().contains("already has 0001_init.sql; recorded without running"), "{}", s.log());
    drop(s);
    drop(start(&binary, &db, &[("KUMI_MIGRATE", "off")]).unwrap());
    // A pending migration under `off`: listed, not applied (the message tests elsewhere rely on).
    let v2 = sqlite_app("off-v2", 2);
    let e = start(&build_plain(&v2), &db, &[("KUMI_MIGRATE", "off")]).unwrap_err();
    assert!(e.contains("has 1 pending migration: 0002_pinned.sql. Nothing was applied, because KUMI_MIGRATE=off"), "{e}");
    assert_eq!(texts(&db, "SELECT name FROM kumi_migrations"), ["0001_init.sql"]);
    for d in [v0, v1, v2] {
        let _ = std::fs::remove_dir_all(d);
    }
}

#[test]
fn a_first_start_that_fails_leaves_an_empty_database() {
    let dir = sqlite_app("first", 1);
    let binary = build_plain(&dir);
    let db = dir.join("new.db");
    write(&dir, "bad-seed.sql", "INSERT INTO notes (owner_id, body) VALUES (1, 'ok');\nINSERT INTO nowhere VALUES (1);\n");
    let e = start(&binary, &db, &[("KUMI_SEED", dir.join("bad-seed.sql").to_str().unwrap())]).unwrap_err();
    assert!(e.contains("bad-seed.sql") && e.contains("nowhere"), "{e}");
    assert_eq!(tables(&db), Vec::<String>::new(), "neither the app's tables nor the runtime's remain");
    // The same file then starts as a new database, and a baseline for it is refused by name only in words.
    let s = start(&binary, &db, &[("KUMI_BASELINE", "0001_typo.sql")]).unwrap();
    assert!(s.log().contains("KUMI_BASELINE=0001_typo.sql is ignored") && s.log().contains("was empty"), "{}", s.log());
    assert_eq!(texts(&db, "SELECT name, how FROM kumi_migrations"), ["0001_init.sql created"]);
    drop(s);
    // Mail that could not be delivered as configured is found at start, not at the first message.
    let e = start(&binary, &db, &[("KUMI_MAIL", "sendmail")]).unwrap_err();
    assert!(e.contains("KUMI_MAIL=sendmail is not a way to deliver mail"), "{e}");
    let e = start(&binary, &db, &[("KUMI_MAIL", "resend")]).unwrap_err();
    assert!(e.contains("KUMI_MAIL=resend needs RESEND_API_KEY and KUMI_MAIL_FROM set"), "{e}");
    let e = start(&binary, &db, &[("KUMI_MAIL", "webhook")]).unwrap_err();
    assert!(e.contains("KUMI_MAIL=webhook needs KUMI_MAIL_WEBHOOK_URL and KUMI_MAIL_FROM set"), "{e}");
    let e = start(&binary, &db, &[("KUMI_MAIL", "webhook"), ("KUMI_MAIL_WEBHOOK_URL", "http://mail.example.com/send"), ("KUMI_MAIL_FROM", "a@example.com")])
        .unwrap_err();
    assert!(e.contains("must use https:// for non-loopback hosts"), "{e}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_database_made_by_the_first_release_gets_the_new_system_columns() {
    let dir = sqlite_app("upgrade", 0);
    // Include a mail-capable action so the built binary enables the background worker that delivers waiting outbox rows.
    script(
        &dir,
        "notes/ping",
        "kind = \"action\"\nroute = \"POST /ping\"\nactor = \"public\"\n\n[input]\n\n[output]\nok = \"bool\"\n\n[effects]\nmail = true\n\n[[example]]\nname = \"pings\"\ninput = {}\nok = { ok = true }\n",
        "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> {\n    Ok(Output { ok: true })\n}\n",
    );
    let binary = build_plain(&dir);
    let db = dir.join("old.db");
    // The runtime's tables as the first release created them, and a job that was waiting.
    Sqlite::open(db.to_str().unwrap())
        .unwrap()
        .batch(&format!(
            "CREATE TABLE kumi_meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             CREATE TABLE kumi_outbox (id INTEGER PRIMARY KEY, to_addr TEXT NOT NULL, subject TEXT NOT NULL, body TEXT NOT NULL, created_ms BIGINT NOT NULL, sent_ms BIGINT, attempts INTEGER NOT NULL DEFAULT 0, error TEXT);
             CREATE TABLE kumi_jobs (id INTEGER PRIMARY KEY, script TEXT NOT NULL, payload TEXT NOT NULL, run_at_ms BIGINT NOT NULL, attempts INTEGER NOT NULL DEFAULT 0, done_ms BIGINT, error TEXT);
             CREATE TABLE kumi_schedules (script TEXT PRIMARY KEY, spec TEXT NOT NULL, next_ms BIGINT NOT NULL, last_ms BIGINT, last_job BIGINT);
             CREATE TABLE kumi_calls (id INTEGER PRIMARY KEY, at_ms BIGINT NOT NULL, kind TEXT NOT NULL, script TEXT NOT NULL, actor_id BIGINT, status INTEGER NOT NULL, error TEXT, micros BIGINT NOT NULL, seed BIGINT, input TEXT);
             CREATE TABLE kumi_migrations (name TEXT PRIMARY KEY, checksum TEXT NOT NULL, applied_ms BIGINT NOT NULL, how TEXT NOT NULL);
             {SCHEMA_1}
             INSERT INTO kumi_meta (key, value) VALUES ('schema', '{}');
             INSERT INTO kumi_outbox (to_addr, subject, body, created_ms) VALUES ('old@example.com', 'waiting', 'since the old version', 1);",
            kumi_rt::sha::hex(&kumi_rt::sha::sha256(SCHEMA_1.as_bytes()))
        ))
        .unwrap();
    // Adding columns is a change: `off` names them and makes none.
    let e = start(&binary, &db, &[("KUMI_MIGRATE", "off")]).unwrap_err();
    assert!(
        e.contains("this version of the runtime adds to its own tables")
            && e.contains("column kumi_jobs.claimed_ms")
            && e.contains("column kumi_outbox.retry_ms"),
        "{e}"
    );
    assert!(rows(&db, "SELECT 1 FROM pragma_table_info('kumi_jobs') WHERE name = 'claimed_ms'").is_empty());
    // An ordinary start adds them, and the worker delivers what was waiting.
    let s = start(&binary, &db, &[]).unwrap();
    eventually("the old message is sent", 10, || s.stdout().contains("old@example.com"), || s.log());
    assert_eq!(rows(&db, "SELECT COUNT(*) FROM pragma_table_info('kumi_jobs') WHERE name IN ('claimed_ms', 'claimed_by')"), vec![vec![Val::Int(2)]]);
    assert_eq!(rows(&db, "SELECT COUNT(*) FROM kumi_outbox WHERE sent_ms IS NOT NULL AND claimed_by IS NULL"), vec![vec![Val::Int(1)]]);
    assert!(!s.log().contains("\"level\":\"error\""), "{}", s.log());
    drop(s);
    let _ = std::fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------- PostgreSQL

const PG_SCHEMA_1: &str = "CREATE TABLE notes (id BIGINT GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY, owner_id BIGINT NOT NULL, body TEXT NOT NULL);\nCREATE INDEX notes_owner ON notes (owner_id);\n";
const PG_KINDS: &str = "CREATE TABLE kinds (id BIGINT GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY, name TEXT NOT NULL);\n";

fn pg_app(name: &str, with_kinds: bool) -> PathBuf {
    let dir = tmp(name);
    write(&dir, "kumi.toml", "name = \"startpg\"\ndatabase = \"postgres\"\n");
    write(&dir, "schema.sql", &format!("{PG_SCHEMA_1}{}", if with_kinds { PG_KINDS } else { "" }));
    script(
        &dir,
        "notes/count",
        "kind = \"page\"\nroute = \"GET /count\"\nactor = \"public\"\n\n[input]\n\n[output]\nn = \"int\"\n\n[effects]\nread = [\"notes\"]\n\n[query.n]\nsql = \"SELECT COUNT(*) FROM notes\"\nreturns = \"scalar:int\"\nallow_scan = true\n\n[[example]]\nname = \"counts\"\ninput = {}\nok = { n = 0 }\n",
        "pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> {\n    Ok(Output { n: cx.db.n()? })\n}\n",
    );
    write(&dir, "scripts/notes/count/view.html", "<p>{{ n }}</p>\n");
    write(&dir, "migrations/0001_init.sql", PG_SCHEMA_1);
    if with_kinds {
        // Slow enough that two processes starting together overlap in it, and it brings rows with ids.
        write(&dir, "migrations/0002_kinds.sql", &format!("SELECT pg_sleep(2);\n{PG_KINDS}INSERT INTO kinds (id, name) VALUES (1, 'plain'), (2, 'urgent');\n"));
    }
    dir
}

/// Two processes of a new release start at the same moment against a database that lacks its
/// migration. One applies it; the other waits and then starts as if nothing had been pending.
fn two_processes_starting_together_apply_a_migration_once(pg: &Pg) {
    pg.schema("start_two");
    let v1 = pg_app("pg-v1", false);
    drop(Server::start(&build(pg, &v1), &pg.db("start_two"), "two-v1", &[]).unwrap());
    let v2 = pg_app("pg-v2", true);
    let binary = build(pg, &v2);
    let mut a = Server::spawn(&binary, &pg.db("start_two"), "two-a", &[]);
    let mut b = Server::spawn(&binary, &pg.db("start_two"), "two-b", &[]);
    let (ra, rb) = (a.wait_listening(), b.wait_listening());
    let logs = format!("--- A\n{}--- B\n{}", a.log(), b.log());
    assert!(ra.is_ok() && rb.is_ok(), "both must end up serving: {ra:?} {rb:?}\n{logs}");
    assert_eq!(logs.matches("applied migration 0002_kinds.sql").count(), 1, "{logs}");
    assert!(logs.contains("another process is setting") && !logs.contains("SQLSTATE") && !logs.contains("failed"), "{logs}");
    let mut c = pg.connect(Some("start_two"));
    assert_eq!(int(&mut c, "SELECT COUNT(*) FROM kumi_migrations WHERE name = '0002_kinds.sql'"), 1);
    assert_eq!(int(&mut c, "SELECT COUNT(*) FROM kinds"), 2);
    // The migration gave its rows ids 1 and 2: the next row the app inserts gets 3, not a collision.
    assert_eq!(c.insert("INSERT INTO kinds (name) VALUES ('later') RETURNING id", &[]).unwrap(), 3);
    for d in [v1, v2] {
        let _ = std::fs::remove_dir_all(d);
    }
}

fn a_postgres_database_with_tables_but_no_history(pg: &Pg) {
    pg.schema("start_adopt");
    let dir = pg_app("pg-adopt", true);
    let binary = build(pg, &dir);
    let mut c = pg.connect(Some("start_adopt"));
    c.batch(&std::fs::read_to_string(dir.join("schema.sql")).unwrap()).unwrap();
    let e = Server::start(&binary, &pg.db("start_adopt"), "adopt", &[]).unwrap_err();
    assert!(e.contains("already has tables (kinds, notes)") && e.contains("KUMI_BASELINE=schema.sql") && !e.contains("already exists"), "{e}");
    assert_eq!(
        int(&mut c, "SELECT COUNT(*) FROM pg_tables WHERE schemaname = 'start_adopt' AND tablename LIKE 'kumi%'"),
        0,
        "the refusal leaves nothing behind"
    );
    let s = Server::start(&binary, &pg.db("start_adopt"), "adopt", &[("KUMI_BASELINE", "schema.sql")]).unwrap();
    assert_eq!(int(&mut c, "SELECT COUNT(*) FROM kumi_migrations WHERE how = 'baseline'"), 2);
    assert_eq!(request(&s.addr, "GET", "/count", &[("accept", "application/json")], "").2, r#"{"n":0}"#);
    drop(s);
    // A first start that fails (a seed that does not load) leaves the schema empty.
    pg.schema("start_failed");
    write(&dir, "bad-seed.sql", "INSERT INTO nowhere VALUES (1);\n");
    let e = Server::start(&binary, &pg.db("start_failed"), "failed", &[("KUMI_SEED", dir.join("bad-seed.sql").to_str().unwrap())]).unwrap_err();
    assert!(e.contains("bad-seed.sql"), "{e}");
    assert_eq!(int(&mut c, "SELECT COUNT(*) FROM pg_tables WHERE schemaname = 'start_failed'"), 0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn postgres() {
    let Some(pg) = Pg::start("start") else { return };
    two_processes_starting_together_apply_a_migration_once(&pg);
    a_postgres_database_with_tables_but_no_history(&pg);
}

/// On SQLite: a job stuck in a statement is given up on at `KUMI_JOB_TIMEOUT`, its statement
/// is stopped (so its transaction no longer holds the database's write lock), and the worker
/// goes on.
#[test]
fn a_job_that_runs_too_long_is_given_up_on() {
    let dir = tmp("slowjob");
    write(&dir, "kumi.toml", "name = \"slowjob\"\n");
    write(&dir, "schema.sql", "CREATE TABLE runs (id INTEGER PRIMARY KEY, n INTEGER NOT NULL);\n");
    script(
        &dir,
        "work/queue",
        "kind = \"action\"\nroute = \"POST /queue\"\nactor = \"public\"\n\n[input]\nn = { type = \"int\", min = 1, max = 1000 }\ncount_to = { type = \"int\", min = 0, max = 9000000000 }\n\n[output]\nn = \"int\"\n\n[effects]\njobs = [\"work/run\"]\n\n[[example]]\nname = \"queues\"\ninput = { n = 1, count_to = 0 }\nok = { n = 1 }\njobs = 1\n",
        "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    cx.jobs.work_run(0, input.n, input.count_to);\n    Ok(Output { n: input.n })\n}\n",
    );
    script(
        &dir,
        "work/run",
        "kind = \"job\"\n\n[input]\nn = { type = \"int\", min = 1, max = 1000 }\ncount_to = { type = \"int\", min = 0, max = 9000000000 }\n\n[output]\ncounted = \"int\"\n\n[effects]\nwrite = [\"runs\"]\n\n[query.record]\nsql = \"INSERT INTO runs (n) VALUES (:n)\"\nargs = { n = \"int\" }\nreturns = \"id\"\n\n[query.count]\nsql = \"WITH RECURSIVE c(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM c WHERE i < :to) SELECT COUNT(*) FROM c\"\nargs = { to = \"int\" }\nreturns = \"scalar:int\"\n\n[[example]]\nname = \"records the run\"\ninput = { n = 3, count_to = 10 }\nok = { counted = 10 }\n",
        "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    cx.db.record(input.n)?;\n    Ok(Output { counted: cx.db.count(input.count_to)? })\n}\n",
    );
    let binary = build_plain(&dir);
    let db = dir.join("slow.db");
    let s = start(&binary, &db, &[("KUMI_JOB_TIMEOUT", "1")]).unwrap();
    let queue = |n: i64, to: i64| assert_eq!(request(&s.addr, "POST", "/queue", &[JSON], &format!(r#"{{"n":{n},"count_to":{to}}}"#)).0, 200);
    // Counting to nine billion takes minutes; the job is given one second.
    queue(1, 9_000_000_000);
    queue(2, 5);
    let count = |sql: &str| match rows(&db, sql).first().and_then(|r| r.first()) {
        Some(Val::Int(n)) => *n,
        other => panic!("{sql}: {other:?}"),
    };
    eventually("the job behind the stuck one ran", 20, || count("SELECT COUNT(*) FROM runs WHERE n = 2") == 1, || s.log());
    eventually("the stuck job was counted as failed", 20, || count("SELECT attempts FROM kumi_jobs WHERE payload LIKE '%\"n\":1,%'") >= 1, || s.log());
    assert_eq!(count("SELECT COUNT(*) FROM runs WHERE n = 1"), 0, "the row the stuck run wrote is not committed");
    let error = texts(&db, "SELECT error FROM kumi_jobs WHERE payload LIKE '%\"n\":1,%'").join("");
    assert!(error.contains("still running after 1 s (KUMI_JOB_TIMEOUT)"), "{error}");
    // Requests can write all along: the stuck run's transaction is gone.
    queue(3, 5);
    eventually("a job queued meanwhile ran", 20, || count("SELECT COUNT(*) FROM runs WHERE n = 3") == 1, || s.log());
    assert!(s.log().contains("timeout: still running after 1 s (KUMI_JOB_TIMEOUT)") && !s.log().contains("database is locked"), "{}", s.log());
    drop(s);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn startup_and_migration_logs_are_structured_json() {
    let dir = sqlite_app("json-boot", 2);
    let binary = build_plain(&dir);
    let db = dir.join("boot.db");
    Sqlite::open(db.to_str().unwrap()).unwrap().batch(SCHEMA_1).unwrap();
    let s = start(&binary, &db, &[("KUMI_BASELINE", "0001_init.sql"), ("KUMI_MAX_CONNECTIONS", "10000000")]).unwrap();
    eventually("startup JSON log lines written", 5, || s.log().contains("the open-file limit allows"), || s.log());
    let log = s.log();
    drop(s);
    let _ = std::fs::remove_dir_all(&dir);

    let mut saw_migration = false;
    let mut saw_recording = false;
    let mut saw_fd_warn = false;
    for line in log.lines().filter(|l| !l.trim().is_empty()) {
        let obj = kumi_rt::json::parse(line).unwrap_or_else(|e| panic!("expected JSON log line on stderr, got {line:?}: {e}"));
        let level = obj.text("level").unwrap_or("");
        let source = obj.text("source").unwrap_or("");
        let msg = obj.text("msg").unwrap_or("");
        assert_ne!(level, "error", "clean startup must never log level=error: {line}");
        if msg.contains("applied migration 0002_pinned.sql") {
            assert_eq!((level, source), ("info", "database"), "{line}");
            saw_migration = true;
        }
        if msg.contains("recording: off (KUMI_RECORD=errors") {
            assert_eq!((level, source), ("info", "server"), "{line}");
            saw_recording = true;
        }
        if msg.contains("the open-file limit allows") {
            assert_eq!((level, source), ("warn", "server"), "{line}");
            saw_fd_warn = true;
        }
    }
    assert!(saw_migration, "missing structured migration line:\n{log}");
    assert!(saw_recording, "missing structured recording line:\n{log}");
    assert!(saw_fd_warn, "missing structured fd-limit warning line:\n{log}");
}
