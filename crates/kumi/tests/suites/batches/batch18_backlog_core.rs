//! Integration tests for interpreter slice-pattern match arms, Json builders & owned list
//! accessors, 502/503/504 upstream errors, allow_private HTTP hosts, per-page CSP/vendors &
//! `[words]`, structured `jobs_queued.input`, template `loop.*` & numeric `<`/`<=`/`>`/`>=`,
//! `:today` seed clock expansion, `[sessions] idle_timeout`, `kumi:live` bubbling, CLI UX
//! (`kumi jobs`, `kumi serve --stop`, `kumi serve --fixtures`, `kumi render` on PG), and
//! default `kumi init --with` starter CSS.
//!
//!   cargo test -p kumi --test batch18_backlog_core
use crate::pgkit;
use pgkit::*;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[test]
fn interp_slice_patterns_without_comma_and_json_builders() {
    let dir = tmp("b18-interp-json");
    write(&dir, "kumi.toml", "name = \"authz_demo\"\n");
    write(&dir, "schema.sql", "CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT NOT NULL);\n");
    write(
        &dir,
        "helpers/authz.rs",
        r#"pub fn check_scope(raw: &str) -> String {
    let parts: Vec<&str> = raw.split(':').collect();
    match parts.as_slice() {
        ["global", perms] => {
            format!("G:{perms}")
        }
        ["team", tid, perms] => {
            format!("T:{tid}:{perms}")
        }
        ["project", pid, perms] => {
            format!("P:{pid}:{perms}")
        }
        _ => "none".to_string(),
    }
}
"#,
    );
    script(
        &dir,
        "api/build_json",
        r#"kind = "action"
route = "POST /api/build"
actor = "public"

[input]
scope = { type = "text", max = 64 }
raw = { type = "text", max = 512 }

[output]
resolved = "text"
payload = "json"
tags = "list:text"

[effects]

[[example]]
name = "parses slice match arms and builds JSON with owned list accessors"
input = { scope = "team:42:write", raw = "{\"meta\":{\"tags\":[\"alpha\",\"beta\"]}}" }
ok = { resolved = "T:42:write", tags = ["alpha", "beta"] }
json_contains = ["\"scope\":\"T:42:write\"", "\"count\":2", "\"active\":true"]
"#,
        r#"pub fn run(_cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let resolved = helpers::authz::check_scope(&input.scope);
    let parsed = Json::parse(&input.raw).map_err(|_| Error::Invalid("raw: invalid json".to_string()))?;
    let mut tags: Vec<String> = Vec::new();
    for item in parsed.path_items("meta.tags") {
        if let Some(s) = item.text("") {
            tags.push(s.to_string());
        }
    }
    let arr = Json::array(tags.iter().map(|t| Json::str(t)).collect());
    let obj = Json::object(&[
        ("scope", Json::str(&resolved)),
        ("count", Json::int_val(tags.len() as i64)),
        ("active", Json::bool(true)),
        ("empty", Json::null()),
        ("tags", arr),
    ]);
    Ok(Output { resolved, payload: obj.to_text(), tags })
}
"#,
    );
    let (ok, out) = kumi(&dir, &["test", "--fresh"]);
    assert!(ok && !out.contains("E901") && out.contains("behaved as the spec says in kumi's interpreter"), "{out}");
    let (ok, out) = kumi(&dir, &["engines", "--json"]);
    assert!(ok && out.contains("\"different\":[]") && out.contains("\"not_run\":[]"), "{out}");
}

#[test]
fn upstream_5xx_errors_and_allow_private_and_answer_items() {
    let dir = tmp("b18-http-5xx");
    write(&dir, "kumi.toml", "name = \"mesh_app\"\n");
    write(&dir, "schema.sql", "CREATE TABLE nodes (id INTEGER PRIMARY KEY, label TEXT NOT NULL);\n");
    script(
        &dir,
        "mesh/sync",
        r#"kind = "action"
route = "POST /mesh/sync"
actor = "public"

[input]
fail_upstream = "bool"

[output]
labels = "list:text"

[errors]
bad_gateway = 502
upstream_unavailable = { status = 503, message = "Mesh node unavailable." }
gateway_timeout = 504

[effects]
write = ["nodes"]
http = [{ host = "100.64.0.10", allow_private = true }]

[query.insert_node]
sql = "INSERT INTO nodes (label) VALUES (:label)"
args = { label = "text" }
returns = "id"

[[example]]
name = "fetches from private mesh host over plain http and extracts owned items"
input = { fail_upstream = false }
http = [{ status = 200, body = "{\"items\":[{\"label\":\"edge-1\"},{\"label\":\"edge-2\"}]}" }]
ok = { labels = ["edge-1", "edge-2"] }
http_sent = 1

[[example]]
name = "returns 502 bad_gateway"
input = { fail_upstream = true }
http = [{ status = 502, body = "" }]
err = "bad_gateway"

[[example]]
name = "returns 503 upstream_unavailable"
input = { fail_upstream = true }
http = [{ status = 503, body = "" }]
err = "upstream_unavailable"

[[example]]
name = "returns 504 gateway_timeout"
input = { fail_upstream = true }
http = [{ status = 0, body = "" }]
err = "gateway_timeout"
"#,
        r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let ans = cx.http.get("http://100.64.0.10:8080/items");
    if input.fail_upstream {
        if ans.status == 0 {
            return Err(Error::GatewayTimeout);
        }
        if ans.status == 502 {
            return Err(Error::BadGateway);
        }
        if ans.status == 503 {
            return Err(Error::UpstreamUnavailable);
        }
    }
    let mut labels: Vec<String> = Vec::new();
    for item in ans.items("items") {
        if let Some(l) = item.text("label") {
            let _ = cx.db.insert_node(l)?;
            labels.push(l.to_string());
        }
    }
    Ok(Output { labels })
}
"#,
    );
    let (ok, out) = kumi(&dir, &["test"]);
    assert!(ok, "{out}");

    // Unsupported 5xx statuses (e.g. 501) remain refused (E018).
    let bad501 = tmp("b18-err-501");
    write(&bad501, "kumi.toml", "name = \"bad501\"\n");
    write(&bad501, "schema.sql", "CREATE TABLE t (id INTEGER PRIMARY KEY);\n");
    script(
        &bad501,
        "a/b",
        "kind = \"action\"\nroute = \"POST /b\"\nactor = \"public\"\n[errors]\nbroke = 501\n[[example]]\nname = \"x\"\ninput = {}\nerr = \"broke\"\n",
        "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> { Err(Error::Broke) }\n",
    );
    let (ok, out) = kumi(&bad501, &["check"]);
    assert!(!ok && out.contains("E018"), "{out}");

    // allow_private = true is refused on wildcard host = "*" (E041).
    let badwild = tmp("b18-wild-priv");
    write(&badwild, "kumi.toml", "name = \"badwild\"\n");
    write(&badwild, "schema.sql", "CREATE TABLE t (id INTEGER PRIMARY KEY);\n");
    script(
        &badwild,
        "a/b",
        "kind = \"action\"\nroute = \"POST /b\"\nactor = \"public\"\n[effects]\nhttp = [{ host = \"*\", allow_private = true }]\n[[example]]\nname = \"x\"\ninput = {}\nok = {}\n",
        "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> { Ok(Output {}) }\n",
    );
    let (ok, out) = kumi(&badwild, &["check"]);
    assert!(!ok && out.contains("E041"), "{out}");
}

#[test]
fn vendors_per_page_csp_words_and_jobs_queued_input() {
    let dir = tmp("b18-csp-words-jobs");
    write(
        &dir,
        "kumi.toml",
        r#"name = "portal"

[vendors.auth]
script_src = ["https://auth.example.com"]
connect_src = ["https://api.auth.example.com"]
"#,
    );
    write(&dir, "schema.sql", "CREATE TABLE users (id INTEGER PRIMARY KEY, email TEXT NOT NULL);\n");
    script(
        &dir,
        "auth/login",
        r#"kind = "page"
route = "GET /login"
actor = "public"
vendors = ["auth"]

[security]
img_src = ["https://cdn.example.com"]

[words]
signing_in = "Signing you in..."
escape_test = "</script><img src=x>"

[[example]]
name = "login gets vendor + per-page CSP and kumi-words JSON script"
input = {}
ok = {}
headers_contain = [
  "script-src 'self' https://auth.example.com",
  "connect-src 'self' https://api.auth.example.com",
  "img-src 'self' data: https://cdn.example.com",
]
html_contains = ["id=\"kumi-words\"", "Signing you in...", "<\\/script>"]
"#,
        "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> { Ok(Output {}) }\n",
    );
    write(&dir, "scripts/auth/login/view.html", "<h1>Login</h1>\n");

    script(
        &dir,
        "auth/about",
        r#"kind = "page"
route = "GET /about"
actor = "public"

[[example]]
name = "about page stays on default strict CSP without vendor origins"
input = {}
ok = {}
html_lacks = ["kumi-words", "auth.example.com"]
"#,
        "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> { Ok(Output {}) }\n",
    );
    write(&dir, "scripts/auth/about/view.html", "<h1>About</h1>\n");

    script(
        &dir,
        "mail/welcome",
        r#"kind = "job"

[input]
user_id = { type = "int", min = 1 }
kind = { type = "text", max = 40 }

[output]

[effects]

[[example]]
name = "runs"
input = { user_id = 7, kind = "welcome" }
ok = {}
"#,
        "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> { Ok(Output {}) }\n",
    );

    script(
        &dir,
        "auth/invite",
        r#"kind = "action"
route = "POST /invite"
actor = "public"

[input]
user_id = { type = "int", min = 1 }

[output]

[effects]
jobs = ["mail/welcome"]

[[example]]
name = "queues welcome job matching structured input subset"
input = { user_id = 7 }
ok = {}
jobs = 1
jobs_queued = [{ script = "mail/welcome", input = { user_id = 7, kind = "welcome" } }]
"#,
        r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    cx.jobs.mail_welcome(0, input.user_id, "welcome");
    Ok(Output {})
}
"#,
    );

    let (ok, out) = kumi(&dir, &["test"]);
    assert!(ok && !out.contains("E901"), "{out}");
    let (ok, out) = kumi(&dir, &["engines", "--json"]);
    assert!(ok && out.contains("\"different\":[]") && out.contains("\"not_run\":[]"), "{out}");
}

#[test]
fn templates_loop_meta_numeric_comparisons_and_seed_today() {
    let dir = tmp("b18-tmpl-loop-cmp");
    write(
        &dir,
        "kumi.toml",
        r#"name = "board"
seed = "seed.sql"

[fixtures]
today_row = "INSERT INTO tasks (id, title, score, due_day, created_ms) VALUES (1, 'First', 10, :today, :now), (2, 'Second', 5, :today, :now), (3, 'Third', 1, :today, :now);"
"#,
    );
    write(
        &dir,
        "schema.sql",
        "CREATE TABLE tasks (id INTEGER PRIMARY KEY, title TEXT NOT NULL, score INTEGER NOT NULL, due_day TEXT NOT NULL, created_ms INTEGER NOT NULL);\n",
    );
    write(&dir, "seed.sql", "INSERT INTO tasks (id, title, score, due_day, created_ms) VALUES (1, 'Seeded', 7, :today, :now);\n");
    script(
        &dir,
        "tasks/list",
        r#"kind = "page"
route = "GET /tasks"
actor = "public"

[input]
min_score = { type = "int", min = 0, max = 100 }

[output]
min_score = "int"
ratio = "float"
tasks = "rows:all"

[effects]
read = ["tasks"]

[query.all]
sql = "SELECT id, title, score, due_day FROM tasks ORDER BY id"
returns = "many"
allow_scan = true

[[example]]
name = "renders loop.index/first/last, numeric comparisons, and :today fixture"
fixtures = ["today_row"]
now = 1796860800000
input = { min_score = 5 }
ok = { tasks = 3 }
html_contains = [
  "[0:F]First(hi:2026-12-10)",
  "[1]Second(eq)",
  "[2:L]Third(lo)",
  "ratio-ok",
]
html_lacks = ["ratio-bad"]
"#,
        r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let tasks = cx.db.all()?;
    Ok(Output { min_score: input.min_score, ratio: 1.5, tasks })
}
"#,
    );
    write(
        &dir,
        "scripts/tasks/list/view.html",
        r#"<ul>{% for t in tasks %}<li>[{{ loop.index }}{% if loop.first %}:F{% end %}{% if loop.last %}:L{% end %}]{{ t.title }}{% if t.score > min_score %}(hi:{{ t.due_day }}){% else if t.score >= min_score %}(eq){% else %}(lo){% end %}</li>{% end %}</ul>
<p>{% if ratio >= 1.5 %}ratio-ok{% end %}{% if ratio < 1 %}ratio-bad{% end %}</p>
"#,
    );

    let (ok, out) = kumi(&dir, &["test", "--fresh"]);
    assert!(ok && !out.contains("E901") && out.contains("behaved as the spec says in kumi's interpreter"), "{out}");
    let (ok, out) = kumi(&dir, &["engines", "--json"]);
    assert!(ok && out.contains("\"different\":[]") && out.contains("\"not_run\":[]"), "{out}");
}

#[test]
fn sessions_idle_timeout_and_live_js_bubbling() {
    use kumi_rt::http::{read_session, read_session_until, refresh_session_cookie, set_session_idle_secs, set_session_max_age_secs, sign_session};
    use kumi_rt::run::Actor;

    // LIVE_JS stays <= 4096 bytes (< 2 KB gzip) and dispatches kumi:live on document with bubbles:1.
    assert!(kumi_rt::live::LIVE_JS.len() <= 4096, "LIVE_JS is {} bytes", kumi_rt::live::LIVE_JS.len());
    assert!(kumi_rt::live::LIVE_JS.contains("bubbles:1") && kumi_rt::live::LIVE_JS.contains("kumi:live"));

    // Sliding idle timeout preserves absolute expiry and expires after idle window.
    set_session_max_age_secs(3600);
    set_session_idle_secs(600);
    let actor = Actor::new(42, "billing.admin");
    let t0 = 1_700_000_000_000;
    let c0 = sign_session("secret-key", &actor, t0);
    assert_eq!(read_session("secret-key", &c0, t0 + 100_000), Some(actor.clone()));
    // Under 25% of 600s (150s) -> no refresh emitted yet.
    assert!(refresh_session_cookie("secret-key", true, &c0, t0 + 100_000).is_none());
    // At 300s (50% of idle window) -> refresh emitted, extending idle deadline to t0+900s while keeping absolute expiry t0+3600s.
    let refreshed = refresh_session_cookie("secret-key", true, &c0, t0 + 300_000).expect("refreshed cookie");
    let val = refreshed[0].split(';').next().unwrap().strip_prefix("kumi_session=").unwrap();
    assert_eq!(read_session_until("secret-key", val, t0 + 800_000), Some((actor.clone(), t0 + 3_600_000)));
    // Original unrefreshed cookie expired after 600s idle.
    assert_eq!(read_session("secret-key", &c0, t0 + 601_000), None);
    // Refreshed cookie expires after 600s past refresh (t0 + 901s).
    assert_eq!(read_session("secret-key", val, t0 + 901_000), None);
    // Reset globals for any other tests in the process.
    set_session_idle_secs(0);
    set_session_max_age_secs(kumi_rt::http::DEFAULT_SESSION_MAX_AGE_SECS);
}

#[test]
fn cli_init_with_css_jobs_and_serve_stop_fixtures() {
    // 1. kumi init --with writes default static/kumi.css and links it in layouts/main.html.
    let parent = tmp("b18-init-css");
    std::fs::create_dir_all(&parent).unwrap();
    let out = Command::new(kumi_bin()).args(["init", "styled_app", "--with", "accounts"]).current_dir(&parent).output().unwrap();
    assert!(out.status.success(), "{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let app_dir = parent.join("styled_app");
    assert!(app_dir.join("static/kumi.css").is_file(), "static/kumi.css missing");
    let layout = std::fs::read_to_string(app_dir.join("layouts/main.html")).unwrap();
    assert!(layout.contains("/static/kumi.css"), "{layout}");

    // 2. kumi jobs --json on unserved app, then kumi serve --fixtures + --stop.
    let dir = tmp("b18-cli-ux");
    write(&dir, "kumi.toml", "name = \"cli_ux\"\n[fixtures]\ndemo = \"INSERT INTO notes (id, body) VALUES (1, 'from-fixture');\"\n");
    write(&dir, "schema.sql", "CREATE TABLE notes (id INTEGER PRIMARY KEY, body TEXT NOT NULL);\n");
    script(
        &dir,
        "notes/list",
        r#"kind = "page"
route = "GET /"
actor = "public"

[output]
notes = "rows:all"

[effects]
read = ["notes"]

[query.all]
sql = "SELECT id, body FROM notes ORDER BY id"
returns = "many"
allow_scan = true

[[example]]
name = "lists"
fixtures = ["demo"]
input = {}
ok = { notes = 1 }
html_contains = ["from-fixture"]
"#,
        "pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> { Ok(Output { notes: cx.db.all()? }) }\n",
    );
    write(&dir, "scripts/notes/list/view.html", "{% for n in notes %}<p>{{ n.body }}</p>{% end %}\n");

    let (ok, out) = kumi(&dir, &["jobs", "--json"]);
    assert!(ok && out.contains("\"pending\":0"), "{out}");

    // Idempotent stop when nothing is running.
    let (ok, out) = kumi(&dir, &["serve", "--stop"]);
    assert!(ok && out.contains("no server is running"), "{out}");

    // Unknown fixture refused with exit 2.
    let (ok, out) = kumi(&dir, &["serve", "--fixtures", "nope"]);
    assert!(!ok && out.contains("unknown fixture `nope`"), "{out}");

    // Start server with --fixtures demo on a free port, fetch /, then stop via `kumi serve --stop`.
    let port = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let mut child = Command::new(kumi_bin())
        .args(["serve", "--port", &port.to_string(), "--fixtures", "demo"])
        .current_dir(&dir)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();

    let deadline = Instant::now() + Duration::from_secs(60);
    let mut body = String::new();
    while Instant::now() < deadline {
        if let Ok(mut sock) = TcpStream::connect(format!("127.0.0.1:{port}")) {
            let _ = sock.set_read_timeout(Some(Duration::from_secs(2)));
            let _ = sock.write_all(b"GET / HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
            let mut resp = String::new();
            let _ = sock.read_to_string(&mut resp);
            if resp.contains("from-fixture") {
                body = resp;
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(body.contains("from-fixture"), "expected fixture row from served app, got: {body}");

    // Inspect kumi jobs against the live SQLite dev DB.
    let (ok, out) = kumi(&dir, &["jobs", "--json"]);
    assert!(ok && out.contains("\"jobs\":[]"), "{out}");

    // Stop via `kumi serve --stop`.
    let (ok, out) = kumi(&dir, &["serve", "--stop"]);
    assert!(ok && out.contains("stopped server"), "{out}");
    let wait_deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < wait_deadline {
        if child.try_wait().ok().flatten().is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = child.kill();
    let _ = child.wait();
}

#[test]
fn pg_isolation_read_committed_and_render_on_postgres() {
    let Some(pg) = Pg::start("b18-pg") else {
        return;
    };
    let dir = tmp("b18-pg-rc-render");
    write(&dir, "kumi.toml", "name = \"pg_rc\"\ndatabase = \"postgres\"\nseed = \"seed.sql\"\n");
    write(&dir, "schema.sql", "CREATE TABLE counters (id BIGINT GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY, n BIGINT NOT NULL);\n");
    write(&dir, "seed.sql", "INSERT INTO counters (id, n) VALUES (1, 99);\n");
    script(
        &dir,
        "counters/bump",
        r#"kind = "action"
route = "POST /counters/:id/bump"
actor = "public"
isolation = "read committed"

[input]
id = { type = "int", min = 1 }

[output]
n = "int"

[effects]
read = ["counters"]
write = ["counters"]

[query.bump]
sql = "UPDATE counters SET n = n + 1 WHERE id = :id RETURNING n"
args = { id = "int" }
returns = "one?"

[[example]]
name = "increments under read committed isolation"
seed = "INSERT INTO counters (id, n) VALUES (1, 10);"
input = { id = 1 }
ok = { n = 11 }
"#,
        r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let row = cx.db.bump(input.id)?.ok_or_else(|| Error::Invalid("id: missing".into()))?;
    Ok(Output { n: row.n })
}
"#,
    );
    script(
        &dir,
        "counters/show",
        r#"kind = "page"
route = "GET /counters/:id"
actor = "public"

[input]
id = { type = "int", min = 1 }

[output]
n = "int"

[effects]
read = ["counters"]

[query.one]
sql = "SELECT n FROM counters WHERE id = :id"
args = { id = "int" }
returns = "one?"

[[example]]
name = "shows counter"
seed = "INSERT INTO counters (id, n) VALUES (1, 42);"
input = { id = 1 }
ok = { n = 42 }
html_contains = ["Counter: 42"]
"#,
        r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let row = cx.db.one(input.id)?.ok_or_else(|| Error::Invalid("id: missing".into()))?;
    Ok(Output { n: row.n })
}
"#,
    );
    write(&dir, "scripts/counters/show/view.html", "<p>Counter: {{ n }}</p>\n");

    let (ok, out) = pg.kumi(&dir, &["test"]);
    assert!(ok, "{out}");

    // kumi render now works on PostgreSQL apps too!
    let (ok, out) = pg.kumi(&dir, &["render", "counters/show", "--input", "{\"id\":1}"]);
    assert!(ok && out.contains("Counter: 99"), "{out}");
}

#[test]
fn security_csp_env_placeholders_seed_log_and_mail_warning() {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpStream;
    use std::process::{Command, Stdio};

    let dir = tmp("csp-env-seed-mail");
    write(
        &dir,
        "kumi.toml",
        r#"name = "csp_env"
format = 1

[security]
connect_src = ["https://${API_HOST}", "wss://${API_HOST}"]

[vendors.cdn]
img_src = ["https://${CDN_HOST}"]
"#,
    );
    write(&dir, "schema.sql", "CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT NOT NULL);\n");
    write(&dir, "seed.sql", "INSERT INTO items (id, name) VALUES (1, 'a');\nINSERT INTO items (id, name) VALUES (2, 'b');\n");
    script(
        &dir,
        "home/show",
        r#"kind = "page"
route = "GET /"
actor = "public"
vendors = ["cdn"]

[[example]]
name = "renders"
input = {}
ok = {}
"#,
        "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> { Ok(Output {}) }\n",
    );
    write(&dir, "scripts/home/show/view.html", "<h1>Home</h1>\n");
    script(
        &dir,
        "mail/ping",
        r#"kind = "action"
route = "POST /ping"
actor = "public"

[input]

[output]

[effects]
mail = true

[[example]]
name = "sends"
input = {}
ok = {}
mails = 1
"#,
        r#"pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> {
    cx.mail.send("ada@example.com", "hi", "hello");
    Ok(Output {})
}
"#,
    );

    let (ok, out) = kumi(&dir, &["test"]);
    assert!(ok, "{out}");

    // Bad placeholder syntax is caught at `kumi check`.
    let bad_dir = tmp("csp-env-bad");
    write(&bad_dir, "kumi.toml", "name = \"bad\"\nformat = 1\n\n[security]\nconnect_src = [\"https://${KUMI_BAD}\"]\n");
    write(&bad_dir, "schema.sql", "CREATE TABLE items (id INTEGER PRIMARY KEY);\n");
    let (ok, out) = kumi(&bad_dir, &["check"]);
    assert!(!ok && out.contains("E003") && out.contains("invalid placeholder"), "{out}");

    // Build once and exercise startup env checks, CSP resolution, KUMI_SEED log, and KUMI_MAIL warning.
    let (ok, out) = kumi(&dir, &["build"]);
    assert!(ok, "{out}");
    let bin = out.lines().last().unwrap().trim().to_string();
    let db_fail = dir.join("fail.db");

    // 1. Missing API_HOST fails fast at startup.
    let res = Command::new(&bin)
        .env("KUMI_ADDR", "127.0.0.1:0")
        .env("KUMI_DB", &db_fail)
        .env("KUMI_SECRET", "s".repeat(32))
        .env_remove("API_HOST")
        .env_remove("CDN_HOST")
        .env_remove("KUMI_DEV")
        .output()
        .unwrap();
    assert!(!res.status.success());
    let stderr = String::from_utf8_lossy(&res.stderr);
    assert!(stderr.contains("set API_HOST"), "{stderr}");

    // 2. Injection in API_HOST is refused at startup.
    let res = Command::new(&bin)
        .env("KUMI_ADDR", "127.0.0.1:0")
        .env("KUMI_DB", &db_fail)
        .env("KUMI_SECRET", "s".repeat(32))
        .env("API_HOST", "evil.example.com; script-src 'unsafe-inline'")
        .env("CDN_HOST", "cdn.example.com")
        .env_remove("KUMI_DEV")
        .output()
        .unwrap();
    assert!(!res.status.success());
    let stderr = String::from_utf8_lossy(&res.stderr);
    assert!(stderr.contains("invalid Content-Security-Policy"), "{stderr}");

    // 3. Valid startup: expands CSP + vendor CSP, logs KUMI_SEED statement count, and warns on unset KUMI_MAIL in non-dev mode.
    let db_ok = dir.join("ok.db");
    let stderr_file = dir.join("ok.stderr");
    let mut child = Command::new(&bin)
        .env("KUMI_ADDR", "127.0.0.1:0")
        .env("KUMI_DB", &db_ok)
        .env("KUMI_SEED", dir.join("seed.sql"))
        .env("KUMI_SECRET", "s".repeat(32))
        .env("API_HOST", "api.stage.example.com")
        .env("CDN_HOST", "cdn.stage.example.com")
        .env_remove("KUMI_DEV")
        .env_remove("KUMI_MAIL")
        .stdout(Stdio::piped())
        .stderr(Stdio::from(std::fs::File::create(&stderr_file).unwrap()))
        .spawn()
        .unwrap();
    let mut line = String::new();
    let mut reader = BufReader::new(child.stdout.take().unwrap());
    reader.read_line(&mut line).unwrap();
    assert!(line.contains("listening on"), "{line}");
    let addr = line.trim().rsplit("http://").next().unwrap().to_string();

    let mut sock = TcpStream::connect(&addr).unwrap();
    write!(sock, "GET / HTTP/1.1\r\nhost: {addr}\r\naccept: text/html\r\nconnection: close\r\n\r\n").unwrap();
    let mut resp = String::new();
    sock.read_to_string(&mut resp).unwrap();
    let _ = child.kill();
    let _ = child.wait();

    assert!(
        resp.contains("connect-src 'self' https://api.stage.example.com wss://api.stage.example.com")
            && resp.contains("img-src 'self' data: https://cdn.stage.example.com"),
        "{resp}"
    );
    let logs = std::fs::read_to_string(&stderr_file).unwrap();
    assert!(logs.contains("seeded from") && logs.contains("(2 statements)"), "{logs}");
    assert!(logs.contains("KUMI_MAIL is not set"), "{logs}");

    // 4. Explicit KUMI_MAIL=log silences the startup warning.
    let stderr_quiet = dir.join("quiet.stderr");
    let mut child = Command::new(&bin)
        .env("KUMI_ADDR", "127.0.0.1:0")
        .env("KUMI_DB", &db_ok)
        .env("KUMI_SECRET", "s".repeat(32))
        .env("API_HOST", "api.stage.example.com")
        .env("CDN_HOST", "cdn.stage.example.com")
        .env("KUMI_MAIL", "log")
        .env_remove("KUMI_DEV")
        .stdout(Stdio::piped())
        .stderr(Stdio::from(std::fs::File::create(&stderr_quiet).unwrap()))
        .spawn()
        .unwrap();
    let mut line2 = String::new();
    BufReader::new(child.stdout.take().unwrap()).read_line(&mut line2).unwrap();
    assert!(line2.contains("listening on"), "{line2}");
    let _ = child.kill();
    let _ = child.wait();
    let logs2 = std::fs::read_to_string(&stderr_quiet).unwrap();
    assert!(!logs2.contains("KUMI_MAIL is not set"), "{logs2}");
}

#[test]
fn builtin_health_optional_jwt_and_db_server_version() {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpStream;
    use std::process::{Command, Stdio};

    let dir = tmp("health-jwt-opt");
    write(
        &dir,
        "kumi.toml",
        r#"name = "health_jwt_opt"
format = 1

[jwt]
jwks_url_env = "TEST_JWT_JWKS_URL"
issuer_env = "TEST_JWT_ISSUER"
optional = true
"#,
    );
    write(&dir, "schema.sql", "CREATE TABLE items (id INTEGER PRIMARY KEY);\n");
    script(
        &dir,
        "items/list",
        r#"kind = "page"
route = "GET /items"
actor = "user"
format = "json"

[output]
ok = "bool"

[[example]]
name = "signed in"
actor = { id = 1 }
input = {}
ok = { ok = true }
"#,
        "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> { Ok(Output { ok: true }) }\n",
    );

    let (ok, out) = kumi(&dir, &["test"]);
    assert!(ok, "{out}");
    let (ok, out) = kumi(&dir, &["build"]);
    assert!(ok, "{out}");
    let bin = out.lines().last().unwrap().trim().to_string();

    // Boots cleanly without TEST_JWT_JWKS_URL / TEST_JWT_ISSUER because optional = true.
    let db = dir.join("app.db");
    let mut child = Command::new(&bin)
        .env("KUMI_ADDR", "127.0.0.1:0")
        .env("KUMI_DB", &db)
        .env("KUMI_SECRET", "s".repeat(32))
        .env_remove("KUMI_DEV")
        .env_remove("TEST_JWT_JWKS_URL")
        .env_remove("TEST_JWT_ISSUER")
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut line = String::new();
    BufReader::new(child.stdout.take().unwrap()).read_line(&mut line).unwrap();
    assert!(line.contains("listening on"), "{line}");
    let addr = line.trim().rsplit("http://").next().unwrap().to_string();

    let get = |path: &str, extra: &str| {
        let mut sock = TcpStream::connect(&addr).unwrap();
        write!(sock, "GET {path} HTTP/1.1\r\nhost: {addr}\r\n{extra}connection: close\r\n\r\n").unwrap();
        let mut resp = String::new();
        sock.read_to_string(&mut resp).unwrap();
        resp
    };
    let h1 = get("/_kumi/health", "");
    assert!(h1.starts_with("HTTP/1.1 200") && h1.contains("{\"ok\":true}") && h1.contains("cache-control: no-store"), "{h1}");
    let h2 = get("/health", "");
    assert!(h2.starts_with("HTTP/1.1 200") && h2.contains("{\"ok\":true}"), "{h2}");
    // JWT route still rejects unauthenticated or bogus Bearer tokens with 401.
    let denied = get("/items", "authorization: Bearer eyJhbGciOiJSUzI1NiJ9.eyJzdWIiOiJ1MSJ9.sig\r\n");
    assert!(denied.starts_with("HTTP/1.1 401"), "{denied}");

    let _ = child.kill();
    let _ = child.wait();

    // [db] server_version validation: refused on SQLite (E003) and refused < 16 (E004).
    let bad_sqlite = tmp("db-ver-sqlite");
    write(&bad_sqlite, "kumi.toml", "name = \"bad_sq\"\nformat = 1\n\n[db]\nserver_version = 17\n");
    write(&bad_sqlite, "schema.sql", "CREATE TABLE t (id INTEGER PRIMARY KEY);\n");
    let (ok, out) = kumi(&bad_sqlite, &["check"]);
    assert!(!ok && out.contains("E003") && out.contains("server_version"), "{out}");

    let bad_old = tmp("db-ver-old");
    write(&bad_old, "kumi.toml", "name = \"bad_old\"\nformat = 1\ndatabase = \"postgres\"\n\n[db]\nserver_version = 15\n");
    write(&bad_old, "schema.sql", "CREATE TABLE t (id BIGINT PRIMARY KEY);\n");
    let (ok, out) = kumi(&bad_old, &["check"]);
    assert!(!ok && out.contains("E004") && out.contains("16 or newer"), "{out}");

    // [db] server_version = 99 on Postgres refuses older local server clearly with E108.
    let too_new = tmp("db-ver-99");
    write(&too_new, "kumi.toml", "name = \"too_new\"\nformat = 1\ndatabase = \"postgres\"\n\n[db]\nserver_version = 99\n");
    write(&too_new, "schema.sql", "CREATE TABLE t (id BIGINT PRIMARY KEY);\n");
    script(
        &too_new,
        "home/show",
        "kind = \"page\"\nroute = \"GET /\"\nactor = \"public\"\nformat = \"json\"\n\n[output]\nok = \"bool\"\n\n[[example]]\nname = \"ok\"\ninput = {}\nok = { ok = true }\n",
        "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> { Ok(Output { ok: true }) }\n",
    );
    let (ok, out) = kumi(&too_new, &["check", "--no-compile"]);
    if !ok && out.contains("no PostgreSQL installation was found") {
        eprintln!("skipped: PostgreSQL is not installed, so [db] server_version = 99 check was skipped");
    } else {
        assert!(!ok && out.contains("E108") && out.contains("99"), "{out}");
    }
}
