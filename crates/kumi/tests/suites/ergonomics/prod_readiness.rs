//! End-to-end tests for production readiness features:
//! 1. Actor check runs before input parsing/validation (401/303/403 instead of 422).
//! 2. `KUMI_ERRORS_DSN` sends standard Sentry v7 envelopes on 5xx script errors.
//! 3. `KUMI_HTTP=send:host1,host2` per-host outbound HTTP allowlist.
//! 4. Shared `types.toml` structs importable & constructible (with `Default`) from `helpers/*.rs`
//!    and `helpers/*_test.rs`, including `omit_none = true` and fast interpreter execution.
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

fn kumi_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_kumi"))
}

fn write_file(root: &Path, rel: &str, body: &str) {
    let p = root.join(rel);
    if let Some(parent) = p.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(&p, body).unwrap();
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

fn http_raw(port: u16, req: &str) -> String {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    s.write_all(req.as_bytes()).unwrap();
    let mut buf = Vec::new();
    let _ = s.read_to_end(&mut buf);
    String::from_utf8_lossy(&buf).to_string()
}

fn wait_ready(port: u16) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if TcpStream::connect(("127.0.0.1", port)).is_ok() {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("server on port {port} did not become ready in time");
}

#[test]
fn actor_before_input_errors_dsn_http_allowlist_and_helper_shared_types() {
    let tmp = std::env::temp_dir().join(format!("kumi-prod-ready-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();

    write_file(&tmp, "kumi.toml", "name = \"prodready\"\nformat = 1\nschema = \"schema.sql\"\nlogin = \"/login\"\n");
    write_file(&tmp, "schema.sql", "CREATE TABLE items (id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL);\n");
    write_file(&tmp, "types.toml", "[ItemSummary]\nid = \"int\"\nlabel = \"text\"\nnote = \"text?\"\n");
    write_file(
        &tmp,
        "helpers/builders.rs",
        "use types::ItemSummary;\n\npub fn make_summary(id: i64, label: &str) -> ItemSummary {\n    ItemSummary { id, label: label.to_string(), ..Default::default() }\n}\n",
    );
    write_file(
        &tmp,
        "helpers/builders_test.rs",
        "#[test]\nfn builds_shared_type_with_default() {\n    let s = helpers::builders::make_summary(7, \"alpha\");\n    assert_eq!(s.id, 7);\n    assert_eq!(s.label, \"alpha\");\n    assert_eq!(s.note, None);\n}\n",
    );

    // 1. Admin action with required validated input (tests actor-before-input).
    write_file(
        &tmp,
        "scripts/admin/create/spec.toml",
        r#"kind = "action"
route = "POST /admin/create"
actor = "role:admin"
omit_none = true

[input]
code = { type = "text", min = 5, max = 20 }

[output]
summary = "ItemSummary"

[effects]

[[example]]
name = "admin gets shared type from helper with omit_none"
actor = { id = 1, role = "admin" }
input = { code = "ABCDE" }
ok = { summary = { id = 1, label = "ABCDE" } }
json_lacks = ["\"note\""]

[[example]]
name = "anonymous refused before input validation"
anonymous = true
input = { code = "x" }
err = "unauthorized"

[[example]]
name = "non-admin refused"
actor = { id = 2, role = "user" }
input = { code = "ABCDE" }
err = "forbidden"
"#,
    );
    write_file(
        &tmp,
        "scripts/admin/create/body.rs",
        "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    let summary = helpers::builders::make_summary(cx.actor.id, &input.code);\n    Ok(Output { summary })\n}\n",
    );

    // 1b. Public preview page using the same helper + types.toml struct (without omit_none).
    write_file(
        &tmp,
        "scripts/admin/preview/spec.toml",
        r#"kind = "page"
route = "GET /admin/preview"
actor = "public"
format = "json"

[input]

[output]
summary = "ItemSummary"

[effects]

[[example]]
name = "helper builds shared type in fast interpreter"
anonymous = true
input = {}
ok = { summary = { id = 42, label = "preview", note = "" } }
"#,
    );
    write_file(
        &tmp,
        "scripts/admin/preview/body.rs",
        "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> {\n    let mut summary = helpers::builders::make_summary(42, \"preview\");\n    summary.note = Some(String::new());\n    Ok(Output { summary })\n}\n",
    );

    // 2. Public JSON page that returns declared 500 error (tests KUMI_ERRORS_DSN).
    write_file(
        &tmp,
        "scripts/ops/boom/spec.toml",
        r#"kind = "page"
route = "GET /ops/boom"
actor = "public"
format = "json"

[input]

[output]
ok = "bool"

[errors]
exploded = { status = 500, message = "synthetic failure" }

[effects]

[[example]]
name = "returns declared 500"
anonymous = true
input = {}
err = "exploded"
"#,
    );
    write_file(&tmp, "scripts/ops/boom/body.rs", "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> {\n    Err(Error::Exploded)\n}\n");

    // 3. Action with two outbound HTTP hosts (one allowed, one suppressed by KUMI_HTTP=send:allowed.example).
    write_file(
        &tmp,
        "scripts/ops/sync/spec.toml",
        r#"kind = "action"
route = "POST /ops/sync"
actor = "public"

[input]

[output]
status = "int"

[effects]
http = [
  { host = "allowed.example", secret = "ALLOWED_KEY", bearer = true, answer = { status = 200, body = "{}" } },
  { host = "blocked.example", secret = "BLOCKED_KEY", bearer = true, answer = { status = 202, body = "{\"stub\":true}" } },
]

[[example]]
name = "calls blocked host stub"
anonymous = true
input = {}
http = [{ status = 202, body = "{\"stub\":true}" }]
ok = { status = 202 }
"#,
    );
    write_file(
        &tmp,
        "scripts/ops/sync/body.rs",
        "pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> {\n    let r = cx.http.post_json(\"https://blocked.example/v1/ping\", \"{}\");\n    Ok(Output { status: r.status })\n}\n",
    );

    // `kumi test --quick` runs every script in the interpreter: `omit_none`, a type of types.toml built by a helper, a declared 500, requests to other servers.
    let quick = Command::new(kumi_bin()).args(["test", "--quick", "--json"]).current_dir(&tmp).output().unwrap();
    let quick_out = format!("{}\n{}", String::from_utf8_lossy(&quick.stdout), String::from_utf8_lossy(&quick.stderr));
    assert!(quick.status.success(), "kumi test --quick failed:\n{quick_out}");
    assert!(quick_out.contains("\"scripts_run\":4") && quick_out.contains("\"not_run\":[]"), "expected all four to run in the interpreter:\n{quick_out}");

    // Run helper unit test too!
    let helper_test = Command::new(kumi_bin()).args(["test", "helpers/builders"]).current_dir(&tmp).output().unwrap();
    let helper_out = format!("{}\n{}", String::from_utf8_lossy(&helper_test.stdout), String::from_utf8_lossy(&helper_test.stderr));
    assert!(helper_test.status.success(), "helper test failed:\n{helper_out}");

    // Build debug binary and test live HTTP server behavior.
    let build = Command::new(kumi_bin()).args(["build"]).current_dir(&tmp).output().unwrap();
    assert!(build.status.success(), "kumi build failed:\n{}", String::from_utf8_lossy(&build.stderr));
    let bin = tmp.join(".kumi/dev/prodready");

    // Verify malformed KUMI_HTTP=send: is rejected at startup.
    let bad_http = Command::new(&bin)
        .env("KUMI_DEV", "1")
        .env("KUMI_ADDR", format!("127.0.0.1:{}", free_port()))
        .env("KUMI_DB", tmp.join("bad.db"))
        .env("KUMI_HTTP", "send:")
        .output()
        .unwrap();
    assert!(!bad_http.status.success(), "expected empty KUMI_HTTP=send: to fail at startup");

    // Start local loopback Sentry envelope collector.
    let sentry_port = free_port();
    let sentry_listener = TcpListener::bind(("127.0.0.1", sentry_port)).unwrap();
    let (ev_tx, ev_rx) = mpsc::channel();
    let sentry_thread = std::thread::spawn(move || {
        if let Ok((mut sock, _)) = sentry_listener.accept() {
            let mut buf = vec![0u8; 8192];
            let n = sock.read(&mut buf).unwrap_or(0);
            let _ = sock.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}");
            let _ = ev_tx.send(String::from_utf8_lossy(&buf[..n]).to_string());
        }
    });

    // Start server with KUMI_HTTP=send:allowed.example (note: BLOCKED_KEY is intentionally unset!)
    // and KUMI_ERRORS_DSN pointing at our loopback collector.
    let port = free_port();
    let mut child = Command::new(&bin)
        .env("KUMI_DEV", "1")
        .env("KUMI_ADDR", format!("127.0.0.1:{port}"))
        .env("KUMI_DB", tmp.join("live.db"))
        .env("KUMI_SECRET", "0123456789abcdef0123456789abcdef")
        .env("KUMI_HTTP", "send:allowed.example")
        .env("ALLOWED_KEY", "secret-allowed-token")
        .env("KUMI_ERRORS_DSN", format!("http://testkey@127.0.0.1:{sentry_port}/42"))
        .env("KUMI_RELEASE", "prodready@sha-abc123")
        .env("KUMI_ENVIRONMENT", "staging")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();

    wait_ready(port);

    // 1. Anonymous JSON POST with MISSING/INVALID input to actor="role:admin" MUST get 401 (NOT 422!).
    let r_unauth_json = http_raw(
        port,
        &format!(
            "POST /admin/create HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAccept: application/json\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}"
        ),
    );
    assert!(r_unauth_json.starts_with("HTTP/1.1 401 "), "expected 401 before input validation, got:\n{r_unauth_json}");
    assert!(!r_unauth_json.contains("code"), "must not leak input field rules to anonymous caller:\n{r_unauth_json}");

    // 2. Anonymous browser HTML POST with missing input MUST get 303 redirect to /login (NOT 422!).
    let r_unauth_html = http_raw(
        port,
        &format!(
            "POST /admin/create HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAccept: text/html\r\nOrigin: http://127.0.0.1:{port}\r\nContent-Type: application/x-www-form-urlencoded\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        ),
    );
    assert!(r_unauth_html.starts_with("HTTP/1.1 303 "), "expected 303 login redirect, got:\n{r_unauth_html}");
    assert!(r_unauth_html.to_ascii_lowercase().contains("location: /login"), "expected redirect to /login:\n{r_unauth_html}");

    // 3. Call POST /ops/sync — blocked.example is suppressed by KUMI_HTTP=send:allowed.example and answers its stub 202!
    let r_sync = http_raw(
        port,
        &format!(
            "POST /ops/sync HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAccept: application/json\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}"
        ),
    );
    assert!(r_sync.starts_with("HTTP/1.1 200 "), "expected 200 from suppressed host stub:\n{r_sync}");
    assert!(r_sync.contains("\"status\":202"), "expected stub status 202:\n{r_sync}");

    // 4. Call GET /ops/boom — triggers 500 and sends Sentry v7 envelope to KUMI_ERRORS_DSN!
    let r_boom = http_raw(port, &format!("GET /ops/boom HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAccept: application/json\r\nConnection: close\r\n\r\n"));
    assert!(r_boom.starts_with("HTTP/1.1 500 "), "expected 500 from /ops/boom:\n{r_boom}");

    let envelope = ev_rx.recv_timeout(Duration::from_secs(5)).expect("did not receive Sentry envelope on KUMI_ERRORS_DSN");
    assert!(envelope.starts_with("POST /api/42/envelope/ HTTP/1.1\r\n"), "{envelope}");
    assert!(envelope.contains("sentry_key=testkey"), "{envelope}");
    assert!(envelope.contains("\"script\":\"ops/boom\""), "{envelope}");
    assert!(envelope.contains("\"route\":\"GET /ops/boom\""), "{envelope}");
    assert!(envelope.contains("\"error_code\":\"exploded\""), "{envelope}");
    assert!(envelope.contains("\"release\":\"prodready@sha-abc123\""), "{envelope}");
    assert!(envelope.contains("\"environment\":\"staging\""), "{envelope}");

    let _ = child.kill();
    let _ = child.wait();
    let _ = sentry_thread.join();
    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn shared_helpers_crate_caches_helper_free_shards() {
    let tmp = std::env::temp_dir().join(format!("kumi-shared-helpers-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();

    write_file(&tmp, "kumi.toml", "name = \"shared_helpers_app\"\n");
    write_file(&tmp, "schema.sql", "CREATE TABLE items (id INTEGER PRIMARY KEY);\n");
    write_file(&tmp, "helpers/math.rs", "pub fn scale(n: i64) -> i64 { n.saturating_mul(2) }\n");
    write_file(&tmp, "helpers/text.rs", "pub fn bump(n: i64) -> i64 { n.saturating_add(10) }\n");
    write_file(
        &tmp,
        "scripts/alpha/show/spec.toml",
        r#"
kind = "page"
route = "GET /alpha"
actor = "public"
format = "json"
[input]
n = "int"
[output]
val = "int"
[[example]]
name = "scaled"
input = { n = 7 }
ok = { val = 14 }
"#,
    );
    write_file(
        &tmp,
        "scripts/alpha/show/body.rs",
        "pub fn run(_cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    Ok(Output { val: helpers::math::scale(input.n) })\n}\n",
    );
    write_file(
        &tmp,
        "scripts/gamma/show/spec.toml",
        r#"
kind = "page"
route = "GET /gamma"
actor = "public"
format = "json"
[input]
n = "int"
[output]
val = "int"
[[example]]
name = "bumped"
input = { n = 7 }
ok = { val = 17 }
"#,
    );
    write_file(
        &tmp,
        "scripts/gamma/show/body.rs",
        "pub fn run(_cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    Ok(Output { val: helpers::text::bump(input.n) })\n}\n",
    );
    write_file(
        &tmp,
        "scripts/beta/show/spec.toml",
        r#"
kind = "page"
route = "GET /beta"
actor = "public"
format = "json"
[input]
n = "int"
[output]
val = "int"
[[example]]
name = "plain"
input = { n = 5 }
ok = { val = 6 }
"#,
    );
    write_file(
        &tmp,
        "scripts/beta/show/body.rs",
        "pub fn run(_cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    Ok(Output { val: input.n.saturating_add(1) })\n}\n",
    );

    // 1. First build + test must pass and emit per-helper `kumi_h_math.rs` and `kumi_h_text.rs`.
    let out1 = Command::new(kumi_bin()).args(["build"]).current_dir(&tmp).output().unwrap();
    assert!(out1.status.success(), "first build failed:\n{}", String::from_utf8_lossy(&out1.stderr));
    assert!(tmp.join(".kumi/gen/kumi_h_math.rs").exists(), "expected kumi_h_math.rs");
    assert!(tmp.join(".kumi/gen/kumi_h_text.rs").exists(), "expected kumi_h_text.rs");
    let shard_alpha = std::fs::read_to_string(tmp.join(".kumi/gen/shard_alpha.rs")).unwrap();
    let shard_gamma = std::fs::read_to_string(tmp.join(".kumi/gen/shard_gamma.rs")).unwrap();
    let shard_beta = std::fs::read_to_string(tmp.join(".kumi/gen/shard_beta.rs")).unwrap();
    assert!(shard_alpha.contains("extern crate kumi_h_math;") && !shard_alpha.contains("extern crate kumi_h_text;"), "alpha should link only kumi_h_math");
    assert!(shard_gamma.contains("extern crate kumi_h_text;") && !shard_gamma.contains("extern crate kumi_h_math;"), "gamma should link only kumi_h_text");
    assert!(!shard_alpha.contains("pub mod helpers"), "alpha must not duplicate helpers inline");
    assert!(!shard_beta.contains("extern crate kumi_h_"), "helper-free beta should not link any helper crate");

    let test1 = Command::new(kumi_bin()).args(["test"]).current_dir(&tmp).output().unwrap();
    assert!(test1.status.success(), "first test failed:\n{}", String::from_utf8_lossy(&test1.stderr));

    // 2. Edit helpers/math.rs -> only kumi_h_math + alpha + main rebuild; kumi_h_text, gamma AND beta stay cached!
    write_file(&tmp, "helpers/math.rs", &format!("// edit-{}\npub fn scale(n: i64) -> i64 {{ n.saturating_mul(3) }}\n", std::process::id()));
    write_file(
        &tmp,
        "scripts/alpha/show/spec.toml",
        r#"
kind = "page"
route = "GET /alpha"
actor = "public"
format = "json"
[input]
n = "int"
[output]
val = "int"
[[example]]
name = "scaled"
input = { n = 7 }
ok = { val = 21 }
"#,
    );
    let out2 = Command::new(kumi_bin()).args(["build"]).current_dir(&tmp).output().unwrap();
    assert!(out2.status.success(), "second build failed:\n{}", String::from_utf8_lossy(&out2.stderr));
    let text2 = format!("{}{}", String::from_utf8_lossy(&out2.stdout), String::from_utf8_lossy(&out2.stderr));
    assert!(text2.contains("3 units compiled, 3 cached"), "expected kumi_h_text, gamma, and beta to stay cached after editing helpers/math.rs, got:\n{text2}");

    let test2 = Command::new(kumi_bin()).args(["test"]).current_dir(&tmp).output().unwrap();
    assert!(test2.status.success(), "second test failed:\n{}", String::from_utf8_lossy(&test2.stderr));

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn live_page_response_cache_invalidates_immediately_and_isolates_actors() {
    let tmp = std::env::temp_dir().join(format!("kumi-live-cache-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();

    write_file(&tmp, "kumi.toml", "name = \"live_cache_app\"\n");
    write_file(
        &tmp,
        "schema.sql",
        "CREATE TABLE notes (id INTEGER PRIMARY KEY, owner_id INTEGER NOT NULL, body TEXT NOT NULL);\nCREATE INDEX idx_notes_owner ON notes(owner_id, id);\n",
    );
    write_file(
        &tmp,
        "scripts/auth/login/spec.toml",
        r#"
kind = "action"
route = "POST /login"
actor = "public"
[input]
user_id = { type = "int", min = 1 }
[output]
ok = "bool"
[effects]
session = true
[[example]]
name = "signs in"
input = { user_id = 1 }
ok = { ok = true }
session = "signed_in"
"#,
    );
    write_file(
        &tmp,
        "scripts/auth/login/body.rs",
        "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    cx.session.sign_in(input.user_id, \"user\");\n    Ok(Output { ok: true })\n}\n",
    );
    write_file(
        &tmp,
        "scripts/notes/show/spec.toml",
        r#"
kind = "page"
route = "GET /notes"
actor = "user"
live = true
watch = ["notes.owner_id = actor.id"]
cache = { per = "actor", until = "10s" }
[output]
owner = "int"
latest = "text"
now = "int"
[effects]
read = ["notes"]
[query.latest_note]
sql = "SELECT body FROM notes WHERE owner_id = :owner_id ORDER BY id DESC LIMIT 1"
args = { owner_id = "int" }
returns = "scalar:text?"
[[example]]
name = "shows latest note"
actor = { id = 1, role = "user" }
input = {}
ok = { owner = 1, latest = "empty" }
cache_hit = true
"#,
    );
    write_file(
        &tmp,
        "scripts/notes/show/body.rs",
        "pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> {\n    let latest = cx.db.latest_note(cx.actor.id)?.unwrap_or_else(|| \"empty\".to_string());\n    Ok(Output { owner: cx.actor.id, latest, now: cx.now })\n}\n",
    );
    write_file(&tmp, "scripts/notes/show/view.html", "<main data-live>owner={{ owner }} latest={{ latest }}</main>\n");
    write_file(
        &tmp,
        "scripts/notes/add/spec.toml",
        r#"
kind = "action"
route = "POST /notes"
actor = "user"
[input]
body = { type = "text", min = 1, max = 100 }
[output]
id = "int"
[effects]
write = ["notes"]
[query.insert_note]
sql = "INSERT INTO notes (owner_id, body) VALUES (:owner_id, :body)"
args = { owner_id = "int", body = "text" }
returns = "id"
[[example]]
name = "inserts note"
actor = { id = 1, role = "user" }
input = { body = "hello" }
ok = {}
"#,
    );
    write_file(
        &tmp,
        "scripts/notes/add/body.rs",
        "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    let id = cx.db.insert_note(cx.actor.id, &input.body)?;\n    Ok(Output { id })\n}\n",
    );

    let t = Command::new(kumi_bin()).args(["test"]).current_dir(&tmp).output().unwrap();
    assert!(t.status.success(), "test failed:\n{}{}", String::from_utf8_lossy(&t.stdout), String::from_utf8_lossy(&t.stderr));

    let b = Command::new(kumi_bin()).args(["build"]).current_dir(&tmp).output().unwrap();
    assert!(b.status.success(), "build failed:\n{}", String::from_utf8_lossy(&b.stderr));

    let port = free_port();
    let db = tmp.join("live.db");
    let mut child = Command::new(tmp.join(".kumi/dev/live_cache_app"))
        .env("KUMI_ADDR", format!("127.0.0.1:{port}"))
        .env("KUMI_DB", &db)
        .env("KUMI_BASELINE", tmp.join("schema.sql"))
        .env("KUMI_SECRET", "live-cache-secret-0123456789abcdef0123456789")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    wait_ready(port);

    let login = |uid: i64| -> String {
        let body = format!("{{\"user_id\":{uid}}}");
        let resp = http_raw(
            port,
            &format!(
                "POST /login HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAccept: application/json\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            ),
        );
        resp.lines()
            .find(|l| l.to_ascii_lowercase().starts_with("set-cookie:"))
            .and_then(|l| l.split_once(':'))
            .map(|(_, v)| v.trim().split(';').next().unwrap().to_string())
            .expect("expected session cookie")
    };
    let c1 = login(1);
    let c2 = login(2);

    let get_notes = |cookie: &str| {
        http_raw(port, &format!("GET /notes HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAccept: text/html\r\nCookie: {cookie}\r\nConnection: close\r\n\r\n"))
    };

    // 1. Both actors start with "empty", isolated per actor, and cache returns strong ETag.
    let r1a = get_notes(&c1);
    assert!(r1a.contains("owner=1 latest=empty"), "{r1a}");
    assert!(r1a.to_ascii_lowercase().contains("etag:"), "{r1a}");
    let r2a = get_notes(&c2);
    assert!(r2a.contains("owner=2 latest=empty"), "{r2a}");

    // 2. Write a note as actor 1 -> MUST invalidate cache immediately (zero staleness) and keep actor 2 isolated!
    let add_body = "{\"body\":\"fresh-v1\"}";
    let add_resp = http_raw(
        port,
        &format!(
            "POST /notes HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAccept: application/json\r\nContent-Type: application/json\r\nCookie: {c1}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{add_body}",
            add_body.len()
        ),
    );
    assert!(add_resp.starts_with("HTTP/1.1 200 "), "{add_resp}");

    let r1b = get_notes(&c1);
    assert!(r1b.contains("owner=1 latest=fresh-v1"), "cache must invalidate immediately on write:\n{r1b}");
    let r2b = get_notes(&c2);
    assert!(r2b.contains("owner=2 latest=empty"), "actor 2 must remain isolated:\n{r2b}");

    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn multi_jwt_cancellable_jobs_and_direct_uploads_work_end_to_end() {
    let tmp = std::env::temp_dir().join(format!("kumi-wave1-e2e-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    write_file(
        &tmp,
        "kumi.toml",
        r#"name = "wave1_app"

[[jwt]]
jwks_url = "https://idp-a.example.com/.well-known/jwks.json"
issuer = "https://idp-a.example.com"
role = "user"
optional = true

[[jwt]]
jwks_url = "https://idp-b.example.org/.well-known/jwks.json"
issuer = "https://idp-b.example.org"
audience = "mobile"
role = "member"
optional = true
"#,
    );
    write_file(&tmp, "schema.sql", "CREATE TABLE docs (id INTEGER PRIMARY KEY, file_id INTEGER NOT NULL);\n");
    write_file(
        &tmp,
        "scripts/reminders/ping/spec.toml",
        r#"kind = "job"
[input]
label = { type = "text", max = 200 }
[output]
ok = "bool"
[[example]]
name = "runs reminder"
input = { label = "follow-up" }
ok = { ok = true }
"#,
    );
    write_file(&tmp, "scripts/reminders/ping/body.rs", "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> { Ok(Output { ok: true }) }\n");
    write_file(
        &tmp,
        "scripts/reminders/schedule/spec.toml",
        r#"kind = "action"
route = "POST /reminders"
actor = "public"
[input]
key = { type = "text", max = 200 }
label = { type = "text", max = 200 }
run_at_ms = "int"
cancel_only = "bool"
[output]
ok = "bool"
[effects]
jobs = ["reminders/ping"]
[[example]]
name = "schedules at timestamp"
input = { key = "r:1", label = "v1", run_at_ms = 2000000000000, cancel_only = false }
ok = { ok = true }
jobs = 1
[[example]]
name = "cancels pending job"
input = { key = "r:1", label = "v1", run_at_ms = 0, cancel_only = true }
ok = { ok = true }
jobs = 0
"#,
    );
    write_file(
        &tmp,
        "scripts/reminders/schedule/body.rs",
        r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    cx.jobs.cancel_reminders_ping(&input.key);
    if !input.cancel_only {
        cx.jobs.reminders_ping_once_at(input.run_at_ms, &input.key, &input.label);
    }
    Ok(Output { ok: true })
}
"#,
    );
    write_file(
        &tmp,
        "scripts/uploads/presign/spec.toml",
        r#"kind = "action"
route = "POST /uploads/presign"
actor = "public"
[input]
content_type = { type = "text", max = 200 }
[output]
key = "text"
url = "text"
[effects]
files = true
[[example]]
name = "presigns upload"
input = { content_type = "application/pdf" }
ok = {}
"#,
    );
    write_file(
        &tmp,
        "scripts/uploads/presign/body.rs",
        r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let pre = cx.files.presign_upload(&input.content_type, 1_048_576, 300).map_err(|e| Error::Invalid(e.0))?;
    Ok(Output { key: pre.key, url: pre.url })
}
"#,
    );
    write_file(
        &tmp,
        "scripts/uploads/confirm/spec.toml",
        r#"kind = "action"
route = "POST /uploads/confirm"
actor = "public"
[input]
key = { type = "text", max = 200 }
name = { type = "text", max = 200 }
content_type = { type = "text", max = 200 }
[output]
id = "int"
url = "text"
[effects]
write = ["docs"]
files = true
[query.save_doc]
sql = "INSERT INTO docs (file_id) VALUES (:file_id)"
args = { file_id = "int" }
returns = "id"
[[example]]
name = "confirms upload"
input = { key = "u:0123456789abcdef0123456789abcdef", name = "a.pdf", content_type = "application/pdf" }
ok = {}
"#,
    );
    write_file(
        &tmp,
        "scripts/uploads/confirm/body.rs",
        r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let file_id = cx.files.confirm_upload(&input.key, &input.name, &input.content_type, 1_048_576).map_err(|e| Error::Invalid(e.0))?;
    cx.db.save_doc(file_id)?;
    Ok(Output { id: file_id, url: cx.files.url(file_id) })
}
"#,
    );

    let t = Command::new(kumi_bin()).args(["test"]).current_dir(&tmp).output().unwrap();
    assert!(t.status.success(), "test failed:\n{}{}", String::from_utf8_lossy(&t.stdout), String::from_utf8_lossy(&t.stderr));

    let b = Command::new(kumi_bin()).args(["build"]).current_dir(&tmp).output().unwrap();
    assert!(b.status.success(), "build failed:\n{}", String::from_utf8_lossy(&b.stderr));

    let port = free_port();
    let db = tmp.join("wave1.db");
    let mut child = Command::new(tmp.join(".kumi/dev/wave1_app"))
        .env("KUMI_ADDR", format!("127.0.0.1:{port}"))
        .env("KUMI_DB", &db)
        .env("KUMI_BASELINE", tmp.join("schema.sql"))
        .env("KUMI_SECRET", "wave1-secret-0123456789abcdef0123456789abcdef")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    wait_ready(port);

    let post_json = |path: &str, body: &str| {
        let resp = http_raw(
            port,
            &format!(
                "POST {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAccept: application/json\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            ),
        );
        let (head, b) = resp.split_once("\r\n\r\n").unwrap_or((&resp, ""));
        (head.to_string(), b.to_string())
    };

    // 1. Schedule a reminder far in the future, reschedule under same key, then cancel it.
    let (h1, _) = post_json("/reminders", r#"{"key":"deal:42","label":"first","run_at_ms":4102444800000,"cancel_only":false}"#);
    assert!(h1.starts_with("HTTP/1.1 200 "), "{h1}");
    let (h2, _) = post_json("/reminders", r#"{"key":"deal:42","label":"second","run_at_ms":4102531200000,"cancel_only":false}"#);
    assert!(h2.starts_with("HTTP/1.1 200 "), "{h2}");
    let conn = rusqlite::Connection::open(&db).unwrap();
    let row: (String, i64) =
        conn.query_row("SELECT payload, run_at_ms FROM kumi_jobs WHERE dedupe_key = 'deal:42'", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
    assert!(row.0.contains("\"second\""), "expected rescheduled payload, got {:?}", row);
    assert_eq!(row.1, 4_102_531_200_000);

    let (h3, _) = post_json("/reminders", r#"{"key":"deal:42","label":"x","run_at_ms":0,"cancel_only":true}"#);
    assert!(h3.starts_with("HTTP/1.1 200 "), "{h3}");
    let count: i64 = conn.query_row("SELECT COUNT(*) FROM kumi_jobs WHERE dedupe_key = 'deal:42'", [], |r| r.get(0)).unwrap();
    assert_eq!(count, 0, "cancelled job must be deleted from kumi_jobs");

    // 2. Direct client upload: presign -> PUT /_kumi/upload/... -> confirm -> GET /_kumi/files/<id>.
    let (hp, bp) = post_json("/uploads/presign", r#"{"content_type":"application/pdf"}"#);
    assert!(hp.starts_with("HTTP/1.1 200 "), "{hp}\n{bp}");
    let pre = kumi_rt::json::parse(&bp).unwrap();
    let key = pre.text("key").unwrap().to_string();
    let put_url = pre.text("url").unwrap().to_string();
    assert!(put_url.starts_with("/_kumi/upload/"), "{put_url}");

    // Confirming before PUT must fail (object does not exist yet).
    let (h_miss, _) = post_json("/uploads/confirm", &format!(r#"{{"key":"{key}","name":"report.pdf","content_type":"application/pdf"}}"#));
    assert!(!h_miss.starts_with("HTTP/1.1 200 "), "confirm before PUT must fail: {h_miss}");

    // PUT raw bytes directly to the presigned local URL.
    let pdf_bytes = "%PDF-1.7 direct-upload-ok";
    let put_resp = http_raw(
        port,
        &format!(
            "PUT {put_url} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/pdf\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{pdf_bytes}",
            pdf_bytes.len()
        ),
    );
    assert!(put_resp.starts_with("HTTP/1.1 200 "), "PUT failed:\n{put_resp}");

    // Confirm now succeeds and returns a normal signed download URL.
    let (hc, bc) = post_json("/uploads/confirm", &format!(r#"{{"key":"{key}","name":"report.pdf","content_type":"application/pdf"}}"#));
    assert!(hc.starts_with("HTTP/1.1 200 "), "confirm failed:\n{hc}\n{bc}");
    let conf = kumi_rt::json::parse(&bc).unwrap();
    let dl_url = conf.text("url").unwrap().to_string();
    let dl_resp = http_raw(port, &format!("GET {dl_url} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"));
    assert!(dl_resp.starts_with("HTTP/1.1 200 "), "download failed:\n{dl_resp}");
    assert!(dl_resp.ends_with(pdf_bytes), "unexpected downloaded bytes:\n{dl_resp}");

    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn sse_streaming_action_forwards_llm_chunks_and_persists_reply() {
    use std::io::{Read, Write};
    use std::net::TcpListener;

    // Local mock LLM server returning HTTP/1.1 chunked Server-Sent Events.
    let llm_listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let llm_port = llm_listener.local_addr().unwrap().port();
    let llm_thread = std::thread::spawn(move || {
        if let Ok((mut stream, _)) = llm_listener.accept() {
            let mut buf = [0u8; 2048];
            let _ = stream.read(&mut buf);
            let head = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n";
            let c1 = "data: {\"choices\":[{\"delta\":{\"content\":\"Hej\"}}]}\n\n";
            let c2 = "data: {\"choices\":[{\"delta\":{\"content\":\" verden\"}}]}\n\n";
            let c3 = "data: [DONE]\n\n";
            let _ = stream.write_all(head.as_bytes());
            let _ = stream.write_all(format!("{:x}\r\n{c1}\r\n", c1.len()).as_bytes());
            let _ = stream.flush();
            std::thread::sleep(std::time::Duration::from_millis(15));
            let _ = stream.write_all(format!("{:x}\r\n{c2}\r\n", c2.len()).as_bytes());
            let _ = stream.flush();
            let _ = stream.write_all(format!("{:x}\r\n{c3}\r\n0\r\n\r\n", c3.len()).as_bytes());
            let _ = stream.flush();
        }
    });

    let tmp = std::env::temp_dir().join(format!("kumi-wave2-sse-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    write_file(&tmp, "kumi.toml", "name = \"sse_app\"\n");
    write_file(&tmp, "schema.sql", "CREATE TABLE messages (id INTEGER PRIMARY KEY, prompt TEXT NOT NULL, reply TEXT NOT NULL);\n");
    write_file(
        &tmp,
        "scripts/chat/stream/spec.toml",
        r#"kind = "action"
route = "POST /chat/stream"
actor = "public"
format = "sse"
cors = ["https://app.example.com"]
[input]
prompt = { type = "text", min = 1, max = 500 }
[output]
id = "int"
reply = "text"
[effects]
write = ["messages"]
http = [{ host = "127.0.0.1", allow_private = true, answer = { status = 200, body = "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"}}]}\n\ndata: [DONE]\n\n" } }]
[query.save_msg]
sql = "INSERT INTO messages (prompt, reply) VALUES (:prompt, :reply)"
args = { prompt = "text", reply = "text" }
returns = "id"
[[example]]
name = "streams reply and saves message"
input = { prompt = "hello" }
ok = { reply = "ok" }
"#,
    );
    write_file(
        &tmp,
        "scripts/chat/stream/body.rs",
        &format!(
            r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {{
    let mut reply = String::new();
    let req = Json::object(&[("prompt", Json::str(&input.prompt))]).to_string();
    let ans = cx.http.stream_post_json_sse("http://127.0.0.1:{llm_port}/v1/chat/completions", &req, |_ev, data| {{
        if data == "[DONE]" {{
            return false;
        }}
        if let Ok(j) = Json::parse(data)
            && let Some(tok) = j.path("choices.0.delta.content").and_then(|v| v.as_str())
        {{
            reply.push_str(tok);
            return cx.stream.json("delta", &Json::object(&[("text", Json::str(tok))]));
        }}
        true
    }});
    if !ans.ok() {{
        return Err(Error::Invalid("upstream failed".into()));
    }}
    let id = cx.db.save_msg(&input.prompt, &reply)?;
    Ok(Output {{ id, reply }})
}}
"#
        ),
    );

    let t = Command::new(kumi_bin()).args(["test"]).current_dir(&tmp).output().unwrap();
    assert!(t.status.success(), "test failed:\n{}{}", String::from_utf8_lossy(&t.stdout), String::from_utf8_lossy(&t.stderr));

    let b = Command::new(kumi_bin()).args(["build"]).current_dir(&tmp).output().unwrap();
    assert!(b.status.success(), "build failed:\n{}", String::from_utf8_lossy(&b.stderr));

    let port = free_port();
    let db = tmp.join("sse.db");
    let mut child = Command::new(tmp.join(".kumi/dev/sse_app"))
        .env("KUMI_ADDR", format!("127.0.0.1:{port}"))
        .env("KUMI_DB", &db)
        .env("KUMI_BASELINE", tmp.join("schema.sql"))
        .env("KUMI_SECRET", "sse-secret-0123456789abcdef0123456789abcdef")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    wait_ready(port);

    // 1. Pre-stream validation failure MUST answer normal HTTP 422 JSON, not 200 SSE.
    let bad_body = r#"{"prompt":""}"#;
    let bad_resp = http_raw(
        port,
        &format!(
            "POST /chat/stream HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAccept: application/json\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{bad_body}",
            bad_body.len()
        ),
    );
    assert!(bad_resp.starts_with("HTTP/1.1 422 "), "expected 422 before stream starts:\n{bad_resp}");

    // 2. Valid request streams SSE chunks + CORS header + final `event: done` and commits to SQLite.
    let ok_body = r#"{"prompt":"sig hej"}"#;
    let ok_resp = http_raw(
        port,
        &format!(
            "POST /chat/stream HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: https://app.example.com\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{ok_body}",
            ok_body.len()
        ),
    );
    assert!(ok_resp.starts_with("HTTP/1.1 200 OK"), "{ok_resp}");
    assert!(ok_resp.to_ascii_lowercase().contains("content-type: text/event-stream"), "{ok_resp}");
    assert!(ok_resp.to_ascii_lowercase().contains("access-control-allow-origin: https://app.example.com"), "{ok_resp}");
    assert!(ok_resp.contains("event: delta\ndata: {\"text\":\"Hej\"}\n\n"), "{ok_resp}");
    assert!(ok_resp.contains("event: delta\ndata: {\"text\":\" verden\"}\n\n"), "{ok_resp}");
    assert!(ok_resp.contains("event: done\ndata: {\"id\":1,\"reply\":\"Hej verden\"}\n\n"), "{ok_resp}");

    let conn = rusqlite::Connection::open(&db).unwrap();
    let saved: String = conn.query_row("SELECT reply FROM messages WHERE id = 1", [], |r| r.get(0)).unwrap();
    assert_eq!(saved, "Hej verden");

    let _ = child.kill();
    let _ = child.wait();
    let _ = llm_thread.join();
    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn postgres_danish_fts_and_extensions_check_and_test_cleanly() {
    let tmp = std::env::temp_dir().join(format!("kumi-wave2-pg-fts-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    write_file(&tmp, "kumi.toml", "name = \"pg_fts_app\"\ndatabase = \"postgres\"\n");
    write_file(
        &tmp,
        "schema.sql",
        r#"CREATE EXTENSION IF NOT EXISTS unaccent;
CREATE EXTENSION IF NOT EXISTS pg_trgm;

CREATE TABLE articles (
  id BIGINT GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY,
  title TEXT NOT NULL,
  body TEXT NOT NULL,
  tsv TSVECTOR GENERATED ALWAYS AS (to_tsvector('danish', coalesce(title, '') || ' ' || coalesce(body, ''))) STORED
);
CREATE INDEX articles_tsv_gin ON articles USING GIN (tsv);
CREATE INDEX articles_title_trgm ON articles USING GIST (title gist_trgm_ops);
"#,
    );
    write_file(
        &tmp,
        "scripts/articles/search/spec.toml",
        r#"kind = "page"
route = "GET /articles/search"
actor = "public"
format = "json"
[input]
q = { type = "text", min = 1, max = 100 }
[output]
titles = "list:text"
fuzzy = "list:text"
vec_lit = "text"
[effects]
read = ["articles"]
[query.fts]
sql = "SELECT title FROM articles WHERE tsv @@ plainto_tsquery('danish', :q) ORDER BY ts_rank(tsv, plainto_tsquery('danish', :q)) DESC LIMIT 10"
args = { q = "text" }
returns = "many"
[query.trgm]
sql = "SELECT title FROM articles ORDER BY title <-> :q LIMIT 5"
args = { q = "text" }
returns = "many"
[[example]]
name = "finds danish stemmed and fuzzy matches"
seed = "INSERT INTO articles (title, body) VALUES ('Bogføring af fakturaer', 'Årsregnskab og momsopgørelse'), ('Kundemøde', 'Salgspipeline');"
input = { q = "faktura" }
ok = { titles = ["Bogføring af fakturaer"], vec_lit = "[0.5,-0.25]" }
"#,
    );
    write_file(
        &tmp,
        "scripts/articles/search/body.rs",
        r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let titles = cx.db.fts(&input.q)?.into_iter().map(|r| r.title).collect();
    let fuzzy = cx.db.trgm(&input.q)?.into_iter().map(|r| r.title).collect();
    let vec_lit = pg_vector(&[0.5, -0.25]);
    Ok(Output { titles, fuzzy, vec_lit })
}
"#,
    );

    let t = Command::new(kumi_bin()).args(["test"]).current_dir(&tmp).output().unwrap();
    let out = format!("{}{}", String::from_utf8_lossy(&t.stdout), String::from_utf8_lossy(&t.stderr));
    if !t.status.success() && out.contains("no PostgreSQL installation was found") {
        // Host without local PostgreSQL binaries skips cleanly.
        let _ = std::fs::remove_dir_all(&tmp);
        return;
    }
    assert!(t.status.success(), "postgres Danish FTS test failed:\n{out}");
    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn multiplexed_websocket_pushes_json_live_updates_across_subscriptions() {
    use std::io::{Read, Write};
    use std::net::TcpStream;

    let tmp = std::env::temp_dir().join(format!("kumi-wave3-ws-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    write_file(&tmp, "kumi.toml", "name = \"ws_app\"\n");
    write_file(&tmp, "schema.sql", "CREATE TABLE notes (id INTEGER PRIMARY KEY, body TEXT NOT NULL);\n");
    write_file(
        &tmp,
        "scripts/notes/list/spec.toml",
        r#"kind = "page"
route = "GET /notes"
actor = "public"
format = "json"
live = true
[output]
count = "int"
latest = "text"
[effects]
read = ["notes"]
[query.count_notes]
sql = "SELECT COUNT(*) AS n FROM notes"
returns = "scalar:int"
allow_scan = true
[query.latest_note]
sql = "SELECT body FROM notes ORDER BY id DESC LIMIT 1"
returns = "one?"
allow_scan = true
[[example]]
name = "empty notes"
ok = { count = 0, latest = "" }
"#,
    );
    write_file(
        &tmp,
        "scripts/notes/list/body.rs",
        "pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> {\n    let count = cx.db.count_notes()?;\n    let latest = cx.db.latest_note()?.map_or_else(String::new, |r| r.body);\n    Ok(Output { count, latest })\n}\n",
    );
    write_file(
        &tmp,
        "scripts/notes/stats/spec.toml",
        r#"kind = "page"
route = "GET /stats"
actor = "public"
format = "json"
live = true
[output]
total = "int"
[effects]
read = ["notes"]
[query.total_notes]
sql = "SELECT COUNT(*) AS n FROM notes"
returns = "scalar:int"
allow_scan = true
[[example]]
name = "zero stats"
ok = { total = 0 }
"#,
    );
    write_file(
        &tmp,
        "scripts/notes/stats/body.rs",
        "pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> {\n    Ok(Output { total: cx.db.total_notes()? })\n}\n",
    );
    write_file(
        &tmp,
        "scripts/notes/work/spec.toml",
        r#"kind = "page"
route = "GET /work"
actor = "public"
format = "json"
live = true
[input]
iters = { type = "int", min = 0, max = 50000000 }
[output]
total = "int"
checksum = "int"
[effects]
read = ["notes"]
[query.total_notes]
sql = "SELECT COUNT(*) AS n FROM notes"
returns = "scalar:int"
allow_scan = true
[[example]]
name = "zero work"
input = { iters = 0 }
ok = { total = 0, checksum = 0 }
"#,
    );
    write_file(
        &tmp,
        "scripts/notes/work/body.rs",
        "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    let mut h: u64 = 0;\n    for i in 0..input.iters {\n        h = h.wrapping_mul(6364136223846793005).wrapping_add((i as u64) ^ 0x9e3779b97f4a7c15);\n    }\n    Ok(Output { total: cx.db.total_notes()?, checksum: (h & 0x7fff_ffff) as i64 })\n}\n",
    );
    write_file(
        &tmp,
        "scripts/notes/add/spec.toml",
        r#"kind = "action"
route = "POST /notes"
actor = "public"
[input]
body = { type = "text", min = 1, max = 200 }
[output]
id = "int"
[effects]
write = ["notes"]
[query.insert_note]
sql = "INSERT INTO notes (body) VALUES (:body)"
args = { body = "text" }
returns = "id"
[[example]]
name = "adds note"
input = { body = "hello" }
ok = {}
"#,
    );
    write_file(
        &tmp,
        "scripts/notes/add/body.rs",
        "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    Ok(Output { id: cx.db.insert_note(&input.body)? })\n}\n",
    );

    let b = Command::new(kumi_bin()).args(["build"]).current_dir(&tmp).output().unwrap();
    assert!(b.status.success(), "build failed:\n{}", String::from_utf8_lossy(&b.stderr));

    let port = free_port();
    let db = tmp.join("ws.db");
    let stderr_log = tmp.join("ws_stderr.log");
    let stderr_file = std::fs::File::create(&stderr_log).unwrap();
    let mut child = Command::new(tmp.join(".kumi/dev/ws_app"))
        .env("KUMI_ADDR", format!("127.0.0.1:{port}"))
        .env("KUMI_DB", &db)
        .env("KUMI_BASELINE", tmp.join("schema.sql"))
        .env("KUMI_SECRET", "ws-secret-0123456789abcdef0123456789abcdef")
        .env("KUMI_RUN_TIMEOUT", "1")
        .stdout(Stdio::null())
        .stderr(Stdio::from(stderr_file))
        .spawn()
        .unwrap();
    wait_ready(port);
    // Let process uptime exceed KUMI_RUN_TIMEOUT (1 s) before running WS queries so the
    // 250 ms reaper tick would immediately abandon any query started with `fast_now = 0`.
    std::thread::sleep(std::time::Duration::from_millis(1250));

    // Open ONE RFC 6455 WebSocket to `/_kumi/ws`.
    let mut sock = TcpStream::connect(("127.0.0.1", port)).unwrap();
    sock.set_read_timeout(Some(std::time::Duration::from_secs(5))).unwrap();
    let handshake = format!(
        "GET /_kumi/ws HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n"
    );
    sock.write_all(handshake.as_bytes()).unwrap();
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        sock.read_exact(&mut byte).unwrap();
        head.push(byte[0]);
    }
    let head_str = String::from_utf8_lossy(&head);
    assert!(head_str.starts_with("HTTP/1.1 101 "), "{head_str}");
    assert!(head_str.contains("s3pPLMBiTxaQ9kYGzzhZRbK+xOo="), "{head_str}");

    let send_masked = |sock: &mut TcpStream, text: &str| {
        let b = text.as_bytes();
        let mask = [0x12u8, 0x34, 0x56, 0x78];
        let mut frame = Vec::with_capacity(b.len() + 10);
        frame.push(0x81);
        if b.len() < 126 {
            frame.push(0x80 | (b.len() as u8));
        } else {
            frame.push(0x80 | 126);
            frame.extend_from_slice(&(b.len() as u16).to_be_bytes());
        }
        frame.extend_from_slice(&mask);
        for (i, &c) in b.iter().enumerate() {
            frame.push(c ^ mask[i & 3]);
        }
        sock.write_all(&frame).unwrap();
        sock.flush().unwrap();
    };
    let read_server_text = |sock: &mut TcpStream| -> String {
        let mut h = [0u8; 2];
        sock.read_exact(&mut h).unwrap();
        assert_eq!(h[0] & 0x0F, 0x01, "expected text frame, got {:x}", h[0]);
        let len7 = (h[1] & 0x7F) as usize;
        let len = if len7 < 126 {
            len7
        } else {
            let mut ext = [0u8; 2];
            sock.read_exact(&mut ext).unwrap();
            u16::from_be_bytes(ext) as usize
        };
        let mut buf = vec![0u8; len];
        sock.read_exact(&mut buf).unwrap();
        String::from_utf8(buf).unwrap()
    };

    // Subscribe to TWO live routes over ONE WebSocket.
    send_masked(&mut sock, r#"{"op":"sub","id":"q1","path":"/notes"}"#);
    let m1 = read_server_text(&mut sock);
    assert!(m1.contains(r#""op":"data""#) && m1.contains(r#""id":"q1""#) && m1.contains(r#""count":0"#), "{m1}");

    send_masked(&mut sock, r#"{"op":"sub","id":"q2","path":"/stats"}"#);
    let m2 = read_server_text(&mut sock);
    assert!(m2.contains(r#""op":"data""#) && m2.contains(r#""id":"q2""#) && m2.contains(r#""total":0"#), "{m2}");

    // Mutate over HTTP -> BOTH subscriptions receive direct JSON pushes over the single WS!
    let body = r#"{"body":"ws-live"}"#;
    let post = http_raw(
        port,
        &format!(
            "POST /notes HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAccept: application/json\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        ),
    );
    assert!(post.starts_with("HTTP/1.1 200 "), "{post}");

    let p1 = read_server_text(&mut sock);
    let p2 = read_server_text(&mut sock);
    let joined = format!("{p1}\n{p2}");
    assert!(joined.contains(r#""id":"q1""#) && joined.contains(r#""latest":"ws-live""#), "{joined}");
    assert!(joined.contains(r#""id":"q2""#) && joined.contains(r#""total":1"#), "{joined}");

    // Unsubscribe q1, mutate again -> only q2 receives the update (and ping replies pong).
    send_masked(&mut sock, r#"{"op":"unsub","id":"q1"}"#);
    send_masked(&mut sock, r#"{"op":"ping"}"#);
    let pong = read_server_text(&mut sock);
    assert!(pong.contains(r#""op":"pong""#), "{pong}");

    let body2 = r#"{"body":"second"}"#;
    let post2 = http_raw(
        port,
        &format!(
            "POST /notes HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAccept: application/json\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body2}",
            body2.len()
        ),
    );
    assert!(post2.starts_with("HTTP/1.1 200 "), "{post2}");
    let p3 = read_server_text(&mut sock);
    assert!(p3.contains(r#""id":"q2""#) && p3.contains(r#""total":2"#), "{p3}");

    // Regression: run WS queries continuously across multiple 250 ms reaper ticks while server
    // uptime > KUMI_RUN_TIMEOUT (1 s). Previously `run_ws_query` passed `fast_now = 0` and
    // `serve_ws` shared `&e.watch`, causing healthy queries to be abandoned and raw HTTP 504
    // bytes to be written onto the upgraded WebSocket TCP stream.
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(750);
    let mut round = 0usize;
    while std::time::Instant::now() < deadline {
        round += 1;
        let sub_id = format!("w{round}");
        send_masked(&mut sock, &format!(r#"{{"op":"sub","id":"{sub_id}","path":"/work","query":"iters=500000"}}"#));
        let msg = read_server_text(&mut sock);
        assert!(msg.contains(r#""op":"data""#) && msg.contains(&format!(r#""id":"{sub_id}""#)) && msg.contains(r#""total":2"#), "round {round} failed: {msg}");
        send_masked(&mut sock, &format!(r#"{{"op":"unsub","id":"{sub_id}"}}"#));
    }
    assert!(round >= 1, "expected at least one post-timeout WS query round");

    let _ = child.kill();
    let _ = child.wait();
    let stderr = std::fs::read_to_string(&stderr_log).unwrap_or_default();
    assert!(!stderr.contains("KUMI_RUN_TIMEOUT") && !stderr.contains("abandoned"), "unexpected WS query abandonment in stderr:\n{stderr}");

    // Regression (unified monotonic clock): start a fresh process with KUMI_RUN_TIMEOUT=1 and
    // wait longer than KUMI_RUN_TIMEOUT BEFORE sending any TCP connection at all, then open SSE
    // streams continuously across multiple 250 ms reaper ticks. Previously `Net::started` and
    // lazily-initialized `server::mono_ms()` diverged by that idle boot delay, causing
    // `open_stream_reactor` -> `run_live` (which stamped `mono_ms()` on `&handle.watch`) to be
    // falsely abandoned by `reap()` (which checked `w.watch` against `Net::started`).
    let sse_port = free_port();
    let sse_stderr_log = tmp.join("sse_stderr.log");
    let sse_stderr_file = std::fs::File::create(&sse_stderr_log).unwrap();
    let mut sse_child = Command::new(tmp.join(".kumi/dev/ws_app"))
        .env("KUMI_ADDR", format!("127.0.0.1:{sse_port}"))
        .env("KUMI_DB", &db)
        .env("KUMI_SECRET", "ws-secret-0123456789abcdef0123456789abcdef")
        .env("KUMI_RUN_TIMEOUT", "1")
        .stdout(Stdio::piped())
        .stderr(Stdio::from(sse_stderr_file))
        .spawn()
        .unwrap();
    let mut sse_stdout = std::io::BufReader::new(sse_child.stdout.take().unwrap());
    let mut ready_line = String::new();
    std::io::BufRead::read_line(&mut sse_stdout, &mut ready_line).unwrap();
    assert!(ready_line.contains("listening on http://"), "unexpected readiness line: {ready_line:?}");
    // Wait > KUMI_RUN_TIMEOUT (1 s) with zero connections so any lazy clock would diverge.
    std::thread::sleep(std::time::Duration::from_millis(1250));
    let sse_deadline = std::time::Instant::now() + std::time::Duration::from_millis(750);
    let mut sse_round = 0usize;
    while std::time::Instant::now() < sse_deadline {
        sse_round += 1;
        let mut c = TcpStream::connect(("127.0.0.1", sse_port)).unwrap();
        c.set_read_timeout(Some(std::time::Duration::from_secs(3))).unwrap();
        c.write_all(
            format!("GET /work?iters=500000 HTTP/1.1\r\nHost: 127.0.0.1:{sse_port}\r\nAccept: text/event-stream\r\nConnection: close\r\n\r\n").as_bytes(),
        )
        .unwrap();
        let mut head = Vec::new();
        let mut b = [0u8; 1];
        while !head.ends_with(b"\r\n\r\n") {
            c.read_exact(&mut b).unwrap();
            head.push(b[0]);
        }
        let h = String::from_utf8_lossy(&head);
        assert!(
            h.starts_with("HTTP/1.1 200 ") && h.to_ascii_lowercase().contains("content-type: text/event-stream"),
            "SSE round {sse_round} falsely failed after idle boot:\n{h}"
        );
        drop(c);
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(sse_round >= 1, "expected at least one SSE open round");
    let _ = sse_child.kill();
    let _ = sse_child.wait();
    let sse_stderr = std::fs::read_to_string(&sse_stderr_log).unwrap_or_default();
    assert!(!sse_stderr.contains("KUMI_RUN_TIMEOUT") && !sse_stderr.contains("abandoned"), "unexpected SSE abandonment after idle boot:\n{sse_stderr}");
    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn phase2_components_sidecar_and_json_file_urls_work_end_to_end() {
    let tmp = std::env::temp_dir().join(format!("kumi_phase2_e2e_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    write_file(&tmp, "kumi.toml", "format = 1\nname = \"phase2_app\"\ndatabase = \"sqlite\"\n");
    write_file(&tmp, "schema.sql", "CREATE TABLE docs (id INTEGER PRIMARY KEY, file_id INTEGER NOT NULL);\n");

    // 1. Add both new official components (`expo-push` and `twilio`) and verify all examples pass!
    let add_expo = Command::new(kumi_bin()).args(["add", "expo-push"]).current_dir(&tmp).output().unwrap();
    assert!(add_expo.status.success(), "kumi add expo-push failed:\n{}", String::from_utf8_lossy(&add_expo.stderr));
    let add_twilio = Command::new(kumi_bin()).args(["add", "twilio"]).current_dir(&tmp).output().unwrap();
    assert!(add_twilio.status.success(), "kumi add twilio failed:\n{}", String::from_utf8_lossy(&add_twilio.stderr));

    // 2. Add a JSON GET page using `file_url(id)` and `public_file_url(id)` WITHOUT `[effects] files = true`.
    write_file(
        &tmp,
        "scripts/docs/links/spec.toml",
        r#"kind = "page"
route = "GET /docs/:id/links"
actor = "public"
format = "json"
[input]
id = { type = "int", min = 1 }
[output]
url = "text"
public_url = "text"
[[example]]
name = "signs kept file urls on a json page"
input = { id = 42 }
ok = {}
"#,
    );
    write_file(
        &tmp,
        "scripts/docs/links/body.rs",
        "pub fn run(_cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    Ok(Output { url: file_url(input.id), public_url: public_file_url(input.id) })\n}\n",
    );

    // 3. Add a sanctioned internal sidecar action (`allow_private = true` + `host_env` + `secret`).
    write_file(
        &tmp,
        "scripts/sidecar/render/spec.toml",
        r#"kind = "action"
route = "POST /render"
actor = "public"
[input]
title = { type = "text", min = 1, max = 120 }
[output]
pages = "int"
engine = "text"
[errors]
sidecar_down = { status = 502, message = "Sidecar failed." }
[effects]
env = ["SIDECAR_HOST"]
http = [{ host_env = "SIDECAR_HOST", secret = "SIDECAR_TOKEN", header = "x-sidecar-secret", allow_private = true, answer = { status = 200, body = '{"pages":3,"engine":"sidecar"}' } }]
[[example]]
name = "calls internal sidecar"
env = { SIDECAR_HOST = "127.0.0.1:18080" }
input = { title = "Q4 Report" }
ok = { pages = 3, engine = "sidecar" }
http_sent = 1
[[example]]
name = "sidecar error"
env = { SIDECAR_HOST = "127.0.0.1:18080" }
input = { title = "Q4 Report" }
http = [{ status = 500, body = "boom" }]
err = "sidecar_down"
http_sent = 1
"#,
    );
    write_file(
        &tmp,
        "scripts/sidecar/render/body.rs",
        r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let host = cx.env.get("SIDECAR_HOST").unwrap_or("127.0.0.1:18080");
    let url = format!("http://{host}/render");
    let body = Json::object(&[("title", Json::str(&input.title))]).to_text();
    let ans = cx.http.post_json(&url, &body);
    if !ans.ok() {
        return Err(Error::SidecarDown);
    }
    let j = Json::parse(&ans.body).map_err(|_| Error::SidecarDown)?;
    Ok(Output {
        pages: j.int("pages").unwrap_or(0),
        engine: j.text("engine").unwrap_or("").to_string(),
    })
}
"#,
    );

    let t = Command::new(kumi_bin()).args(["test"]).current_dir(&tmp).output().unwrap();
    assert!(t.status.success(), "kumi test failed:\n{}\n{}", String::from_utf8_lossy(&t.stdout), String::from_utf8_lossy(&t.stderr));

    let b = Command::new(kumi_bin()).args(["build"]).current_dir(&tmp).output().unwrap();
    assert!(b.status.success(), "kumi build failed:\n{}", String::from_utf8_lossy(&b.stderr));

    // Spawn a real loopback sidecar server asserting the secret header.
    let sidecar_listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let sidecar_port = sidecar_listener.local_addr().unwrap().port();
    let sidecar_thread = std::thread::spawn(move || {
        if let Ok((mut s, _)) = sidecar_listener.accept() {
            let _ = s.set_read_timeout(Some(std::time::Duration::from_secs(3)));
            let mut buf = [0u8; 4096];
            let n = s.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]);
            let resp = if req.to_ascii_lowercase().contains("x-sidecar-secret: top-secret-sidecar-key") && req.contains("Q4 Report") {
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 32\r\nConnection: close\r\n\r\n{\"pages\":7,\"engine\":\"node-pdf\"}\n"
            } else {
                "HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            };
            let _ = s.write_all(resp.as_bytes());
        }
    });

    let port = free_port();
    let db = tmp.join("p2.db");
    let mut child = Command::new(tmp.join(".kumi/dev/phase2_app"))
        .env("KUMI_ADDR", format!("127.0.0.1:{port}"))
        .env("KUMI_DB", &db)
        .env("KUMI_BASELINE", tmp.join("schema.sql"))
        .env("KUMI_SECRET", "p2-secret-0123456789abcdef0123456789abcdef")
        .env("SIDECAR_HOST", format!("127.0.0.1:{sidecar_port}"))
        .env("SIDECAR_TOKEN", "top-secret-sidecar-key")
        .env("TWILIO_AUTH", "AC1:tok")
        .env("TWILIO_WEBHOOK_TOKEN", "tw-secret")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    wait_ready(port);

    // Verify JSON page file_url + public_file_url output.
    let links = http_raw(port, &format!("GET /docs/42/links HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"));
    assert!(links.starts_with("HTTP/1.1 200 ") && links.contains("/_kumi/files/42?e=") && links.contains("/_kumi/files/42?p="), "{links}");

    // Verify live loopback sidecar call over HTTP with secret injection!
    let body = r#"{"title":"Q4 Report"}"#;
    let render = http_raw(
        port,
        &format!(
            "POST /render HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAccept: application/json\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        ),
    );
    assert!(render.starts_with("HTTP/1.1 200 ") && render.contains(r#""pages":7"#) && render.contains(r#""engine":"node-pdf""#), "{render}");

    let _ = sidecar_thread.join();
    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn app_wide_cors_wildcard_origins_env_and_multiservice_runtime_schema_work() {
    let tmp = std::env::temp_dir().join(format!("kumi_cors_rt_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    write_file(
        &tmp,
        "kumi.toml",
        r#"format = 1
name = "cors_app"
database = "sqlite"

[cors]
origins = ["https://*.example.com"]
origins_env = "EXTRA_CORS_ORIGINS"
headers = ["x-trace-id"]
max_age = 3600
"#,
    );
    write_file(&tmp, "schema.sql", "CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT NOT NULL);\n");
    write_file(
        &tmp,
        "scripts/items/ping/spec.toml",
        r#"kind = "page"
route = "GET /ping"
actor = "public"
format = "json"
[output]
ok = "bool"
[[example]]
name = "pings"
ok = { ok = true }
"#,
    );
    write_file(&tmp, "scripts/items/ping/body.rs", "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> { Ok(Output { ok: true }) }\n");

    let b = Command::new(kumi_bin()).args(["build"]).current_dir(&tmp).output().unwrap();
    assert!(b.status.success(), "build failed:\n{}", String::from_utf8_lossy(&b.stderr));

    // Also verify generated TS client omits SSE helpers when no SSE routes exist and exposes getToken + idle useKumiQuery.
    let ts_gen = Command::new(kumi_bin()).args(["client", "ts", "--out", "ts_out"]).current_dir(&tmp).output().unwrap();
    assert!(ts_gen.status.success(), "client ts failed:\n{}", String::from_utf8_lossy(&ts_gen.stderr));
    let client_ts = std::fs::read_to_string(tmp.join("ts_out/client.ts")).unwrap();
    assert!(!client_ts.contains("streamAction"), "unused streamAction must not be emitted without SSE routes");
    assert!(!client_ts.contains("function seg("), "unused seg() must not be emitted without path params");
    assert!(
        client_ts.contains("getToken?:") && client_ts.contains("refreshAuth():") && client_ts.contains("LiveQuery<T, E> | null | undefined"),
        "{client_ts}"
    );

    let port = free_port();
    let db = tmp.join("cors.db");
    let mut child = Command::new(tmp.join(".kumi/dev/cors_app"))
        .env("KUMI_ADDR", format!("127.0.0.1:{port}"))
        .env("KUMI_DB", &db)
        .env("KUMI_BASELINE", tmp.join("schema.sql"))
        .env("EXTRA_CORS_ORIGINS", "https://portal.partner.dev, http://localhost:5173")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    wait_ready(port);

    // 1. Wildcard subdomain matches app-wide [cors] without per-script cors declaration.
    let r1 = http_raw(port, &format!("GET /ping HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: https://crm.example.com\r\nConnection: close\r\n\r\n"));
    assert!(r1.starts_with("HTTP/1.1 200 ") && r1.to_ascii_lowercase().contains("access-control-allow-origin: https://crm.example.com"), "{r1}");

    // 2. Runtime origins_env matches preflight OPTIONS and includes extra header + max-age.
    let r2 = http_raw(
        port,
        &format!(
            "OPTIONS /ping HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: https://portal.partner.dev\r\nAccess-Control-Request-Method: GET\r\nConnection: close\r\n\r\n"
        ),
    );
    let r2l = r2.to_ascii_lowercase();
    assert!(
        r2.starts_with("HTTP/1.1 204 ")
            && r2l.contains("access-control-allow-origin: https://portal.partner.dev")
            && r2l.contains("x-trace-id")
            && r2l.contains("access-control-max-age: 3600"),
        "{r2}"
    );

    // 3. Evil / mismatched origin gets no ACAO header.
    let r3 = http_raw(port, &format!("GET /ping HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: https://evil-example.com\r\nConnection: close\r\n\r\n"));
    assert!(r3.starts_with("HTTP/1.1 200 ") && !r3.to_ascii_lowercase().contains("access-control-allow-origin:"), "{r3}");

    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&tmp);

    // 4. Verify [db] runtime_schema is accepted WITHOUT migrations = "external" on PostgreSQL specs.
    let tmp_pg = std::env::temp_dir().join(format!("kumi_pg_rtschema_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp_pg);
    write_file(&tmp_pg, "kumi.toml", "format = 1\nname = \"svc_a\"\ndatabase = \"postgres\"\n[db]\nruntime_schema = \"kumi_svc_a\"\n");
    write_file(&tmp_pg, "schema.sql", "CREATE TABLE svc_a_items (id BIGINT GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY, name TEXT NOT NULL);\n");
    write_file(
        &tmp_pg,
        "scripts/items/list/spec.toml",
        r#"kind = "page"
route = "GET /items"
actor = "public"
format = "json"
live = true
[output]
n = "int"
[effects]
read = ["svc_a_items"]
[query.count_items]
sql = "SELECT COUNT(*) AS n FROM svc_a_items"
returns = "scalar:int"
allow_scan = true
[[example]]
name = "zero"
ok = { n = 0 }
"#,
    );
    write_file(
        &tmp_pg,
        "scripts/items/list/body.rs",
        "pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> { Ok(Output { n: cx.db.count_items()? }) }\n",
    );
    let chk = Command::new(kumi_bin()).args(["check", "--no-compile"]).current_dir(&tmp_pg).output().unwrap();
    let chk_out = format!("{}\n{}", String::from_utf8_lossy(&chk.stdout), String::from_utf8_lossy(&chk.stderr));
    if !chk.status.success() && chk_out.contains("no PostgreSQL installation was found") {
        // Host without local PostgreSQL binaries skips cleanly.
    } else {
        assert!(chk.status.success(), "runtime_schema with managed migrations failed:\n{chk_out}");
    }
    let _ = std::fs::remove_dir_all(&tmp_pg);
}

#[test]
fn app_wide_cors_applies_to_builtin_file_uploads_and_downloads() {
    let tmp = std::env::temp_dir().join(format!("kumi_cors_files_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    write_file(
        &tmp,
        "kumi.toml",
        r#"format = 1
name = "cors_files_app"
[cors]
origins = ["https://*.example.com"]
headers = ["x-upload-trace"]
max_age = 1200
"#,
    );
    write_file(&tmp, "schema.sql", "CREATE TABLE items (id INTEGER PRIMARY KEY);\n");
    write_file(
        &tmp,
        "scripts/uploads/presign/spec.toml",
        r#"kind = "action"
route = "POST /uploads/presign"
actor = "public"
[input]
content_type = { type = "text", max = 100 }
max_bytes = "int"
[output]
key = "text"
url = "text"
[effects]
files = true
[[example]]
name = "ok"
input = { content_type = "image/png", max_bytes = 2000000 }
ok = {}
"#,
    );
    write_file(
        &tmp,
        "scripts/uploads/presign/body.rs",
        r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let pre = cx.files.presign_upload(&input.content_type, input.max_bytes, 300)?;
    Ok(Output { key: pre.key, url: pre.url })
}
"#,
    );
    write_file(
        &tmp,
        "scripts/uploads/confirm/spec.toml",
        r#"kind = "action"
route = "POST /uploads/confirm"
actor = "public"
[input]
key = { type = "text", max = 128 }
name = { type = "text", max = 200 }
content_type = { type = "text", max = 100 }
max_bytes = "int"
[output]
url = "text"
[effects]
files = true
[[example]]
name = "bad"
input = { key = "bad", name = "a.png", content_type = "image/png", max_bytes = 2000000 }
err = "internal"
"#,
    );
    write_file(
        &tmp,
        "scripts/uploads/confirm/body.rs",
        r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let id = cx.files.confirm_upload(&input.key, &input.name, &input.content_type, input.max_bytes)?;
    Ok(Output { url: cx.files.url(id) })
}
"#,
    );

    let out = Command::new(kumi_bin()).args(["build"]).current_dir(&tmp).output().unwrap();
    assert!(out.status.success(), "build failed:\n{}\n{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));

    let port = free_port();
    let db = tmp.join("cors_files.db");
    let files_dir = tmp.join("files_store");
    let mut child = Command::new(tmp.join(".kumi/dev/cors_files_app"))
        .env("KUMI_ADDR", format!("127.0.0.1:{port}"))
        .env("KUMI_DB", &db)
        .env("KUMI_FILES", &files_dir)
        .env("KUMI_BASELINE", tmp.join("schema.sql"))
        .env("KUMI_SECRET", "cors-files-secret-0123456789abcdef0123456789abcdef")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    wait_ready(port);

    // 1. OPTIONS preflight on /_kumi/upload/<tok> with allowed wildcard origin -> 204 + PUT + content-type.
    let pre_ok = http_raw(
        port,
        &format!(
            "OPTIONS /_kumi/upload/test HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: https://app.example.com\r\nAccess-Control-Request-Method: PUT\r\nAccess-Control-Request-Headers: content-type\r\nConnection: close\r\n\r\n"
        ),
    );
    let pre_ok_l = pre_ok.to_ascii_lowercase();
    assert!(
        pre_ok.starts_with("HTTP/1.1 204 ")
            && pre_ok_l.contains("access-control-allow-origin: https://app.example.com")
            && pre_ok_l.contains("access-control-allow-methods: put, options")
            && pre_ok_l.contains("access-control-allow-headers: content-type, x-upload-trace")
            && pre_ok_l.contains("access-control-max-age: 1200")
            && pre_ok_l.contains("vary: origin"),
        "OPTIONS /_kumi/upload/test failed:\n{pre_ok}"
    );

    // 2. OPTIONS preflight on /_kumi/upload/<tok> with disallowed origin -> 404, no ACAO.
    let pre_bad = http_raw(
        port,
        &format!(
            "OPTIONS /_kumi/upload/test HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: https://evil.test\r\nAccess-Control-Request-Method: PUT\r\nConnection: close\r\n\r\n"
        ),
    );
    assert!(
        pre_bad.starts_with("HTTP/1.1 404 ") && !pre_bad.to_ascii_lowercase().contains("access-control-allow-origin:"),
        "disallowed OPTIONS should fail closed:\n{pre_bad}"
    );

    // 3. Invalid PUT /_kumi/upload/test with allowed origin -> 400 WITH ACAO + Vary: Origin.
    let bad_put = http_raw(
        port,
        &format!(
            "PUT /_kumi/upload/test HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: https://app.example.com\r\nContent-Type: image/png\r\nContent-Length: 1\r\nConnection: close\r\n\r\nx"
        ),
    );
    let bad_put_l = bad_put.to_ascii_lowercase();
    assert!(
        bad_put.starts_with("HTTP/1.1 400 ")
            && bad_put_l.contains("access-control-allow-origin: https://app.example.com")
            && bad_put_l.contains("vary: origin"),
        "error PUT should carry CORS headers:\n{bad_put}"
    );

    // 4. Real presigned upload larger than 1 MiB default KUMI_MAX_BODY (1.2 MiB within signed 2 MiB cap).
    let presign_body = r#"{"content_type":"image/png","max_bytes":2000000}"#;
    let presign_resp = http_raw(
        port,
        &format!(
            "POST /uploads/presign HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: https://app.example.com\r\nAccept: application/json\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{presign_body}",
            presign_body.len()
        ),
    );
    let (_, pb) = presign_resp.split_once("\r\n\r\n").unwrap();
    let pre = kumi_rt::json::parse(pb).unwrap();
    let key = pre.text("key").unwrap().to_string();
    let put_url = pre.text("url").unwrap().to_string();

    let big_body = "A".repeat(1_200_000);
    let put_ok = http_raw(
        port,
        &format!(
            "PUT {put_url} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: https://app.example.com\r\nContent-Type: image/png\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{big_body}",
            big_body.len()
        ),
    );
    let put_ok_l = put_ok.to_ascii_lowercase();
    assert!(
        put_ok.starts_with("HTTP/1.1 200 ") && put_ok_l.contains("access-control-allow-origin: https://app.example.com") && put_ok_l.contains("vary: origin"),
        "signed >1MiB PUT failed:\n{put_ok}"
    );

    // 5. Oversized PUT (> signed 2 MiB cap) returns 413 WITH CORS headers.
    let too_big_head = format!(
        "PUT {put_url} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: https://app.example.com\r\nContent-Type: image/png\r\nContent-Length: 2500000\r\nConnection: close\r\n\r\n"
    );
    let put_413 = http_raw(port, &too_big_head);
    let put_413_l = put_413.to_ascii_lowercase();
    assert!(
        put_413.starts_with("HTTP/1.1 413 ")
            && put_413_l.contains("access-control-allow-origin: https://app.example.com")
            && put_413_l.contains("vary: origin"),
        "413 PUT should carry CORS headers:\n{put_413}"
    );

    // 6. Confirm upload -> OPTIONS, HEAD, and GET /_kumi/files/<id> carry CORS for allowed origin, none for evil origin.
    let confirm_body = format!(r#"{{"key":"{key}","name":"logo.png","content_type":"image/png","max_bytes":2000000}}"#);
    let confirm_resp = http_raw(
        port,
        &format!(
            "POST /uploads/confirm HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAccept: application/json\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{confirm_body}",
            confirm_body.len()
        ),
    );
    let (_, cb) = confirm_resp.split_once("\r\n\r\n").unwrap();
    let dl_url = kumi_rt::json::parse(cb).unwrap().text("url").unwrap().to_string();

    let file_opt = http_raw(
        port,
        &format!(
            "OPTIONS {dl_url} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: https://app.example.com\r\nAccess-Control-Request-Method: GET\r\nConnection: close\r\n\r\n"
        ),
    );
    let file_opt_l = file_opt.to_ascii_lowercase();
    assert!(
        file_opt.starts_with("HTTP/1.1 204 ")
            && file_opt_l.contains("access-control-allow-origin: https://app.example.com")
            && file_opt_l.contains("access-control-allow-methods: get, head, options")
            && file_opt_l.contains("vary: origin"),
        "OPTIONS /_kumi/files failed:\n{file_opt}"
    );

    let file_head =
        http_raw(port, &format!("HEAD {dl_url} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: https://app.example.com\r\nConnection: close\r\n\r\n"));
    let file_head_l = file_head.to_ascii_lowercase();
    assert!(
        file_head.starts_with("HTTP/1.1 200 ")
            && file_head_l.contains("access-control-allow-origin: https://app.example.com")
            && file_head_l.contains("vary: origin")
            && file_head_l.contains("content-length: 1200000"),
        "HEAD /_kumi/files failed:\n{file_head}"
    );

    let file_get_evil = http_raw(port, &format!("HEAD {dl_url} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: https://evil.test\r\nConnection: close\r\n\r\n"));
    assert!(
        file_get_evil.starts_with("HTTP/1.1 200 ") && !file_get_evil.to_ascii_lowercase().contains("access-control-allow-origin:"),
        "disallowed origin must not get ACAO on /_kumi/files:\n{file_get_evil}"
    );

    // 7. GET /_kumi/files/<id> with allowed origin returns full file with CORS headers.
    let file_get = http_raw(port, &format!("GET {dl_url} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: https://app.example.com\r\nConnection: close\r\n\r\n"));
    let (fg_head, fg_body) = file_get.split_once("\r\n\r\n").unwrap();
    let fg_head_l = fg_head.to_ascii_lowercase();
    assert!(
        fg_head.starts_with("HTTP/1.1 200 ")
            && fg_head_l.contains("access-control-allow-origin: https://app.example.com")
            && fg_head_l.contains("vary: origin")
            && fg_body.len() == 1_200_000,
        "GET /_kumi/files failed:\n{fg_head}\nbody_len={}",
        fg_body.len()
    );

    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn fast_interpreter_runs_ref_patterns_entry_or_default_and_unannotated_collect() {
    let tmp = std::env::temp_dir().join(format!("kumi_interp_dx_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    write_file(&tmp, "kumi.toml", "format = 1\nname = \"interp_dx\"\n");
    write_file(&tmp, "schema.sql", "CREATE TABLE t (id INTEGER PRIMARY KEY);\n");
    write_file(
        &tmp,
        "scripts/demo/run/spec.toml",
        r#"kind = "page"
route = "GET /demo"
actor = "public"
format = "json"
[input]
csv = { type = "text", max = 200 }
note = { type = "text?", max = 200 }
[output]
sorted = "list:text"
grouped_a = "int"
note_len = "int"
standalone = "int"
[[example]]
name = "all_three_idioms"
input = { csv = "b,a,c,a", note = "hello" }
ok = { sorted = ["b", "a", "c", "a"], grouped_a = 2, note_len = 5, standalone = 7 }
"#,
    );
    write_file(
        &tmp,
        "scripts/demo/run/body.rs",
        r#"pub fn run(_cx: &mut Cx, input: Input) -> Result<Output, Error> {
    // 1. Unannotated .collect() inferred from a nested `if` branch returning `Output { sorted, .. }`.
    let sorted = input.csv.split(',').map(|s| s.to_string()).collect();

    // 2. HashMap::entry().or_default().push(...) + standalone entry().or_insert(...)
    let mut groups: HashMap<String, Vec<i64>> = HashMap::new();
    for (idx, item) in input.csv.split(',').enumerate() {
        groups.entry(item.to_string()).or_default().push(idx as i64);
    }
    let mut standalone_map: HashMap<String, i64> = HashMap::new();
    standalone_map.entry("k".to_string()).or_insert(7);
    let standalone = *standalone_map.entry("k".to_string()).or_insert(99);

    // 3. Immutable `Some(ref x)` pattern binding.
    let note_len = match input.note {
        Some(ref s) => s.len() as i64,
        None => 0,
    };

    let grouped_a = groups.get("a").map(|v| v.len() as i64).unwrap_or(0);
    if note_len >= 0 {
        return Ok(Output { sorted, grouped_a, note_len, standalone });
    }
    Ok(Output { sorted: vec![], grouped_a: 0, note_len: 0, standalone: 0 })
}
"#,
    );

    let quick = Command::new(kumi_bin()).args(["test", "--quick"]).current_dir(&tmp).output().unwrap();
    let stdout = String::from_utf8_lossy(&quick.stdout);
    let stderr = String::from_utf8_lossy(&quick.stderr);
    assert!(quick.status.success(), "kumi test --quick failed:\n{stdout}\n{stderr}");
    assert!(
        !stdout.contains("skipped") && !stderr.contains("skipped") && !stdout.contains("fell back"),
        "expected interpreter to run script without skipping:\n{stdout}\n{stderr}"
    );

    // Full compiled kumi test must agree identically.
    let full = Command::new(kumi_bin()).args(["test"]).current_dir(&tmp).output().unwrap();
    assert!(full.status.success(), "compiled kumi test failed:\n{}\n{}", String::from_utf8_lossy(&full.stdout), String::from_utf8_lossy(&full.stderr));
    let _ = std::fs::remove_dir_all(&tmp);
}
