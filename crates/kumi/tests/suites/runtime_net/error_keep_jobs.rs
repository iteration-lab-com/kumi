//! End-to-end tests for:
//! 1. `[errors] <name> = { ..., keep_jobs = true }`: commits ONLY queued `[effects] jobs` in a
//!    separate transaction after rolling back all table writes, with full compiled/interpreter
//!    and SQLite/PostgreSQL parity, worker wakeup, and `E013`/`E018` static checks.
//! 2. Dynamic `cx.retry_after(secs)` overriding static `retry_after` on error answers (verified
//!    in `headers_contain` in both engines and on a live HTTP server).
//! 3. `cx.auth_refused` on `actor = "public"` routes in apps with `[api_keys]` / `[jwt]`
//!    (verified in `[[example]]` with `auth_refused = true` in both engines and on a live HTTP server).
use crate::pgkit;
use pgkit::{Pg, build_plain, kumi, tmp};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

fn write_file(dir: &Path, rel: &str, body: &str) {
    let p = dir.join(rel);
    if let Some(parent) = p.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(p, body).unwrap();
}

fn free_port() -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    l.local_addr().unwrap().port()
}

fn http_raw(port: u16, req: &str) -> String {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    s.write_all(req.as_bytes()).unwrap();
    let mut buf = Vec::new();
    let _ = s.read_to_end(&mut buf);
    String::from_utf8_lossy(&buf).into_owned()
}

struct LocalServer {
    child: Child,
    port: u16,
}

impl LocalServer {
    fn start(bin: &Path, db: &Path) -> LocalServer {
        let port = free_port();
        let mut cmd = Command::new(bin);
        cmd.env("KUMI_ADDR", format!("127.0.0.1:{port}"))
            .env("KUMI_DB", db)
            .env("KUMI_DEV", "1")
            .env("KUMI_SECRET", "test-secret-keep-jobs-0123456789")
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        let mut child = cmd.spawn().expect("spawn app binary");
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            if TcpStream::connect(("127.0.0.1", port)).is_ok() {
                return LocalServer { child, port };
            }
            thread::sleep(Duration::from_millis(25));
        }
        let _ = child.kill();
        let _ = child.wait();
        panic!("server on port {port} did not become ready");
    }
}

impl Drop for LocalServer {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn make_app(dir: &Path, database: &str) {
    let serial = if database == "postgres" { "BIGSERIAL PRIMARY KEY" } else { "INTEGER PRIMARY KEY AUTOINCREMENT" };
    write_file(
        dir,
        "kumi.toml",
        &format!(
            r#"name = "cacheapp"
format = 1
database = "{database}"
schema = "schema.sql"

[api_keys]
query = "SELECT user_id, role FROM api_keys WHERE key_hash = :key_hash AND revoked = 0"
headers = ["x-api-key", "authorization"]

[jwt]
jwks_url = "https://auth.example.com/.well-known/jwks.json"
issuer = "https://auth.example.com"
"#
        ),
    );
    write_file(
        dir,
        "schema.sql",
        &format!(
            r#"CREATE TABLE api_keys (
    id {serial},
    user_id BIGINT NOT NULL,
    role TEXT NOT NULL,
    key_hash TEXT NOT NULL UNIQUE,
    revoked INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE cache_entries (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
CREATE TABLE audit_rows (
    id {serial},
    note TEXT NOT NULL
);
"#
        ),
    );

    // Background job that fills cache_entries.
    write_file(
        dir,
        "scripts/cache/warm/spec.toml",
        r#"kind = "job"

[input]
key = { type = "text", max = 100 }

[effects]
write = ["cache_entries"]

[query.put]
sql = "INSERT INTO cache_entries (key, value) VALUES (:key, :val) ON CONFLICT (key) DO UPDATE SET value = excluded.value"
args = { key = "text", val = "text" }
returns = "exec"

[[example]]
name = "warms a key"
input = { key = "item-1" }
ok = {}
db = [{ sql = "SELECT value FROM cache_entries WHERE key = 'item-1'", is = "warm:item-1" }]
"#,
    );
    write_file(
        dir,
        "scripts/cache/warm/body.rs",
        r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    cx.db.put(&input.key, &format!("warm:{}", input.key))?;
    Ok(Output {})
}
"#,
    );

    // JSON GET page: checks cache; on miss queues cache/warm once and returns 503 with keep_jobs = true
    // and optional dynamic cx.retry_after(secs).
    write_file(
        dir,
        "scripts/cache/get/spec.toml",
        r#"kind = "page"
route = "GET /api/cache/:key"
format = "json"
actor = "public"

[input]
key = { type = "text", max = 100 }
wait = { type = "int?", min = 1, max = 3600 }

[output]
value = "text"

[errors]
unavailable = { status = 503, json = true, retry_after = 5, keep_jobs = true }
plain_fail = { status = 503, json = true, retry_after = 7 }

[effects]
read = ["cache_entries"]
jobs = ["cache/warm"]

[query.entry]
sql = "SELECT value FROM cache_entries WHERE key = :key"
args = { key = "text" }
returns = "one?"

[[example]]
name = "hit returns cached value"
seed = "INSERT INTO cache_entries (key, value) VALUES ('k1', 'ready')"
input = { key = "k1" }
ok = { value = "ready" }
jobs = 0

[[example]]
name = "miss queues warm job and keeps it on 503 with static retry_after"
input = { key = "k2" }
err = "unavailable"
jobs = 1
jobs_queued = [{ script = "cache/warm", key = "warm:k2", input = { key = "k2" } }]
headers_contain = ["retry-after: 5"]
db = [{ sql = "SELECT COUNT(*) FROM kumi_jobs WHERE script = 'cache/warm' AND dedupe_key = 'warm:k2'", is = 1 }]

[[example]]
name = "miss overrides retry_after dynamically"
input = { key = "k3", wait = 17 }
err = "unavailable"
jobs = 1
headers_contain = ["retry-after: 17"]
db = [{ sql = "SELECT COUNT(*) FROM kumi_jobs WHERE script = 'cache/warm' AND dedupe_key = 'warm:k3'", is = 1 }]

[[example]]
name = "out of range retry_after fails with internal"
input = { key = "bad_ra" }
err = "internal"
jobs = 0
db = [{ sql = "SELECT COUNT(*) FROM kumi_jobs", is = 0 }]

[[example]]
name = "error without keep_jobs drops queued job"
input = { key = "drop" }
err = "plain_fail"
jobs = 0
headers_contain = ["retry-after: 7"]
db = [{ sql = "SELECT COUNT(*) FROM kumi_jobs", is = 0 }]
"#,
    );
    write_file(
        dir,
        "scripts/cache/get/body.rs",
        r##"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    if let Some(row) = cx.db.entry(&input.key)? {
        return Ok(Output { value: row.value });
    }
    cx.jobs.cache_warm_once(0, &format!("warm:{}", input.key), &input.key);
    if input.key == "drop" {
        return Err(Error::PlainFail(r#"{"error":"dropped"}"#.to_string()));
    }
    if input.key == "bad_ra" {
        cx.retry_after(0);
        return Err(Error::Unavailable(r#"{"error":"warming"}"#.to_string()));
    }
    if let Some(secs) = input.wait {
        cx.retry_after(secs);
    }
    Err(Error::Unavailable(r#"{"error":"warming"}"#.to_string()))
}
"##,
    );

    // POST action: writes an audit row AND queues a job, then returns Err(Error::Busy).
    // Proves keep_jobs = true rolls back audit_rows (0 rows) while committing ONLY kumi_jobs (1 row).
    write_file(
        dir,
        "scripts/cache/trigger/spec.toml",
        r#"kind = "action"
route = "POST /api/cache/:key/trigger"
actor = "public"

[input]
key = { type = "text", max = 100 }

[output]
queued = "bool"

[errors]
busy = { status = 503, json = true, retry_after = 9, keep_jobs = true }

[effects]
write = ["audit_rows"]
jobs = ["cache/warm"]

[query.log]
sql = "INSERT INTO audit_rows (note) VALUES (:note)"
args = { note = "text" }
returns = "exec"

[[example]]
name = "rolls back table writes while committing queued job"
input = { key = "tx-1" }
err = "busy"
jobs = 1
headers_contain = ["retry-after: 9"]
db = [
    { sql = "SELECT COUNT(*) FROM audit_rows", is = 0 },
    { sql = "SELECT COUNT(*) FROM kumi_jobs WHERE script = 'cache/warm' AND dedupe_key = 'warm:tx-1'", is = 1 },
]
"#,
    );
    write_file(
        dir,
        "scripts/cache/trigger/body.rs",
        r##"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    cx.db.log(&input.key)?;
    cx.jobs.cache_warm_once(0, &format!("warm:{}", input.key), &input.key);
    Err(Error::Busy(r#"{"error":"try again"}"#.to_string()))
}
"##,
    );

    // Public JSON page distinguishing anonymous vs refused API key via cx.auth_refused.
    write_file(
        dir,
        "scripts/auth/whoami/spec.toml",
        r#"kind = "page"
route = "GET /api/whoami"
format = "json"
actor = "public"

[output]
user_id = "int"

[errors]
unauthorized = { status = 401, json = true }

[[example]]
name = "signed in caller succeeds"
actor = { id = 42, role = "user" }
ok = { user_id = 42 }

[[example]]
name = "anonymous caller gets missing_credentials"
anonymous = true
err = "unauthorized"
json_contains = ["missing_credentials"]

[[example]]
name = "refused api key via bool gets invalid_api_key"
auth_refused = true
err = "unauthorized"
json_contains = ["invalid_api_key"]

[[example]]
name = "refused api key gets invalid_api_key"
auth_refused = "api_key"
err = "unauthorized"
json_contains = ["invalid_api_key"]

[[example]]
name = "refused jwt gets expired_oauth_token"
auth_refused = "jwt"
err = "unauthorized"
json_contains = ["expired_oauth_token"]
"#,
    );
    write_file(
        dir,
        "scripts/auth/whoami/body.rs",
        r##"pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> {
    if let Some(a) = &cx.actor {
        return Ok(Output { user_id: a.id });
    }
    match cx.auth_refused_kind {
        Some("api_key") if cx.auth_refused => Err(Error::Unauthorized(r#"{"error":"invalid_api_key"}"#.to_string())),
        Some("jwt") if cx.auth_refused => Err(Error::Unauthorized(r#"{"error":"expired_oauth_token"}"#.to_string())),
        _ => Err(Error::Unauthorized(r#"{"error":"missing_credentials"}"#.to_string())),
    }
}
"##,
    );
}

#[test]
fn keep_jobs_retry_after_and_auth_refused_work_in_both_engines_and_live_server() {
    let dir = tmp("keep-jobs-sqlite");
    make_app(&dir, "sqlite");

    // 1. kumi check passes cleanly.
    let (ok, out) = kumi(&dir, &["check"]);
    assert!(ok, "check failed:\n{out}");

    // 2. Both interpreter (--quick) and compiled (kumi test) pass every example!
    let (ok, out) = kumi(&dir, &["test", "--quick"]);
    assert!(ok, "quick test failed:\n{out}");
    assert!(!out.contains("not run by"), "expected interpreter to run every script:\n{out}");
    let (ok, out) = kumi(&dir, &["test"]);
    assert!(ok, "compiled test failed:\n{out}");

    // 3. Live server test: build binary, start with fresh SQLite DB, verify:
    //    - GET /api/cache/live1?wait=17 returns 503 with retry-after: 17 AND queues cache/warm
    //    - Worker wakes up and runs cache/warm, so polling GET /api/cache/live1 soon returns 200 {"value":"warm:live1"}
    //    - GET /api/whoami distinguishes missing credentials vs revoked/malformed API key vs valid API key
    let bin = build_plain(&dir);
    let db = dir.join("live.db");
    let srv = LocalServer::start(&bin, &db);

    // Auth refused check (a): no credentials -> missing_credentials (also confirms server finished DB setup)
    let a0 = http_raw(srv.port, "GET /api/whoami HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n");
    assert!(a0.starts_with("HTTP/1.1 401") && a0.contains("missing_credentials"), "expected missing_credentials:\n{a0}");

    // Seed a valid key and a revoked key directly into live.db.
    let valid_token = "sk_live_valid_token_0123456789";
    let revoked_token = "sk_live_revoked_token_9876543210";
    let valid_hash = kumi_rt::sha::sha256_hex(valid_token);
    let revoked_hash = kumi_rt::sha::sha256_hex(revoked_token);
    {
        let conn = rusqlite::Connection::open(&db).unwrap();
        conn.execute(
            "INSERT INTO api_keys (user_id, role, key_hash, revoked) VALUES (99, 'user', ?1, 0), (99, 'user', ?2, 1)",
            rusqlite::params![valid_hash, revoked_hash],
        )
        .unwrap();
    }

    // Cache miss -> 503 + dynamic Retry-After: 17 + job persisted and executed by worker.
    let r1 = http_raw(srv.port, "GET /api/cache/live1?wait=17 HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n");
    assert!(r1.starts_with("HTTP/1.1 503"), "expected 503, got:\n{r1}");
    assert!(r1.to_ascii_lowercase().contains("retry-after: 17\r\n"), "expected dynamic retry-after: 17, got:\n{r1}");
    assert!(r1.contains(r#"{"error":"warming"}"#), "expected warming JSON body, got:\n{r1}");

    // Wait for worker wakeup to finish cache/warm, then GET returns 200 with warmed value.
    let mut warmed = false;
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        let r2 = http_raw(srv.port, "GET /api/cache/live1 HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n");
        if r2.starts_with("HTTP/1.1 200") && r2.contains(r#""value":"warm:live1""#) {
            warmed = true;
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }
    assert!(warmed, "worker did not execute job kept by keep_jobs = true");

    // Auth refused checks:
    // (b) Revoked Bearer key -> invalid_api_key
    let a1 = http_raw(srv.port, &format!("GET /api/whoami HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {revoked_token}\r\nConnection: close\r\n\r\n"));
    assert!(a1.starts_with("HTTP/1.1 401") && a1.contains("invalid_api_key"), "expected invalid_api_key for revoked bearer:\n{a1}");

    // (c) Malformed short Bearer key -> invalid_api_key
    let a2 = http_raw(srv.port, "GET /api/whoami HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer bad\r\nConnection: close\r\n\r\n");
    assert!(a2.starts_with("HTTP/1.1 401") && a2.contains("invalid_api_key"), "expected invalid_api_key for malformed bearer:\n{a2}");

    // (d) Unknown x-api-key -> invalid_api_key
    let a3 = http_raw(srv.port, "GET /api/whoami HTTP/1.1\r\nHost: 127.0.0.1\r\nx-api-key: sk_unknown_0123456789\r\nConnection: close\r\n\r\n");
    assert!(a3.starts_with("HTTP/1.1 401") && a3.contains("invalid_api_key"), "expected invalid_api_key for unknown x-api-key:\n{a3}");

    // (e) Expired / invalid Bearer JWT -> expired_oauth_token (auth_refused_kind == Some("jwt"))
    let bad_jwt = "eyJhbGciOiJSUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiJ1MSIsImlzcyI6Imh0dHBzOi8vYXV0aC5leGFtcGxlLmNvbSIsImV4cCI6MX0.invalid_sig";
    let a_jwt = http_raw(srv.port, &format!("GET /api/whoami HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {bad_jwt}\r\nConnection: close\r\n\r\n"));
    assert!(a_jwt.starts_with("HTTP/1.1 401") && a_jwt.contains("expired_oauth_token"), "expected expired_oauth_token for refused JWT:\n{a_jwt}");

    // (f) Valid Bearer key -> 200 user_id=99
    let a4 = http_raw(srv.port, &format!("GET /api/whoami HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {valid_token}\r\nConnection: close\r\n\r\n"));
    assert!(a4.starts_with("HTTP/1.1 200") && a4.contains(r#""user_id":99"#), "expected 200 user_id 99:\n{a4}");
}

#[test]
fn static_checks_refuse_invalid_keep_jobs_and_auth_refused_uses() {
    let dir = tmp("keep-jobs-diags");
    write_file(&dir, "kumi.toml", "name = \"diagapp\"\nformat = 1\nschema = \"schema.sql\"\n");
    write_file(&dir, "schema.sql", "CREATE TABLE items (id INTEGER PRIMARY KEY);\n");
    write_file(&dir, "scripts/bg/work/spec.toml", "kind = \"job\"\n[[example]]\nname = \"ok\"\nok = {}\n");
    write_file(&dir, "scripts/bg/work/body.rs", "pub fn run(_cx: &mut Cx, _i: Input) -> Result<Output, Error> { Ok(Output {}) }\n");

    // 1. E018: keep_jobs = true on a script with no [effects] jobs
    // 2. E013: err example expecting jobs = 1 when error does not set keep_jobs = true
    // 3. E013: auth_refused = true when app has neither [api_keys] nor [jwt]
    write_file(
        &dir,
        "scripts/api/bad/spec.toml",
        r#"kind = "action"
route = "POST /bad"
actor = "public"

[errors]
no_jobs_declared = { status = 503, keep_jobs = true }

[[example]]
name = "bad auth refused"
auth_refused = true
ok = {}

[[example]]
name = "bad auth refused jwt"
auth_refused = "jwt"
ok = {}

[[example]]
name = "bad auth refused kind"
auth_refused = "cookie"
ok = {}
"#,
    );
    write_file(&dir, "scripts/api/bad/body.rs", "pub fn run(_cx: &mut Cx, _i: Input) -> Result<Output, Error> { Ok(Output {}) }\n");

    write_file(
        &dir,
        "scripts/api/errjobs/spec.toml",
        r#"kind = "action"
route = "POST /errjobs"
actor = "public"

[errors]
nope = 503

[effects]
jobs = ["bg/work"]

[[example]]
name = "err cannot expect jobs without keep_jobs"
err = "nope"
jobs = 1
"#,
    );
    write_file(&dir, "scripts/api/errjobs/body.rs", "pub fn run(cx: &mut Cx, _i: Input) -> Result<Output, Error> { cx.jobs.bg_work(0); Err(Error::Nope) }\n");

    let (ok, out) = kumi(&dir, &["check"]);
    assert!(!ok, "expected check to fail");
    assert!(out.contains("E018") && out.contains("keep_jobs = true"), "expected E018 for keep_jobs without jobs:\n{out}");
    assert!(out.contains("E013") && out.contains("rolls back the call and drops queued jobs"), "expected E013 for err + jobs = 1:\n{out}");
    assert!(out.contains("E013") && out.contains("neither [api_keys] nor [jwt]"), "expected E013 for auth_refused without [api_keys]/[jwt]:\n{out}");
    assert!(out.contains("E013") && out.contains("does not declare [jwt]"), "expected E013 for auth_refused = \"jwt\" without [jwt]:\n{out}");
    assert!(out.contains("E013") && out.contains("must be true, false, \"api_key\", or \"jwt\""), "expected E013 for invalid auth_refused string:\n{out}");
}

#[test]
fn keep_jobs_and_retry_after_work_on_postgres() {
    let Some(pg) = Pg::start("keep-jobs-pg") else {
        return;
    };
    let dir = tmp("keep-jobs-pg-app");
    make_app(&dir, "postgres");

    let (ok, out) = pg.kumi(&dir, &["check"]);
    assert!(ok, "pg check failed:\n{out}");

    let (ok, out) = pg.kumi(&dir, &["test", "--quick"]);
    assert!(ok, "pg quick test failed:\n{out}");
    assert!(!out.contains("not run by"), "expected interpreter to run every script on PG:\n{out}");

    let (ok, out) = pg.kumi(&dir, &["test"]);
    assert!(ok, "pg compiled test failed:\n{out}");
}

#[test]
fn payload_json_schedules_default_and_job_deadletter_work_end_to_end() {
    let dir = tmp("payload-sched-deadletter");
    write_file(
        &dir,
        "kumi.toml",
        r#"name = "jobbox"
format = 1
schema = "schema.sql"

[jobs]
schedules_default = "off"
"#,
    );
    write_file(
        &dir,
        "schema.sql",
        r#"CREATE TABLE deadletters (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    payload TEXT NOT NULL,
    reason TEXT NOT NULL
);
CREATE TABLE scratch (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    note TEXT NOT NULL
);
"#,
    );

    // Scheduled job that must stay off when KUMI_SCHEDULES is unset.
    write_file(
        &dir,
        "scripts/cron/tick/spec.toml",
        r#"kind = "job"
schedule = "every 1m"

[[example]]
name = "ticks"
ok = {}
"#,
    );
    write_file(&dir, "scripts/cron/tick/body.rs", "pub fn run(_cx: &mut Cx, _i: Input) -> Result<Output, Error> { Ok(Output {}) }\n");

    // Dead-letter job that records permanent failure.
    write_file(
        &dir,
        "scripts/events/deadletter/spec.toml",
        r#"kind = "job"

[input]
data_json = "json"
reason = { type = "text", max = 200 }

[effects]
write = ["deadletters"]

[query.record]
sql = "INSERT INTO deadletters (payload, reason) VALUES (:p, :r)"
args = { p = "text", r = "text" }
returns = "exec"

[[example]]
name = "records deadletter"
input = { data_json = '{"reasons":[{"code":"R1"}]}', reason = "exhausted" }
ok = {}
db = [{ sql = "SELECT reason FROM deadletters", is = "exhausted" }]
"#,
    );
    write_file(
        &dir,
        "scripts/events/deadletter/body.rs",
        r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    cx.db.record(&input.data_json, &input.reason)?;
    Ok(Output {})
}
"#,
    );

    // Flaky job with max_attempts = 1 + keep_jobs = true: writes to scratch (rolled back!),
    // queues events/deadletter on is_last_attempt(), and returns Err(Error::DeliveryFailed).
    write_file(
        &dir,
        "scripts/events/process/spec.toml",
        r#"kind = "job"
retry = { max = 1, backoff = "1s" }

[input]
data_json = "json"

[errors]
delivery_failed = { status = 500, keep_jobs = true }

[effects]
write = ["scratch"]
jobs = ["events/deadletter"]

[query.touch]
sql = "INSERT INTO scratch (note) VALUES (:n)"
args = { n = "text" }
returns = "exec"

[[example]]
name = "last attempt rolls back scratch and queues deadletter"
attempt = 1
input = { data_json = '{"reasons":[{"code":"A","weight":10}]}' }
err = "delivery_failed"
jobs = 1
jobs_queued = [{ script = "events/deadletter", contains = ["exhausted", "weight"] }]
db = [
    { sql = "SELECT COUNT(*) FROM scratch", is = 0 },
    { sql = "SELECT COUNT(*) FROM kumi_jobs WHERE script = 'events/deadletter'", is = 1 },
]
"#,
    );
    write_file(
        &dir,
        "scripts/events/process/body.rs",
        r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    cx.db.touch("must-roll-back")?;
    if cx.job.is_last_attempt() {
        cx.jobs.events_deadletter(0, &input.data_json, "exhausted");
    }
    Err(Error::DeliveryFailed)
}
"#,
    );

    // Webhook action using cx.payload.json("data") + cx.payload.raw() to pass nested JSON to job.
    write_file(
        &dir,
        "scripts/events/receive/spec.toml",
        r#"kind = "action"
route = "POST /events"
actor = "public"

[webhook]
scheme = "none"

[output]
reason_count = "int"
raw_len = "int"

[effects]
jobs = ["events/process"]

[[example]]
name = "reads nested data object via payload.json and raw"
payload = '{"name":"risk.changed","data":{"reasons":[{"code":"A","weight":10},{"code":"B","weight":20}]}}'
ok = { reason_count = 2, raw_len = 94 }
jobs = 1
jobs_queued = [{ script = "events/process", contains = ["\"weight\":20"] }]
"#,
    );
    write_file(
        &dir,
        "scripts/events/receive/body.rs",
        r#"pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> {
    let Some(data) = cx.payload.json("data") else {
        return Err(Error::Invalid("data: missing".to_string()));
    };
    let count = data.path_items("reasons").len() as i64;
    let raw_len = cx.payload.raw().len() as i64;
    cx.jobs.events_process(0, &data.to_text());
    Ok(Output { reason_count: count, raw_len })
}
"#,
    );

    // 1. Check + both test engines (0 interpreter fallbacks!).
    let (ok, out) = kumi(&dir, &["check"]);
    assert!(ok, "check failed:\n{out}");
    let (ok, out) = kumi(&dir, &["test", "--quick"]);
    assert!(ok, "quick test failed:\n{out}");
    assert!(!out.contains("not run by"), "expected interpreter to run every script:\n{out}");
    let (ok, out) = kumi(&dir, &["test"]);
    assert!(ok, "compiled test failed:\n{out}");

    // 2. Build binary and start WITHOUT KUMI_SCHEDULES:
    //    - schedules_default = "off" keeps kumi_schedules empty.
    //    - POST /events queues events/process -> fails on attempt 1 -> rolls back scratch -> commits & runs events/deadletter!
    let bin = build_plain(&dir);
    let db_off = dir.join("off.db");
    {
        let srv = LocalServer::start(&bin, &db_off);
        let body = r#"{"name":"risk.changed","data":{"reasons":[{"code":"X","weight":42}]}}"#;
        let resp = http_raw(
            srv.port,
            &format!(
                "POST /events HTTP/1.1\r\nHost: 127.0.0.1\r\nAccept: application/json\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            ),
        );
        assert!(resp.starts_with("HTTP/1.1 200") && resp.contains(r#""reason_count":1"#), "expected 200:\n{resp}");

        let deadline = Instant::now() + Duration::from_secs(5);
        let mut recorded = false;
        while Instant::now() < deadline {
            let conn = rusqlite::Connection::open(&db_off).unwrap();
            let dl_count: i64 = conn.query_row("SELECT COUNT(*) FROM deadletters WHERE reason = 'exhausted'", [], |r| r.get(0)).unwrap_or(0);
            if dl_count == 1 {
                let scratch_count: i64 = conn.query_row("SELECT COUNT(*) FROM scratch", [], |r| r.get(0)).unwrap();
                assert_eq!(scratch_count, 0, "scratch write from failed job must stay rolled back");
                let sched_count: i64 = conn.query_row("SELECT COUNT(*) FROM kumi_schedules", [], |r| r.get(0)).unwrap();
                assert_eq!(sched_count, 0, "schedules_default = off must keep kumi_schedules empty when KUMI_SCHEDULES is unset");
                recorded = true;
                break;
            }
            thread::sleep(Duration::from_millis(50));
        }
        assert!(recorded, "SQLite worker did not commit and execute deadletter job kept by keep_jobs = true");
    }

    // 3. Start same binary WITH KUMI_SCHEDULES=all: kumi_schedules now has cron/tick!
    let db_on = dir.join("on.db");
    let port = free_port();
    let mut child = Command::new(&bin)
        .env("KUMI_ADDR", format!("127.0.0.1:{port}"))
        .env("KUMI_DB", &db_on)
        .env("KUMI_DEV", "1")
        .env("KUMI_SECRET", "test-secret-sched-on-0123456789")
        .env("KUMI_SCHEDULES", "all")
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn server with KUMI_SCHEDULES=all");
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut installed = false;
    while Instant::now() < deadline {
        if let Ok(conn) = rusqlite::Connection::open(&db_on)
            && let Ok(n) = conn.query_row::<i64, _, _>("SELECT COUNT(*) FROM kumi_schedules WHERE script = 'cron/tick'", [], |r| r.get(0))
            && n == 1
        {
            installed = true;
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }
    let _ = child.kill();
    let _ = child.wait();
    assert!(installed, "KUMI_SCHEDULES=all did not override schedules_default = off");

    // 4. Invalid schedules_default value is refused by kumi check with E004.
    let bad = tmp("schedules-default-bad");
    write_file(&bad, "kumi.toml", "name = \"bad\"\nformat = 1\nschema = \"schema.sql\"\n\n[jobs]\nschedules_default = \"maybe\"\n");
    write_file(&bad, "schema.sql", "CREATE TABLE t (id INTEGER PRIMARY KEY);\n");
    let (ok, out) = kumi(&bad, &["check"]);
    assert!(!ok && out.contains("E004") && out.contains("schedules_default"), "expected E004 for invalid schedules_default:\n{out}");
}

#[test]
fn job_elapsed_ms_duration_ms_large_helper_test_and_e073_hint() {
    let dir = tmp("job-elapsed-and-big-test");
    write_file(&dir, "kumi.toml", "name = \"snapapp\"\nformat = 1\nschema = \"schema.sql\"\n");
    write_file(&dir, "schema.sql", "CREATE TABLE snapshots (id INTEGER PRIMARY KEY AUTOINCREMENT, took_ms BIGINT NOT NULL);\n");
    write_file(&dir, "helpers/classify.rs", "pub fn double(x: i64) -> i64 { x * 2 }\n");

    // 1. A >256 KB helpers/*_test.rs file (~320 KB) is allowed by kumi check and runs in kumi test.
    let mut big_test = String::from("use helpers::classify::double;\n#[test]\nfn parity_table() {\n");
    for i in 0..10_000 {
        big_test.push_str(&format!("    assert_eq!(double({i}), {});\n", i * 2));
    }
    big_test.push_str("}\n");
    assert!(big_test.len() > 260_000, "test file should exceed 256 KB: {}", big_test.len());
    write_file(&dir, "helpers/classify_test.rs", &big_test);

    // 2. Job using cx.job.elapsed_ms() (deterministic 0 in examples, real ms in worker + kumi_jobs.duration_ms).
    write_file(
        &dir,
        "scripts/snap/refresh/spec.toml",
        r#"kind = "job"

[output]
took_ms = "int"

[effects]
write = ["snapshots"]

[query.save]
sql = "INSERT INTO snapshots (took_ms) VALUES (:ms)"
args = { ms = "int" }
returns = "exec"

[[example]]
name = "records deterministic 0 elapsed_ms in tests"
ok = { took_ms = 0 }
db = [{ sql = "SELECT took_ms FROM snapshots", is = 0 }]
"#,
    );
    write_file(
        &dir,
        "scripts/snap/refresh/body.rs",
        r#"pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> {
    let ms = cx.job.elapsed_ms();
    cx.db.save(ms)?;
    Ok(Output { took_ms: ms })
}
"#,
    );
    write_file(
        &dir,
        "scripts/snap/kick/spec.toml",
        r#"kind = "action"
route = "POST /refresh"
actor = "public"

[effects]
jobs = ["snap/refresh"]

[[example]]
name = "queues refresh"
ok = {}
jobs = 1
"#,
    );
    write_file(
        &dir,
        "scripts/snap/kick/body.rs",
        "pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> { cx.jobs.snap_refresh(0); Ok(Output {}) }\n",
    );

    let (ok, out) = kumi(&dir, &["check"]);
    assert!(ok, "check failed with >256KB helper test:\n{out}");
    let (ok, out) = kumi(&dir, &["test", "--quick"]);
    assert!(ok, "quick test failed:\n{out}");
    assert!(!out.contains("not run by"), "expected interpreter to run every script:\n{out}");
    let (ok, out) = kumi(&dir, &["test"]);
    assert!(ok, "compiled test failed:\n{out}");

    // 3. Live worker persists non-null duration_ms in kumi_jobs.
    let bin = build_plain(&dir);
    let db = dir.join("snap.db");
    let srv = LocalServer::start(&bin, &db);
    let r = http_raw(srv.port, "POST /refresh HTTP/1.1\r\nHost: 127.0.0.1\r\nAccept: application/json\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
    assert!(r.starts_with("HTTP/1.1 200"), "expected 200:\n{r}");
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut done_dur: Option<i64> = None;
    while Instant::now() < deadline {
        if let Ok(conn) = rusqlite::Connection::open(&db)
            && let Ok(dur) =
                conn.query_row::<Option<i64>, _, _>("SELECT duration_ms FROM kumi_jobs WHERE script = 'snap/refresh' AND done_ms IS NOT NULL", [], |r| r.get(0))
            && let Some(ms) = dur
        {
            done_dur = Some(ms);
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }
    assert!(done_dur.is_some_and(|ms| ms >= 0), "expected non-null duration_ms in kumi_jobs, got {done_dur:?}");

    // 4. Production body.rs >256 KB is still refused with E010, and 4-deep output type emits E073 with CSS-grid flattening hint.
    let bad = tmp("body-limit-and-e073");
    write_file(&bad, "kumi.toml", "name = \"bad2\"\nformat = 1\nschema = \"schema.sql\"\n");
    write_file(&bad, "schema.sql", "CREATE TABLE t (id INTEGER PRIMARY KEY);\n");
    write_file(
        &bad,
        "scripts/ui/deep/spec.toml",
        r#"kind = "page"
route = "GET /deep"
format = "json"
actor = "public"

[types.Cell]
v = "text"

[types.Line]
cells = "list:Cell"

[types.Table]
lines = "list:Line"

[types.Panel]
tables = "list:Table"

[output]
panels = "list:Panel"

[[example]]
name = "empty"
ok = { panels = 0 }
"#,
    );
    let mut huge_body = String::from("pub fn run(_cx: &mut Cx, _i: Input) -> Result<Output, Error> {\n");
    huge_body.push_str(&format!("    let _ = \"{}\";\n", "x".repeat(265_000)));
    huge_body.push_str("    Ok(Output { panels: Vec::new() })\n}\n");
    write_file(&bad, "scripts/ui/deep/body.rs", &huge_body);
    let (ok, out) = kumi(&bad, &["check"]);
    assert!(!ok, "expected check to fail");
    assert!(out.contains("E073") && out.contains("CSS grid"), "expected E073 flattening hint:\n{out}");
    assert!(out.contains("E010") && out.contains("larger than 256 KB"), "expected E010 256 KB body limit:\n{out}");
}

#[test]
fn kumi_check_warns_when_dev_binary_is_older_than_latest_changes() {
    let dir = tmp("stale-dev-bin");
    write_file(&dir, "kumi.toml", "name = \"staledemo\"\nformat = 1\nschema = \"schema.sql\"\n");
    write_file(&dir, "schema.sql", "CREATE TABLE items (id INTEGER PRIMARY KEY);\n");
    write_file(
        &dir,
        "scripts/api/ping/spec.toml",
        r#"kind = "page"
route = "GET /ping"
format = "json"
actor = "public"

[output]
v = "int"

[[example]]
name = "pings"
ok = { v = 1 }
"#,
    );
    write_file(&dir, "scripts/api/ping/body.rs", "pub fn run(_cx: &mut Cx, _i: Input) -> Result<Output, Error> { Ok(Output { v: 1 }) }\n");

    // 1. Before any build, `kumi check` prints no stale binary note.
    let (ok, out) = kumi(&dir, &["check"]);
    assert!(ok && !out.contains(".kumi/dev/staledemo"), "unexpected stale note before build:\n{out}");

    // 2. After `kumi build`, `kumi check` prints no stale binary note.
    let _bin = build_plain(&dir);
    let (ok, out) = kumi(&dir, &["check"]);
    assert!(ok && !out.contains(".kumi/dev/staledemo"), "unexpected stale note right after build:\n{out}");

    // 3. Edit body.rs (after a short sleep so filesystem mtime ticks past the binary) -> `kumi check` warns!
    thread::sleep(Duration::from_millis(20));
    write_file(&dir, "scripts/api/ping/body.rs", "pub fn run(_cx: &mut Cx, _i: Input) -> Result<Output, Error> { Ok(Output { v: 1 }) }\n// edited\n");
    let (ok, out) = kumi(&dir, &["check"]);
    assert!(
        ok && out.contains("note: .kumi/dev/staledemo is older than your latest changes (run `kumi build` before restarting it)"),
        "expected stale binary note after editing body.rs:\n{out}"
    );

    // 4. After rebuilding, the warning clears.
    let _bin2 = build_plain(&dir);
    let (ok, out) = kumi(&dir, &["check"]);
    assert!(ok && !out.contains(".kumi/dev/staledemo"), "stale note should clear after rebuild:\n{out}");
    // Restore the original input. The first artifact predates this edit even on a cold machine.
    write_file(&dir, "scripts/api/ping/body.rs", "pub fn run(_cx: &mut Cx, _i: Input) -> Result<Output, Error> { Ok(Output { v: 1 }) }\n");
    build_plain(&dir);
    let (ok, out) = kumi(&dir, &["check"]);
    assert!(ok && !out.contains(".kumi/dev/staledemo"), "stale note after restoring a cached build:\n{out}");
}

#[test]
fn ordering_property_panic_and_jobs_queue_work_end_to_end() {
    let dir = tmp("batch3-sqlite");
    write_file(&dir, "kumi.toml", "name = \"batch3app\"\nformat = 1\nschema = \"schema.sql\"\n");
    write_file(&dir, "schema.sql", "CREATE TABLE items (id INTEGER PRIMARY KEY, label TEXT NOT NULL);\n");

    // 1. Script using `Ordering` in both fast interpreter and compiled code (no `sort_by`).
    write_file(
        &dir,
        "scripts/cmp/rank/spec.toml",
        r#"kind = "page"
route = "GET /rank"
format = "json"
actor = "public"

[input]
a = "float"
b = "float"

[output]
sign = "int"

[[example]]
name = "less"
input = { a = 1.5, b = 2.5 }
ok = { sign = -1 }

[[example]]
name = "equal"
input = { a = 3.0, b = 3.0 }
ok = { sign = 0 }

[[example]]
name = "greater"
input = { a = 9.0, b = 1.0 }
ok = { sign = 1 }
"#,
    );
    write_file(
        &dir,
        "scripts/cmp/rank/body.rs",
        r#"pub fn run(_cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let ord = input.a.partial_cmp(&input.b).unwrap_or(Ordering::Equal).then(Ordering::Equal);
    let sign = match ord {
        Ordering::Less => -1,
        Ordering::Equal => 0,
        Ordering::Greater => 1,
    };
    Ok(Output { sign })
}
"#,
    );

    // 2. Script using `Ordering` with `Vec::sort_by` (compiled).
    write_file(
        &dir,
        "scripts/cmp/sort/spec.toml",
        r#"kind = "page"
route = "GET /sort"
format = "json"
actor = "public"

[output]
first = "int"

[[example]]
name = "sorts descending with Ordering"
ok = { first = 3 }
"#,
    );
    write_file(
        &dir,
        "scripts/cmp/sort/body.rs",
        r#"pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> {
    let mut scores = vec![(1i64, 1.5f64), (2, 1.5), (3, 9.0)];
    scores.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(Ordering::Equal).then(a.0.cmp(&b.0)));
    Ok(Output { first: scores[0].0 })
}
"#,
    );

    // 3. Job for testing `kumi jobs queue`.
    write_file(
        &dir,
        "scripts/bg/ping/spec.toml",
        r#"kind = "job"

[input]
note = { type = "text", max = 100 }

[output]
echoed = "text"

[[example]]
name = "echoes note"
input = { note = "hi" }
ok = { echoed = "hi" }
"#,
    );
    write_file(&dir, "scripts/bg/ping/body.rs", "pub fn run(_cx: &mut Cx, input: Input) -> Result<Output, Error> { Ok(Output { echoed: input.note }) }\n");

    // Fast interpreter runs cmp/rank (Ordering + partial_cmp + then) cleanly.
    let (ok, out) = kumi(&dir, &["test", "--quick", "cmp/rank"]);
    assert!(ok && !out.contains("not run by"), "expected interpreter to run cmp/rank:\n{out}");

    // Compiled test runs everything cleanly.
    let (ok, out) = kumi(&dir, &["test"]);
    assert!(ok, "compiled test failed:\n{out}");

    // 4. `kumi jobs queue` against an explicit SQLite DB (`--db`): inserts pending job and validates args.
    let db_path = dir.join("ops.db");
    {
        let mut conn = kumi_rt::sqlite::Sqlite::open(&db_path.to_string_lossy()).unwrap();
        use kumi_rt::db::Conn;
        conn.batch(&kumi_rt::sysschema::system_schema(kumi_rt::db::Dialect::Sqlite)).unwrap();
    }
    let db_str = db_path.to_string_lossy().to_string();
    let (ok, out) = kumi(&dir, &["jobs", "queue", "bg/ping", r#"{"note":"from-cli"}"#, "--db", &db_str, "--json"]);
    assert!(ok && out.contains("\"script\":\"bg/ping\"") && out.contains("\"note\":\"from-cli\""), "jobs queue failed:\n{out}");

    let (ok, listed) = kumi(&dir, &["jobs", "--db", &db_str, "--json"]);
    assert!(ok && listed.contains("\"pending\":1") && listed.contains("\"script\":\"bg/ping\""), "jobs list failed:\n{listed}");

    // Bad script and bad input field are rejected cleanly.
    let (ok, bad_script) = kumi(&dir, &["jobs", "queue", "bg/nope", "{}", "--db", &db_str]);
    assert!(!ok && bad_script.contains("unknown job `bg/nope`"), "{bad_script}");
    let (ok, bad_key) = kumi(&dir, &["jobs", "queue", "bg/ping", r#"{"typo":1}"#, "--db", &db_str]);
    assert!(!ok && bad_key.contains("has no input field `typo`"), "{bad_key}");

    // 5. Property test panic reports the generated Input and panic message (never silent).
    write_file(
        &dir,
        "scripts/boom/check/spec.toml",
        r#"kind = "page"
route = "GET /boom"
format = "json"
actor = "public"

[input]
n = { type = "int", min = 1 }

[output]
v = "int"

[[example]]
name = "small n succeeds"
input = { n = 5 }
ok = { v = 5 }
"#,
    );
    write_file(
        &dir,
        "scripts/boom/check/body.rs",
        r#"pub fn run(_cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let arr = [10i64, 20, 30];
    if input.n > 100 {
        let idx = input.n as usize;
        let _ = arr[idx];
    }
    Ok(Output { v: input.n })
}
"#,
    );
    let (ok, out) = kumi(&dir, &["test", "boom"]);
    assert!(!ok, "expected boom property test to fail:\n{out}");
    assert!(
        out.contains("property_random_inputs") && out.contains("the script panicked:") && out.contains("Input { n:"),
        "expected property panic to report test name, panic message, and generated Input:\n{out}"
    );
}

#[test]
fn refresh_materialized_view_works_on_postgres() {
    let Some(pg) = Pg::start("refresh-mv-pg") else {
        return;
    };
    let dir = tmp("refresh-mv-app");
    write_file(&dir, "kumi.toml", "name = \"mvapp\"\nformat = 1\ndatabase = \"postgres\"\nschema = \"schema.sql\"\n");
    write_file(
        &dir,
        "schema.sql",
        r#"CREATE TABLE items (
    id BIGINT GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY,
    kind TEXT NOT NULL,
    amount BIGINT NOT NULL
);
CREATE MATERIALIZED VIEW item_totals AS
    SELECT kind, COUNT(*)::bigint AS total_count, COALESCE(SUM(amount), 0)::bigint AS total_amount
    FROM items
    GROUP BY kind
WITH NO DATA;
CREATE UNIQUE INDEX item_totals_kind_idx ON item_totals (kind);
"#,
    );
    write_file(
        &dir,
        "scripts/mv/refresh/spec.toml",
        r#"kind = "job"

[effects]
write = ["item_totals"]

[query.refresh_concurrent]
sql = "REFRESH MATERIALIZED VIEW CONCURRENTLY item_totals"
returns = "exec"

[query.refresh_plain]
sql = "REFRESH MATERIALIZED VIEW item_totals"
returns = "exec"

[[example]]
name = "refreshes materialized view concurrently and plainly"
seed = "INSERT INTO items (kind, amount) VALUES ('a', 10), ('a', 20), ('b', 5)"
ok = {}
db = [
    { sql = "SELECT COUNT(*) FROM item_totals", is = 2 },
    { sql = "SELECT total_amount FROM item_totals WHERE kind = 'a'", is = 30 },
]
"#,
    );
    write_file(
        &dir,
        "scripts/mv/refresh/body.rs",
        r#"pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> {
    cx.db.refresh_concurrent()?;
    cx.db.refresh_plain()?;
    Ok(Output {})
}
"#,
    );

    let (ok, out) = pg.kumi(&dir, &["check"]);
    assert!(ok, "pg check failed for REFRESH MATERIALIZED VIEW:\n{out}");
    let (ok, out) = pg.kumi(&dir, &["test"]);
    assert!(ok, "pg test failed for REFRESH MATERIALIZED VIEW:\n{out}");

    // Negative checks:
    // (a) Omitting `item_totals` from `[effects] write` triggers E104.
    write_file(
        &dir,
        "scripts/mv/bad_effect/spec.toml",
        r#"kind = "job"

[query.refresh]
sql = "REFRESH MATERIALIZED VIEW CONCURRENTLY item_totals"
returns = "exec"

[[example]]
name = "ok"
ok = {}
"#,
    );
    write_file(&dir, "scripts/mv/bad_effect/body.rs", "pub fn run(cx: &mut Cx, _i: Input) -> Result<Output, Error> { cx.db.refresh()?; Ok(Output {}) }\n");

    // (b) Targeting a regular table instead of a materialized view triggers E101.
    write_file(
        &dir,
        "scripts/mv/bad_target/spec.toml",
        r#"kind = "job"

[effects]
write = ["items"]

[query.refresh]
sql = "REFRESH MATERIALIZED VIEW items"
returns = "exec"

[[example]]
name = "ok"
ok = {}
"#,
    );
    write_file(&dir, "scripts/mv/bad_target/body.rs", "pub fn run(cx: &mut Cx, _i: Input) -> Result<Output, Error> { cx.db.refresh()?; Ok(Output {}) }\n");

    let (ok, out) = pg.kumi(&dir, &["check"]);
    assert!(!ok, "expected negative checks to fail:\n{out}");
    assert!(out.contains("E104") && out.contains("item_totals"), "expected E104 for missing effects.write:\n{out}");
    assert!(out.contains("E101") && out.contains("not a materialized view"), "expected E101 for non-matview target:\n{out}");
}

#[test]
fn html_regex_and_rs256_sign_work_in_scripts() {
    let dir = tmp("html-regex-rs256");
    write_file(&dir, "kumi.toml", "name = \"scrapeapp\"\nformat = 1\nschema = \"schema.sql\"\n");
    write_file(&dir, "schema.sql", "CREATE TABLE items (id INTEGER PRIMARY KEY);\n");
    write_file(
        &dir,
        "scripts/web/extract/spec.toml",
        r#"kind = "page"
route = "GET /extract"
format = "json"
actor = "public"

[input]
html = { type = "text", max = 4000 }

[output]
title = "text"
lang = "text"
tel = "text"
email = "text"
reg = "text"

[[example]]
name = "extracts metadata, phone, email, and reg number via Html and Regex"
input = { html = '<html lang="da"><head><title>Nordic &amp; Co</title><meta name="description" content="Tech"></head><body><script>var ignore="99999999";</script><a href="tel:+4512345678">Call</a> Kontakt hej@nordic.dk ORG-nr.: DK 12 34 56 78</body></html>' }
ok = { title = "Nordic & Co", lang = "da", tel = "tel:+4512345678", email = "hej@nordic.dk", reg = "12 34 56 78" }
"#,
    );
    write_file(
        &dir,
        "scripts/web/extract/body.rs",
        r##"pub fn run(_cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let doc = Html::parse(&input.html);
    let title = doc.title().unwrap_or_default();
    let lang = doc.select_one("html[lang]").and_then(|n| n.attr("lang").map(str::to_string)).unwrap_or_default();
    let tel = doc.select_one(r#"a[href^="tel:"]"#).and_then(|n| n.attr("href").map(str::to_string)).unwrap_or_default();
    let text = doc.text();
    let email = Regex::new(r"(?i)[a-z0-9._%+-]+@[a-z0-9.-]+\.[a-z]{2,}")
        .ok()
        .and_then(|re| re.find(&text))
        .map(|m| m.text)
        .unwrap_or_default();
    let reg = Regex::new(r"(?i)\bORG(?:\s*[-.:]?\s*(?:nr\.?)?\s*[-.:]?)?\s*(?:DK)?\s*(\d{2}\s?\d{2}\s?\d{2}\s?\d{2})\b")
        .ok()
        .and_then(|re| re.captures(&text))
        .and_then(|c| c.get(1).cloned().flatten())
        .unwrap_or_default();
    Ok(Output { title, lang, tel, email, reg })
}
"##,
    );

    // Also test cx.secrets.sign_rs256_jwt in a real script when openssl is available.
    let key_path = dir.join("ephemeral_sa.pem");
    let has_key = std::process::Command::new("openssl")
        .args(["genpkey", "-algorithm", "RSA", "-pkeyopt", "rsa_keygen_bits:2048", "-out", key_path.to_str().unwrap()])
        .output()
        .is_ok_and(|o| o.status.success());
    if has_key {
        let raw_pem = std::fs::read_to_string(&key_path).unwrap();
        let pem = raw_pem.replace('\n', "\\n");
        let b64_pem = kumi_rt::files::base64_encode(raw_pem.as_bytes());
        let _ = std::fs::remove_file(&key_path);
        write_file(
            &dir,
            "scripts/auth/sign/spec.toml",
            &format!(
                r#"kind = "job"

[effects]
secrets = ["SA_KEY", "PLAYBACK_KEY_B64"]

[output]
parts = "int"
kid_parts = "int"

[[example]]
name = "signs compact RS256 JWT from raw PEM and Base64-encoded PEM declared secrets"
secrets = {{ SA_KEY = "{pem}", PLAYBACK_KEY_B64 = "{b64_pem}" }}
ok = {{ parts = 3, kid_parts = 3 }}
"#
            ),
        );
        write_file(
            &dir,
            "scripts/auth/sign/body.rs",
            r#"pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> {
    let claims = Json::object(&[("iss", Json::str("sa@example.com")), ("exp", Json::int_val(cx.now / 1000 + 3600))]).to_string();
    let jwt = cx.secrets.sign_rs256_jwt("SA_KEY", &claims).map_err(|_| Error::Invalid("bad key".to_string()))?;
    let kid_jwt = cx.secrets.sign_rs256_jwt_with_kid("PLAYBACK_KEY_B64", "key-1", &claims).map_err(|_| Error::Invalid("bad b64 key".to_string()))?;
    Ok(Output { parts: jwt.split('.').count() as i64, kid_parts: kid_jwt.split('.').count() as i64 })
}
"#,
        );
    }

    let (ok, out) = kumi(&dir, &["test"]);
    assert!(ok, "html/regex/rs256 script test failed:\n{out}");
    if has_key {
        let (_ok, eng) = kumi(&dir, &["engines", "--json"]);
        assert!(
            eng.contains("\"scripts_identical\":1") && eng.contains("\"different\":[]") && !eng.contains("\"script\":\"auth/sign\""),
            "expected auth/sign identical across compiled and interpreter engines:\n{eng}"
        );
    }
}

#[test]
fn pg_conflicting_param_casts_caught_by_e102() {
    let Some(pg) = Pg::start("conflicting-casts-pg") else {
        return;
    };
    let dir = tmp("conflicting-casts-app");
    write_file(&dir, "kumi.toml", "name = \"castapp\"\nformat = 1\ndatabase = \"postgres\"\nschema = \"schema.sql\"\n");
    write_file(
        &dir,
        "schema.sql",
        r#"CREATE TABLE events (
    id BIGINT GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY,
    at TIMESTAMPTZ NOT NULL,
    at_iso TEXT NOT NULL
);
CREATE INDEX events_at_idx ON events (at);
"#,
    );
    write_file(
        &dir,
        "scripts/ev/bad/spec.toml",
        r#"kind = "action"
route = "POST /bad"
actor = "public"

[input]
ts = { type = "text", max = 64 }

[effects]
write = ["events"]

[query.ins]
sql = "INSERT INTO events (at, at_iso) VALUES (:ts::timestamptz, :ts::text)"
args = { ts = "text" }
returns = "exec"

[[example]]
name = "ok"
input = { ts = "2026-11-01T12:00:00Z" }
ok = {}
"#,
    );
    write_file(&dir, "scripts/ev/bad/body.rs", "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> { cx.db.ins(&input.ts)?; Ok(Output {}) }\n");

    let (ok, out) = pg.kumi(&dir, &["check"]);
    assert!(!ok, "expected conflicting casts to fail check:\n{out}");
    assert!(
        out.contains("E102") && out.contains(":ts") && out.contains("timestamptz") && out.contains("text"),
        "expected E102 for conflicting casts on :ts:\n{out}"
    );

    // Casting `:ts::text` first binds the parameter as text, so a subsequent `::timestamptz` is clean!
    write_file(
        &dir,
        "scripts/ev/bad/spec.toml",
        r#"kind = "action"
route = "POST /bad"
actor = "public"

[input]
ts = { type = "text", one_of = ["2026-11-01T12:00:00Z"] }

[effects]
write = ["events"]

[query.ins]
sql = "INSERT INTO events (at_iso, at) VALUES (:ts::text, :ts::timestamptz)"
args = { ts = "text" }
returns = "exec"

[[example]]
name = "preserves exact ISO text while inserting timestamptz"
input = { ts = "2026-11-01T12:00:00Z" }
ok = {}
db = [{ sql = "SELECT at_iso FROM events LIMIT 1", is = "2026-11-01T12:00:00Z" }]
"#,
    );
    let (ok, out) = pg.kumi(&dir, &["test"]);
    assert!(ok, "expected text-first cast to pass check and preserve exact ISO text:\n{out}");
}

#[test]
fn batch5_html5_allow_http_err_detail_and_sa_json() {
    let dir = tmp("batch5-e2e");
    write_file(&dir, "kumi.toml", "name = \"batch5app\"\nformat = 1\nschema = \"schema.sql\"\n");
    write_file(&dir, "schema.sql", "CREATE TABLE items (id INTEGER PRIMARY KEY);\n");

    // 1. Job using `err_detail` in `[[example]]` (tested in BOTH interpreter and compiled runs).
    write_file(
        &dir,
        "scripts/jobs/check/spec.toml",
        r#"kind = "job"

[input]
code = { type = "text", max = 64 }

[errors]
upstream = { status = 502, detail = true }

[output]
ok = "bool"

[[example]]
name = "ok path"
input = { code = "good" }
ok = { ok = true }

[[example]]
name = "error detail matches substring"
input = { code = "timeout" }
err = "upstream"
err_detail = "timed out after 5s"
"#,
    );
    write_file(
        &dir,
        "scripts/jobs/check/body.rs",
        r#"pub fn run(_cx: &mut Cx, input: Input) -> Result<Output, Error> {
    if input.code == "timeout" {
        return Err(Error::Upstream("remote endpoint timed out after 5s".to_string()));
    }
    Ok(Output { ok: true })
}
"#,
    );

    // 2. Scraper job with `{ host = "*", allow_http = true, follow_redirects = true }` + HTML5 entities.
    write_file(
        &dir,
        "scripts/scrape/page/spec.toml",
        r#"kind = "job"

[input]
url = { type = "text", max = 200 }

[effects]
http = [{ host = "*", allow_http = true, follow_redirects = true }]

[output]
title = "text"
final_url = "text"

[[example]]
name = "fetches plain http and decodes HTML5 entities"
input = { url = "http://legacy.example.org/" }
http = [
  { status = 301, body = "", headers = { location = "http://www.legacy.example.org/home" } },
  { status = 200, body = "<html><head><title>Caf&eacute; &rsaquo; Soft&shy;ware &amp;eacute;</title></head><body>ok</body></html>" },
]
ok = { title = "Caf\u00e9 \u203a Soft\u00adware &eacute;", final_url = "http://www.legacy.example.org/home" }
"#,
    );
    write_file(
        &dir,
        "scripts/scrape/page/body.rs",
        r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let ans = cx.http.get(&input.url);
    let doc = Html::parse(&ans.body);
    Ok(Output { title: doc.title().unwrap_or_default(), final_url: ans.final_url })
}
"#,
    );

    // 3. Service-account JSON pasted as-is into `cx.secrets.sign_rs256_jwt` (fills `iss` & `kid`).
    let key_path = dir.join("ephemeral_sa.pem");
    let has_key = std::process::Command::new("openssl")
        .args(["genpkey", "-algorithm", "RSA", "-pkeyopt", "rsa_keygen_bits:2048", "-out", key_path.to_str().unwrap()])
        .output()
        .is_ok_and(|o| o.status.success());
    if has_key {
        let pem = std::fs::read_to_string(&key_path).unwrap();
        let _ = std::fs::remove_file(&key_path);
        let sa_json = kumi_rt::json::Json::object(&[
            ("type", kumi_rt::json::Json::str("service_account")),
            ("private_key_id", kumi_rt::json::Json::str("kid-99")),
            ("private_key", kumi_rt::json::Json::str(&pem)),
            ("client_email", kumi_rt::json::Json::str("bot@example.iam.gserviceaccount.com")),
        ])
        .to_string();
        write_file(
            &dir,
            "scripts/auth/sa/spec.toml",
            &format!(
                r#"kind = "job"

[effects]
secrets = ["SA_JSON"]

[output]
has_iss = "bool"
has_kid = "bool"

[[example]]
name = "signs RS256 JWT from full service-account JSON"
secrets = {{ SA_JSON = '{}' }}
ok = {{ has_iss = true, has_kid = true }}
"#,
                sa_json.replace('\'', "")
            ),
        );
        write_file(
            &dir,
            "scripts/auth/sa/body.rs",
            r#"pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> {
    let claims = Json::object(&[
        ("scope", Json::str("https://www.googleapis.com/auth/webmasters.readonly")),
        ("aud", Json::str("https://oauth2.googleapis.com/token")),
        ("iat", Json::int_val(cx.now / 1000)),
        ("exp", Json::int_val(cx.now / 1000 + 3600)),
    ]).to_string();
    let jwt = cx.secrets.sign_rs256_jwt("SA_JSON", &claims).map_err(|_| Error::Invalid("bad sa".into()))?;
    let parsed_claims = jwt_claims_unverified(&jwt);
    let hdr_b64 = jwt.split('.').next().unwrap_or("").replace('-', "+").replace('_', "/");
    let padded = format!("{hdr_b64}{}", "=".repeat((4 - hdr_b64.len() % 4) % 4));
    let hdr = String::from_utf8(base64_decode(&padded).unwrap_or_default()).unwrap_or_default();
    Ok(Output {
        has_iss: parsed_claims.text("iss").as_deref() == Some("bot@example.iam.gserviceaccount.com"),
        has_kid: hdr.contains("\"kid\":\"kid-99\""),
    })
}
"#,
        );
    }

    // Fast interpreter handles `err_detail` on `jobs/check`.
    let (ok, out) = kumi(&dir, &["test", "--quick", "jobs/check"]);
    assert!(ok && !out.contains("not run by"), "expected interpreter to run jobs/check with err_detail:\n{out}");

    // Full compiled suite passes everything.
    let (ok, out) = kumi(&dir, &["test"]);
    assert!(ok, "batch5 compiled tests failed:\n{out}");

    // Verify `KUMI_HTTP_ROUTE` preserves the original `Host` header so one local server can serve multiple routed domains.
    write_file(
        &dir,
        "scripts/route/host/spec.toml",
        r#"kind = "page"
route = "GET /host"
format = "json"
actor = "public"

[input]
url = { type = "text", max = 200 }

[effects]
http = [{ host = "*", allow_http = true }]

[output]
seen_host = "text"

[[example]]
name = "fetches routed host"
input = { url = "https://alpha.example.test/ping" }
http = [{ status = 200, body = "alpha.example.test" }]
ok = { seen_host = "alpha.example.test" }
"#,
    );
    write_file(
        &dir,
        "scripts/route/host/body.rs",
        r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let ans = cx.http.get(&input.url);
    Ok(Output { seen_host: ans.body })
}
"#,
    );
    let bin = build_plain(&dir);
    let fake_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let fake_port = fake_listener.local_addr().unwrap().port();
    let fake_srv = std::thread::spawn(move || {
        use std::io::{Read, Write};
        for _ in 0..3 {
            let (mut sock, _) = fake_listener.accept().unwrap();
            let mut buf = [0u8; 2048];
            let n = sock.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]);
            let host = req
                .lines()
                .find_map(|l| l.split_once(':').filter(|(k, _)| k.eq_ignore_ascii_case("host")).map(|(_, v)| v.trim().to_string()))
                .unwrap_or_default();
            let resp = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{host}", host.len());
            let _ = sock.write_all(resp.as_bytes());
        }
    });
    let app_port = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let mut child = std::process::Command::new(&bin)
        .current_dir(&dir)
        .env("KUMI_DEV", "1")
        .env("KUMI_ADDR", format!("127.0.0.1:{app_port}"))
        .env("KUMI_SECRET", "test-secret-batch5-0123456789")
        .env("KUMI_DB", dir.join("route.db"))
        .env("KUMI_HTTP_ROUTE", format!("alpha.example.test=http://127.0.0.1:{fake_port},*=http://127.0.0.1:{fake_port}"))
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let mut ready = false;
    for _ in 0..80 {
        if std::net::TcpStream::connect(("127.0.0.1", app_port)).is_ok() {
            ready = true;
            break;
        }
        thread::sleep(Duration::from_millis(25));
    }
    assert!(ready, "routed test server did not start");
    let b1 = http_raw(app_port, "GET /host?url=https%3A%2F%2Falpha.example.test%2Fping HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n");
    let b2 = http_raw(app_port, "GET /host?url=http%3A%2F%2Fbeta.example.com%2Fping HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n");
    let b3 = http_raw(app_port, "GET /host?url=https%3A%2F%2Funlisted.example.org%2Fping HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n");
    let b_priv = http_raw(app_port, "GET /host?url=http%3A%2F%2F10.0.0.1%2Fsecret HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n");
    let _ = child.kill();
    let _ = child.wait();
    fake_srv.join().unwrap();
    assert!(b1.contains("200 OK") && b1.contains("\"seen_host\":\"alpha.example.test\""), "expected original Host alpha.example.test: {b1}");
    assert!(b2.contains("200 OK") && b2.contains("\"seen_host\":\"beta.example.com\""), "expected original Host beta.example.com over plain http://: {b2}");
    assert!(
        b3.contains("200 OK") && b3.contains("\"seen_host\":\"unlisted.example.org\""),
        "expected wildcard `*` route to deliver unlisted.example.org: {b3}"
    );
    assert!(b_priv.contains("200 OK") && b_priv.contains("\"seen_host\":\"\""), "expected private IP to be blocked even under *=: {b_priv}");

    // Negative check: `allow_http` + `upgrade_http` together triggers E041; `err_detail` without `err` triggers E013.
    write_file(
        &dir,
        "scripts/bad/conf/spec.toml",
        r#"kind = "job"

[effects]
http = [{ host = "*", allow_http = true, upgrade_http = true }]

[output]
ok = "bool"

[[example]]
name = "err_detail without err"
err_detail = "oops"
ok = { ok = true }
"#,
    );
    write_file(&dir, "scripts/bad/conf/body.rs", "pub fn run(_cx: &mut Cx, _i: Input) -> Result<Output, Error> { Ok(Output { ok: true }) }\n");
    let (ok, out) = kumi(&dir, &["check"]);
    assert!(!ok, "expected negative checks to fail:\n{out}");
    assert!(out.contains("E041") && out.contains("allow_http"), "expected E041 for allow_http+upgrade_http:\n{out}");
    assert!(out.contains("E013") && out.contains("err_detail"), "expected E013 for err_detail without err:\n{out}");
}

#[test]
fn public_only_app_boots_without_kumi_secret_matching_kumi_secrets() {
    let dir = tmp("public-only-no-secret");
    write_file(&dir, "kumi.toml", "name = \"pubsite\"\nformat = 1\nschema = \"schema.sql\"\n");
    write_file(&dir, "schema.sql", "CREATE TABLE notes (id INTEGER PRIMARY KEY);\n");
    write_file(
        &dir,
        "scripts/site/home/spec.toml",
        r#"kind = "page"
route = "GET /"
format = "json"
actor = "public"

[output]
ok = "bool"

[[example]]
name = "serves home"
ok = { ok = true }
"#,
    );
    write_file(&dir, "scripts/site/home/body.rs", "pub fn run(_cx: &mut Cx, _i: Input) -> Result<Output, Error> { Ok(Output { ok: true }) }\n");

    // 1. `kumi secrets` reports no required secrets.
    let (ok, sec_out) = kumi(&dir, &["secrets"]);
    assert!(ok && sec_out.contains("no secret environment variables declared"), "{sec_out}");

    // 2. Built binary boots in production mode (no KUMI_DEV, no KUMI_SECRET!) and serves 200 OK.
    let _ = build_plain(&dir);
    let bin = dir.join(".kumi/dev/pubsite");
    let port = free_port();
    let mut child = Command::new(&bin)
        .current_dir(&dir)
        .env_remove("KUMI_DEV")
        .env_remove("KUMI_SECRET")
        .env_remove("KUMI_DASHBOARD")
        .env("KUMI_ADDR", format!("127.0.0.1:{port}"))
        .env("KUMI_DB", dir.join("pub.db"))
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut ready = false;
    for _ in 0..80 {
        if TcpStream::connect(("127.0.0.1", port)).is_ok() {
            ready = true;
            break;
        }
        thread::sleep(Duration::from_millis(25));
    }
    assert!(ready, "public-only production server failed to boot without KUMI_SECRET");
    let resp = http_raw(port, "GET / HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n");
    let _ = child.kill();
    let _ = child.wait();
    assert!(resp.starts_with("HTTP/1.1 200") && resp.contains("\"ok\":true"), "{resp}");

    // 3. Passing a short KUMI_SECRET or KUMI_DASHBOARD=role:admin without KUMI_SECRET is still refused.
    let short = Command::new(&bin)
        .current_dir(&dir)
        .env_remove("KUMI_DEV")
        .env("KUMI_SECRET", "short")
        .env("KUMI_ADDR", format!("127.0.0.1:{}", free_port()))
        .env("KUMI_DB", dir.join("pub2.db"))
        .output()
        .unwrap();
    assert!(!short.status.success() && String::from_utf8_lossy(&short.stderr).contains("at least 16"));

    let dash = Command::new(&bin)
        .current_dir(&dir)
        .env_remove("KUMI_DEV")
        .env_remove("KUMI_SECRET")
        .env("KUMI_DASHBOARD", "role:admin")
        .env("KUMI_ADDR", format!("127.0.0.1:{}", free_port()))
        .env("KUMI_DB", dir.join("pub3.db"))
        .output()
        .unwrap();
    assert!(!dash.status.success() && String::from_utf8_lossy(&dash.stderr).contains("KUMI_SECRET"));

    // 4. Adding `request_meta = true` makes BOTH `kumi secrets` AND the server require `KUMI_SECRET`.
    write_file(
        &dir,
        "scripts/site/home/spec.toml",
        r#"kind = "page"
route = "GET /"
format = "json"
actor = "public"

[effects]
request_meta = true

[output]
ok = "bool"

[[example]]
name = "serves home"
ok = { ok = true }
"#,
    );
    let (ok, sec_out) = kumi(&dir, &["secrets"]);
    assert!(ok && sec_out.contains("KUMI_SECRET") && sec_out.contains("request_meta"), "{sec_out}");
    let _ = build_plain(&dir);
    let bin2 = dir.join(".kumi/dev/pubsite");
    let refused = Command::new(&bin2)
        .current_dir(&dir)
        .env_remove("KUMI_DEV")
        .env_remove("KUMI_SECRET")
        .env("KUMI_ADDR", format!("127.0.0.1:{}", free_port()))
        .env("KUMI_DB", dir.join("pub4.db"))
        .output()
        .unwrap();
    assert!(!refused.status.success() && String::from_utf8_lossy(&refused.stderr).contains("KUMI_SECRET"));
}

#[test]
fn transitive_helper_deps_survive_char_quote_literals() {
    let dir = tmp("helper-char-quote");
    write_file(&dir, "kumi.toml", "name = \"helperquote\"\nformat = 1\nschema = \"schema.sql\"\n");
    write_file(&dir, "schema.sql", "CREATE TABLE items (id INTEGER PRIMARY KEY);\n");
    write_file(&dir, "helpers/time.rs", "pub fn label(ms: i64) -> String { format!(\"t={ms}\") }\n");
    // Reproduces `helpers/emails.rs` having `.replace('"', "&quot;")` and `b'"'` BEFORE calling
    // `helpers::time::label(...)` across a shard boundary.
    write_file(
        &dir,
        "helpers/emails.rs",
        r#"//! Email renderer helper with inner doc comment and quote char literals.
pub fn esc<'a>(s: &'a str) -> String {
    let _q = b'"';
    s.replace('&', "&amp;").replace('"', "&quot;")
}
pub fn render(title: &str, ms: i64) -> String {
    let ts = helpers::time::label(ms);
    format!("{} ({ts})", esc(title))
}
"#,
    );
    write_file(
        &dir,
        "scripts/mail/preview/spec.toml",
        r#"kind = "page"
route = "GET /preview"
format = "json"
actor = "public"

[output]
text = "text"

[[example]]
name = "renders via transitive helper after char quote literal"
now = 1800000000000
ok = { text = "A &quot;B&quot; (t=1800000000000)" }
"#,
    );
    write_file(
        &dir,
        "scripts/mail/preview/body.rs",
        "pub fn run(cx: &mut Cx, _i: Input) -> Result<Output, Error> { Ok(Output { text: helpers::emails::render(\"A \\\"B\\\"\", cx.now) }) }\n",
    );
    let (ok, out) = kumi(&dir, &["check"]);
    assert!(ok, "check failed with transitive helper after char quote literal:\n{out}");
    let (ok, out) = kumi(&dir, &["test"]);
    assert!(ok, "test failed with transitive helper after char quote literal:\n{out}");
    let _ = build_plain(&dir);
}
