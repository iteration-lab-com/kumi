//! Integration tests for batch 17 components, JWT, PostgreSQL planner stability, and ergonomics:
//! 1. `kumi add` staging copies `queries.toml`, `types.toml`, `helpers/`, `fixtures/`, `islands/`
//!    so adding a component to a real multi-module app works without `E055`; and
//!    `kumi component remove <name> [--dry-run]` removes component-owned files cleanly.
//! 2. `[security] worker_src`, `[examples] secrets` defaults, local `[types.<Name>]` shadowing
//!    shared `types.toml`, `cx.http.delete_json`, `http_sent`/`http_contains`/`http_lacks` on
//!    failing (`err = "..."`) examples (preserving waited calls, rolling back `post_json_later`),
//!    `| iso` on Unix-ms `int`, and `{% if back %}` in `layouts/error.html`.
//! 3. `[sessions] max_age` in `kumi.toml` (live `Set-Cookie: Max-Age=...` + bounds validation).
//! 4. `kumi test <filter>` notice when helper unit tests are skipped by a filter.
//! 5. `kumi serve --watch` child lifetime bound via stdin watch (no orphan on SIGKILL).
//! 6. PostgreSQL `E106` planner stability: partial index scan, correlated subquery, cold-vs-warm
//!    determinism, and unindexed full scan still refused.
use crate::pgkit;
use pgkit::*;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[test]
fn component_add_stages_shared_files_and_component_remove_cleans_up() {
    let dir = tmp("batch17-component-stage-remove");
    let _ = std::fs::remove_dir_all(&dir);
    write(&dir, "kumi.toml", "name = \"b17comp\"\n");
    write(&dir, "schema.sql", "CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT NOT NULL);\n");
    write(&dir, "queries.toml", "[item_by_id]\nsql = \"SELECT id, name FROM items WHERE id = :id\"\nargs = { id = \"int\" }\nreturns = \"one?\"\n");
    write(&dir, "types.toml", "[ItemTag]\nlabel = { type = \"text\", max = 40 }\n");
    write(&dir, "helpers/text.rs", "pub fn clean(s: &str) -> String { s.trim().to_string() }\n");
    write(&dir, "fixtures/base.sql", "INSERT INTO items (id, name) VALUES (1, 'Starter');\n");
    write(&dir, "layouts/main.html", "<!doctype html><html><body>{{ content }}</body></html>\n");
    script(
        &dir,
        "items/show",
        r#"kind = "page"
route = "GET /items/:id"
actor = "public"
layout = "main"

[input]
id = "int"

[output]
name = "text"
tag = "ItemTag"

[errors]
not_found = 404

[effects]
read = ["items"]

[query.item_by_id]
use = "item_by_id"

[[example]]
name = "shows item using shared query, type, helper and fixture"
fixtures = ["base"]
input = { id = 1 }
ok = { name = "Starter", tag = { label = "ok" } }

[[example]]
name = "missing item returns not_found"
input = { id = 999 }
err = "not_found"
"#,
        r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let row = cx.db.item_by_id(input.id)?.ok_or(Error::NotFound)?;
    Ok(Output { name: helpers::text::clean(&row.name), tag: ItemTag { label: "ok".to_string() } })
}
"#,
    );
    write(&dir, "scripts/items/show/view.html", "<h1>{{ name }}</h1><p>{{ tag.label }}</p>\n");

    let (ok, out) = kumi(&dir, &["test"]);
    assert!(ok, "base app test failed:\n{out}");

    // Adding a component must stage queries.toml, types.toml, helpers/, fixtures/ cleanly.
    let (ok, out) = kumi(&dir, &["add", "clerk-auth"]);
    assert!(ok, "kumi add clerk-auth failed on app with shared files:\n{out}");
    assert!(dir.join("scripts/clerk/exchange/spec.toml").exists());
    assert!(dir.join("components/clerk-auth/component.toml").exists());
    assert!(dir.join("components.lock").exists());

    // Dry-run remove leaves files intact.
    let (ok, out) = kumi(&dir, &["component", "remove", "clerk-auth", "--dry-run"]);
    assert!(ok, "kumi component remove --dry-run failed:\n{out}");
    assert!(out.contains("dry run"), "{out}");
    assert!(dir.join("scripts/clerk/exchange/spec.toml").exists());

    // Real remove deletes component scripts, reference copy, and lock entry while keeping schema.sql and app scripts.
    let (ok, out) = kumi(&dir, &["component", "remove", "clerk-auth"]);
    assert!(ok, "kumi component remove failed:\n{out}");
    assert!(!dir.join("scripts/clerk/exchange/spec.toml").exists());
    assert!(!dir.join("components/clerk-auth").exists());
    assert!(!dir.join("components.lock").exists());
    assert!(dir.join("schema.sql").exists());
    assert!(dir.join("scripts/items/show/spec.toml").exists());

    let (ok, out) = kumi(&dir, &["test"]);
    assert!(ok, "app tests should remain green after component remove:\n{out}");
}

#[test]
fn worker_src_examples_secrets_type_shadowing_delete_json_err_http_iso_and_error_back() {
    let dir = tmp("batch17-ergonomics");
    let _ = std::fs::remove_dir_all(&dir);
    write(
        &dir,
        "kumi.toml",
        r#"name = "b17erg"

[security]
worker_src = ["blob:"]

[security.dev]
worker_src = ["http://127.0.0.1:*"]
"#,
    );
    write(&dir, "schema.sql", "CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT NOT NULL);\n");
    write(&dir, "types.toml", "[ItemInfo]\nid = \"int\"\n");
    write(&dir, "layouts/main.html", "<!doctype html><html><body>{{ content }}</body></html>\n");
    write(
        &dir,
        "layouts/error.html",
        r#"<!doctype html><html><body><h1>{{ status }}</h1><p>{{ message }}</p>{% if back %}<a href="{{ back }}">Back</a>{% else %}<span>No back link</span>{% end %}</body></html>"#,
    );
    write(&dir, "helpers/math.rs", "pub fn double(n: i64) -> i64 { n * 2 }\n");
    write(&dir, "helpers/math_test.rs", "#[test]\nfn doubles_number() { assert_eq!(helpers::math::double(3), 6); }\n");

    // 1. Page testing [security] worker_src header, local [types.ItemInfo] shadowing types.toml, and | iso on int.
    script(
        &dir,
        "web/home",
        r#"kind = "page"
route = "GET /"
actor = "public"
layout = "main"

[types.ItemInfo]
label = { type = "text", max = 40 }

[input]

[output]
info = "ItemInfo"
when_ms = "int"

[[example]]
name = "renders iso timestamp from int, shadowed local type, and worker-src CSP"
input = {}
ok = { info = { label = "local" }, when_ms = 1764840600000 }
html_contains = ["2025-12-04T09:30:00.000Z", "local"]
headers_contain = ["worker-src 'self' blob:"]
"#,
        r#"pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> {
    Ok(Output { info: ItemInfo { label: "local".to_string() }, when_ms: 1764840600000 })
}
"#,
    );
    write(&dir, "scripts/web/home/view.html", "<p>{{ info.label }}</p><time>{{ when_ms | iso }}</time>\n");

    // 2. Action testing [examples] secrets defaults + override, cx.http.delete_json, and http_sent/contains/lacks on err example.
    script(
        &dir,
        "api/revoke",
        r#"kind = "action"
route = "POST /api/revoke"
actor = "public"

[input]
token = { type = "text", max = 64 }
fail_after = "bool"

[output]
revoked = "bool"

[errors]
upstream = { status = 424, message = "Upstream refused" }

[effects]
secrets = ["INTERNAL_KEY"]
http = [{ host = "127.0.0.1", headers = ["x-caller"] }]

[examples]
secrets = { INTERNAL_KEY = "shared-default-secret" }

[[example]]
name = "uses [examples] secrets default and sends DELETE with JSON body"
input = { token = "tok_1", fail_after = false }
http = [{ status = 200, body = '{"ok":true}' }]
ok = { revoked = true }
http_sent = 2
http_contains = ["DELETE http://127.0.0.1:9/sessions", '{"token":"tok_1"}']

[[example]]
name = "failing example preserves waited delete_json request and drops post_json_later"
input = { token = "tok_err", fail_after = true }
http = [{ status = 500, body = '{"err":"boom"}' }]
err = "upstream"
http_sent = 1
http_contains = ["DELETE http://127.0.0.1:9/sessions", '{"token":"tok_err"}']
http_lacks = ["/audit-later"]

[[example]]
name = "per-example secrets overrides [examples] secrets default"
secrets = { INTERNAL_KEY = "other-secret" }
input = { token = "tok_2", fail_after = false }
err = "forbidden"
http_sent = 0
"#,
        r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    if !cx.secrets.equals("INTERNAL_KEY", "shared-default-secret") {
        return Err(Error::Forbidden);
    }
    let body = format!("{{\"token\":{}}}", json_text(&input.token));
    let ans = cx.http.header("x-caller", "b17").delete_json("http://127.0.0.1:9/sessions", &body);
    cx.http.post_json_later("http://127.0.0.1:9/audit-later", &body);
    if input.fail_after || !ans.ok() {
        return Err(Error::Upstream);
    }
    Ok(Output { revoked: true })
}
"#,
    );

    // Full test run passes everything including helpers.
    let (ok, out) = kumi(&dir, &["test"]);
    assert!(ok, "batch17 ergonomics test failed:\n{out}");
    assert!(!out.contains("helper unit tests were not run"), "full test must not print skipped-helpers note:\n{out}");

    // Filtered test run not matching helpers prints the one-line note.
    let (ok, out) = kumi(&dir, &["test", "web/home"]);
    assert!(ok, "filtered test web/home failed:\n{out}");
    assert!(out.contains("helper unit tests were not run under this filter"), "expected helper notice:\n{out}");

    // Filtered test run targeting helpers does NOT print the notice.
    let (ok, out) = kumi(&dir, &["test", "helpers"]);
    assert!(ok, "filtered test helpers failed:\n{out}");
    assert!(!out.contains("helper unit tests were not run"), "helpers filter must not print skipped note:\n{out}");

    // Direct unit check on render_error_template with {% if back %}.
    let tmpl = r#"<h1>{{ status }}</h1>{% if back %}<a href="{{ back }}">Back</a>{% else %}<span>None</span>{% end %}"#;
    let with_back = kumi_rt::http::render_error_template(tmpl, 404, "not_found", "Gone", "/home");
    assert_eq!(with_back, r#"<h1>404</h1><a href="/home">Back</a>"#);
    let without_back = kumi_rt::http::render_error_template(tmpl, 404, "not_found", "Gone", "");
    assert_eq!(without_back, "<h1>404</h1><span>None</span>");
}

#[test]
fn sessions_max_age_validation_and_live_cookie() {
    let dir = tmp("batch17-sessions-max-age");
    let _ = std::fs::remove_dir_all(&dir);
    // Out-of-range max_age is refused by kumi check.
    write(&dir, "kumi.toml", "name = \"b17sess\"\n\n[sessions]\nmax_age = 10\n");
    write(&dir, "schema.sql", "CREATE TABLE items (id INTEGER PRIMARY KEY);\n");
    let (ok, out) = kumi(&dir, &["check", "--no-compile"]);
    assert!(!ok && out.contains("between 60 and 31536000"), "expected range error:\n{out}");

    // Valid max_age = 3600 is emitted in Set-Cookie on sign-in.
    write(&dir, "kumi.toml", "name = \"b17sess\"\n\n[sessions]\nmax_age = 3600\n");
    script(
        &dir,
        "auth/login",
        r#"kind = "action"
route = "POST /login"
actor = "public"

[input]

[output]
ok = "bool"

[effects]
session = true

[[example]]
name = "signs in"
input = {}
ok = { ok = true }
session = "signed_in"
"#,
        "pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> { cx.session.sign_in(1, \"user\"); Ok(Output { ok: true }) }\n",
    );
    let (ok, out) = kumi(&dir, &["build"]);
    assert!(ok, "build failed:\n{out}");
    let bin = dir.join(".kumi/dev/b17sess");
    let port = free_port();
    let addr = format!("127.0.0.1:{port}");
    let mut child = Command::new(&bin)
        .env("KUMI_ADDR", &addr)
        .env("KUMI_DB", dir.join(".kumi/sess.db"))
        .env("KUMI_DEV", "1")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn built server");
    wait_port(port);

    let resp = http_raw(port, "POST /login HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}");
    let _ = child.kill();
    let _ = child.wait();
    assert!(resp.contains("Max-Age=3600"), "expected Max-Age=3600 in Set-Cookie:\n{resp}");
}

#[cfg(unix)]
#[test]
fn serve_watch_does_not_orphan_child_on_sigkill() {
    let dir = tmp("batch17-serve-watch-cleanup");
    let _ = std::fs::remove_dir_all(&dir);
    write(&dir, "kumi.toml", "name = \"b17watch\"\n");
    write(&dir, "schema.sql", "CREATE TABLE items (id INTEGER PRIMARY KEY);\n");
    script(
        &dir,
        "web/ping",
        r#"kind = "page"
route = "GET /ping"
actor = "public"
format = "json"

[input]

[output]
ok = "bool"

[[example]]
name = "pings"
input = {}
ok = { ok = true }
"#,
        "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> { Ok(Output { ok: true }) }\n",
    );
    let (ok, out) = kumi(&dir, &["build"]);
    assert!(ok, "prebuild failed:\n{out}");

    let port = free_port();
    let addr = format!("127.0.0.1:{port}");
    let mut watcher = Command::new(kumi_bin())
        .current_dir(&dir)
        .args(["serve", "--watch"])
        .env("KUMI_ADDR", &addr)
        .env("KUMI_DEV", "1")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn kumi serve --watch");
    wait_port(port);

    // Hard-kill the watcher process: the child server must observe stdin EOF and free the port.
    let _ = watcher.kill();
    let _ = watcher.wait();

    let deadline = Instant::now() + Duration::from_secs(5);
    let mut freed = false;
    while Instant::now() < deadline {
        if TcpListener::bind(("127.0.0.1", port)).is_ok() {
            freed = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(freed, "port {port} remained bound after SIGKILL on `kumi serve --watch` (child server orphaned)");
}

#[test]
fn pg_e106_partial_index_correlated_subquery_and_cold_warm_stability() {
    let Some(pg) = Pg::start("batch17-pg-e106") else { return };
    let dir = tmp("batch17-pg-e106-app");
    let _ = std::fs::remove_dir_all(&dir);
    write(&dir, "kumi.toml", "name = \"b17pg\"\ndatabase = \"postgres\"\nseed = \"seed.sql\"\n");
    write(
        &dir,
        "schema.sql",
        r#"CREATE TABLE clients (
  id BIGINT GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY,
  team_id BIGINT NOT NULL,
  status TEXT NOT NULL DEFAULT 'active',
  note TEXT NOT NULL DEFAULT ''
);
CREATE INDEX clients_team_idx ON clients (team_id);
CREATE INDEX clients_active_idx ON clients (id) WHERE status = 'active';

CREATE TABLE api_keys (
  id BIGINT GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY,
  team_id BIGINT NOT NULL,
  label TEXT NOT NULL
);
CREATE INDEX api_keys_team_idx ON api_keys (team_id);
"#,
    );
    write(
        &dir,
        "seed.sql",
        "INSERT INTO clients (id, team_id, status, note) VALUES (1, 10, 'active', 'hi');\nINSERT INTO api_keys (id, team_id, label) VALUES (1, 10, 'k1');\n",
    );

    // 1. Correlated subquery + partial index lookup must pass E106 on both cold and warm runs.
    script(
        &dir,
        "clients/summary",
        r#"kind = "page"
route = "GET /clients/:id"
actor = "public"
format = "json"

[input]
id = "int"

[output]
id = "int"
key_count = "int"
active_count = "int"

[effects]
read = ["clients", "api_keys"]

[query.summary]
sql = """
SELECT c.id,
       (SELECT COUNT(*) FROM api_keys k WHERE k.team_id = c.team_id) AS key_count
FROM clients c
WHERE c.id = :id
"""
args = { id = "int" }
cols = { key_count = "int" }
returns = "one?"

[query.active_count]
sql = "SELECT COUNT(*) FROM clients WHERE status = 'active'"
args = {}
returns = "scalar:int"

[[example]]
name = "loads summary and active count"
seed = "INSERT INTO clients (id, team_id, status, note) VALUES (1, 10, 'active', 'hi'); INSERT INTO api_keys (id, team_id, label) VALUES (1, 10, 'k1');"
input = { id = 1 }
ok = { id = 1, key_count = 1, active_count = 1 }
"#,
        r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let row = cx.db.summary(input.id)?.ok_or(Error::NotFound)?;
    let active_count = cx.db.active_count()?;
    Ok(Output { id: row.id, key_count: row.key_count, active_count })
}
"#,
    );

    // Cold check.
    let (ok, out) = pg.kumi(&dir, &["check", "--no-compile"]);
    assert!(ok, "cold pg check failed (unexpected E106):\n{out}");

    // Warm check after removing .kumi/pg-check (schema already exists in Postgres after seed rolled back).
    let _ = std::fs::remove_file(dir.join(".kumi/pg-check"));
    let (ok, out) = pg.kumi(&dir, &["check", "--no-compile"]);
    assert!(ok, "warm pg check drifted (unexpected E106):\n{out}");

    // Unindexed full scan must STILL be refused with E106.
    script(
        &dir,
        "clients/by_note",
        r#"kind = "page"
route = "GET /by-note"
actor = "public"
format = "json"

[input]
note = { type = "text", max = 64 }

[output]
n = "int"

[effects]
read = ["clients"]

[query.by_note]
sql = "SELECT COUNT(*) FROM clients WHERE note = :note"
args = { note = "text" }
returns = "scalar:int"

[[example]]
name = "counts by note"
input = { note = "hi" }
ok = { n = 0 }
"#,
        "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> { Ok(Output { n: cx.db.by_note(&input.note)? }) }\n",
    );
    let (ok, out) = pg.kumi(&dir, &["check", "--no-compile"]);
    assert!(!ok && out.contains("E106"), "unindexed query must still trigger E106:\n{out}");
}

fn free_port() -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral port");
    l.local_addr().unwrap().port()
}

fn wait_port(port: u16) {
    let deadline = Instant::now() + Duration::from_secs(15);
    while Instant::now() < deadline {
        if TcpStream::connect(("127.0.0.1", port)).is_ok() {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("server did not open 127.0.0.1:{port} in time");
}

fn http_raw(port: u16, req: &str) -> String {
    let mut s = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    s.write_all(req.as_bytes()).unwrap();
    let mut buf = String::new();
    let _ = s.read_to_string(&mut buf);
    buf
}
