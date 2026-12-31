//! Integration tests for batch 16 production & PostgreSQL ergonomics:
//! 1. `omit_none = true` with optional Copy scalars (`bool?`, `int?`, `float?`) + `json_lacks`.
//! 2. Job inputs named `key` / `delay_ms` with both normal and `_once` queueing.
//! 3. `cx.secrets.hmac_sha256_hex`, `cx.meta.origin`, `cx.payload.sha256()`, `HttpAnswer::none()`,
//!    `[examples] env` defaults, `[examples] seed` semicolon joining, and `file_text_lacks`.
//! 4. `[security.dev]` dev-only CSP origins (merged only under `KUMI_DEV=1` in dev builds).
//! 5. PostgreSQL `int` arguments beside small integer literals (`NULLIF(:ms, 0)`, `:now - 60000`,
//!    `(:site = 0 OR id = :site)`) upgraded to `bigint` without SQLSTATE 22003.
//! 6. `LIVE_JS` `data-live-keep` + `kumi:live` event and `run::is_busy` classification.
use crate::pgkit;
use pgkit::*;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::time::{Duration, Instant};

#[test]
fn omit_none_copy_scalars_job_key_secrets_hmac_origin_payload_sha256_and_lacks() {
    let dir = tmp("batch16-core");
    let _ = std::fs::remove_dir_all(&dir);
    write(&dir, "kumi.toml", "name = \"b16core\"\n");
    write(&dir, "schema.sql", "CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT NOT NULL);\n");

    // 1. Job whose inputs are named `key` and `delay_ms` (previously collided in JobQueue codegen).
    script(
        &dir,
        "ops/sync",
        r#"kind = "job"

[input]
key = { type = "text", max = 64 }
delay_ms = { type = "int", min = 0 }

[output]
ok = "bool"

[[example]]
name = "runs with key and delay_ms inputs"
input = { key = "k1", delay_ms = 5 }
ok = { ok = true }
"#,
        "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> { Ok(Output { ok: true }) }\n",
    );

    // 2. Action testing omit_none with bool?/int?/float?, [types.*], json_lacks, cx.secrets.hmac_sha256_hex,
    //    cx.meta.origin, [examples] env, [examples] seed without trailing semicolon, and job `key` input.
    script(
        &dir,
        "api/check",
        r#"kind = "action"
route = "POST /api/check"
actor = "public"
omit_none = true

[types.Flags]
active = "bool?"
rank = "int?"
score = "float?"

[input]
show = "bool"
token_text = { type = "text", max = 64 }

[output]
origin = "text"
sig = "text"
env_site = "text"
item_count = "int"
flag = "bool?"
count = "int?"
ratio = "float?"
nested = "Flags"

[effects]
read = ["items"]
jobs = ["ops/sync"]
request_meta = true
secrets = ["SIGN_SECRET"]
env = ["SITE_URL"]

[query.count_items]
sql = "SELECT COUNT(*) FROM items"
returns = "scalar:int"
allow_scan = true

[examples]
seed = "INSERT INTO items (id, name) VALUES (1, 'base')"
env = { SITE_URL = "https://default.example" }

[[example]]
name = "omits none copy scalars and computes secret hmac + origin"
seed = "INSERT INTO items (id, name) VALUES (2, 'extra');"
meta = { origin = "https://widget.example" }
secrets = { SIGN_SECRET = "s3cr3t" }
input = { show = false, token_text = "hello" }
ok = { origin = "https://widget.example", env_site = "https://default.example", item_count = 2 }
json_contains = ["\"origin\":\"https://widget.example\"", "\"nested\":{}"]
json_lacks = ["\"flag\":", "\"count\":", "\"ratio\":", "\"active\":", "\"rank\":", "\"score\":"]
jobs = 1

[[example]]
name = "emits present copy scalars and overrides default env"
env = { SITE_URL = "https://override.example" }
meta = { origin = "https://other.example" }
secrets = { SIGN_SECRET = "s3cr3t" }
input = { show = true, token_text = "hello" }
ok = { env_site = "https://override.example", item_count = 1, flag = true, count = 7 }
json_contains = ["\"flag\":true", "\"count\":7", "\"ratio\":1.5", "\"active\":false", "\"rank\":3", "\"score\":2.25"]
jobs = 1
"#,
        r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let item_count = cx.db.count_items()?;
    let sig = cx.secrets.hmac_sha256_hex("SIGN_SECRET", &input.token_text).unwrap_or_default();
    let env_site = cx.env.get("SITE_URL").unwrap_or("").to_string();
    cx.jobs.ops_sync_once(0, "dedupe-1", "payload-key", 42);
    let _empty_http = HttpAnswer::none();
    let (flag, count, ratio, nested) = if input.show {
        (Some(true), Some(7), Some(1.5), Flags { active: Some(false), rank: Some(3), score: Some(2.25) })
    } else {
        (None, None, None, Flags { active: None, rank: None, score: None })
    };
    Ok(Output { origin: cx.meta.origin.clone(), sig, env_site, item_count, flag, count, ratio, nested })
}
"#,
    );

    // 3. Signed webhook verifying cx.payload.sha256().
    script(
        &dir,
        "hooks/event",
        r#"kind = "action"
route = "POST /hooks/event"
actor = "public"

[webhook]
scheme = "hmac-sha256"
header = "x-sig"
secret = "HOOK_SECRET"

[input]

[output]
digest = "text"

[[example]]
name = "computes raw payload sha256"
signed = true
payload = '{"id":"evt_1"}'
ok = { digest = "40993c639ffb5f13a0a2ef5c93c965f10b405f2b87a379272381da2dbc158dfa" }
"#,
        r#"pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> {
    Ok(Output { digest: cx.payload.sha256().to_string() })
}
"#,
    );

    // 4. File download verifying `file_text_lacks`.
    script(
        &dir,
        "exports/csv",
        r#"kind = "page"
route = "GET /export.csv"
actor = "public"

[output]
file = { types = ["text/csv"], max_bytes = 4096 }

[[example]]
name = "checks file_text_contains and file_text_lacks"
input = {}
ok = {}
file_name = "items.csv"
file_type = "text/csv"
file_text_contains = ["id,name", "1,alpha"]
file_text_lacks = ["secret_tenant"]
"#,
        r#"pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> {
    Ok(Output { file: FileAnswer::text("items.csv", "text/csv", "id,name\r\n1,alpha\r\n".to_string()) })
}
"#,
    );

    let (ok, out) = kumi(&dir, &["test", "--fresh"]);
    assert!(ok, "kumi test failed:\n{out}");
    assert!(!out.contains("E901"), "interpreter disagreed:\n{out}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn security_dev_csp_applies_only_in_dev_mode() {
    let dir = tmp("batch16-secdev");
    let _ = std::fs::remove_dir_all(&dir);
    write(
        &dir,
        "kumi.toml",
        r#"name = "secdev"

[security]
frame_src = ["https://prod.example"]

[security.dev]
frame_src = ["http://127.0.0.1:*"]
media_src = ["http://127.0.0.1:*"]
"#,
    );
    write(&dir, "schema.sql", "CREATE TABLE t (id INTEGER PRIMARY KEY);\n");
    script(
        &dir,
        "site/home",
        r#"kind = "page"
route = "GET /"
actor = "public"
title = "Home"

[output]
ok = "bool"

[[example]]
name = "ok"
input = {}
ok = { ok = true }
"#,
        "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> { Ok(Output { ok: true }) }\n",
    );
    write(&dir, "scripts/site/home/view.html", "<p>hi</p>\n");

    let (ok, out) = kumi(&dir, &["build"]);
    assert!(ok, "kumi build failed:\n{out}");
    let bin = dir.join(".kumi/dev/secdev");

    let fetch_csp = |dev: bool| -> String {
        let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let db = dir.join(if dev { "dev.db" } else { "prod.db" });
        let mut cmd = std::process::Command::new(&bin);
        cmd.env("KUMI_ADDR", format!("127.0.0.1:{port}"))
            .env("KUMI_DB", &db)
            .env("KUMI_SECRET", "0123456789abcdef0123456789abcdef")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        if dev {
            cmd.env("KUMI_DEV", "1");
        } else {
            cmd.env_remove("KUMI_DEV");
        }
        let mut child = cmd.spawn().unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut resp = String::new();
        while Instant::now() < deadline {
            if let Ok(mut s) = TcpStream::connect(("127.0.0.1", port)) {
                let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
                let req = format!("GET / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAccept: text/html\r\nConnection: close\r\n\r\n");
                let _ = s.write_all(req.as_bytes());
                let _ = s.read_to_string(&mut resp);
                if !resp.is_empty() {
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = child.kill();
        let _ = child.wait();
        resp
    };

    let dev_resp = fetch_csp(true);
    assert!(
        dev_resp.contains("https://prod.example") && dev_resp.contains("http://127.0.0.1:*") && dev_resp.contains("media-src"),
        "expected [security.dev] CSP under KUMI_DEV=1:\n{dev_resp}"
    );
    let prod_resp = fetch_csp(false);
    assert!(prod_resp.contains("https://prod.example") && !prod_resp.contains("http://127.0.0.1:*"), "prod response leaked [security.dev] CSP:\n{prod_resp}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn postgres_int_param_next_to_literal_binds_as_bigint() {
    let Some(pg) = Pg::start("batch16-int8") else {
        return;
    };
    let dir = tmp("batch16-pg-int8");
    let _ = std::fs::remove_dir_all(&dir);
    write(&dir, "kumi.toml", "name = \"pgint8\"\ndatabase = \"postgres\"\n");
    write(
        &dir,
        "schema.sql",
        "CREATE TABLE events (id BIGSERIAL PRIMARY KEY, site_id BIGINT NOT NULL, at_ms BIGINT NOT NULL);\nCREATE INDEX events_site_at ON events (site_id, at_ms);\n",
    );
    script(
        &dir,
        "events/recent",
        r#"kind = "page"
route = "GET /events"
actor = "public"

[input]
site = { type = "int", min = 0 }
until_ms = { type = "int", min = 0 }

[output]
n = "int"

[effects]
read = ["events"]

[query.count_recent]
sql = "SELECT COUNT(*) FROM events WHERE (:site = 0 OR site_id = :site) AND at_ms >= (:now - 3600000) AND (NULLIF(:until_ms, 0) IS NULL OR at_ms <= NULLIF(:until_ms, 0))"
args = { site = "int", now = "int", until_ms = "int" }
returns = "scalar:int"
allow_scan = true

[[example]]
name = "handles 64-bit timestamps and large site ids without 22003"
now = 1794783600000
seed = "INSERT INTO events (site_id, at_ms) VALUES (9000000000, 1794783000000);"
input = { site = 9000000000, until_ms = 1794783600000 }
ok = { n = 1 }
"#,
        r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let n = cx.db.count_recent(input.site, cx.now, input.until_ms)?;
    Ok(Output { n })
}
"#,
    );
    write(&dir, "scripts/events/recent/view.html", "<p>{{ n }}</p>\n");

    let (ok, out) = pg.kumi(&dir, &["test", "--fresh"]);
    assert!(ok, "PG int8 upgrade test failed:\n{out}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn live_js_and_busy_classification() {
    assert!(kumi_rt::live::LIVE_JS.contains("data-live-keep"));
    assert!(kumi_rt::live::LIVE_JS.contains("data-live-hold"));
    assert!(kumi_rt::live::LIVE_JS.contains("data-live-src"));
    assert!(kumi_rt::live::LIVE_JS.contains("kumi:live"));
    assert!(kumi_rt::run::is_busy(&kumi_rt::db::DbError("SQLSTATE 40001: could not serialize access".into())));
    assert!(kumi_rt::run::is_busy(&kumi_rt::db::DbError("SQLSTATE 40P01: deadlock detected".into())));
    assert!(!kumi_rt::run::is_busy(&kumi_rt::db::DbError("SQLSTATE 23505: unique violation".into())));
}

#[test]
fn live_page_422_holds_refusal_and_template_comments_are_stripped() {
    let dir = tmp("batch16-live422");
    let _ = std::fs::remove_dir_all(&dir);
    write(&dir, "kumi.toml", "name = \"live422\"\n");
    write(&dir, "schema.sql", "CREATE TABLE notes (id INTEGER PRIMARY KEY AUTOINCREMENT, body TEXT NOT NULL);\n");
    write(
        &dir,
        "layouts/app.html",
        "{# layout comment must not appear #}<!doctype html><html><head><title>{{ title }}</title></head><body>{{ content }}</body></html>\n",
    );
    script(
        &dir,
        "notes/list",
        r#"kind = "page"
route = "GET /notes"
actor = "public"
title = "Notes"
layout = "app"
live = true

[output]
n = "int"

[effects]
read = ["notes"]

[query.count]
sql = "SELECT COUNT(*) FROM notes"
returns = "scalar:int"
allow_scan = true

[[example]]
name = "strips comments in layout and view"
input = {}
ok = { n = 0 }
html_contains = ["<p>0</p>"]
html_lacks = ["layout comment", "view comment"]
"#,
        "pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> { Ok(Output { n: cx.db.count()? }) }\n",
    );
    write(
        &dir,
        "scripts/notes/list/view.html",
        "{# view comment\nmultiline #}<p>{{ n }}</p>{% if form_error %}<p class=\"err\">{{ form_error }}</p>{% end %}\n",
    );
    script(
        &dir,
        "notes/create",
        r#"kind = "action"
route = "POST /notes/create"
actor = "public"
form = "notes/list"

[input]
body = { type = "text", min = 5, max = 100 }

[output]
ok = "bool"

[effects]
write = ["notes"]

[query.add]
sql = "INSERT INTO notes (body) VALUES (:body)"
args = { body = "text" }
returns = "exec"

[[example]]
name = "adds note"
input = { body = "hello world" }
ok = { ok = true }
"#,
        "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> { cx.db.add(&input.body)?; Ok(Output { ok: true }) }\n",
    );

    let (ok, out) = kumi(&dir, &["test", "--fresh"]);
    assert!(ok, "kumi test failed:\n{out}");

    // Build and verify live HTTP 422 response carries `data-live-hold data-live-src="/notes"`
    // while a normal GET /notes does NOT carry `data-live-hold`.
    let (ok_b, out_b) = kumi(&dir, &["build"]);
    assert!(ok_b, "kumi build failed:\n{out_b}");
    let bin = dir.join(".kumi/dev/live422");
    let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let db = dir.join("live.db");
    let mut child = std::process::Command::new(&bin)
        .env("KUMI_ADDR", format!("127.0.0.1:{port}"))
        .env("KUMI_DB", &db)
        .env("KUMI_DEV", "1")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut get_resp = String::new();
    while Instant::now() < deadline {
        if let Ok(mut s) = TcpStream::connect(("127.0.0.1", port)) {
            let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
            let req = format!("GET /notes HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAccept: text/html\r\nConnection: close\r\n\r\n");
            let _ = s.write_all(req.as_bytes());
            let _ = s.read_to_string(&mut get_resp);
            if !get_resp.is_empty() {
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let post_body = "body=hi";
    let mut post_resp = String::new();
    {
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
        let req = format!(
            "POST /notes/create HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: http://127.0.0.1:{port}\r\nAccept: text/html\r\nContent-Type: application/x-www-form-urlencoded\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{post_body}",
            post_body.len()
        );
        s.write_all(req.as_bytes()).unwrap();
        s.read_to_string(&mut post_resp).unwrap();
    }
    let _ = child.kill();
    let _ = child.wait();

    assert!(get_resp.starts_with("HTTP/1.1 200") && !get_resp.contains("data-live-hold"), "GET /notes unexpected:\n{get_resp}");
    assert!(
        post_resp.starts_with("HTTP/1.1 422")
            && post_resp.contains("data-live-hold data-live-src=\"/notes\"")
            && !post_resp.contains("layout comment")
            && !post_resp.contains("view comment"),
        "POST /notes/create 422 missing data-live-hold / data-live-src:\n{post_resp}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
