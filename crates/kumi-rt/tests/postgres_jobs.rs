//! What several server processes on one PostgreSQL database rely on, against a real server:
//! a job is claimed by one worker however many reach for it, a run holds its queue row from
//! its first statement, a dead worker's claim is released once and counted, a read
//! transaction cannot write, a collision is remembered by the connection, and sequences
//! follow the ids a migration or a seed gave.
//!
//! One test function starts a throwaway cluster with `scripts/dev-postgres.sh`, runs every
//! case, and removes it. Skipped, saying so, when PostgreSQL is not installed.
//!
//!   cargo test -p kumi-rt --test postgres_jobs -- --nocapture
// Tables of cases pair a name with a function; a type alias for each would hide what a row is.
#![allow(clippy::type_complexity)]
#[path = "../../kumi/tests/tmpkit/mod.rs"]
mod tmpkit;
use kumi_rt::db::{Conn, DbError, Dialect, Val};
use kumi_rt::postgres::{self, Config, PgConn, retryable, sqlstate};
use kumi_rt::run::{Effects, Env, NOT_WAITING, finish, retry_call};
use kumi_rt::worker::{Claimed, JOB_CLAIM_MS, claim_job, fail_job, release_stale_jobs};
use std::collections::BTreeSet;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Command;

const D: Dialect = Dialect::Postgres;

struct Cluster {
    port: u16,
    dir: PathBuf,
    url: String,
}

fn script() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/dev-postgres.sh")
}

impl Cluster {
    fn start() -> Option<Cluster> {
        let dir = tmpkit::own(std::env::temp_dir().join(format!("kumi-pg-jobs-{}", std::process::id())));
        // PostgreSQL has to be told its port: one that was free a moment ago, and another
        // when somebody else took it first.
        let free_port = || TcpListener::bind(("127.0.0.1", 0)).and_then(|l| l.local_addr()).map(|a| a.port()).expect("a free port");
        let (mut port, mut tries) = (free_port(), 1);
        let out = loop {
            let out =
                Command::new("bash").arg(script()).arg("start").arg(port.to_string()).env("KUMI_PG_DIR", &dir).output().expect("run scripts/dev-postgres.sh");
            let err = String::from_utf8_lossy(&out.stderr);
            if !out.status.success() && err.contains("no PostgreSQL found") {
                println!("skipped: PostgreSQL is not installed, so claims were not tested against a server");
                return None;
            }
            if out.status.success() || tries == 5 {
                assert!(out.status.success(), "scripts/dev-postgres.sh start failed: {err}");
                break out;
            }
            (port, tries) = (free_port(), tries + 1);
        };
        let url = String::from_utf8_lossy(&out.stdout).lines().last().unwrap_or_default().trim().to_string();
        Some(Cluster { port, dir, url })
    }

    /// A new schema with the runtime's tables. Returns the URL that works in it.
    fn space(&self, name: &str) -> String {
        let url = format!("{}?options=-c%20search_path%3D{name}", self.url);
        let mut c = PgConn::connect(&Config::parse(&self.url).unwrap()).unwrap();
        c.batch(&format!("CREATE SCHEMA {name}")).unwrap();
        connect(&url).batch(&kumi_rt::sysschema::system_schema(D)).unwrap();
        url
    }
}

impl Drop for Cluster {
    fn drop(&mut self) {
        let _ = Command::new("bash").arg(script()).arg("rm").arg(self.port.to_string()).env("KUMI_PG_DIR", &self.dir).output();
    }
}

fn connect(url: &str) -> PgConn {
    PgConn::connect(&Config::parse(url).unwrap()).unwrap()
}

fn int(c: &mut dyn Conn, sql: &str) -> i64 {
    match c.query(sql, &[]).unwrap_or_else(|e| panic!("{sql}: {e}")).first().and_then(|r| r.first()) {
        Some(Val::Int(n)) => *n,
        other => panic!("{sql}: {other:?}"),
    }
}

fn job(c: &mut dyn Conn, run_at: i64) -> i64 {
    c.insert("INSERT INTO kumi_jobs (script, payload, run_at_ms) VALUES ('a/job', '{}', ?1) RETURNING id", &[Val::Int(run_at)]).unwrap()
}

/// Eight workers reach for the same three hundred jobs at once. Each job goes to exactly one.
fn many_workers_claim_each_job_once(cluster: &Cluster) {
    let url = cluster.space("claims");
    let mut c = connect(&url);
    c.batch("INSERT INTO kumi_jobs (script, payload, run_at_ms) SELECT 'a/job', '{}', g FROM generate_series(1, 300) g").unwrap();
    let workers: Vec<_> = (0..8)
        .map(|w| {
            let url = url.clone();
            std::thread::spawn(move || {
                let mut c = connect(&url);
                let mut got = Vec::new();
                let mut n = 0;
                loop {
                    n += 1;
                    match claim_job(&mut c, D, 1000, &format!("w{w}-{n}")).unwrap() {
                        Some(j) => got.push(j.id),
                        // Rows another worker was in the middle of claiming are passed over, not
                        // waited for: look once more before believing that nothing is left.
                        None if int(&mut c, "SELECT COUNT(*) FROM kumi_jobs WHERE claimed_ms IS NULL") > 0 => {}
                        None => return got,
                    }
                }
            })
        })
        .collect();
    let all: Vec<i64> = workers.into_iter().flat_map(|w| w.join().unwrap()).collect();
    let distinct: BTreeSet<i64> = all.iter().copied().collect();
    assert_eq!((all.len(), distinct.len()), (300, 300), "every job claimed, none twice");
    assert_eq!(int(&mut c, "SELECT COUNT(DISTINCT claimed_by) FROM kumi_jobs"), 300);
}

/// From the first statement of its transaction a run holds its queue row: no other worker can
/// take the job or release its claim, however old the claim is, and nobody waits for it.
fn a_run_holds_its_row(cluster: &Cluster) {
    let url = cluster.space("held");
    let (mut a, mut b) = (connect(&url), connect(&url));
    a.batch("CREATE TABLE work (id BIGINT PRIMARY KEY)").unwrap();
    let id = job(&mut a, 0);
    let other = job(&mut a, 1);
    let claimed = claim_job(&mut a, D, 10, "a-1").unwrap().unwrap();
    assert_eq!(claimed.id, id);
    {
        let mut on = Claimed::new(&mut a, id, "a-1");
        // A job that declares no writes still gets a write transaction.
        on.begin(false).unwrap();
        on.exec("INSERT INTO work (id) VALUES (1)", &[]).unwrap();
        // Hours later by the other worker's clock: the claim looks dead, the row is held.
        let far = 10 + 1000 * JOB_CLAIM_MS;
        assert_eq!(release_stale_jobs(&mut b, D, far).unwrap(), 0, "a claim whose run holds the row is not released");
        // The other worker takes the next job instead of waiting for this one.
        assert_eq!(claim_job(&mut b, D, far, "b-1").unwrap().map(|j| j.id), Some(other));
        assert_eq!(claim_job(&mut b, D, far, "b-2").unwrap(), None);
        finish(
            &mut Env { conn: &mut on, now_ms: 20, seed: 1, job: Some(id), body: &[], meta: None, cookies: &[], api_key: None, auth_refused: None },
            &Effects::default(),
        )
        .unwrap();
    }
    assert_eq!(
        b.query("SELECT done_ms, claimed_by, attempts FROM kumi_jobs WHERE id = ?1", &[Val::Int(id)]).unwrap(),
        vec![vec![Val::Int(20), Val::Null, Val::Int(0)]]
    );
    assert_eq!(int(&mut b, "SELECT COUNT(*) FROM work"), 1);
    // Done is done: marking it again fails the transaction that tried.
    b.begin(true).unwrap();
    b.exec("INSERT INTO work (id) VALUES (2)", &[]).unwrap();
    let e = finish(
        &mut Env { conn: &mut b, now_ms: 30, seed: 2, job: Some(id), body: &[], meta: None, cookies: &[], api_key: None, auth_refused: None },
        &Effects::default(),
    )
    .unwrap_err();
    assert!(e.0.starts_with(NOT_WAITING) && !retryable(&e), "{e}");
    b.rollback().unwrap();
    assert_eq!(int(&mut b, "SELECT COUNT(*) FROM work"), 1);
}

/// A worker is stopped by the database in the middle of a job, and while it gets ready to run
/// again its claim is taken over. The second attempt must not run the body: the job's writes
/// would exist twice.
fn a_retry_does_not_turn_a_lost_claim_into_a_second_run(cluster: &Cluster) {
    let url = cluster.space("lost");
    let (mut a, mut b) = (connect(&url), connect(&url));
    a.batch("CREATE TABLE work (id BIGINT GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY, who TEXT NOT NULL)").unwrap();
    let id = job(&mut a, 0);
    let claimed = claim_job(&mut a, D, 10, "a-1").unwrap().unwrap();
    // First attempt: begins, writes, and is stopped (here: simply rolled back, as after SQLSTATE 40001).
    {
        let mut on = Claimed::new(&mut a, id, "a-1");
        on.begin(true).unwrap();
        on.exec("INSERT INTO work (who) VALUES ('a')", &[]).unwrap();
        on.rollback().unwrap();
    }
    // Meanwhile the claim has stood too long (a long job), and another worker takes the job over.
    assert_eq!(release_stale_jobs(&mut b, D, 10 + JOB_CLAIM_MS).unwrap(), 1);
    let taken = claim_job(&mut b, D, 10 + JOB_CLAIM_MS, "b-1").unwrap().unwrap();
    assert_eq!((taken.id, taken.attempts), (id, 1));
    let mut on_b = Claimed::new(&mut b, id, "b-1");
    on_b.begin(true).unwrap();
    on_b.exec("INSERT INTO work (who) VALUES ('b')", &[]).unwrap();
    // The first worker's second attempt arrives while the other's run holds the row.
    let second = std::thread::spawn(move || {
        let mut on = Claimed::new(&mut a, id, "a-1");
        let began = on.begin(true);
        let lost = on.lost;
        // What the generated call does when `begin` fails: it returns the error. No body runs.
        let failed = fail_job(&mut a, D, &claimed, "a-1", "x", 99).unwrap();
        (began, lost, failed, a)
    });
    std::thread::sleep(std::time::Duration::from_millis(300));
    finish(
        &mut Env { conn: &mut on_b, now_ms: 50, seed: 1, job: Some(id), body: &[], meta: None, cookies: &[], api_key: None, auth_refused: None },
        &Effects::default(),
    )
    .unwrap();
    let (began, lost, counted, mut a) = second.join().unwrap();
    let e = began.unwrap_err();
    assert!(lost && e.0.starts_with(NOT_WAITING) && !retryable(&e), "the second attempt must be refused, finally: {e}");
    assert!(!counted, "a run that never was is not a failed attempt");
    // The connection is usable and outside a transaction.
    a.begin(true).unwrap();
    a.rollback().unwrap();
    assert_eq!(a.query("SELECT who FROM work", &[]).unwrap(), vec![vec![Val::Text("b".into())]], "the job's write exists once, from the worker that owns it");
    assert_eq!(a.query("SELECT attempts, done_ms FROM kumi_jobs", &[]).unwrap(), vec![vec![Val::Int(1), Val::Int(50)]]);
}

/// `begin(false)` opens a transaction the server itself keeps from writing.
fn a_read_transaction_cannot_write(cluster: &Cluster) {
    let url = cluster.space("readonly");
    let mut c = connect(&url);
    c.batch("CREATE TABLE notes (id BIGINT PRIMARY KEY); CREATE FUNCTION sneak() RETURNS bigint LANGUAGE sql AS 'INSERT INTO notes VALUES (7) RETURNING id'; CREATE SEQUENCE s").unwrap();
    for sql in ["INSERT INTO notes VALUES (1)", "SELECT sneak()", "SELECT nextval('s')", "DELETE FROM notes"] {
        c.begin(false).unwrap();
        let e = c.query(sql, &[]).unwrap_err();
        assert_eq!(sqlstate(&e), Some("25006"), "`{sql}` in a read transaction: {e}");
        c.rollback().unwrap();
    }
    // It still reads, at one moment.
    c.begin(false).unwrap();
    assert_eq!(int(&mut c, "SELECT COUNT(*) FROM notes"), 0);
    assert_eq!(c.query("SHOW transaction_read_only", &[]).unwrap(), vec![vec![Val::Text("on".into())]]);
    c.commit().unwrap();
    // A write transaction is what it was.
    c.begin(true).unwrap();
    assert_eq!(int(&mut c, "SELECT sneak()"), 7);
    c.commit().unwrap();
    assert_eq!(int(&mut c, "SELECT COUNT(*) FROM notes"), 1);
}

/// A statement the database stopped for colliding is remembered by the connection, so a call
/// whose body turned that failure into an error of its own still runs again.
fn the_connection_remembers_a_collision(cluster: &Cluster) {
    let url = cluster.space("stopped");
    let (mut a, mut b) = (connect(&url), connect(&url));
    a.batch("CREATE TABLE acct (id BIGINT PRIMARY KEY, n BIGINT NOT NULL); INSERT INTO acct VALUES (1, 100)").unwrap();
    a.begin(true).unwrap();
    assert_eq!(int(&mut a, "SELECT n FROM acct WHERE id = 1"), 100);
    b.exec("UPDATE acct SET n = n + 1 WHERE id = 1", &[]).unwrap();
    // The script's insert-or-update is refused: the row changed after its transaction began.
    let e = a.exec("UPDATE acct SET n = n - 30 WHERE id = 1", &[]).unwrap_err();
    assert_eq!(sqlstate(&e), Some("40001"));
    // The body reports it as something else ("insufficient funds", "email taken"), and the call rolls back.
    a.rollback().unwrap();
    let mut attempt = 0;
    assert!(retry_call(&mut a, None, &mut attempt), "the call must run again although the body returned no database error");
    assert_eq!(attempt, 1);
    // Asked once. The next transaction starts with a clean slate.
    assert!(a.take_stopped().is_none());
    a.begin(true).unwrap();
    a.exec("UPDATE acct SET n = n - 30 WHERE id = 1", &[]).unwrap();
    a.commit().unwrap();
    assert!(!retry_call(&mut a, None, &mut attempt));
    assert_eq!(int(&mut a, "SELECT n FROM acct WHERE id = 1"), 71);
    // An error that is the script's own business is not a reason to run again.
    a.begin(true).unwrap();
    let dup = a.exec("INSERT INTO acct VALUES (1, 5)", &[]).unwrap_err();
    assert_eq!(sqlstate(&dup), Some("23505"));
    a.rollback().unwrap();
    assert!(!retry_call(&mut a, Some(&dup), &mut attempt));
    // A database error that is a collision still is, as before.
    assert!(retry_call(&mut a, Some(&DbError("SQLSTATE 40P01: deadlock detected".into())), &mut attempt));
    // So is a cached statement that went stale under a migration in another process.
    assert!(postgres::rerun(&DbError("SQLSTATE 0A000: cached plan must not change result type".into())));
    assert!(!postgres::rerun(&DbError("SQLSTATE 0A000: something else is not supported".into())));
}

/// Rows that came with ids of their own (a seed, a migration that copies a table) leave the
/// sequence behind; `sync_sequences` moves it, also past odd ids, never back.
fn sequences_follow_the_ids_that_rows_brought(cluster: &Cluster) {
    let url = cluster.space("seq");
    let mut c = connect(&url);
    c.batch(
        "CREATE TABLE a (id BIGINT GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY, v TEXT);
         CREATE TABLE zero (id BIGINT GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY, v TEXT);
         CREATE TABLE used (id BIGSERIAL PRIMARY KEY, v TEXT);
         INSERT INTO a (id, v) VALUES (1, 'x'), (2, 'y'), (40, 'z');
         INSERT INTO zero (id, v) VALUES (0, 'none'), (-5, 'below');
         INSERT INTO used (v) VALUES ('one'), ('two'), ('three');
         DELETE FROM used WHERE id > 1;",
    )
    .unwrap();
    // A table whose highest id is 0 or negative used to make this fail (setval to 0 is out of bounds).
    postgres::sync_sequences(&mut c).unwrap();
    assert_eq!(c.insert("INSERT INTO a (v) VALUES ('next') RETURNING id", &[]).unwrap(), 41);
    assert_eq!(c.insert("INSERT INTO zero (v) VALUES ('first') RETURNING id", &[]).unwrap(), 1);
    // Never back: ids 2 and 3 were handed out once and are not handed out again.
    assert_eq!(c.insert("INSERT INTO used (v) VALUES ('four') RETURNING id", &[]).unwrap(), 4);
    postgres::sync_sequences(&mut c).unwrap();
    assert_eq!(c.insert("INSERT INTO a (v) VALUES ('after') RETURNING id", &[]).unwrap(), 42);
}

/// Text that is not UTF-8 (possible in a database whose encoding is SQL_ASCII) is not handed
/// to a script repaired: the read fails. PostgreSQL itself refuses to send such bytes to a
/// session that asked for UTF-8 (SQLSTATE 22021); the driver, which once replaced what it
/// could not decode, now has no such path either.
fn text_that_is_not_utf8_is_refused(cluster: &Cluster) {
    let mut c = connect(&cluster.url);
    c.batch("CREATE DATABASE raw ENCODING 'SQL_ASCII' TEMPLATE template0 LC_COLLATE 'C' LC_CTYPE 'C'").unwrap();
    let mut raw = connect(&format!("{}/raw", cluster.url.rsplit_once('/').unwrap().0));
    raw.batch("CREATE TABLE t (id BIGINT PRIMARY KEY, v TEXT); INSERT INTO t VALUES (1, 'plain'), (2, E'caf\\351')").unwrap();
    assert_eq!(raw.query("SELECT v FROM t WHERE id = 1", &[]).unwrap(), vec![vec![Val::Text("plain".into())]]);
    let e = raw.query("SELECT v FROM t WHERE id = 2", &[]).unwrap_err();
    assert!(sqlstate(&e) == Some("22021") || e.0.contains("not valid UTF-8"), "{e}");
    // The connection is not broken by it, and the bytes are still what they were.
    assert!(!raw.broken());
    assert_eq!(int(&mut raw, "SELECT octet_length(v) FROM t WHERE id = 2"), 4);
}

#[test]
fn postgres_jobs() {
    let Some(cluster) = Cluster::start() else { return };
    let cases: [(&str, fn(&Cluster)); 7] = [
        ("claims", many_workers_claim_each_job_once),
        ("held", a_run_holds_its_row),
        ("lost", a_retry_does_not_turn_a_lost_claim_into_a_second_run),
        ("readonly", a_read_transaction_cannot_write),
        ("stopped", the_connection_remembers_a_collision),
        ("sequences", sequences_follow_the_ids_that_rows_brought),
        ("utf8", text_that_is_not_utf8_is_refused),
    ];
    let only = std::env::var("KUMI_PG_CASE").ok();
    for (name, case) in cases {
        if only.as_deref().is_none_or(|o| name.contains(o)) {
            case(&cluster);
            println!("{name}: ok");
        }
    }
}
