//! The Postgres driver against a real server.
//!
//! One test function starts two throwaway clusters (one with trust authentication through
//! `scripts/dev-postgres.sh`, one that asks for passwords), runs every case below against
//! them, and removes them again, also when a case fails. It skips, saying so, when PostgreSQL
//! is not installed.
//!
//!   cargo test -p kumi-rt --test postgres -- --nocapture
//!   KUMI_PG_CASE=listen cargo test -p kumi-rt --test postgres     # cases whose name contains "listen"
//!   cargo test --release -p kumi-rt --test postgres -- --ignored --nocapture speed
//!
//! The case `served_over_http` runs the real HTTP server on Postgres: the test binary starts
//! itself a second time as the server (`serve_child`).
// Tables of cases pair a name with a function; a type alias for each would hide what a row is.
#![allow(clippy::type_complexity)]
#[path = "../../kumi/tests/tmpkit/mod.rs"]
mod tmpkit;
use kumi_rt::db::{Backend, Conn, DbError, Dialect, Val};
use kumi_rt::postgres::{self, Config, PgConn, retryable, sqlstate};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

// ---------------------------------------------------------------- clusters

fn script() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/dev-postgres.sh")
}

/// A port that was free a moment ago. PostgreSQL has to be told its port, so the system
/// picks one and lets it go again; whoever starts a server there tries another when someone
/// else took it first (`START_TRIES`).
fn free_port() -> u16 {
    TcpListener::bind(("127.0.0.1", 0)).and_then(|l| l.local_addr()).map(|a| a.port()).expect("a free port")
}

/// How often a cluster's start is tried, each time on another port.
const START_TRIES: usize = 5;

/// A cluster started by `scripts/dev-postgres.sh` (trust authentication).
struct Trust {
    port: u16,
    dir: PathBuf,
    url: String,
}

impl Trust {
    /// `None` when PostgreSQL is not installed.
    fn start(tag: &str) -> Option<Trust> {
        let dir = tmpkit::own(std::env::temp_dir().join(format!("kumi-pg-test-{}-{tag}", std::process::id())));
        let (mut port, mut tries) = (free_port(), 1);
        let out = loop {
            let out =
                Command::new("bash").arg(script()).arg("start").arg(port.to_string()).env("KUMI_PG_DIR", &dir).output().expect("run scripts/dev-postgres.sh");
            let err = String::from_utf8_lossy(&out.stderr);
            if !out.status.success() && err.contains("no PostgreSQL found") {
                println!("skipped: PostgreSQL is not installed, so the Postgres driver was not tested against a server ({})", err.trim());
                return None;
            }
            // Somebody else may have taken the port first: another one.
            if out.status.success() || tries == START_TRIES {
                assert!(out.status.success(), "scripts/dev-postgres.sh start failed: {err}");
                break out;
            }
            (port, tries) = (free_port(), tries + 1);
        };
        let url = String::from_utf8_lossy(&out.stdout).lines().last().unwrap_or_default().trim().to_string();
        assert!(url.starts_with("postgres://"), "scripts/dev-postgres.sh printed no URL: {url}");
        Some(Trust { port, dir, url })
    }
}

impl Drop for Trust {
    fn drop(&mut self) {
        let _ = Command::new("bash").arg(script()).arg("rm").arg(self.port.to_string()).env("KUMI_PG_DIR", &self.dir).output();
    }
}

const ADMIN_PASSWORD: &str = "s3cret pass/word@:%";

/// A cluster that asks for passwords: SCRAM by default, MD5 and cleartext for two users,
/// and one user who is only let in over TLS.
struct Passwords {
    port: u16,
    dir: PathBuf,
    bin: PathBuf,
}

impl Passwords {
    fn start(bin: &Path) -> Passwords {
        let mut port = free_port();
        let dir = tmpkit::own(std::env::temp_dir().join(format!("kumi-pg-test-{}-pw", std::process::id())));
        let _ = std::fs::remove_dir_all(&dir);
        let pwfile = tmpkit::own(std::env::temp_dir().join(format!("kumi-pg-test-{}-pwfile", std::process::id())));
        std::fs::write(&pwfile, ADMIN_PASSWORD).unwrap();
        let out = Command::new(bin.join("initdb"))
            .arg("-D")
            .arg(&dir)
            .args(["-U", "kumi", "--auth=scram-sha-256", "--encoding=UTF8", "--locale=C", "--no-sync"])
            .arg(format!("--pwfile={}", pwfile.display()))
            .output()
            .expect("run initdb");
        let _ = std::fs::remove_file(&pwfile);
        assert!(out.status.success(), "initdb failed: {}", String::from_utf8_lossy(&out.stderr));
        std::fs::write(
            dir.join("pg_hba.conf"),
            "hostnossl all tlsonly 127.0.0.1/32 reject\nhost all md5user 127.0.0.1/32 md5\nhost all plainuser 127.0.0.1/32 password\nhost all all 127.0.0.1/32 scram-sha-256\n",
        )
        .unwrap();
        for tries in 1.. {
            let out = Command::new(bin.join("pg_ctl"))
                .arg("-D")
                .arg(&dir)
                .arg("-w")
                .arg("-l")
                .arg(dir.join("server.log"))
                .arg("-o")
                .arg(format!("-p {port} -c listen_addresses=127.0.0.1 -c unix_socket_directories='' -c fsync=off"))
                .arg("start")
                .output()
                .expect("run pg_ctl");
            if out.status.success() {
                break;
            }
            // Somebody else may have taken the port first: another one.
            assert!(tries < START_TRIES, "pg_ctl start failed: {}", String::from_utf8_lossy(&out.stderr));
            port = free_port();
        }
        Passwords { port, dir, bin: bin.to_path_buf() }
    }

    fn config(&self, user: &str, password: Option<&str>) -> Config {
        let mut c = Config::parse(&format!("postgres://{user}@127.0.0.1:{}/postgres", self.port)).unwrap();
        c.password = password.map(str::to_string);
        c
    }
}

impl Drop for Passwords {
    fn drop(&mut self) {
        let _ = Command::new(self.bin.join("pg_ctl")).arg("-D").arg(&self.dir).args(["-m", "immediate", "stop"]).output();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

// ---------------------------------------------------------------- helpers

struct Ctx {
    /// The trust cluster.
    url: String,
    passwords: Passwords,
}

fn connect(url: &str) -> PgConn {
    PgConn::connect(&Config::parse(url).unwrap()).unwrap_or_else(|e| panic!("connect: {e}"))
}

/// A private schema for one case, dropped at the end of it.
struct Space {
    admin: String,
    name: String,
    /// The cluster's URL with `search_path` set to the schema.
    url: String,
}

fn space(ctx: &Ctx) -> Space {
    use std::sync::atomic::{AtomicU32, Ordering};
    static N: AtomicU32 = AtomicU32::new(0);
    let name = format!("case_{}_{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed));
    connect(&ctx.url).batch(&format!("CREATE SCHEMA {name}")).unwrap();
    Space { admin: ctx.url.clone(), url: format!("{}?options=-c%20search_path%3D{name}", ctx.url), name }
}

impl Drop for Space {
    fn drop(&mut self) {
        let _ = connect(&self.admin).batch(&format!("DROP SCHEMA IF EXISTS {} CASCADE", self.name));
    }
}

fn t(s: &str) -> Val {
    Val::Text(s.to_string())
}

fn one(c: &mut dyn Conn, sql: &str) -> Val {
    c.query(sql, &[]).unwrap_or_else(|e| panic!("{sql}: {e}")).into_iter().next().and_then(|r| r.into_iter().next()).unwrap_or(Val::Null)
}

fn state(r: &Result<impl Sized, DbError>) -> String {
    match r {
        Ok(_) => "ok".to_string(),
        Err(e) => sqlstate(e).map(str::to_string).unwrap_or_else(|| format!("no SQLSTATE: {e}")),
    }
}

// ---------------------------------------------------------------- cases

fn type_mapping(ctx: &Ctx) {
    let sp = space(ctx);
    let mut c = connect(&sp.url);
    let rows = c
        .query(
            "SELECT 1::int2, 2::int4, 3::int8, 7::oid, true, false, 'x'::text, 'y'::varchar(5), 'z'::char(3), 'n'::name, \
             1.50::numeric(10,2), 2.5::float8, 1.25::float4, '2026-01-02 03:04:05+02'::timestamptz, '2026-01-02 03:04:05'::timestamp, \
             '2026-01-02'::date, '03:04:05'::time, '1 day 02:00:00'::interval, 'a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11'::uuid, \
             '{\"a\": [1, null]}'::jsonb, '{\"a\":1}'::json, '\\x0102ff'::bytea, ARRAY[1,2], ARRAY['a','b c'], '127.0.0.1'::inet, \
             NULL::int, NULL::text, NULL::bool, NULL::numeric",
            &[],
        )
        .unwrap();
    assert_eq!(
        rows,
        vec![vec![
            Val::Int(1),
            Val::Int(2),
            Val::Int(3),
            Val::Int(7),
            Val::Int(1),
            Val::Int(0),
            t("x"),
            t("y"),
            t("z  "),
            t("n"),
            t("1.50"),
            Val::Float(2.5),
            Val::Float(1.25),
            t("2026-01-02 01:04:05+00"),
            t("2026-01-02 03:04:05"),
            t("2026-01-02"),
            t("03:04:05"),
            t("1 day 02:00:00"),
            t("a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11"),
            t("{\"a\": [1, null]}"),
            t("{\"a\":1}"),
            t("\\x0102ff"),
            t("{1,2}"),
            t("{a,\"b c\"}"),
            t("127.0.0.1"),
            Val::Null,
            Val::Null,
            Val::Null,
            Val::Null,
        ]]
    );
    // The ends of the integer range, both ways.
    let rows = c.query("SELECT ?1::int8, ?2::int8, ?3::int2", &[Val::Int(i64::MIN), Val::Int(i64::MAX), Val::Int(-32768)]).unwrap();
    assert_eq!(rows, vec![vec![Val::Int(i64::MIN), Val::Int(i64::MAX), Val::Int(-32768)]]);

    // numeric: a table column is text whatever it holds; a computed one is an integer when it is whole.
    c.batch("CREATE TABLE sums (n NUMERIC, price NUMERIC(10,2), big BIGINT, small INTEGER, ok BOOLEAN); INSERT INTO sums VALUES (5, 5, 5, 5, true), (6, 6.5, 6, 6, false)").unwrap();
    assert_eq!(c.query("SELECT n, price FROM sums ORDER BY big", &[]).unwrap(), vec![vec![t("5"), t("5.00")], vec![t("6"), t("6.50")]]);
    let rows = c.query("SELECT SUM(big), COALESCE(SUM(big), 0), SUM(small), COUNT(*), SUM(n), SUM(price), AVG(big), SUM(big) * 1.5, bool_or(ok), EXISTS (SELECT 1 FROM sums) FROM sums", &[]).unwrap();
    assert_eq!(
        rows,
        vec![vec![
            Val::Int(11),
            Val::Int(11),
            Val::Int(11),
            Val::Int(2),
            Val::Int(11),
            t("11.50"),
            t("5.5000000000000000"),
            t("16.5"),
            Val::Int(1),
            Val::Int(1)
        ]]
    );
    assert_eq!(one(&mut c, "SELECT SUM(big) FROM sums WHERE false"), Val::Null);
    // Too large for 64 bits: text, not a wrong number.
    assert_eq!(one(&mut c, "SELECT SUM(big) * 1000000000000000000000 FROM sums"), t("11000000000000000000000"));
    assert_eq!(one(&mut c, "SELECT 'NaN'::numeric + 0"), t("NaN"));
}

fn nulls_and_parameters(ctx: &Ctx) {
    let sp = space(ctx);
    let mut c = connect(&sp.url);
    c.batch("CREATE TABLE p (id BIGINT PRIMARY KEY, name TEXT, qty INTEGER, done BOOLEAN, at TIMESTAMPTZ, tags JSONB)").unwrap();
    let odd = "it's \"quoted\" \\ back\nline two é ø 日本 🙂 ?1 $1 -- not a comment";
    let ins = "INSERT INTO p (id, name, qty, done, at, tags) VALUES (?1, ?2, ?3, ?4, ?5, ?6)";
    assert_eq!(c.exec(ins, &[Val::Int(1), t(odd), Val::Int(-3), Val::Int(1), t("2026-05-06 07:08:09+00"), t("{\"k\": true}")]).unwrap(), 1);
    assert_eq!(c.exec(ins, &[Val::Int(2), Val::Null, Val::Null, Val::Null, Val::Null, Val::Null]).unwrap(), 1);
    // Any non-zero integer is true for a bool parameter, as it is when read back.
    assert_eq!(c.exec(ins, &[Val::Int(3), t(""), Val::Int(0), Val::Int(5), Val::Null, Val::Null]).unwrap(), 1);
    // From<bool> and From<Option<_>> are what generated code uses.
    assert_eq!(c.exec(ins, &[4i64.into(), "four".into(), Some(4i64).into(), false.into(), None::<String>.into(), None::<String>.into()]).unwrap(), 1);
    let rows = c.query("SELECT id, name, qty, done, at, tags FROM p ORDER BY id", &[]).unwrap();
    assert_eq!(rows[0], vec![Val::Int(1), t(odd), Val::Int(-3), Val::Int(1), t("2026-05-06 07:08:09+00"), t("{\"k\": true}")]);
    assert_eq!(rows[1], vec![Val::Int(2), Val::Null, Val::Null, Val::Null, Val::Null, Val::Null]);
    assert_eq!(rows[2], vec![Val::Int(3), t(""), Val::Int(0), Val::Int(1), Val::Null, Val::Null]);
    assert_eq!(rows[3], vec![Val::Int(4), t("four"), Val::Int(4), Val::Int(0), Val::Null, Val::Null]);
    assert_eq!(c.query("SELECT id FROM p WHERE name IS NULL", &[]).unwrap(), vec![vec![Val::Int(2)]]);
    assert_eq!(c.query("SELECT id FROM p WHERE done = ?1 ORDER BY id", &[true.into()]).unwrap(), vec![vec![Val::Int(1)], vec![Val::Int(3)]]);
    assert_eq!(c.query("SELECT id FROM p WHERE name = ?1", &[t(odd)]).unwrap(), vec![vec![Val::Int(1)]]);
    // One parameter used twice, parameters out of order, a NULL parameter.
    assert_eq!(
        c.query("SELECT ?2::text, ?1::int + ?1::int, ?3::text", &[Val::Int(21), t("b"), Val::Null]).unwrap(),
        vec![vec![t("b"), Val::Int(42), Val::Null]]
    );
    assert_eq!(
        c.query("SELECT id FROM p WHERE id > ?1 ORDER BY id LIMIT ?2", &[Val::Int(1), Val::Int(2)]).unwrap(),
        vec![vec![Val::Int(2)], vec![Val::Int(3)]]
    );
    assert_eq!(c.exec("UPDATE p SET qty = qty + ?1 WHERE qty IS NOT NULL", &[Val::Int(10)]).unwrap(), 3);
    assert_eq!(c.exec("DELETE FROM p WHERE id = ?1", &[Val::Int(99)]).unwrap(), 0);
    assert_eq!(c.query("UPDATE p SET qty = 0 WHERE id = 1 RETURNING id, qty", &[]).unwrap(), vec![vec![Val::Int(1), Val::Int(0)]]);
    assert_eq!(c.query("DELETE FROM p WHERE id = 99", &[]).unwrap(), Vec::<Vec<Val>>::new());

    // The wrong number of values is caught before anything is sent.
    let e = c.query("SELECT ?1::int, ?2::int", &[Val::Int(1)]).unwrap_err();
    assert!(e.0.contains("2 parameters and 1 values"), "{e}");
    // A value the column cannot take is the server's error, and the connection goes on.
    let r = c.exec(ins, &[t("not a number"), Val::Null, Val::Null, Val::Null, Val::Null, Val::Null]);
    assert_eq!(state(&r), "22P02");
    assert_eq!(one(&mut c, "SELECT COUNT(*) FROM p"), Val::Int(4));

    // Big things: a megabyte of text, a thousand parameters, a result larger than the read buffer.
    let big = "é".repeat(600_000);
    assert_eq!(c.query("SELECT ?1::text, length(?1::text)", std::slice::from_ref(&t(&big))).unwrap(), vec![vec![t(&big), Val::Int(600_000)]]);
    let many: Vec<Val> = (0..1000).map(Val::Int).collect();
    let sql = format!("SELECT {}", (1..=1000).map(|i| format!("?{i}::int8")).collect::<Vec<_>>().join(" + "));
    assert_eq!(c.query(&sql, &many).unwrap(), vec![vec![Val::Int(499_500)]]);
    let rows = c.query("SELECT g, repeat('x', 100) FROM generate_series(1, 20000) g", &[]).unwrap();
    assert_eq!((rows.len(), rows[19_999][0].clone()), (20_000, Val::Int(20_000)));
}

fn parameter_rewrite(ctx: &Ctx) {
    let sp = space(ctx);
    let mut c = connect(&sp.url);
    let sql = "SELECT '?1' || ?1, 'it''s ?2', \"?3\", $q$ ?4 $q$, E'\\' ?5' /* ?6 /* ?7 */ ?8 */ -- ?9\n FROM (SELECT 1 AS \"?3\") s WHERE ?2 = 1";
    assert_eq!(c.query(sql, &[t("a"), Val::Int(1)]).unwrap(), vec![vec![t("?1a"), t("it's ?2"), Val::Int(1), t(" ?4 "), t("' ?5")]]);
    // The jsonb operators that contain a question mark still work.
    assert_eq!(
        c.query("SELECT '{\"a\": 1}'::jsonb ? 'a', '{\"a\": 1}'::jsonb ?| ARRAY[?1], '{\"a\": 1}'::jsonb ?& ARRAY['a', 'b']", &[t("a")]).unwrap(),
        vec![vec![Val::Int(1), Val::Int(1), Val::Int(0)]]
    );
    // Statements already written the PostgreSQL way pass through.
    assert_eq!(c.query("SELECT $1::int + ?2::int", &[Val::Int(1), Val::Int(2)]).unwrap(), vec![vec![Val::Int(3)]]);
}

fn transactions(ctx: &Ctx) {
    let sp = space(ctx);
    let mut c = connect(&sp.url);
    c.batch("CREATE TABLE tx (id BIGINT PRIMARY KEY, v TEXT)").unwrap();
    let count = |c: &mut PgConn| one(c, "SELECT COUNT(*) FROM tx");

    c.begin(true).unwrap();
    assert_eq!(one(&mut c, "SHOW transaction_isolation"), t("serializable"));
    c.exec("INSERT INTO tx VALUES (1, 'a')", &[]).unwrap();
    assert_eq!(count(&mut c), Val::Int(1));
    c.rollback().unwrap();
    assert_eq!(count(&mut c), Val::Int(0));

    c.begin(true).unwrap();
    c.exec("INSERT INTO tx VALUES (1, 'a')", &[]).unwrap();
    c.commit().unwrap();
    assert_eq!(count(&mut c), Val::Int(1));
    assert_eq!(one(&mut c, "SHOW transaction_isolation"), t("read committed"));

    c.begin(false).unwrap();
    assert_eq!(one(&mut c, "SHOW transaction_isolation"), t("repeatable read"));
    // A read transaction sees one moment: a row another connection commits meanwhile stays invisible.
    assert_eq!(count(&mut c), Val::Int(1));
    connect(&sp.url).exec("INSERT INTO tx VALUES (2, 'b')", &[]).unwrap();
    assert_eq!(count(&mut c), Val::Int(1));
    c.commit().unwrap();
    assert_eq!(count(&mut c), Val::Int(2));

    // A transaction in which nothing ran never reaches the server.
    c.begin(true).unwrap();
    c.commit().unwrap();
    c.begin(true).unwrap();
    c.rollback().unwrap();

    // Misuse is reported, the way SQLite reports it.
    c.begin(true).unwrap();
    assert!(c.begin(true).unwrap_err().0.contains("already open"));
    c.exec("INSERT INTO tx VALUES (3, 'c')", &[]).unwrap();
    assert!(c.begin(false).unwrap_err().0.contains("already open"));
    c.rollback().unwrap();
    assert!(c.commit().unwrap_err().0.contains("no transaction"));
    c.rollback().unwrap();

    // The first statement of a transaction fails (it travels with the BEGIN): roll back, go on.
    c.begin(true).unwrap();
    assert_eq!(state(&c.exec("INSERT INTO tx VALUES (1, 'dup')", &[])), "23505");
    assert_eq!(state(&c.query("SELECT 1", &[])), "25P02");
    c.rollback().unwrap();
    assert_eq!(count(&mut c), Val::Int(2));

    // A later statement fails and the caller commits anyway: that is an error, and nothing is kept.
    c.begin(true).unwrap();
    c.exec("INSERT INTO tx VALUES (4, 'd')", &[]).unwrap();
    assert_eq!(state(&c.exec("INSERT INTO tx VALUES (1, 'dup')", &[])), "23505");
    assert!(c.commit().unwrap_err().0.contains("rolled back, not committed"));
    assert_eq!(count(&mut c), Val::Int(2));
    c.rollback().unwrap();

    // batch inside a transaction belongs to it, also as the first thing in it.
    c.begin(true).unwrap();
    c.batch("INSERT INTO tx VALUES (5, 'e'); INSERT INTO tx VALUES (6, 'f')").unwrap();
    assert_eq!(count(&mut c), Val::Int(4));
    c.rollback().unwrap();
    assert_eq!(count(&mut c), Val::Int(2));

    // A statement prepared for the first time inside a transaction, and DDL in a transaction.
    c.begin(true).unwrap();
    c.batch("CREATE TABLE tx2 (a INT)").unwrap();
    c.exec("INSERT INTO tx2 VALUES (?1)", &[Val::Int(1)]).unwrap();
    c.rollback().unwrap();
    assert_eq!(state(&c.query("SELECT a FROM tx2", &[])), "42P01");
}

fn insert_returns_the_id(ctx: &Ctx) {
    let sp = space(ctx);
    let mut c = connect(&sp.url);
    c.batch("CREATE TABLE ins (id BIGINT GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY, name TEXT UNIQUE)").unwrap();
    assert_eq!(c.insert("INSERT INTO ins (name) VALUES (?1) RETURNING id", &[t("a")]).unwrap(), 1);
    assert_eq!(c.insert("INSERT INTO ins (name) VALUES (?1) RETURNING id", &[t("b")]).unwrap(), 2);
    assert_eq!(c.insert("INSERT INTO ins (id, name) VALUES (?1, ?2) RETURNING id, name", &[Val::Int(40), t("c")]).unwrap(), 40);

    // Without RETURNING there is no id: a clear error, and the row is not stored.
    let e = c.insert("INSERT INTO ins (name) VALUES (?1)", &[t("lost")]).unwrap_err();
    assert!(e.0.contains("RETURNING id"), "{e}");
    assert_eq!(one(&mut c, "SELECT COUNT(*) FROM ins WHERE name = 'lost'"), Val::Int(0));
    // The same inside a transaction: the transaction is still usable.
    c.begin(true).unwrap();
    assert!(c.insert("INSERT INTO ins (name) VALUES (?1)", &[t("lost")]).is_err());
    assert_eq!(c.insert("INSERT INTO ins (name) VALUES (?1) RETURNING id", &[t("d")]).unwrap(), 3);
    c.commit().unwrap();

    let e = c.insert("INSERT INTO ins (name) VALUES (?1) ON CONFLICT DO NOTHING RETURNING id", &[t("a")]).unwrap_err();
    assert!(e.0.contains("stored no row"), "{e}");
    let e = c.insert("INSERT INTO ins (name) VALUES (?1) RETURNING name", &[t("e")]).unwrap_err();
    assert!(e.0.contains("must be the integer id"), "{e}");
    // exec and query take the same statements.
    assert_eq!(c.exec("INSERT INTO ins (name) VALUES (?1)", &[t("f")]).unwrap(), 1);
    assert_eq!(c.exec("INSERT INTO ins (name) VALUES (?1), (?2) RETURNING id", &[t("g"), t("h")]).unwrap(), 2);
}

fn statement_cache(ctx: &Ctx) {
    let sp = space(ctx);
    let mut c = connect(&sp.url);
    c.batch("CREATE TABLE sc (id INT PRIMARY KEY, v TEXT); INSERT INTO sc VALUES (1, 'one')").unwrap();
    for i in 0..50 {
        assert_eq!(c.query("SELECT v FROM sc WHERE id = ?1", &[Val::Int(1)]).unwrap(), vec![vec![t("one")]], "run {i}");
    }
    assert_eq!(c.cached_statements(), 1);
    // The server agrees: one statement for fifty runs (plus the one that asks).
    assert_eq!(one(&mut c, "SELECT COUNT(*) FROM pg_prepared_statements"), Val::Int(2));
    let rows = c.query("SELECT statement FROM pg_prepared_statements ORDER BY prepare_time", &[]).unwrap();
    assert_eq!(rows[0], vec![t("SELECT v FROM sc WHERE id = $1")]);

    // More distinct statements than the cache holds evict the oldest entries.
    for i in 0..600 {
        assert_eq!(c.query(&format!("SELECT {i} + ?1::int"), &[Val::Int(1)]).unwrap(), vec![vec![Val::Int(i + 1)]]);
    }
    assert!(c.cached_statements() <= 256, "{}", c.cached_statements());
    match one(&mut c, "SELECT COUNT(*) FROM pg_prepared_statements") {
        Val::Int(n) => assert!(n <= 257, "{n} statements on the server"),
        other => panic!("{other:?}"),
    }
    // The same inside a transaction.
    c.begin(true).unwrap();
    for i in 0..300 {
        c.query(&format!("SELECT {i} - ?1::int"), &[Val::Int(1)]).unwrap();
    }
    c.commit().unwrap();

    // A table changes under a cached statement: outside a transaction the statement is prepared again.
    assert_eq!(c.query("SELECT * FROM sc", &[]).unwrap(), vec![vec![Val::Int(1), t("one")]]);
    connect(&sp.url).batch("ALTER TABLE sc ADD COLUMN extra BOOLEAN DEFAULT true").unwrap();
    assert_eq!(c.query("SELECT * FROM sc", &[]).unwrap(), vec![vec![Val::Int(1), t("one"), Val::Int(1)]]);
    // Inside a transaction the error is returned (the transaction is lost) and the next try works.
    connect(&sp.url).batch("ALTER TABLE sc DROP COLUMN extra").unwrap();
    c.begin(false).unwrap();
    c.query("SELECT 1", &[]).unwrap();
    assert_eq!(state(&c.query("SELECT * FROM sc", &[])), "0A000");
    c.rollback().unwrap();
    assert_eq!(c.query("SELECT * FROM sc", &[]).unwrap(), vec![vec![Val::Int(1), t("one")]]);
    // The server forgets every statement (a pooler or DISCARD ALL does this).
    c.batch("DEALLOCATE ALL").unwrap();
    assert_eq!(c.query("SELECT v FROM sc WHERE id = ?1", &[Val::Int(1)]).unwrap(), vec![vec![t("one")]]);
    assert_eq!(c.query("SELECT * FROM sc", &[]).unwrap(), vec![vec![Val::Int(1), t("one")]]);
}

fn errors_carry_the_sqlstate(ctx: &Ctx) {
    let sp = space(ctx);
    let mut c = connect(&sp.url);
    c.batch("CREATE TABLE er (id INT PRIMARY KEY, parent INT REFERENCES er (id), n INT CHECK (n > 0))").unwrap();
    c.exec("INSERT INTO er VALUES (1, NULL, 1)", &[]).unwrap();

    let e = c.exec("INSERT INTO er VALUES (?1, NULL, 1)", &[Val::Int(1)]).unwrap_err();
    assert_eq!(sqlstate(&e), Some("23505"));
    assert!(e.0.starts_with("SQLSTATE 23505: duplicate key value violates unique constraint \"er_pkey\""), "{e}");
    assert!(e.0.contains("\n  detail: Key (id)=(1) already exists."), "{e}");
    assert!(!retryable(&e));

    assert_eq!(state(&c.exec("INSERT INTO er VALUES (2, 77, 1)", &[])), "23503");
    assert_eq!(state(&c.exec("INSERT INTO er VALUES (2, NULL, 0)", &[])), "23514");
    assert_eq!(state(&c.exec("INSERT INTO er VALUES (NULL, NULL, 1)", &[])), "23502");
    assert_eq!(state(&c.query("SELECT * FROM nowhere", &[])), "42P01");
    assert_eq!(state(&c.query("SELECT 1 / ?1::int", &[Val::Int(0)])), "22012");

    // A syntax error says where: the position counts characters of the statement as written.
    let e = c.query("SELECT id FROM er WHERE id = ?1 AND AND n = 1", &[Val::Int(1)]).unwrap_err();
    assert_eq!(sqlstate(&e), Some("42601"));
    assert!(e.0.contains("syntax error at or near \"AND\" (at character 37 of the statement)"), "{e}");
    let e = c.query("SELECT nope FROM er", &[]).unwrap_err();
    assert!(e.0.starts_with("SQLSTATE 42703: column \"nope\" does not exist (at character 8 of the statement)"), "{e}");
    // batch reports the first error and runs nothing after it.
    let e = c.batch("INSERT INTO er VALUES (5, NULL, 1); INSERT INTO er VALUES (5, NULL, 1); INSERT INTO er VALUES (6, NULL, 1)").unwrap_err();
    assert_eq!(sqlstate(&e), Some("23505"));
    assert_eq!(one(&mut c, "SELECT COUNT(*) FROM er"), Val::Int(1));
    // Several statements cannot go through exec.
    assert_eq!(state(&c.exec("SELECT 1; SELECT 2", &[])), "42601");
    // A raised error keeps its hint.
    let e = c.batch("DO $$ BEGIN RAISE EXCEPTION 'custom failure' USING HINT = 'try again later', ERRCODE = 'P0042'; END $$").unwrap_err();
    assert_eq!(e.0, "SQLSTATE P0042: custom failure\n  hint: try again later");

    // COPY from the client is refused without hanging; COPY to the client is read and dropped.
    assert_eq!(state(&c.batch("COPY er FROM STDIN")), "57014");
    c.batch("COPY er TO STDOUT").unwrap();
    assert_eq!(one(&mut c, "SELECT COUNT(*) FROM er"), Val::Int(1));
    assert!(!c.broken());
}

fn serialization_failure_and_deadlock(ctx: &Ctx) {
    let sp = space(ctx);
    let mut a = connect(&sp.url);
    let mut b = connect(&sp.url);
    a.batch("CREATE TABLE acct (id INT PRIMARY KEY, n BIGINT NOT NULL); INSERT INTO acct VALUES (1, 100), (2, 100)").unwrap();

    // Both read the same row and then write it: the second writer is told to start over.
    a.begin(true).unwrap();
    b.begin(true).unwrap();
    assert_eq!(a.query("SELECT n FROM acct WHERE id = 1", &[]).unwrap(), vec![vec![Val::Int(100)]]);
    assert_eq!(b.query("SELECT n FROM acct WHERE id = 1", &[]).unwrap(), vec![vec![Val::Int(100)]]);
    a.exec("UPDATE acct SET n = ?1 WHERE id = 1", &[Val::Int(90)]).unwrap();
    a.commit().unwrap();
    let e = b.exec("UPDATE acct SET n = ?1 WHERE id = 1", &[Val::Int(80)]).unwrap_err();
    assert!(e.0.starts_with("SQLSTATE 40001: "), "{e}");
    assert!(retryable(&e));
    b.rollback().unwrap();
    // Run again from the start: now it sees the committed value.
    b.begin(true).unwrap();
    assert_eq!(b.query("SELECT n FROM acct WHERE id = 1", &[]).unwrap(), vec![vec![Val::Int(90)]]);
    b.exec("UPDATE acct SET n = ?1 WHERE id = 1", &[Val::Int(80)]).unwrap();
    b.commit().unwrap();

    // Write skew: each reads the total and withdraws from a different row. Neither blocks the
    // other and plain snapshot isolation would let both through; serializable stops the second,
    // here or at its commit.
    a.begin(true).unwrap();
    b.begin(true).unwrap();
    assert_eq!(one(&mut a, "SELECT SUM(n) FROM acct"), Val::Int(180));
    assert_eq!(one(&mut b, "SELECT SUM(n) FROM acct"), Val::Int(180));
    a.exec("UPDATE acct SET n = n - 150 WHERE id = 1", &[]).unwrap();
    let second = b.exec("UPDATE acct SET n = n - 150 WHERE id = 2", &[]);
    a.commit().unwrap();
    let e = second.and_then(|_| b.commit()).unwrap_err();
    assert!(retryable(&e), "{e}");
    assert_eq!(sqlstate(&e), Some("40001"));
    b.rollback().unwrap();
    assert_eq!(one(&mut a, "SELECT SUM(n) FROM acct"), Val::Int(30));

    // A deadlock: each holds one row and wants the other's. The server picks a victim.
    // (Write transactions: a read transaction is read-only and may not update at all.)
    a.begin(true).unwrap();
    b.begin(true).unwrap();
    a.exec("UPDATE acct SET n = n + 1 WHERE id = 1", &[]).unwrap();
    b.exec("UPDATE acct SET n = n + 1 WHERE id = 2", &[]).unwrap();
    let ta = std::thread::spawn(move || {
        let r = a.exec("UPDATE acct SET n = n + 1 WHERE id = 2", &[]);
        let r = r.and_then(|_| a.commit());
        let _ = a.rollback();
        r
    });
    let tb = std::thread::spawn(move || {
        let r = b.exec("UPDATE acct SET n = n + 1 WHERE id = 1", &[]);
        let r = r.and_then(|_| b.commit());
        let _ = b.rollback();
        r
    });
    let results = [ta.join().unwrap(), tb.join().unwrap()];
    let failed: Vec<&DbError> = results.iter().filter_map(|r| r.as_ref().err()).collect();
    assert!(!failed.is_empty(), "nobody was stopped: {results:?}");
    for e in &failed {
        assert!(retryable(e), "{e}");
    }
    assert!(failed.iter().any(|e| sqlstate(e) == Some("40P01")), "{failed:?}");
}

fn password_authentication(ctx: &Ctx) {
    let p = &ctx.passwords;
    // SCRAM-SHA-256, with a password full of characters that need care in a URL.
    let mut admin = PgConn::connect(&p.config("kumi", Some(ADMIN_PASSWORD))).unwrap_or_else(|e| panic!("scram: {e}"));
    assert_eq!(one(&mut admin, "SELECT current_user::text"), t("kumi"));
    assert_eq!(one(&mut admin, "SELECT rolpassword LIKE 'SCRAM-SHA-256$%' FROM pg_authid WHERE rolname = 'kumi'"), Val::Int(1));
    // The same through a URL, percent-encoded.
    let url = format!("postgres://kumi:s3cret%20pass%2Fword%40%3A%25@127.0.0.1:{}/postgres", p.port);
    let backend = postgres::backend(&url, &[]).unwrap();
    assert_eq!(backend.dialect(), Dialect::Postgres);
    assert_eq!(one(&mut *backend.connect().unwrap(), "SELECT 41 + 1"), Val::Int(42));

    let e = PgConn::connect(&p.config("kumi", Some("wrong"))).err().unwrap();
    assert!(e.0.contains("SQLSTATE 28P01: password authentication failed for user \"kumi\""), "{e}");
    let e = PgConn::connect(&p.config("kumi", None)).err().unwrap();
    assert!(e.0.contains("asks for a password and the URL has none"), "{e}");

    admin
        .batch(
            "SET password_encryption = 'md5'; CREATE ROLE md5user LOGIN PASSWORD 'old style'; \
             SET password_encryption = 'scram-sha-256'; CREATE ROLE plainuser LOGIN PASSWORD 'in the clear'; CREATE ROLE tlsonly LOGIN PASSWORD 'x'",
        )
        .unwrap();
    assert_eq!(one(&mut admin, "SELECT rolpassword LIKE 'md5%' FROM pg_authid WHERE rolname = 'md5user'"), Val::Int(1));
    // MD5 and cleartext.
    let mut c = PgConn::connect(&p.config("md5user", Some("old style"))).unwrap_or_else(|e| panic!("md5: {e}"));
    assert_eq!(one(&mut c, "SELECT current_user::text"), t("md5user"));
    assert!(PgConn::connect(&p.config("md5user", Some("new style"))).err().unwrap().0.contains("SQLSTATE 28P01"));
    let mut c = PgConn::connect(&p.config("plainuser", Some("in the clear"))).unwrap_or_else(|e| panic!("password: {e}"));
    assert_eq!(one(&mut c, "SELECT current_user::text"), t("plainuser"));
    assert!(PgConn::connect(&p.config("plainuser", Some("nope"))).err().unwrap().0.contains("SQLSTATE 28P01"));

    // A server that only lets this user in over TLS: the refusal explains how to turn TLS on.
    let e = PgConn::connect(&p.config("tlsonly", Some("x"))).err().unwrap();
    assert!(e.0.contains("SQLSTATE 28000") && e.0.contains("sslmode=require"), "{e}");
    // Asking for TLS against a server without SSL enabled fails cleanly after SSLRequest.
    let tls_backend = postgres::backend(&format!("{url}?sslmode=require"), &[]).unwrap();
    let e = tls_backend.connect().err().unwrap().0;
    assert!(e.contains("does not support TLS") && !e.contains("s3cret"), "{e}");
    // A database that does not exist.
    let mut cfg = p.config("kumi", Some(ADMIN_PASSWORD));
    cfg.database = "nowhere".into();
    assert!(PgConn::connect(&cfg).err().unwrap().0.contains("SQLSTATE 3D000"));
}

fn broken_connection(ctx: &Ctx) {
    let sp = space(ctx);
    let mut c = connect(&sp.url);
    assert_eq!(one(&mut c, "SELECT 1"), Val::Int(1));
    assert!(!c.broken());
    // The server ends the session under us.
    let pid = c.backend_pid();
    assert_eq!(one(&mut connect(&ctx.url), &format!("SELECT pg_terminate_backend({pid})")), Val::Int(1));
    std::thread::sleep(Duration::from_millis(100));
    let e = c.query("SELECT 1", &[]).unwrap_err();
    assert!(e.0.contains("57P01") || e.0.contains("connection lost"), "{e}");
    assert!(c.broken());
    assert!(c.query("SELECT 1", &[]).unwrap_err().0.contains("the connection is broken"));
    assert!(c.begin(true).is_err());
    assert!(c.batch("SELECT 1").is_err());

    // The same in the middle of a transaction: the work is gone, the connection says it is broken.
    let mut c = connect(&sp.url);
    c.batch("CREATE TABLE bc (id INT)").unwrap();
    c.begin(true).unwrap();
    c.exec("INSERT INTO bc VALUES (1)", &[]).unwrap();
    one(&mut connect(&ctx.url), &format!("SELECT pg_terminate_backend({})", c.backend_pid()));
    std::thread::sleep(Duration::from_millis(100));
    assert!(c.commit().is_err());
    assert!(c.broken());
    assert_eq!(one(&mut connect(&sp.url), "SELECT COUNT(*) FROM bc"), Val::Int(0));

    // Nobody listens on the port: a clear error, quickly.
    let port = free_port();
    let e = PgConn::connect(&Config::parse(&format!("postgres://kumi@127.0.0.1:{port}/kumi?connect_timeout=2")).unwrap()).err().unwrap();
    assert!(e.0.contains(&format!("cannot connect to 127.0.0.1:{port}")), "{e}");
    // Something that is not PostgreSQL answers.
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let th = std::thread::spawn(move || {
        use std::io::{Read, Write};
        let (mut s, _) = l.accept().unwrap();
        let mut buf = [0u8; 512];
        let _ = s.read(&mut buf);
        let _ = s.write_all(b"HTTP/1.1 400 Bad Request\r\n\r\n");
    });
    let e = PgConn::connect(&Config::parse(&format!("postgres://kumi@127.0.0.1:{port}/kumi?connect_timeout=2")).unwrap()).err().unwrap();
    th.join().unwrap();
    assert!(e.0.starts_with("postgres: "), "{e}");
}

fn setup_flush_finish(ctx: &Ctx) {
    use kumi_rt::run::{Effects, Env, Job, Mail, finish, flush};
    use kumi_rt::server::{App, Config as ServerConfig};
    const SCHEMA: &str = "CREATE TABLE notes (id BIGINT GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY, owner_id BIGINT NOT NULL, body TEXT NOT NULL);\nCREATE INDEX notes_owner ON notes (owner_id);";
    static APP: App =
        App { name: "pgtest", database: "postgres", schema: SCHEMA, migrations: &[], routes: &[], jobs: &[], watch: &[], statics: &[], error_page: None };
    static CHANGED: App = App {
        name: "pgtest",
        database: "postgres",
        schema: "CREATE TABLE notes (id BIGINT PRIMARY KEY);",
        migrations: &[],
        routes: &[],
        jobs: &[],
        watch: &[],
        statics: &[],
        error_page: None,
    };
    let sp = space(ctx);
    let cfg =
        ServerConfig { addr: "127.0.0.1:0".into(), db: sp.url.clone(), secret: "0123456789abcdef".into(), dev: true, max_body: 1 << 20, desktop_token: None };
    let backend = kumi_rt::server::open_backend(&APP, &cfg).unwrap();
    assert_eq!(backend.dialect(), Dialect::Postgres);

    // First start creates the system tables and the app's schema; a second start changes nothing.
    kumi_rt::setup::prepare(&APP, &cfg, backend.as_ref()).unwrap();
    kumi_rt::setup::prepare(&APP, &cfg, backend.as_ref()).unwrap();
    let mut c = backend.connect().unwrap();
    assert_eq!(
        c.query("SELECT table_name::text FROM information_schema.tables WHERE table_schema = current_schema() ORDER BY 1", &[]).unwrap(),
        [
            "kumi_calls",
            "kumi_files",
            "kumi_http",
            "kumi_jobs",
            "kumi_meta",
            "kumi_migrations",
            "kumi_outbox",
            "kumi_ratelimits",
            "kumi_schedules",
            "kumi_session_ends",
            "notes",
        ]
        .iter()
        .map(|n| vec![t(n)])
        .collect::<Vec<_>>()
    );
    assert_eq!(one(&mut *c, "SELECT length(value) FROM kumi_meta WHERE key = 'schema'"), Val::Int(64));
    // A binary built from another schema.sql refuses to start.
    let e = kumi_rt::setup::prepare(&CHANGED, &cfg, backend.as_ref()).unwrap_err();
    assert!(e.contains("schema.sql changed since") && !e.contains("search_path"), "{e}");

    // A call's queued mail and jobs are stored in its transaction.
    let fx = Effects {
        mails: vec![Mail::new("a@example.com", "Hello", "It's \"here\"")],
        jobs: vec![Job::simple("notes/remind", "{\"id\":1}".into(), 500, None)],
        session: None,
        ..Effects::default()
    };
    c.begin(true).unwrap();
    assert_eq!(c.insert("INSERT INTO notes (owner_id, body) VALUES (?1, ?2) RETURNING id", &[Val::Int(7), t("first")]).unwrap(), 1);
    flush(&mut *c, 1000, &fx).unwrap();
    c.rollback().unwrap();
    assert_eq!(one(&mut *c, "SELECT COUNT(*) FROM kumi_outbox"), Val::Int(0));
    assert_eq!(one(&mut *c, "SELECT COUNT(*) FROM notes"), Val::Int(0));

    c.begin(true).unwrap();
    c.insert("INSERT INTO notes (owner_id, body) VALUES (?1, ?2) RETURNING id", &[Val::Int(7), t("first")]).unwrap();
    finish(&mut Env { conn: &mut *c, now_ms: 1000, seed: 1, job: None, body: &[], meta: None, cookies: &[], api_key: None, auth_refused: None }, &fx).unwrap();
    // (Ids come from sequences, which a rollback does not rewind: these rows are number 2.)
    assert_eq!(
        c.query("SELECT to_addr, subject, body, created_ms, sent_ms, attempts, error FROM kumi_outbox", &[]).unwrap(),
        vec![vec![t("a@example.com"), t("Hello"), t("It's \"here\""), Val::Int(1000), Val::Null, Val::Int(0), Val::Null]]
    );
    assert_eq!(
        c.query("SELECT script, payload, run_at_ms, attempts, done_ms, error FROM kumi_jobs", &[]).unwrap(),
        vec![vec![t("notes/remind"), t("{\"id\":1}"), Val::Int(1500), Val::Int(0), Val::Null, Val::Null]]
    );
    let (Val::Int(job), Val::Int(mail)) = (one(&mut *c, "SELECT id FROM kumi_jobs"), one(&mut *c, "SELECT id FROM kumi_outbox")) else { panic!("ids") };
    assert_eq!((job, mail), (2, 2));

    // The statements the worker runs, as it writes them.
    let due = c
        .query(
            "SELECT id, script, payload, attempts FROM kumi_jobs WHERE done_ms IS NULL AND attempts < ?1 AND run_at_ms <= ?2 ORDER BY run_at_ms, id LIMIT 1",
            &[Val::Int(5), Val::Int(2000)],
        )
        .unwrap();
    assert_eq!(due, vec![vec![Val::Int(job), t("notes/remind"), t("{\"id\":1}"), Val::Int(0)]]);
    let waiting =
        c.query("SELECT id, to_addr, subject, body FROM kumi_outbox WHERE sent_ms IS NULL AND attempts < ?1 ORDER BY id LIMIT 20", &[Val::Int(5)]).unwrap();
    assert_eq!(waiting.len(), 1);
    assert_eq!(c.exec("UPDATE kumi_outbox SET attempts = attempts + 1, error = ?1 WHERE id = ?2", &[t("no route"), Val::Int(mail)]).unwrap(), 1);
    assert_eq!(c.exec("UPDATE kumi_outbox SET sent_ms = ?1 WHERE id = ?2", &[Val::Int(1200), Val::Int(mail)]).unwrap(), 1);
    assert_eq!(
        c.exec("UPDATE kumi_jobs SET attempts = attempts + 1, error = ?1, run_at_ms = ?2 WHERE id = ?3", &[t("failed"), Val::Int(3000), Val::Int(job)])
            .unwrap(),
        1
    );
    assert_eq!(one(&mut *c, "SELECT MIN(run_at_ms) FROM kumi_jobs WHERE done_ms IS NULL AND attempts < 5"), Val::Int(3000));

    // A job marks itself done in the transaction that holds its work.
    c.begin(true).unwrap();
    finish(
        &mut Env { conn: &mut *c, now_ms: 4000, seed: 2, job: Some(job), body: &[], meta: None, cookies: &[], api_key: None, auth_refused: None },
        &Effects::default(),
    )
    .unwrap();
    assert_eq!(c.query("SELECT done_ms, error FROM kumi_jobs WHERE id = ?1", &[Val::Int(job)]).unwrap(), vec![vec![Val::Int(4000), Val::Null]]);
    assert_eq!(one(&mut *c, "SELECT MIN(run_at_ms) FROM kumi_jobs WHERE done_ms IS NULL AND attempts < 5"), Val::Null);
    // Connections of this driver report no topics of their own; the listener does that.
    assert!(c.take_topics().is_empty());
    assert!(!c.broken());

    // KUMI_SCHEMA=accept is read from the environment by prepare; here only its statement.
    assert_eq!(c.exec("UPDATE kumi_meta SET value = ?1 WHERE key = 'schema'", &[t("x")]).unwrap(), 1);
}

/// Everything published within `quiet` of the first batch, as one sorted list.
fn gather(rx: &Receiver<Vec<String>>) -> Vec<String> {
    let mut all = std::collections::BTreeSet::new();
    let Ok(first) = rx.recv_timeout(Duration::from_secs(5)) else { return Vec::new() };
    all.extend(first);
    while let Ok(more) = rx.recv_timeout(Duration::from_millis(250)) {
        all.extend(more);
    }
    all.into_iter().collect()
}

fn nothing(rx: &Receiver<Vec<String>>) {
    if let Ok(got) = rx.recv_timeout(Duration::from_millis(400)) {
        panic!("expected no topics, got {got:?}");
    }
}

fn listener(url: &str, watch: &[(&str, &[&str])]) -> (Box<dyn Backend>, Receiver<Vec<String>>) {
    let backend = postgres::backend(url, watch).unwrap();
    let (tx, rx) = channel();
    backend
        .listen(Box::new(move |topics| {
            let _ = tx.send(topics);
        }))
        .unwrap_or_else(|e| panic!("listen: {e}"));
    (backend, rx)
}

fn strs(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

fn listen_notify(ctx: &Ctx) {
    let sp = space(ctx);
    let mut w = connect(&sp.url);
    w.batch(
        "CREATE TABLE invoices (id BIGINT GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY, owner_id BIGINT NOT NULL, paid BOOLEAN NOT NULL DEFAULT false, note TEXT, amount NUMERIC(10,2));
         CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT);
         CREATE TABLE other (id INT);",
    )
    .unwrap();
    let live_triggers = "SELECT c.relname::text, t.tgname::text, t.tgnargs, (t.tgtype & 1)::int FROM pg_trigger t JOIN pg_class c ON c.oid = t.tgrelid JOIN pg_namespace n ON n.oid = c.relnamespace \
                         WHERE t.tgname IN ('kumi_live', 'kumi_live_ins', 'kumi_live_upd', 'kumi_live_del') AND n.nspname = current_schema() ORDER BY 1, 2";
    let (first, rx) = listener(&sp.url, &[("invoices", &["owner_id", "paid", "note"]), ("settings", &[])]);
    assert_eq!(
        w.query(live_triggers, &[]).unwrap(),
        vec![
            vec![t("invoices"), t("kumi_live_del"), Val::Int(8), Val::Int(0)],
            vec![t("invoices"), t("kumi_live_ins"), Val::Int(8), Val::Int(0)],
            vec![t("invoices"), t("kumi_live_upd"), Val::Int(8), Val::Int(0)],
            vec![t("settings"), t("kumi_live"), Val::Int(2), Val::Int(0)],
        ]
    );

    // An insert: the table, and each watched column's new value. NULL makes no topic; a bool reads 1 or 0.
    w.exec("INSERT INTO invoices (owner_id) VALUES (?1)", &[Val::Int(7)]).unwrap();
    assert_eq!(gather(&rx), strs(&["invoices", "invoices.owner_id=7", "invoices.paid=0"]));
    // An update: old and new values. Other owners' keys do not appear.
    w.exec("UPDATE invoices SET owner_id = 8, paid = true, note = 'hello world' WHERE owner_id = 7", &[]).unwrap();
    let got = gather(&rx);
    assert_eq!(got, strs(&["invoices", "invoices.note=hello world", "invoices.owner_id=7", "invoices.owner_id=8", "invoices.paid=0", "invoices.paid=1"]));
    assert!(!got.contains(&"invoices.owner_id=9".to_string()));
    // A change to a column nobody watches still names the row's keys, so its watchers refresh.
    w.exec("UPDATE invoices SET amount = 12.5 WHERE owner_id = 8", &[]).unwrap();
    assert_eq!(gather(&rx), strs(&["invoices", "invoices.note=hello world", "invoices.owner_id=8", "invoices.paid=1"]));
    // A table nobody watches is silent.
    w.exec("INSERT INTO other VALUES (1)", &[]).unwrap();
    nothing(&rx);
    // A rolled-back change is silent; what commits afterwards arrives alone.
    w.begin(true).unwrap();
    w.exec("INSERT INTO invoices (owner_id) VALUES (55)", &[]).unwrap();
    w.exec("INSERT INTO settings VALUES ('a', 'b')", &[]).unwrap();
    w.rollback().unwrap();
    nothing(&rx);
    w.exec("INSERT INTO settings VALUES ('theme', 'dark')", &[]).unwrap();
    assert_eq!(gather(&rx), strs(&["settings"]));
    // One transaction, many rows and tables: each topic once, after the commit.
    w.begin(true).unwrap();
    for _ in 0..50 {
        w.exec("INSERT INTO invoices (owner_id) VALUES (?1)", &[Val::Int(3)]).unwrap();
    }
    w.exec("UPDATE settings SET value = 'light'", &[]).unwrap();
    nothing(&rx);
    w.commit().unwrap();
    assert_eq!(gather(&rx), strs(&["invoices", "invoices.owner_id=3", "invoices.paid=0", "settings"]));
    // A delete: the old values.
    w.exec("DELETE FROM invoices WHERE owner_id = 3", &[]).unwrap();
    assert_eq!(gather(&rx), strs(&["invoices", "invoices.owner_id=3", "invoices.paid=0"]));
    // A value too long for a notification: the write succeeds, the table topic arrives, the key topic is left out.
    let long = "x".repeat(9000);
    w.exec("INSERT INTO invoices (owner_id, note) VALUES (4, ?1)", &[t(&long)]).unwrap();
    assert_eq!(gather(&rx), strs(&["invoices", "invoices.owner_id=4", "invoices.paid=0"]));
    // Just under the limit goes through whole.
    let fits = "y".repeat(7999 - "invoices.note=".len());
    w.exec("UPDATE invoices SET note = ?1 WHERE owner_id = 4", &[t(&fits)]).unwrap();
    assert!(gather(&rx).contains(&format!("invoices.note={fits}")));
    w.exec("DELETE FROM invoices WHERE owner_id = 4", &[]).unwrap();
    gather(&rx);

    // A change made by another server process arrives too: the listener is the only source.
    connect(&sp.url).exec("INSERT INTO invoices (owner_id) VALUES (21)", &[]).unwrap();
    assert_eq!(gather(&rx), strs(&["invoices", "invoices.owner_id=21", "invoices.paid=0"]));

    // Bulk single-statement multi-row write: FOR EACH STATEMENT fires once and emits each distinct topic once.
    w.exec("INSERT INTO invoices (owner_id) SELECT 77 FROM generate_series(1, 500)", &[]).unwrap();
    assert_eq!(gather(&rx), strs(&["invoices", "invoices.owner_id=77", "invoices.paid=0"]));
    w.exec("DELETE FROM invoices WHERE owner_id = 77", &[]).unwrap();
    assert_eq!(gather(&rx), strs(&["invoices", "invoices.owner_id=77", "invoices.paid=0"]));

    // Starting again with the same watch list changes nothing in the database.
    let trig_oids = "SELECT t.oid::bigint FROM pg_trigger t WHERE t.tgname IN ('kumi_live', 'kumi_live_ins', 'kumi_live_upd', 'kumi_live_del') ORDER BY 1";
    let before = w.query(trig_oids, &[]).unwrap();
    let (same, rx_same) = listener(&sp.url, &[("invoices", &["owner_id", "paid", "note"]), ("settings", &[])]);
    assert_eq!(w.query(trig_oids, &[]).unwrap(), before);
    w.exec("UPDATE settings SET value = 'dark'", &[]).unwrap();
    assert_eq!(gather(&rx), strs(&["settings"]));
    assert_eq!(gather(&rx_same), strs(&["settings"]));
    drop(same);

    // Names as the app writes them, whatever case the database folded them to.
    let (folded, rx_folded) = listener(&sp.url, &[("Invoices", &["Owner_Id"])]);
    assert_eq!(
        w.query(live_triggers, &[]).unwrap(),
        vec![
            vec![t("invoices"), t("kumi_live_del"), Val::Int(4), Val::Int(0)],
            vec![t("invoices"), t("kumi_live_ins"), Val::Int(4), Val::Int(0)],
            vec![t("invoices"), t("kumi_live_upd"), Val::Int(4), Val::Int(0)],
        ]
    );
    w.exec("INSERT INTO invoices (owner_id) VALUES (30)", &[]).unwrap();
    assert_eq!(gather(&rx_folded), strs(&["Invoices", "Invoices.Owner_Id=30"]));
    drop(folded);
    gather(&rx);

    // A new watch list: triggers follow it. `invoices` is no longer watched, `settings` gains a key.
    let (second, rx2) = listener(&sp.url, &[("settings", &["key"])]);
    assert_eq!(
        w.query(live_triggers, &[]).unwrap(),
        vec![
            vec![t("settings"), t("kumi_live_del"), Val::Int(4), Val::Int(0)],
            vec![t("settings"), t("kumi_live_ins"), Val::Int(4), Val::Int(0)],
            vec![t("settings"), t("kumi_live_upd"), Val::Int(4), Val::Int(0)],
        ]
    );
    w.exec("INSERT INTO invoices (owner_id) VALUES (9)", &[]).unwrap();
    nothing(&rx2);
    nothing(&rx);
    w.exec("INSERT INTO settings VALUES ('lang', 'en')", &[]).unwrap();
    assert_eq!(gather(&rx2), strs(&["settings", "settings.key=lang"]));
    assert_eq!(gather(&rx), strs(&["settings", "settings.key=lang"]));

    // Dropping a backend ends its listener.
    let listeners = "SELECT COUNT(*) FROM pg_stat_activity WHERE application_name = 'kumi (live)'";
    assert_eq!(one(&mut w, listeners), Val::Int(2));
    drop(first);
    let deadline = Instant::now() + Duration::from_secs(5);
    while one(&mut w, listeners) != Val::Int(1) {
        assert!(Instant::now() < deadline, "the listener of a dropped backend is still connected");
        std::thread::sleep(Duration::from_millis(50));
    }

    // The listener's connection dies: it connects again, says so by publishing the watched
    // tables with all that is watched of them, and later changes arrive as before.
    assert_eq!(one(&mut w, "SELECT COUNT(pg_terminate_backend(pid)) FROM pg_stat_activity WHERE application_name = 'kumi (live)'"), Val::Int(1));
    assert_eq!(gather(&rx2), strs(&["settings.*"]));
    w.exec("DELETE FROM settings WHERE key = 'lang'", &[]).unwrap();
    assert_eq!(gather(&rx2), strs(&["settings", "settings.key=lang"]));
    drop(second);

    // What cannot be watched is an error at start, in the words the SQLite driver uses.
    let e = postgres::backend(&sp.url, &[("invoices", &["nope"])]).unwrap().listen(Box::new(|_| {})).unwrap_err();
    assert!(e.0.contains("live: no column invoices.nope"), "{e}");
    let e = postgres::backend(&sp.url, &[("missing", &[])]).unwrap().listen(Box::new(|_| {})).unwrap_err();
    assert!(e.0.contains("live: no table missing"), "{e}");
    // The failed starts left the triggers as they were.
    assert_eq!(
        w.query(live_triggers, &[]).unwrap(),
        vec![
            vec![t("settings"), t("kumi_live_del"), Val::Int(4), Val::Int(0)],
            vec![t("settings"), t("kumi_live_ins"), Val::Int(4), Val::Int(0)],
            vec![t("settings"), t("kumi_live_upd"), Val::Int(4), Val::Int(0)],
        ]
    );
    // No live pages at all: the triggers go, and no listener stays connected.
    postgres::backend(&sp.url, &[]).unwrap().listen(Box::new(|_| {})).unwrap();
    assert_eq!(w.query(live_triggers, &[]).unwrap(), Vec::<Vec<Val>>::new());
    let deadline = Instant::now() + Duration::from_secs(5);
    while one(&mut w, listeners) != Val::Int(0) {
        assert!(Instant::now() < deadline, "a listener is still connected");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn private_test_connection(ctx: &Ctx) {
    let schema = "CREATE TABLE things (id BIGINT GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY, name TEXT NOT NULL);";
    let mut a = postgres::test_conn_at(&ctx.url, schema);
    let mut b = postgres::test_conn_at(&ctx.url, schema);
    // Each has the system tables and the schema, and neither sees the other's rows.
    assert_eq!(a.insert("INSERT INTO things (name) VALUES (?1) RETURNING id", &[t("a")]).unwrap(), 1);
    assert_eq!(b.insert("INSERT INTO things (name) VALUES (?1) RETURNING id", &[t("b")]).unwrap(), 1);
    assert_eq!(a.query("SELECT name FROM things", &[]).unwrap(), vec![vec![t("a")]]);
    assert_eq!(one(&mut *a, "SELECT COUNT(*) FROM kumi_jobs"), Val::Int(0));
    assert_eq!(one(&mut *a, "SELECT COUNT(*) FROM kumi_outbox"), Val::Int(0));
    assert_eq!(one(&mut *a, "SELECT COUNT(*) FROM kumi_meta"), Val::Int(0));
    let name = match one(&mut *a, "SELECT current_schema()::text") {
        Val::Text(s) => s,
        other => panic!("{other:?}"),
    };
    assert!(name.starts_with("kumi_test_"), "{name}");
    let exists = format!("SELECT COUNT(*) FROM pg_namespace WHERE nspname = '{name}'");
    let mut admin = connect(&ctx.url);
    assert_eq!(one(&mut admin, &exists), Val::Int(1));
    // Dropped with the connection, also in the middle of a failed transaction.
    a.begin(true).unwrap();
    assert!(a.exec("INSERT INTO things (id, name) VALUES (1, 'dup')", &[]).is_err());
    drop(a);
    assert_eq!(one(&mut admin, &exists), Val::Int(0));
    assert_eq!(b.query("SELECT name FROM things", &[]).unwrap(), vec![vec![t("b")]]);
    drop(b);
    assert_eq!(one(&mut admin, "SELECT COUNT(*) FROM pg_namespace WHERE nspname LIKE 'kumi_test_%'"), Val::Int(0));
}

// ---------------------------------------------------------------- through the HTTP server

mod served {
    //! A small app written by hand the way generated code is written, served by the real
    //! server (`server::serve`) on Postgres. The test binary starts itself as the server.
    use kumi_rt::db::Val;
    use kumi_rt::http::{Fields, Req, Resp};
    use kumi_rt::run::{Actor, Effects, Env, Mail, finish};
    use kumi_rt::server::{App, Handled, Route, Seg};

    fn add(env: &mut Env, req: &Req, _actor: Option<Actor>) -> Handled {
        let fields = Fields::from_req(req).ok();
        let owner = fields.as_ref().and_then(|f| f.int("owner").ok().flatten()).unwrap_or(0);
        let body = fields.as_ref().and_then(|f| f.text("body").ok().flatten()).unwrap_or_default();
        let stored = (|| {
            env.conn.begin(true)?;
            let id = env.conn.insert("INSERT INTO notes (owner_id, body) VALUES (?1, ?2) RETURNING id", &[Val::Int(owner), Val::Text(body.clone())])?;
            let effects =
                Effects { mails: vec![Mail::new("owner@example.com", &format!("Note {id}"), &body)], jobs: Vec::new(), session: None, ..Effects::default() };
            finish(env, &effects)?;
            Ok::<i64, kumi_rt::db::DbError>(id)
        })();
        match stored {
            Ok(id) => Handled { resp: Resp::json(200, format!("{{\"id\":{id}}}")), session: None, cookies: Vec::new(), queued: true, code: None },
            Err(e) => {
                let _ = env.conn.rollback();
                eprintln!("add: {e}");
                Handled { resp: Resp::json(500, "{\"error\":\"db\"}".into()), session: None, cookies: Vec::new(), queued: false, code: Some("db") }
            }
        }
    }

    fn owner_of(req: &Req) -> i64 {
        req.params.iter().find(|(k, _)| *k == "owner").and_then(|(_, v)| v.parse().ok()).unwrap_or(0)
    }

    fn list(env: &mut Env, req: &Req, _actor: Option<Actor>) -> Handled {
        let rows = (|| {
            env.conn.begin(false)?;
            let rows = env.conn.query("SELECT body FROM notes WHERE owner_id = ?1 ORDER BY id", &[Val::Int(owner_of(req))])?;
            env.conn.commit()?;
            Ok::<_, kumi_rt::db::DbError>(rows)
        })();
        match rows {
            Ok(rows) => {
                let items: String = rows.iter().map(|r| if let Some(Val::Text(b)) = r.first() { format!("<li>{b}</li>") } else { String::new() }).collect();
                Handled {
                    resp: Resp::html(200, format!("<main data-live><ul>{items}</ul></main>")),
                    session: None,
                    cookies: Vec::new(),
                    queued: false,
                    code: None,
                }
            }
            Err(e) => {
                let _ = env.conn.rollback();
                eprintln!("list: {e}");
                Handled { resp: Resp::json(500, "{\"error\":\"db\"}".into()), session: None, cookies: Vec::new(), queued: false, code: Some("db") }
            }
        }
    }

    fn topics(req: &Req, _actor: Option<&Actor>) -> Vec<String> {
        vec![format!("notes.owner_id={}", owner_of(req))]
    }

    pub static APP: App = App {
        name: "pgserve",
        database: "postgres",
        schema: "CREATE TABLE notes (id BIGINT GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY, owner_id BIGINT NOT NULL, body TEXT NOT NULL);\nCREATE INDEX notes_owner ON notes (owner_id);",
        migrations: &[],
        routes: &[
            Route { method: "POST", path: &[Seg::Lit("notes")], script: "notes/add", actor: "user", doc: "", handle: add, live: None, shared: false },
            Route {
                method: "GET",
                path: &[Seg::Lit("notes"), Seg::Param("owner")],
                script: "notes/list",
                actor: "user",
                doc: "",
                handle: list,
                live: Some(topics),
                shared: false,
            },
        ],
        jobs: &[],
        watch: &[("notes", &["owner_id"])],
        statics: &[],
        error_page: None,
    };
}

/// Not a test of its own: `served_over_http` starts this test binary again with
/// `KUMI_PG_SERVE` set, and then this function is the server.
#[test]
#[ignore = "the server side of the served_over_http case"]
fn serve_child() {
    if std::env::var("KUMI_PG_SERVE").is_ok()
        && let Err(e) = kumi_rt::server::serve(&served::APP)
    {
        eprintln!("serve: {e}");
        std::process::exit(1);
    }
}

struct Served {
    child: std::process::Child,
    addr: String,
    /// Every line the server prints after its first.
    lines: Receiver<String>,
}

impl Served {
    fn start(db: &str) -> Served {
        use std::io::BufRead;
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "serve_child", "--ignored", "--nocapture"])
            .env("KUMI_PG_SERVE", "1")
            .env("KUMI_DEV", "1")
            .env("KUMI_ADDR", "127.0.0.1:0")
            .env("KUMI_DB", db)
            .env_remove("KUMI_SEED")
            .env_remove("KUMI_SCHEMA")
            .env_remove("KUMI_MAIL")
            .stdout(std::process::Stdio::piped())
            .spawn()
            .expect("start the server");
        let out = std::io::BufReader::new(child.stdout.take().unwrap());
        let (tx, lines) = channel();
        std::thread::spawn(move || {
            for line in out.lines().map_while(Result::ok) {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            match lines.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok(line) if line.contains("listening on http://") => {
                    let addr = line.rsplit("http://").next().unwrap().trim().to_string();
                    return Served { child, addr, lines };
                }
                Ok(_) => {}
                Err(_) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    panic!("the server did not start");
                }
            }
        }
    }

    fn request(&self, method: &str, path: &str, headers: &[(&str, &str)], body: &str) -> (u16, String) {
        http_request(&self.addr, method, path, headers, body)
    }
}

/// One request on its own connection: status and body.
fn http_request(addr: &str, method: &str, path: &str, headers: &[(&str, &str)], body: &str) -> (u16, String) {
    use std::io::{Read, Write};
    let mut c = std::net::TcpStream::connect(addr).unwrap();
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
    (head.split(' ').nth(1).and_then(|x| x.parse().ok()).unwrap_or(0), body.to_string())
}

impl Drop for Served {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// A live page's event stream.
struct Events {
    sock: std::net::TcpStream,
    buf: String,
}

impl Events {
    fn open(s: &Served, path: &str) -> Events {
        use std::io::Write;
        let mut sock = std::net::TcpStream::connect(&s.addr).unwrap();
        sock.write_all(format!("GET {path} HTTP/1.1\r\nhost: {}\r\naccept: text/event-stream\r\n\r\n", s.addr).as_bytes()).unwrap();
        let mut e = Events { sock, buf: String::new() };
        let head = e.next(Duration::from_secs(5)).expect("the stream's headers");
        assert!(head.starts_with("HTTP/1.1 200") && head.contains("text/event-stream"), "{head}");
        // The comment every stream begins with.
        assert_eq!(e.next(Duration::from_secs(5)).as_deref(), Some(": open"));
        e
    }
    /// The next block (headers first, then one event per call), or `None` when `wait` passes.
    fn next(&mut self, wait: Duration) -> Option<String> {
        use std::io::Read;
        let deadline = Instant::now() + wait;
        loop {
            let sep = if self.buf.starts_with("HTTP/") { "\r\n\r\n" } else { "\n\n" };
            if let Some(at) = self.buf.find(sep) {
                let block = self.buf[..at].to_string();
                self.buf.drain(..at + sep.len());
                return Some(block);
            }
            let left = deadline.checked_duration_since(Instant::now()).filter(|d| !d.is_zero())?;
            self.sock.set_read_timeout(Some(left)).unwrap();
            let mut chunk = [0u8; 4096];
            match self.sock.read(&mut chunk) {
                Ok(0) => return None,
                Ok(n) => self.buf.push_str(&String::from_utf8_lossy(&chunk[..n])),
                Err(_) => return None,
            }
        }
    }
}

fn served_over_http(ctx: &Ctx) {
    let sp = space(ctx);
    let s = Served::start(&sp.url);
    let mut db = connect(&sp.url);
    // Start-up created the schema, the statement-level triggers (`ins`/`upd`/`del` for keyed `notes`), and one listener.
    assert_eq!(
        one(&mut db, "SELECT COUNT(*) FROM pg_trigger WHERE tgname IN ('kumi_live', 'kumi_live_ins', 'kumi_live_upd', 'kumi_live_del') AND (tgtype & 1) = 0"),
        Val::Int(3)
    );
    assert_eq!(one(&mut db, "SELECT COUNT(*) FROM pg_stat_activity WHERE application_name = 'kumi (live)'"), Val::Int(1));
    let html = [("accept", "text/html")];
    let json = [("content-type", "application/json")];
    assert_eq!(s.request("GET", "/notes/7", &html, ""), (200, "<main data-live><ul></ul></main>".to_string()));

    let mut seven = Events::open(&s, "/notes/7");
    let mut eight = Events::open(&s, "/notes/8");
    // A write through the server reaches the page that watches that owner, and only that page.
    assert_eq!(s.request("POST", "/notes", &json, "{\"owner\":7,\"body\":\"first\"}"), (200, "{\"id\":1}".to_string()));
    assert_eq!(seven.next(Duration::from_secs(5)).as_deref(), Some("event: html\ndata: <main data-live><ul><li>first</li></ul></main>"));
    assert_eq!(eight.next(Duration::from_millis(500)), None);
    // A write that never went through this server (another process, a psql session) does too.
    db.exec("INSERT INTO notes (owner_id, body) VALUES (?1, ?2)", &[Val::Int(7), t("second")]).unwrap();
    // The second push on a stream is what changed in the page: the new row, and where it goes.
    assert_eq!(seven.next(Duration::from_secs(5)).as_deref(), Some("event: patch\ndata: 34 0 15\ndata: <li>second</li>"));
    db.exec("INSERT INTO notes (owner_id, body) VALUES (?1, ?2)", &[Val::Int(8), t("theirs")]).unwrap();
    assert_eq!(eight.next(Duration::from_secs(5)).as_deref(), Some("event: html\ndata: <main data-live><ul><li>theirs</li></ul></main>"));
    assert_eq!(seven.next(Duration::from_millis(500)), None);
    // A rolled-back write pushes nothing.
    db.begin(true).unwrap();
    db.exec("INSERT INTO notes (owner_id, body) VALUES (7, 'never')", &[]).unwrap();
    db.rollback().unwrap();
    assert_eq!(seven.next(Duration::from_millis(500)), None);

    // The worker delivered the mail the first request queued: its statements run on Postgres.
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut printed = false;
    while !printed {
        let line = s.lines.recv_timeout(deadline.saturating_duration_since(Instant::now())).expect("the mail line");
        printed = line.contains("{\"mail\":{\"to\":\"owner@example.com\",\"subject\":\"Note 1\"");
    }
    let deadline = Instant::now() + Duration::from_secs(5);
    while one(&mut db, "SELECT COUNT(*) FROM kumi_outbox WHERE sent_ms IS NOT NULL") != Val::Int(1) {
        assert!(Instant::now() < deadline, "the mail was not marked as sent");
        std::thread::sleep(Duration::from_millis(50));
    }
    // Many requests at once on pooled connections.
    let done: Vec<u16> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..8)
            .map(|i| {
                let addr = s.addr.as_str();
                scope.spawn(move || {
                    let post = |j: i32| {
                        http_request(addr, "POST", "/notes", &[("content-type", "application/json")], &format!("{{\"owner\":{},\"body\":\"n{j}\"}}", 100 + i))
                    };
                    (0..10).map(|j| post(j).0).collect::<Vec<_>>()
                })
            })
            .collect();
        handles.into_iter().flat_map(|h| h.join().unwrap()).collect()
    });
    assert!(done.iter().all(|s| *s == 200), "{done:?}");
    assert_eq!(one(&mut db, "SELECT COUNT(*) FROM notes WHERE owner_id >= 100"), Val::Int(80));
    drop(s);

    // A second start finds the database as it should be and serves what is there.
    let s = Served::start(&sp.url);
    assert_eq!(s.request("GET", "/notes/7", &html, "").1, "<main data-live><ul><li>first</li><li>second</li></ul></main>");
    assert_eq!(
        one(&mut db, "SELECT COUNT(*) FROM pg_trigger WHERE tgname IN ('kumi_live', 'kumi_live_ins', 'kumi_live_upd', 'kumi_live_del') AND (tgtype & 1) = 0"),
        Val::Int(3)
    );
}

fn query_pipeline(ctx: &Ctx) {
    let sp = space(ctx);
    let mut c = connect(&sp.url);
    c.batch(
        "CREATE TABLE users (id BIGINT PRIMARY KEY, name TEXT NOT NULL, active BOOLEAN NOT NULL); \
         CREATE TABLE items (id BIGINT PRIMARY KEY, user_id BIGINT NOT NULL, label TEXT NOT NULL, price BIGINT NOT NULL); \
         INSERT INTO users VALUES (1, 'Ada', true), (2, 'Linus', false); \
         INSERT INTO items VALUES (10, 1, 'Pen', 500), (11, 1, 'Book', 1500), (12, 2, 'Mug', 900);",
    )
    .unwrap();

    // 1. Cold connection + pending BEGIN piggybacked with 5 queries (including duplicate SQL, bool param, and 0-row query).
    c.begin(false).unwrap();
    let q_user = "SELECT id, name, active FROM users WHERE id = ?1";
    let q_items = "SELECT id, label, price FROM items WHERE user_id = ?1 ORDER BY id";
    let q_sum = "SELECT COALESCE(SUM(price), 0)::bigint FROM items WHERE user_id = ?1";
    let q_active = "SELECT COUNT(*) FROM users WHERE active = ?1";
    let a1 = [Val::Int(1)];
    let a2 = [Val::Int(2)];
    let a99 = [Val::Int(99)];
    let atrue = [Val::Int(1)];
    let out = c.query_pipeline(&[(q_user, &a1), (q_items, &a1), (q_sum, &a1), (q_user, &a99), (q_active, &atrue), (q_items, &a2)]).unwrap();
    c.commit().unwrap();

    assert_eq!(out.len(), 6);
    assert_eq!(out[0], vec![vec![Val::Int(1), t("Ada"), Val::Int(1)]]);
    assert_eq!(out[1], vec![vec![Val::Int(10), t("Pen"), Val::Int(500)], vec![Val::Int(11), t("Book"), Val::Int(1500)],]);
    assert_eq!(out[2], vec![vec![Val::Int(2000)]]);
    assert!(out[3].is_empty(), "missing user returns 0 rows");
    assert_eq!(out[4], vec![vec![Val::Int(1)]]);
    assert_eq!(out[5], vec![vec![Val::Int(12), t("Mug"), Val::Int(900)]]);

    // 2. Warm cached statements run again identically outside a transaction.
    let out2 = c.query_pipeline(&[(q_sum, &a1), (q_sum, &a2)]).unwrap();
    assert_eq!(out2, vec![vec![vec![Val::Int(2000)]], vec![vec![Val::Int(900)]]]);

    // 2b. `plan = "custom"` (unnamed one-shot statement) works standalone and mixed inside a
    // pipeline even past PostgreSQL's 5-call generic-plan threshold.
    let q_sum_custom = format!("{}{q_sum}", kumi_rt::db::CUSTOM_PLAN_PREFIX);
    let q_active_custom = format!("{}{q_active}", kumi_rt::db::CUSTOM_PLAN_PREFIX);
    for _ in 0..8 {
        assert_eq!(c.query(&q_sum_custom, &a1).unwrap(), vec![vec![Val::Int(2000)]]);
        let mixed = c.query_pipeline(&[(q_user, &a1), (&q_sum_custom, &a2), (&q_active_custom, &atrue)]).unwrap();
        assert_eq!(mixed[0], vec![vec![Val::Int(1), t("Ada"), Val::Int(1)]]);
        assert_eq!(mixed[1], vec![vec![Val::Int(900)]]);
        assert_eq!(mixed[2], vec![vec![Val::Int(1)]]);
    }

    // 3. Mid-pipeline error leaves connection healthy after rollback.
    c.begin(false).unwrap();
    let err = c.query_pipeline(&[(q_user, &a1), ("SELECT 1 / 0", &[])]).unwrap_err();
    assert!(err.0.contains("division by zero") || sqlstate(&err) == Some("22012"), "{err}");
    c.rollback().unwrap();
    assert_eq!(c.query(q_sum, &a1).unwrap(), vec![vec![Val::Int(2000)]]);
}

/// A migration changes a column while a server is up. A statement with `plan = "custom"` is
/// parsed again on every call, and its values were still read as the types of the first.
fn custom_plan_after_a_migration(ctx: &Ctx) {
    let sp = space(ctx);
    let (mut c, mut other) = (connect(&sp.url), connect(&sp.url));
    c.batch("CREATE TABLE things (id BIGINT PRIMARY KEY, code BIGINT NOT NULL, flag BOOLEAN NOT NULL); INSERT INTO things VALUES (1, 42, true)").unwrap();
    let custom = |sql: &str| format!("{}{sql}", kumi_rt::db::CUSTOM_PLAN_PREFIX);
    let (read, by_flag) = (custom("SELECT code, flag FROM things WHERE id = ?1"), custom("SELECT id FROM things WHERE flag = ?1"));
    let one = [Val::Int(1)];
    assert_eq!(c.query(&read, &one).unwrap(), [[Val::Int(42), Val::Int(1)]]);
    assert_eq!(c.query(&by_flag, &one).unwrap(), [[Val::Int(1)]]);

    other.batch("ALTER TABLE things ALTER code TYPE TEXT USING code::text, ALTER flag TYPE INTEGER USING flag::integer").unwrap();
    assert_eq!(c.query(&read, &one).unwrap(), [[t("42"), Val::Int(1)]]);
    // The parameter is a number now: the value is written as one.
    assert_eq!(c.query(&by_flag, &one).unwrap(), [[Val::Int(1)]]);

    // And back, for several statements sent at once; what is remembered of each is its own.
    other.batch("ALTER TABLE things ALTER code TYPE BIGINT USING code::bigint, ALTER flag TYPE BOOLEAN USING flag = 1").unwrap();
    let plain = "SELECT id FROM things WHERE id = ?1";
    for _ in 0..2 {
        let all = c.query_pipeline(&[(&read, &one), (plain, &one), (&by_flag, &one), (&read, &one)]).unwrap();
        assert_eq!(all[0], [[Val::Int(42), Val::Int(1)]]);
        assert_eq!(all[1], [[Val::Int(1)]]);
        assert_eq!(all[2], [[Val::Int(1)]]);
        assert_eq!(all[3], all[0]);
    }
}

fn pipeline_statement_cache(ctx: &Ctx) {
    let sp = space(ctx);
    let mut c = connect(&sp.url);
    let count = "SELECT COUNT(*) FROM pg_prepared_statements";
    for i in 0..4 {
        if i % 2 == 1 {
            c.begin(false).unwrap();
            c.query("SELECT 1", &[]).unwrap();
        }
        let good = format!("SELECT {i} AS prepared_before_error");
        let err = c.query_pipeline(&[(&good, &[]), ("SELECT FROM", &[])]).unwrap_err();
        assert_eq!(sqlstate(&err), Some("42601"));
        c.rollback().unwrap();
        let server = one(&mut c, count);
        assert_eq!(server, Val::Int(c.cached_statements() as i64), "prepared prefix leaked after error");
    }
    let sqls: Vec<_> = (0..300).map(|i| format!("SELECT {i} AS in_pipeline")).collect();
    let queries: Vec<_> = sqls.iter().map(|sql| (sql.as_str(), &[][..])).collect();
    let results = c.query_pipeline(&queries).unwrap();
    assert_eq!(results.len(), sqls.len());
    assert_eq!(results[299], vec![vec![Val::Int(299)]]);
    assert!(c.cached_statements() <= 256, "retained {} prepared statements", c.cached_statements());
    let server = one(&mut c, count);
    assert_eq!(server, Val::Int(c.cached_statements() as i64));
}

fn distributed_ratelimit(ctx: &Ctx) {
    let sp = space(ctx);
    let mut r1 = connect(&sp.url);
    let mut r2 = connect(&sp.url);
    kumi_rt::sysschema::install(&mut r1, Dialect::Postgres).unwrap();
    let limit = kumi_rt::ratelimit::parse("3/minute per address").unwrap();
    let who = kumi_rt::ratelimit::Who::Addr("198.51.100.42".parse().unwrap());
    let base = 1_800_000_000_000i64;

    // Two independent connections (simulating two replicas) share one exact atomic counter.
    assert_eq!(kumi_rt::ratelimit::check_db(&mut r1, "api/lookup", &limit, &who, base + 100).unwrap(), Ok(()));
    assert_eq!(kumi_rt::ratelimit::check_db(&mut r2, "api/lookup", &limit, &who, base + 200).unwrap(), Ok(()));
    assert_eq!(kumi_rt::ratelimit::check_db(&mut r1, "api/lookup", &limit, &who, base + 300).unwrap(), Ok(()));
    // 4th call from replica 2 is refused with Retry-After.
    assert_eq!(kumi_rt::ratelimit::check_db(&mut r2, "api/lookup", &limit, &who, base + 58_500).unwrap(), Err(2));
    // Next minute resets across both replicas.
    assert_eq!(kumi_rt::ratelimit::check_db(&mut r2, "api/lookup", &limit, &who, base + 60_000).unwrap(), Ok(()));
    // Sweep removes expired windows cleanly.
    let swept = kumi_rt::worker::sweep_finished(&mut r1, Dialect::Postgres, base + 300_000).unwrap();
    assert_eq!(swept, 1);
}

// ---------------------------------------------------------------- the test

fn job_concurrency_and_multistep(ctx: &Ctx) {
    let sp = space(ctx);
    let mut c1 = connect(&sp.url);
    let mut c2 = connect(&sp.url);
    kumi_rt::sysschema::install(&mut c1, Dialect::Postgres).unwrap();
    // Enqueue 2 jobs for team 1 (conc_limit = 1) and 1 job for team 2 (conc_limit = 1).
    let a1 = c1
        .insert(
            "INSERT INTO kumi_jobs (script, payload, run_at_ms, conc_key, conc_limit, max_attempts, step) \
             VALUES ('sync/team', '{\"team_id\":1}', 0, '1', 1, 3, 'fetch') RETURNING id",
            &[],
        )
        .unwrap();
    let a2 = c1
        .insert(
            "INSERT INTO kumi_jobs (script, payload, run_at_ms, conc_key, conc_limit, max_attempts, step) \
             VALUES ('sync/team', '{\"team_id\":1}', 0, '1', 1, 3, 'fetch') RETURNING id",
            &[],
        )
        .unwrap();
    let b1 = c1
        .insert(
            "INSERT INTO kumi_jobs (script, payload, run_at_ms, conc_key, conc_limit, max_attempts, step) \
             VALUES ('sync/team', '{\"team_id\":2}', 0, '2', 1, 3, 'fetch') RETURNING id",
            &[],
        )
        .unwrap();
    // Two workers claiming concurrently on PostgreSQL: worker 1 claims a1, worker 2 skips a2 and claims b1.
    let w1 = kumi_rt::worker::claim_jobs(&mut c1, Dialect::Postgres, 1_000, "pg-w1", 1).unwrap();
    assert_eq!(w1.len(), 1);
    assert_eq!(w1[0].id, a1);
    assert_eq!(w1[0].step.as_deref(), Some("fetch"));
    assert_eq!(w1[0].max_attempts, Some(3));
    assert_eq!(w1[0].conc_key.as_deref(), Some("1"));
    assert_eq!(w1[0].conc_limit, Some(1));

    let w2 = kumi_rt::worker::claim_jobs(&mut c2, Dialect::Postgres, 1_000, "pg-w2", 1).unwrap();
    assert_eq!(w2.len(), 1);
    assert_eq!(w2[0].id, b1, "worker 2 must skip a2 while team 1 is at concurrency limit 1");

    // Neither worker can claim a2 while a1 is still in-flight.
    assert!(kumi_rt::worker::claim_jobs(&mut c2, Dialect::Postgres, 1_000, "pg-w2", 1).unwrap().is_empty());

    // Simulate a1 completing step 'fetch' and enqueueing continuation step 'enrich' in the same transaction.
    let _active = kumi_rt::run::enter_active_job(kumi_rt::run::ActiveJob {
        script: "sync/team",
        payload: w1[0].payload.clone(),
        dedupe_key: w1[0].dedupe_key.clone(),
        attempt: w1[0].attempts + 1,
        step: w1[0].step.clone(),
        max_attempts: w1[0].max_attempts,
        conc_key: w1[0].conc_key.clone(),
        conc_limit: w1[0].conc_limit,
        started: Some(std::time::Instant::now()),
    });
    let mut js = kumi_rt::run::JobSteps::for_call(&["fetch", "enrich"]);
    assert_eq!(js.current(), "fetch");
    assert!(js.advance(0));
    let (next, delay) = js.next.unwrap();
    let cont = kumi_rt::run::continuation_job("sync/team", &next, delay).unwrap();
    c1.begin(true).unwrap();
    let mut env =
        kumi_rt::run::Env { conn: &mut c1, now_ms: 2_000, seed: 1, job: Some(a1), body: &[], meta: None, cookies: &[], api_key: None, auth_refused: None };
    kumi_rt::run::finish(&mut env, &kumi_rt::run::Effects { jobs: vec![cont], ..Default::default() }).unwrap();

    // Now a1 is done; a2 is next in id order, then the continuation row with step='enrich'.
    let w3 = kumi_rt::worker::claim_jobs(&mut c2, Dialect::Postgres, 2_000, "pg-w2", 1).unwrap();
    assert_eq!(w3.len(), 1);
    assert_eq!(w3[0].id, a2);
    c2.exec("UPDATE kumi_jobs SET done_ms = 2500 WHERE id = ?1", &[Val::Int(a2)]).unwrap();
    let w4 = kumi_rt::worker::claim_jobs(&mut c2, Dialect::Postgres, 3_000, "pg-w2", 1).unwrap();
    assert_eq!(w4.len(), 1);
    assert_eq!(w4[0].step.as_deref(), Some("enrich"));
    assert_eq!(w4[0].conc_key.as_deref(), Some("1"));
    assert_eq!(w4[0].conc_limit, Some(1));
    assert_eq!(w4[0].max_attempts, Some(3));
}

fn non_superuser_reset_preserves_relfilenodes(ctx: &Ctx) {
    // Create a non-superuser role with CREATE on database, matching how kumi tests PostgreSQL apps.
    let mut admin = connect(&ctx.url);
    let base = Config::parse(&ctx.url).unwrap();
    let _ = admin.batch("DROP ROLE IF EXISTS kumi_nonsu_reset");
    admin
        .batch(&format!(
            "CREATE ROLE kumi_nonsu_reset LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE; GRANT CREATE ON DATABASE \"{}\" TO kumi_nonsu_reset",
            base.database
        ))
        .unwrap();
    let role_url = format!("postgres://kumi_nonsu_reset@{}:{}/{}?auth=any", base.host, base.port, base.database);

    let schema = "CREATE TABLE orgs (id BIGINT GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY, name TEXT NOT NULL);\n\
                  CREATE TABLE members (id BIGINT GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY, org_id BIGINT NOT NULL REFERENCES orgs(id), email TEXT NOT NULL);\n\
                  CREATE TABLE unused_tbl (id BIGINT GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY, note TEXT NOT NULL);";

    kumi_rt::test::set_pg_url(Some(role_url));
    let mut db1 = kumi_rt::test::TestDb::open("postgres", schema);
    let org_id = db1.int("INSERT INTO orgs (name) VALUES ('Acme') RETURNING id");
    assert_eq!(org_id, 1);
    db1.seed(&format!("INSERT INTO members (org_id, email) VALUES ({org_id}, 'a@acme.test');"));
    let nodes = |db: &mut kumi_rt::test::TestDb| {
        (
            db.int("SELECT relfilenode::bigint FROM pg_class WHERE relnamespace = current_schema()::regnamespace AND relname = 'orgs'"),
            db.int("SELECT relfilenode::bigint FROM pg_class WHERE relnamespace = current_schema()::regnamespace AND relname = 'members'"),
            db.int("SELECT relfilenode::bigint FROM pg_class WHERE relnamespace = current_schema()::regnamespace AND relname = 'unused_tbl'"),
        )
    };
    let before = nodes(&mut db1);
    drop(db1);

    // Reopen twice: must empty parent+child tables, restart sequences to 1, and allocate ZERO new relfilenode files.
    for _ in 0..2 {
        let mut db = kumi_rt::test::TestDb::open("postgres", schema);
        assert_eq!(db.int("SELECT COUNT(*) FROM orgs"), 0);
        assert_eq!(db.int("SELECT COUNT(*) FROM members"), 0);
        assert_eq!(nodes(&mut db), before, "non-superuser reset must not allocate new relfilenodes via TRUNCATE");
        let next_id = db.int("INSERT INTO orgs (name) VALUES ('Beta') RETURNING id");
        assert_eq!(next_id, 1, "sequence must restart to 1 after reset");
        db.seed("INSERT INTO members (org_id, email) VALUES (1, 'b@beta.test');");
    }
    kumi_rt::test::set_pg_url(None);
}

/// A test seed that drops a table (or a pre-existing pooled schema corrupted by external DDL)
/// must never trap `TestDb::open("postgres", ...)` in an infinite reclaim loop.
fn test_db_recovers_from_ddl_seed_and_corrupted_schema(ctx: &Ctx) {
    let schema = "CREATE TABLE drop_rec_items (id BIGINT GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY, name TEXT NOT NULL);\n\
                  CREATE TABLE drop_rec_optional (id BIGINT GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY, label TEXT NOT NULL);";
    kumi_rt::test::set_pg_url(Some(ctx.url.clone()));

    // 1. Seed with `DROP TABLE` via `seed_from` (including a dropped table that owns a sequence).
    {
        let mut db = kumi_rt::test::TestDb::open("postgres", schema);
        db.seed_from("ddl example", "INSERT INTO drop_rec_items (name) VALUES ('a'); DROP TABLE drop_rec_optional;");
        assert_eq!(db.int("SELECT COUNT(*) FROM drop_rec_items"), 1);
    }
    {
        let mut db = kumi_rt::test::TestDb::open("postgres", schema);
        assert_eq!(db.int("SELECT COUNT(*) FROM drop_rec_items"), 0);
        assert_eq!(db.int("SELECT COUNT(*) FROM drop_rec_optional"), 0);
    }

    // 2. Simulate an already-corrupted pooled schema (bypassing `seed` via raw `conn.batch`,
    //    matching a schema left behind by a crashed or older process). The next `open` must
    //    detect `empty()` failure, drop that schema while holding its lock, and build a fresh one.
    let corrupted_name = {
        let mut db = kumi_rt::test::TestDb::open("postgres", schema);
        let name = db.text("SELECT current_schema()::text");
        db.conn.batch("DROP TABLE drop_rec_optional;").unwrap();
        name
    };
    let started = Instant::now();
    {
        let mut db = kumi_rt::test::TestDb::open("postgres", schema);
        let fresh_name = db.text("SELECT current_schema()::text");
        assert_ne!(fresh_name, corrupted_name, "corrupted schema must be dropped and replaced");
        assert_eq!(db.int("SELECT COUNT(*) FROM drop_rec_optional"), 0);
    }
    assert!(started.elapsed() < Duration::from_secs(10), "recovery took too long: {:?}", started.elapsed());

    // Verify the corrupted schema is actually gone from pg_namespace.
    let mut admin = connect(&ctx.url);
    assert_eq!(
        one(&mut admin, &format!("SELECT COUNT(*) FROM pg_namespace WHERE nspname = '{}'", corrupted_name.replace('\'', "''"))),
        Val::Int(0),
        "corrupted schema `{corrupted_name}` was left behind in pg_namespace"
    );

    // 3. Concurrent multi-thread pool stress (8 threads > MAX_CREATED = 4) exercising
    //    `pg::another` -> `take()` handoff and `restart()` under contention without deadlocking.
    let parallel_started = Instant::now();
    std::thread::scope(|scope| {
        for tid in 0..8 {
            scope.spawn(move || {
                let mut db = kumi_rt::test::TestDb::open("postgres", schema);
                for round in 0..4 {
                    if round > 0 {
                        db.restart("postgres", schema);
                    }
                    db.seed(&format!("INSERT INTO drop_rec_items (name) VALUES ('t{tid}_{round}');"));
                    assert_eq!(db.int("SELECT COUNT(*) FROM drop_rec_items"), 1);
                }
            });
        }
    });
    assert!(parallel_started.elapsed() < Duration::from_secs(15), "parallel pool took too long: {:?}", parallel_started.elapsed());
    kumi_rt::test::set_pg_url(None);
}

const CASES: &[(&str, fn(&Ctx))] = &[
    ("type_mapping", type_mapping),
    ("nulls_and_parameters", nulls_and_parameters),
    ("parameter_rewrite", parameter_rewrite),
    ("transactions", transactions),
    ("insert_returns_the_id", insert_returns_the_id),
    ("statement_cache", statement_cache),
    ("errors_carry_the_sqlstate", errors_carry_the_sqlstate),
    ("serialization_failure_and_deadlock", serialization_failure_and_deadlock),
    ("password_authentication", password_authentication),
    ("broken_connection", broken_connection),
    ("setup_flush_finish", setup_flush_finish),
    ("listen_notify", listen_notify),
    ("private_test_connection", private_test_connection),
    ("served_over_http", served_over_http),
    ("job_concurrency_and_multistep", job_concurrency_and_multistep),
    ("query_pipeline", query_pipeline),
    ("custom_plan_after_a_migration", custom_plan_after_a_migration),
    ("pipeline_statement_cache", pipeline_statement_cache),
    ("distributed_ratelimit", distributed_ratelimit),
    ("non_superuser_reset_preserves_relfilenodes", non_superuser_reset_preserves_relfilenodes),
    ("test_db_recovers_from_ddl_seed_and_corrupted_schema", test_db_recovers_from_ddl_seed_and_corrupted_schema),
];

#[test]
fn postgres() {
    let Some(trust) = Trust::start("trust") else { return };
    let bin = match one(&mut connect(&trust.url), "SELECT setting FROM pg_config WHERE name = 'BINDIR'") {
        Val::Text(s) => PathBuf::from(s),
        other => panic!("pg_config has no BINDIR: {other:?}"),
    };
    let ctx = Ctx { url: trust.url.clone(), passwords: Passwords::start(&bin) };
    let only = std::env::var("KUMI_PG_CASE").ok();
    let mut failed = Vec::new();
    let mut ran = 0;
    for (name, case) in CASES {
        if only.as_ref().is_some_and(|f| !name.contains(f.as_str())) {
            continue;
        }
        let started = Instant::now();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| case(&ctx)));
        ran += 1;
        println!("postgres case {name} ... {} ({} ms)", if result.is_ok() { "ok" } else { "FAILED" }, started.elapsed().as_millis());
        if result.is_err() {
            failed.push(*name);
        }
    }
    // Nothing may be left behind in the database.
    let left = one(&mut connect(&ctx.url), "SELECT COUNT(*) FROM pg_namespace WHERE nspname LIKE 'case_%' OR nspname LIKE 'kumi_test_%'");
    drop(ctx);
    drop(trust);
    assert!(failed.is_empty(), "failed cases: {failed:?}");
    assert!(ran > 0, "KUMI_PG_CASE matched no case");
    assert_eq!(left, Val::Int(0), "schemas left behind");
    println!("postgres: {ran} cases passed");
}

/// Point selects on one connection, next to `pgbench` doing the same through libpq.
/// Both are measured in alternating rounds and the best round of each is printed, so that
/// other work on the machine disturbs the comparison as little as possible.
#[test]
#[ignore = "a measurement, not a check: run it with --release --ignored --nocapture"]
fn speed() {
    let Some(trust) = Trust::start("speed") else { return };
    let mut c = connect(&trust.url);
    c.batch("CREATE TABLE speed_kv (id INT PRIMARY KEY, v TEXT NOT NULL); INSERT INTO speed_kv SELECT g, 'value ' || g FROM generate_series(1, 1000) g; ANALYZE speed_kv").unwrap();
    let bin = match one(&mut c, "SELECT setting FROM pg_config WHERE name = 'BINDIR'") {
        Val::Text(s) => PathBuf::from(s),
        other => panic!("{other:?}"),
    };
    let file = tmpkit::own(std::env::temp_dir().join(format!("kumi-pg-speed-{}.sql", std::process::id())));
    std::fs::write(&file, "\\set id random(1, 1000)\nSELECT v FROM speed_kv WHERE id = :id;\n").unwrap();
    let pgbench = |mode: &str| -> Option<f64> {
        let out = Command::new(bin.join("pgbench"))
            .args(["-n", "-h", "127.0.0.1", "-U", "kumi", "-c", "1", "-j", "1", "-T", "2", "-M", mode, "-f"])
            .arg(&file)
            .args(["-p", &trust.port.to_string(), "kumi"])
            .output()
            .ok()?;
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        text.lines().find_map(|l| l.strip_prefix("tps = ")).and_then(|l| l.split(' ').next()).and_then(|n| n.parse().ok())
    };
    let sql = "SELECT v FROM speed_kv WHERE id = ?1";
    let n = 20_000i64;
    // best of: our autocommit selects, our begin + select + commit, pgbench prepared, pgbench simple
    let mut best = [0f64; 4];
    for _ in 0..5 {
        let started = Instant::now();
        for i in 0..n {
            assert_eq!(c.query(sql, &[Val::Int(i % 1000 + 1)]).unwrap().len(), 1);
        }
        best[0] = best[0].max(n as f64 / started.elapsed().as_secs_f64());
        let started = Instant::now();
        for i in 0..n / 2 {
            c.begin(false).unwrap();
            c.query(sql, &[Val::Int(i % 1000 + 1)]).unwrap();
            c.commit().unwrap();
        }
        best[1] = best[1].max((n / 2) as f64 / started.elapsed().as_secs_f64());
        best[2] = best[2].max(pgbench("prepared").unwrap_or(0.0));
        best[3] = best[3].max(pgbench("simple").unwrap_or(0.0));
    }
    let _ = std::fs::remove_file(&file);

    // What the notify trigger costs a writer: single-row inserts, each its own transaction,
    // into a table nobody watches and into one with a watched column and a listener attached.
    c.batch("CREATE TABLE speed_plain (id BIGINT GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY, owner_id BIGINT NOT NULL, body TEXT NOT NULL); CREATE TABLE speed_watched (LIKE speed_plain INCLUDING ALL)").unwrap();
    let (_backend, rx) = listener(&trust.url, &[("speed_watched", &["owner_id"])]);
    let mut writes = [0f64; 2];
    for _ in 0..3 {
        for (i, table) in ["speed_plain", "speed_watched"].iter().enumerate() {
            let sql = format!("INSERT INTO {table} (owner_id, body) VALUES (?1, ?2) RETURNING id");
            let started = Instant::now();
            for k in 0..5000 {
                c.begin(true).unwrap();
                c.insert(&sql, &[Val::Int(k % 50), t("a note of ordinary length")]).unwrap();
                c.commit().unwrap();
            }
            writes[i] = writes[i].max(5000.0 / started.elapsed().as_secs_f64());
        }
    }
    let mut published = 0;
    while let Ok(topics) = rx.recv_timeout(Duration::from_millis(300)) {
        published += topics.len();
    }

    // What a private test connection costs: schema, system tables, a small app schema, drop.
    let schema = "CREATE TABLE a (id BIGINT GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY, name TEXT NOT NULL); CREATE TABLE b (id BIGINT GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY, a_id BIGINT NOT NULL REFERENCES a (id), n BIGINT NOT NULL); CREATE INDEX b_a ON b (a_id);";
    let started = Instant::now();
    for _ in 0..50 {
        drop(postgres::test_conn_at(&trust.url, schema));
    }
    let per_test = started.elapsed().as_secs_f64() * 1000.0 / 50.0;

    println!("best of 5 rounds, one connection, a server on the same machine:");
    println!("  kumi driver, point select by primary key:        {:>7.0} per second", best[0]);
    println!("  pgbench (libpq), the same select, -M prepared:     {:>7.0} per second", best[2]);
    println!("  pgbench (libpq), the same select, -M simple:       {:>7.0} per second", best[3]);
    println!("  kumi driver, begin + select + commit:            {:>7.0} transactions per second", best[1]);
    println!("  insert in its own transaction, table not watched:  {:>7.0} per second", writes[0]);
    println!("  the same with the notify trigger and a listener:   {:>7.0} per second ({published} topics published)", writes[1]);
    println!("  a private test connection, created and dropped:    {per_test:>7.1} ms");
}
