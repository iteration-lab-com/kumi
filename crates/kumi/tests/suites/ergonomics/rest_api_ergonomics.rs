//! REST API ergonomics end-to-end tests:
//! 1. `format = "json"` GET pages may declare `[effects] http` for waited read-only calls
//!    (while HTML, `live`, `cache`, and `*_later` remain refused with E040).
//! 2. `[api_keys] header = "x-api-key"` and `headers = ["x-api-key", "authorization"]`.
//! 3. `limit_unless_role = ["legacy", "internal"]` exempting matching roles from `limit`.
//! 4. Declared `500` errors, dynamic error messages (`detail = true`), raw JSON error bodies
//!    (`json = true`), and app-wide `[messages] envelope = "message-as-error"`.
use crate::pgkit;
use pgkit::{build_plain, kumi, tmp};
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
    fn start(bin: &Path, db: &Path, extra_env: &[(&str, &str)]) -> LocalServer {
        let port = free_port();
        let mut cmd = Command::new(bin);
        cmd.env("KUMI_ADDR", format!("127.0.0.1:{port}"))
            .env("KUMI_DB", db)
            .env("KUMI_DEV", "1")
            .env("KUMI_SECRET", "test-secret-rest-api-0123456789")
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        for (k, v) in extra_env {
            cmd.env(k, v);
        }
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

/// Start a tiny one-shot/multi-request local fake upstream search HTTP server on 127.0.0.1.
fn spawn_fake_upstream() -> (u16, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    listener.set_nonblocking(false).unwrap();
    let handle = thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut s = stream;
            let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
            let mut buf = [0u8; 2048];
            let n = s.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]);
            if req.contains("quit=1") {
                let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok");
                break;
            }
            let body = if req.contains("q=boom") { r#"{"error":"upstream failed"}"# } else { r#"{"hits":[{"name":"Nordic Widgets"}]}"# };
            let status = if req.contains("q=boom") { "500 Internal Server Error" } else { "200 OK" };
            let resp = format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            let _ = s.write_all(resp.as_bytes());
        }
    });
    (port, handle)
}

#[test]
fn rest_api_get_http_custom_api_key_header_exempt_limit_and_error_shapes() {
    let (up_port, up_handle) = spawn_fake_upstream();
    let root = tmp("rest_api_ergonomics");
    let _ = std::fs::remove_dir_all(&root);

    write_file(
        &root,
        "kumi.toml",
        r#"name = "restapi"

[api_keys]
query = "SELECT user_id, role FROM api_keys WHERE key_hash = :key_hash AND revoked = 0"
headers = ["x-api-key", "authorization"]

[messages]
envelope = "message-as-error"
unauthorized = "Invalid or missing API key."
rate_limited = "Rate limit exceeded."
"#,
    );
    write_file(
        &root,
        "schema.sql",
        r#"CREATE TABLE api_keys (
    id INTEGER PRIMARY KEY,
    user_id INTEGER NOT NULL,
    role TEXT NOT NULL,
    key_hash TEXT NOT NULL UNIQUE,
    revoked INTEGER NOT NULL DEFAULT 0
);
"#,
    );

    // 1. GET JSON page with waited outbound HTTP + limit_unless_role + 500 + detail=true + json=true errors
    write_file(
        &root,
        "scripts/search/companies/spec.toml",
        r#"kind = "page"
route = "GET /api/v1/companies/search"
actor = "user"
format = "json"
limit = "1/minute per key"
limit_unless_role = ["legacy", "internal"]

[input]
q = { type = "text", max = 100 }
mode = { type = "text?", max = 20 }

[output]
top = "text"

[errors]
search_failed = { status = 500, message = "Search failed" }
quota_exceeded = { status = 429, detail = true }
validation_failed = { status = 422, json = true }

[effects]
http = [{ host = "127.0.0.1", allow_private = true, answer = { status = 200, body = '{"hits":[{"name":"Demo Co"}]}' } }]

[[example]]
name = "searches via waited GET http"
input = { q = "demo" }
ok = { top = "Demo Co" }
http_sent = 1

[[example]]
name = "returns declared 500 with message-as-error envelope"
input = { q = "boom" }
http = [{ status = 500, body = "down" }]
err = "search_failed"
json_contains = ['"error":"Search failed"']
json_lacks = ['"message":']

[[example]]
name = "returns dynamic 429 message"
input = { q = "demo", mode = "quota" }
err = "quota_exceeded"
json_contains = ['"error":"Used 1000 of 1000 lookups this month"']

[[example]]
name = "returns custom raw json 422 payload"
input = { q = "demo", mode = "bad" }
err = "validation_failed"
json_contains = ['"error":"Invalid query"', '"retryAfterSeconds":60', '"field":"q"']
"#,
    );
    write_file(
        &root,
        "scripts/search/companies/body.rs",
        &format!(
            r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {{
    if input.mode.as_deref() == Some("quota") {{
        return Err(Error::QuotaExceeded("Used 1000 of 1000 lookups this month".to_string()));
    }}
    if input.mode.as_deref() == Some("bad") {{
        let payload = Json::object(&[
            ("error", Json::str("Invalid query")),
            ("retryAfterSeconds", Json::int_val(60)),
            ("errors", Json::array(vec![Json::object(&[("field", Json::str("q")), ("message", Json::str("too short"))])])),
        ]).to_text();
        return Err(Error::ValidationFailed(payload));
    }}
    let clean: String = input.q.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    let ans = cx.http.get(&format!("http://127.0.0.1:{up_port}/search?q={{clean}}"));
    if ans.status != 200 {{
        return Err(Error::SearchFailed);
    }}
    let items = ans.items("hits");
    let top = items.first().and_then(|j| j.text("name")).unwrap_or("").to_string();
    Ok(Output {{ top }})
}}
"#
        ),
    );

    // Both `kumi test` and `kumi show` must succeed.
    let (ok, out) = kumi(&root, &["show", "search/companies"]);
    assert!(ok && out.contains("QuotaExceeded(String) /* 429 */") && out.contains("ValidationFailed(String) /* 422, json */"), "{out}");
    let (ok, out) = kumi(&root, &["test"]);
    assert!(ok, "kumi test failed:\n{out}");

    // Build and run live server tests.
    let bin = build_plain(&root);
    let db = root.join("live.db");
    let srv = LocalServer::start(&bin, &db, &[]);

    // Anonymous -> 401 with message-as-error envelope (also proves DB is initialized).
    let r401 = http_raw(srv.port, "GET /api/v1/companies/search?q=hi HTTP/1.1\r\nHost: 127.0.0.1\r\nAccept: application/json\r\nConnection: close\r\n\r\n");
    assert!(r401.starts_with("HTTP/1.1 401 ") && r401.contains(r#"{"error":"Invalid or missing API key."}"#), "{r401}");

    // Seed two API keys: one standard ("standard") and one exempt ("legacy").
    let std_key = "sk_standard_0123456789abcdef";
    let leg_key = "sk_legacy_0123456789abcdef";
    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.execute(
        "INSERT INTO api_keys (user_id, role, key_hash, revoked) VALUES (10, 'standard', ?1, 0), (20, 'legacy', ?2, 0)",
        rusqlite::params![kumi_rt::sha::sha256_hex(std_key), kumi_rt::sha::sha256_hex(leg_key)],
    )
    .unwrap();
    drop(conn);

    // 1. x-api-key header authenticates and calls live fake upstream via GET + waited HTTP!
    let r1 = http_raw(
        srv.port,
        &format!(
            "GET /api/v1/companies/search?q=nordic HTTP/1.1\r\nHost: 127.0.0.1\r\nx-api-key: {std_key}\r\nAccept: application/json\r\nConnection: close\r\n\r\n"
        ),
    );
    assert!(r1.starts_with("HTTP/1.1 200 ") && r1.contains("Nordic Widgets"), "{r1}");

    // 2. Second call within 1 minute for standard key hits 429 rate limit with message-as-error envelope!
    let r2 = http_raw(
        srv.port,
        &format!(
            "GET /api/v1/companies/search?q=nordic HTTP/1.1\r\nHost: 127.0.0.1\r\nx-api-key: {std_key}\r\nAccept: application/json\r\nConnection: close\r\n\r\n"
        ),
    );
    assert!(r2.starts_with("HTTP/1.1 429 ") && r2.contains(r#"{"error":"Rate limit exceeded."}"#), "{r2}");

    // 3. Legacy key is exempt from limit (`limit_unless_role = ["legacy", "internal"]`) and works via x-api-key AND Bearer!
    for i in 0..3 {
        let auth_hdr = if i % 2 == 0 { format!("x-api-key: {leg_key}") } else { format!("Authorization: Bearer {leg_key}") };
        let rl = http_raw(
            srv.port,
            &format!(
                "GET /api/v1/companies/search?q=nordic HTTP/1.1\r\nHost: 127.0.0.1\r\n{auth_hdr}\r\nAccept: application/json\r\nConnection: close\r\n\r\n"
            ),
        );
        assert!(rl.starts_with("HTTP/1.1 200 ") && rl.contains("Nordic Widgets"), "call {i}: {rl}");
    }

    // 4. Declared 500 error returns HTTP 500 with `{"error":"Search failed"}`
    let r500 = http_raw(
        srv.port,
        &format!(
            "GET /api/v1/companies/search?q=boom HTTP/1.1\r\nHost: 127.0.0.1\r\nx-api-key: {leg_key}\r\nAccept: application/json\r\nConnection: close\r\n\r\n"
        ),
    );
    assert!(r500.starts_with("HTTP/1.1 500 ") && r500.contains(r#"{"error":"Search failed"}"#), "{r500}");

    // 5. Dynamic 429 error returns dynamic sentence in `{"error":"..."}`
    let r429 = http_raw(
        srv.port,
        &format!(
            "GET /api/v1/companies/search?q=x&mode=quota HTTP/1.1\r\nHost: 127.0.0.1\r\nx-api-key: {leg_key}\r\nAccept: application/json\r\nConnection: close\r\n\r\n"
        ),
    );
    assert!(r429.starts_with("HTTP/1.1 429 ") && r429.contains(r#"{"error":"Used 1000 of 1000 lookups this month"}"#), "{r429}");

    // 6. Raw JSON 422 error returns custom JSON object body verbatim!
    let r422 = http_raw(
        srv.port,
        &format!(
            "GET /api/v1/companies/search?q=x&mode=bad HTTP/1.1\r\nHost: 127.0.0.1\r\nx-api-key: {leg_key}\r\nAccept: application/json\r\nConnection: close\r\n\r\n"
        ),
    );
    assert!(
        r422.starts_with("HTTP/1.1 422 ")
            && r422.contains(r#""error":"Invalid query""#)
            && r422.contains(r#""retryAfterSeconds":60"#)
            && r422.contains(r#""field":"q""#),
        "{r422}"
    );

    drop(srv);
    let _ = http_raw(up_port, "GET /?quit=1 HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n");
    let _ = up_handle.join();
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn shared_limit_bucket_custom_retry_after_and_detail_over_messages_envelope() {
    let root = tmp("rest_api_bucket_retry_detail");
    let _ = std::fs::remove_dir_all(&root);
    write_file(
        &root,
        "kumi.toml",
        r#"name = "apipolish"

[api_keys]
query = "SELECT user_id, role FROM api_keys WHERE key_hash = :key_hash AND revoked = 0"
header = "x-api-key"

[messages]
envelope = "message-as-error"
forbidden = "Default forbidden."
rate_limited = "Shared bucket limit exceeded."
"#,
    );
    write_file(
        &root,
        "schema.sql",
        r#"CREATE TABLE api_keys (
    id INTEGER PRIMARY KEY,
    user_id INTEGER NOT NULL,
    role TEXT NOT NULL,
    key_hash TEXT NOT NULL UNIQUE,
    revoked INTEGER NOT NULL DEFAULT 0
);
"#,
    );
    write_file(
        &root,
        "scripts/api/one/spec.toml",
        r#"kind = "page"
route = "GET /api/v1/one"
actor = "user"
format = "json"
limit = "2/minute per key"
limit_bucket = "fair_use"

[input]
mode = { type = "text?", max = 20 }

[output]
ok = "bool"

[errors]
forbidden = { status = 403, detail = true }
overloaded = { status = 503, json = true, retry_after = 30 }

[[example]]
name = "ok"
input = {}
ok = { ok = true }

[[example]]
name = "detail overrides static messages.forbidden under message-as-error"
input = { mode = "forbid" }
err = "forbidden"
json_contains = ['"error":"Plan does not include financials"']
json_lacks = ['"detail":', "Default forbidden"]

[[example]]
name = "json 503 error"
input = { mode = "busy" }
err = "overloaded"
json_contains = ['"error":"Temporarily unavailable"', '"retryAfterSeconds":30']
"#,
    );
    write_file(
        &root,
        "scripts/api/one/body.rs",
        r##"pub fn run(_cx: &mut Cx, input: Input) -> Result<Output, Error> {
    if input.mode.as_deref() == Some("forbid") {
        return Err(Error::Forbidden("Plan does not include financials".to_string()));
    }
    if input.mode.as_deref() == Some("busy") {
        return Err(Error::Overloaded(r#"{"error":"Temporarily unavailable","retryAfterSeconds":30}"#.to_string()));
    }
    Ok(Output { ok: true })
}
"##,
    );
    write_file(
        &root,
        "scripts/api/two/spec.toml",
        r#"kind = "page"
route = "GET /api/v1/two"
actor = "user"
format = "json"
limit = "2/minute per key"
limit_bucket = "fair_use"

[output]
ok = "bool"

[[example]]
name = "ok"
ok = { ok = true }
"#,
    );
    write_file(&root, "scripts/api/two/body.rs", "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> { Ok(Output { ok: true }) }\n");

    let (ok, out) = kumi(&root, &["test", "--fresh"]);
    assert!(ok, "kumi test failed:\n{out}");

    let bin = build_plain(&root);
    let db = root.join("live.db");
    let srv = LocalServer::start(&bin, &db, &[]);
    let r401 = http_raw(srv.port, "GET /api/v1/one HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n");
    assert!(r401.starts_with("HTTP/1.1 401 "), "{r401}");

    let key_a = "sk_bucket_a_0123456789";
    let key_b = "sk_bucket_b_0123456789";
    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.execute(
        "INSERT INTO api_keys (user_id, role, key_hash, revoked) VALUES (1, 'api', ?1, 0), (2, 'api', ?2, 0)",
        rusqlite::params![kumi_rt::sha::sha256_hex(key_a), kumi_rt::sha::sha256_hex(key_b)],
    )
    .unwrap();
    drop(conn);

    // 1. Key A: call /one (1/2), call /two (2/2) -> both 200; 3rd call to /one -> 429 from shared bucket!
    let r1 = http_raw(srv.port, &format!("GET /api/v1/one HTTP/1.1\r\nHost: 127.0.0.1\r\nx-api-key: {key_a}\r\nConnection: close\r\n\r\n"));
    assert!(r1.starts_with("HTTP/1.1 200 "), "{r1}");
    let r2 = http_raw(srv.port, &format!("GET /api/v1/two HTTP/1.1\r\nHost: 127.0.0.1\r\nx-api-key: {key_a}\r\nConnection: close\r\n\r\n"));
    assert!(r2.starts_with("HTTP/1.1 200 "), "{r2}");
    let r3 = http_raw(srv.port, &format!("GET /api/v1/one HTTP/1.1\r\nHost: 127.0.0.1\r\nx-api-key: {key_a}\r\nConnection: close\r\n\r\n"));
    assert!(r3.starts_with("HTTP/1.1 429 ") && r3.contains("Shared bucket limit exceeded."), "{r3}");

    // 2. Key B: detail=true forbidden overrides `[messages] forbidden` under message-as-error, and json=true 503 sends Retry-After: 30.
    let r403 = http_raw(srv.port, &format!("GET /api/v1/one?mode=forbid HTTP/1.1\r\nHost: 127.0.0.1\r\nx-api-key: {key_b}\r\nConnection: close\r\n\r\n"));
    assert!(r403.starts_with("HTTP/1.1 403 ") && r403.contains(r#"{"error":"Plan does not include financials"}"#) && !r403.contains("\"detail\""), "{r403}");
    let r503 = http_raw(srv.port, &format!("GET /api/v1/one?mode=busy HTTP/1.1\r\nHost: 127.0.0.1\r\nx-api-key: {key_b}\r\nConnection: close\r\n\r\n"));
    assert!(r503.starts_with("HTTP/1.1 503 ") && r503.to_ascii_lowercase().contains("retry-after: 30") && r503.contains(r#""retryAfterSeconds":30"#), "{r503}");

    // 3. Mismatched `limit` on same `limit_bucket` must fail check with E043.
    write_file(
        &root,
        "scripts/api/mismatch/spec.toml",
        r#"kind = "page"
route = "GET /api/v1/mismatch"
actor = "user"
format = "json"
limit = "5/minute per key"
limit_bucket = "fair_use"

[output]
ok = "bool"

[[example]]
name = "ok"
ok = { ok = true }
"#,
    );
    write_file(&root, "scripts/api/mismatch/body.rs", "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> { Ok(Output { ok: true }) }\n");
    let (ok, out) = kumi(&root, &["check"]);
    assert!(!ok && out.contains("E043") && out.contains("limit_bucket = \"fair_use\""), "{out}");

    drop(srv);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn file_action_with_form_pg_dump_restrict_and_clean_input_errors() {
    let root = tmp("customer_app_polish");
    let _ = std::fs::remove_dir_all(&root);
    write_file(&root, "kumi.toml", "name = \"exportapp\"\n");
    // Includes pg_dump 17.6+/18 `\restrict` and `\unrestrict` lines to verify they are stripped cleanly.
    write_file(&root, "schema.sql", "\\restrict abcdef123456\nCREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT NOT NULL);\n\\unrestrict abcdef123456\n");
    write_file(
        &root,
        "scripts/reports/index/spec.toml",
        r#"kind = "page"
route = "GET /reports"
actor = "public"

[output]
ready = "bool"

[[example]]
name = "shows export form"
ok = { ready = true }
html_contains = ["Export CSV"]
"#,
    );
    write_file(&root, "scripts/reports/index/body.rs", "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> { Ok(Output { ready: true }) }\n");
    write_file(
        &root,
        "scripts/reports/index/view.html",
        r#"<h1>Export CSV</h1>
{% if form_error %}<p class="err">{{ form_error }}</p>{% end %}
<form method="post" action="/reports/export"><input name="limit_rows" value="{{ form.limit_rows }}"></form>
"#,
    );
    write_file(
        &root,
        "scripts/reports/export/spec.toml",
        r#"kind = "action"
route = "POST /reports/export"
actor = "public"
form = "reports/index"

[input]
limit_rows = { type = "int", min = 1, max = 10000 }

[output]
file = { types = ["text/csv"], max_bytes = 100000 }

[errors]
forbidden = { status = 403, detail = true }

[[example]]
name = "exports csv"
input = { limit_rows = 10 }
ok = {}
file_name = "items.csv"
file_type = "text/csv"
file_text_contains = ["id,name"]

[[example]]
name = "refused export re-renders form page"
input = { limit_rows = 500 }
err = "forbidden"
html_contains = ["Export CSV", "Upgrade to export over 100 rows.", "value=\"500\""]
"#,
    );
    write_file(
        &root,
        "scripts/reports/export/body.rs",
        r#"pub fn run(_cx: &mut Cx, input: Input) -> Result<Output, Error> {
    if input.limit_rows > 100 {
        return Err(Error::Forbidden("Upgrade to export over 100 rows.".to_string()));
    }
    Ok(Output { file: FileAnswer::text("items.csv", "text/csv", "id,name\n1,Alpha\n".to_string()) })
}
"#,
    );

    let (ok, out) = kumi(&root, &["test", "--fresh"]);
    assert!(ok, "file action with form + pg_dump restrict failed:\n{out}");

    // Live server check: browser HTML POST refusal re-renders form page; valid POST returns CSV.
    let bin = build_plain(&root);
    let db = root.join("live.db");
    let srv = LocalServer::start(&bin, &db, &[]);
    let body_bad = "limit_rows=500";
    let r_err = http_raw(
        srv.port,
        &format!(
            "POST /reports/export HTTP/1.1\r\nHost: 127.0.0.1\r\nAccept: text/html\r\nOrigin: http://127.0.0.1:{}\r\nContent-Type: application/x-www-form-urlencoded\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body_bad}",
            srv.port,
            body_bad.len()
        ),
    );
    assert!(r_err.starts_with("HTTP/1.1 403 ") && r_err.contains("Upgrade to export over 100 rows.") && r_err.contains("value=\"500\""), "{r_err}");
    let body_ok = "limit_rows=10";
    let r_ok = http_raw(
        srv.port,
        &format!(
            "POST /reports/export HTTP/1.1\r\nHost: 127.0.0.1\r\nAccept: text/html\r\nOrigin: http://127.0.0.1:{}\r\nContent-Type: application/x-www-form-urlencoded\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body_ok}",
            srv.port,
            body_ok.len()
        ),
    );
    assert!(r_ok.starts_with("HTTP/1.1 200 ") && r_ok.contains("id,name\n1,Alpha\n"), "{r_ok}");
    drop(srv);

    // Unknown input type `{ type = "email" }` must emit E004 WITHOUT cascading E013 "`email` is not an input field",
    // and Rust keyword `ref` must suggest `param = "ref"`.
    write_file(
        &root,
        "scripts/bad_in/check/spec.toml",
        r#"kind = "action"
route = "POST /bad-in"
actor = "public"

[input]
email = { type = "email" }
ref = { type = "text", max = 20 }

[output]
ok = "bool"

[[example]]
name = "uses bad input"
input = { email = "a@b.com", ref = "x" }
ok = { ok = true }
"#,
    );
    write_file(&root, "scripts/bad_in/check/body.rs", "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> { Ok(Output { ok: true }) }\n");
    let (ok, out) = kumi(&root, &["check"]);
    assert!(
        !ok && out.contains("E004")
            && out.contains("unknown type `email`")
            && !out.contains("`email` is not an input field")
            && out.contains("param = \"ref\""),
        "{out}"
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn http_url_secret_substitutes_only_on_wire_and_never_leaks_to_db_or_logs() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let up_port = listener.local_addr().unwrap().port();
    let seen_req = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
    let seen_clone = seen_req.clone();
    let up_handle = thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut s = stream;
            let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
            let mut buf = [0u8; 4096];
            let n = s.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]).to_string();
            if req.contains("quit=1") {
                let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok");
                break;
            }
            *seen_clone.lock().unwrap() = req;
            let body = r#"{"accepted":true}"#;
            let resp = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            let _ = s.write_all(resp.as_bytes());
        }
    });

    let root = tmp("rest_api_url_secret");
    let _ = std::fs::remove_dir_all(&root);
    write_file(&root, "kumi.toml", "name = \"eventapp\"\n");
    write_file(&root, "schema.sql", "CREATE TABLE jobs_log (id INTEGER PRIMARY KEY, note TEXT NOT NULL);\n");
    write_file(
        &root,
        "scripts/events/emit/spec.toml",
        &format!(
            r#"kind = "action"
route = "POST /events/emit"
actor = "public"

[input]
name = {{ type = "text", min = 1, max = 40 }}
later = "bool"

[output]
final_url = "text"

[errors]
upstream = 502

[effects]
write = ["jobs_log"]
http = [{{ host = "127.0.0.1", secret = "EVENT_KEY", url_secret = true, allow_private = true, answer = {{ status = 200, body = '{{"accepted":true}}' }} }}]

[query.log]
sql = "INSERT INTO jobs_log (note) VALUES (:note)"
args = {{ note = "text" }}
returns = "exec"

[[example]]
name = "sends waited event with secret placeholder in path"
input = {{ name = "sync.start", later = false }}
ok = {{ final_url = "http://127.0.0.1:{up_port}/e/{{secret}}" }}
http_sent = 1
http_contains = ["POST http://127.0.0.1:{up_port}/e/<EVENT_KEY>"]
http_lacks = ["authorization:"]

[[example]]
name = "queues later event with secret placeholder"
input = {{ name = "sync.later", later = true }}
ok = {{ final_url = "queued" }}
http_sent = 1
http_contains = ["POST http://127.0.0.1:{up_port}/e/<EVENT_KEY>"]
http_lacks = ["authorization:"]

[[example]]
name = "handles upstream failure"
input = {{ name = "sync.fail", later = false }}
http = [{{ status = 500, body = "err" }}]
err = "upstream"
"#
        ),
    );
    write_file(
        &root,
        "scripts/events/emit/body.rs",
        &format!(
            r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {{
    let url = "http://127.0.0.1:{up_port}/e/{{secret}}";
    let payload = Json::object(&[("name", Json::str(&input.name))]).to_text();
    if input.later {{
        cx.db.log(&input.name)?;
        cx.http.post_json_later(url, &payload);
        return Ok(Output {{ final_url: "queued".to_string() }});
    }}
    let ans = cx.http.post_json(url, &payload);
    if ans.status != 200 {{
        return Err(Error::Upstream);
    }}
    cx.db.log(&input.name)?;
    Ok(Output {{ final_url: ans.final_url }})
}}
"#
        ),
    );

    let (ok, out) = kumi(&root, &["test", "--fresh"]);
    assert!(ok, "url_secret test failed:\n{out}");

    let bin = build_plain(&root);
    let db = root.join("live.db");
    let secret_val = "sec/key+1";
    let srv = LocalServer::start(&bin, &db, &[("EVENT_KEY", secret_val)]);

    // 1. Waited POST substitutes percent-encoded secret on wire, omits Authorization header, and keeps `{secret}` in final_url.
    let body = r#"{"name":"sync.live","later":false}"#;
    let resp = http_raw(
        srv.port,
        &format!(
            "POST /events/emit HTTP/1.1\r\nHost: 127.0.0.1\r\nAccept: application/json\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        ),
    );
    assert!(resp.starts_with("HTTP/1.1 200 ") && resp.contains("/e/{secret}") && !resp.contains(secret_val) && !resp.contains("sec%2Fkey%2B1"), "{resp}");
    let wire = seen_req.lock().unwrap().clone();
    assert!(wire.starts_with("POST /e/sec%2Fkey%2B1 HTTP/1.1") && !wire.to_ascii_lowercase().contains("authorization:"), "unexpected wire request:\n{wire}");

    // 2. Queued `post_json_later` stores `{secret}` in kumi_http (never the actual secret value).
    let body_later = r#"{"name":"sync.queued","later":true}"#;
    let resp2 = http_raw(
        srv.port,
        &format!(
            "POST /events/emit HTTP/1.1\r\nHost: 127.0.0.1\r\nAccept: application/json\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body_later}",
            body_later.len()
        ),
    );
    assert!(resp2.starts_with("HTTP/1.1 200 "), "{resp2}");
    let conn = rusqlite::Connection::open(&db).unwrap();
    let stored_url: String = conn.query_row("SELECT url FROM kumi_http LIMIT 1", [], |r| r.get(0)).unwrap();
    assert!(stored_url.ends_with("/e/{secret}") && !stored_url.contains(secret_val), "kumi_http stored: {stored_url}");
    drop(conn);

    // 3. Invalid combo `url_secret = true` with `header` or `"*"` refused with E041.
    write_file(
        &root,
        "scripts/bad_url_sec/check/spec.toml",
        r#"kind = "action"
route = "POST /bad-url-sec"
actor = "public"
[output]
ok = "bool"
[effects]
http = [{ host = "inn.gs", secret = "K", header = "x-k", url_secret = true }]
[[example]]
name = "ok"
ok = { ok = true }
"#,
    );
    write_file(&root, "scripts/bad_url_sec/check/body.rs", "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> { Ok(Output { ok: true }) }\n");
    let (ok, out) = kumi(&root, &["check"]);
    assert!(!ok && out.contains("E041") && out.contains("url_secret = true"), "{out}");

    drop(srv);
    let _ = http_raw(up_port, "GET /?quit=1 HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n");
    let _ = up_handle.join();
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn json_page_http_still_rejects_cache_live_and_later() {
    let root = tmp("rest_api_e040_guards");
    let _ = std::fs::remove_dir_all(&root);
    write_file(&root, "kumi.toml", "name = \"guards\"\n");
    write_file(&root, "schema.sql", "CREATE TABLE t (id INTEGER PRIMARY KEY);\n");
    write_file(
        &root,
        "scripts/api/proxy/spec.toml",
        r#"kind = "page"
route = "GET /proxy"
actor = "public"
format = "json"
cache = true

[output]
ok = "bool"

[effects]
http = [{ host = "127.0.0.1", answer = [200, "ok"] }]

[[example]]
name = "ok"
ok = { ok = true }
"#,
    );
    write_file(
        &root,
        "scripts/api/proxy/body.rs",
        r#"pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> {
    cx.http.post_json_later("http://127.0.0.1/hook", "{}", "k1");
    Ok(Output { ok: true })
}
"#,
    );
    let (ok, out) = kumi(&root, &["check"]);
    assert!(!ok && out.contains("E040") && out.contains("live") && out.contains("*_later"), "{out}");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn json_get_page_allows_insert_metering_and_jobs_while_refusing_update_delete_and_html_writes() {
    let root = tmp("rest_api_json_get_metering");
    let _ = std::fs::remove_dir_all(&root);
    write_file(&root, "kumi.toml", "name = \"metered\"\n");
    write_file(
        &root,
        "schema.sql",
        r#"CREATE TABLE companies (cvr TEXT NOT NULL PRIMARY KEY, name TEXT NOT NULL);
CREATE TABLE usage_records (id INTEGER PRIMARY KEY, cvr TEXT NOT NULL, actor_id INTEGER NOT NULL);
CREATE TABLE usage_counters (actor_id INTEGER PRIMARY KEY, hits INTEGER NOT NULL);
"#,
    );
    write_file(
        &root,
        "scripts/usage/ping/spec.toml",
        r#"kind = "job"

[input]
cvr = { type = "text", max = 16 }

[effects]
write = ["usage_records"]

[query.insert]
sql = "INSERT INTO usage_records (cvr, actor_id) VALUES (:cvr, 0)"
args = { cvr = "text" }
returns = "exec"

[[example]]
name = "records async usage"
input = { cvr = "12345678" }
ok = {}
db = [{ sql = "SELECT COUNT(*) FROM usage_records", is = 1 }]
"#,
    );
    write_file(
        &root,
        "scripts/usage/ping/body.rs",
        r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    cx.db.insert(&input.cvr)?;
    Ok(Output {})
}
"#,
    );
    write_file(
        &root,
        "scripts/companies/get/spec.toml",
        r#"kind = "page"
route = "GET /api/v1/companies/:cvr"
actor = "user"
format = "json"

[input]
cvr = { type = "text", min = 1, max = 16 }

[output]
name = "text"

[errors]
not_found = 404

[effects]
read = ["companies"]
write = ["usage_records", "usage_counters"]
jobs = ["usage/ping"]

[query.find]
sql = "SELECT name FROM companies WHERE cvr = :cvr"
args = { cvr = "text" }
returns = "one?"

[query.meter]
sql = "INSERT INTO usage_records (cvr, actor_id) VALUES (:cvr, :actor_id)"
args = { cvr = "text", actor_id = "int" }
returns = "exec"

[query.bump]
sql = "INSERT INTO usage_counters (actor_id, hits) VALUES (:actor_id, 1) ON CONFLICT(actor_id) DO UPDATE SET hits = usage_counters.hits + 1"
args = { actor_id = "int" }
returns = "exec"

[[example]]
name = "reads company, inserts usage row, bumps counter, and queues job"
seed = "INSERT INTO companies (cvr, name) VALUES ('12345678', 'Acme ApS');"
actor = { id = 7, role = "api" }
input = { cvr = "12345678" }
ok = { name = "Acme ApS" }
jobs = 1
db = [
  { sql = "SELECT COUNT(*) FROM usage_records WHERE cvr = '12345678' AND actor_id = 7", is = 1 },
  { sql = "SELECT hits FROM usage_counters WHERE actor_id = 7", is = 1 },
]

[[example]]
name = "missing company returns 404 without metering"
actor = { id = 7, role = "api" }
input = { cvr = "99999999" }
err = "not_found"
jobs = 0
db = [
  { sql = "SELECT COUNT(*) FROM usage_records", is = 0 },
  { sql = "SELECT COUNT(*) FROM usage_counters", is = 0 },
]
"#,
    );
    write_file(
        &root,
        "scripts/companies/get/body.rs",
        r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let row = cx.db.find(&input.cvr)?.ok_or(Error::NotFound)?;
    cx.db.meter(&input.cvr, cx.actor.id)?;
    cx.db.bump(cx.actor.id)?;
    cx.jobs.usage_ping(0, &input.cvr);
    Ok(Output { name: row.name })
}
"#,
    );
    let (ok, out) = kumi(&root, &["test", "--fresh"]);
    assert!(ok && !out.contains("E901"), "metered JSON GET failed:\n{out}");
    let (ok, out) = kumi(&root, &["engines", "--json"]);
    assert!(ok && out.contains("\"different\":[]") && out.contains("\"not_run\":[]"), "{out}");

    // 1. Bare DELETE on a GET JSON page MUST be rejected with E015.
    write_file(
        &root,
        "scripts/bad_del/del/spec.toml",
        r#"kind = "page"
route = "GET /api/v1/bad/del"
actor = "public"
format = "json"

[output]
ok = "bool"

[effects]
write = ["usage_records"]

[query.wipe]
sql = "DELETE FROM usage_records"
returns = "exec"
allow_scan = true

[[example]]
name = "never"
ok = { ok = true }
"#,
    );
    write_file(
        &root,
        "scripts/bad_del/del/body.rs",
        "pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> { cx.db.wipe()?; Ok(Output { ok: true }) }\n",
    );
    // 2. Bare UPDATE on a GET JSON page MUST be rejected with E015.
    write_file(
        &root,
        "scripts/bad_upd/upd/spec.toml",
        r#"kind = "page"
route = "GET /api/v1/bad/upd"
actor = "public"
format = "json"

[output]
ok = "bool"

[effects]
write = ["usage_counters"]

[query.mut_row]
sql = "UPDATE usage_counters SET hits = 0 WHERE actor_id = 1"
returns = "exec"

[[example]]
name = "never"
ok = { ok = true }
"#,
    );
    write_file(
        &root,
        "scripts/bad_upd/upd/body.rs",
        "pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> { cx.db.mut_row()?; Ok(Output { ok: true }) }\n",
    );
    // 3. HTML page with write MUST still be rejected with E015.
    write_file(
        &root,
        "scripts/bad_html/html/spec.toml",
        r#"kind = "page"
route = "GET /bad/html"
actor = "public"

[output]
ok = "bool"

[effects]
write = ["usage_records"]

[query.meter]
sql = "INSERT INTO usage_records (cvr, actor_id) VALUES ('1', 1)"
returns = "exec"

[[example]]
name = "never"
ok = { ok = true }
"#,
    );
    write_file(
        &root,
        "scripts/bad_html/html/body.rs",
        "pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> { cx.db.meter()?; Ok(Output { ok: true }) }\n",
    );
    write_file(&root, "scripts/bad_html/html/view.html", "<p>{{ ok }}</p>\n");

    let (ok, out) = kumi(&root, &["check"]);
    assert!(
        !ok && out.contains("[query.wipe] on a GET JSON or file page must be an `INSERT`")
            && out.contains("[query.mut_row] on a GET JSON or file page must be an `INSERT`")
            && out.contains("scripts/bad_html/html/spec.toml")
            && out.contains("E015"),
        "{out}"
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn http_host_env_validates_at_start_and_routes_live() {
    let (up_port, up_handle) = spawn_fake_upstream();
    let root = tmp("rest_api_host_env");
    let _ = std::fs::remove_dir_all(&root);
    write_file(&root, "kumi.toml", "name = \"envhost\"\n");
    write_file(&root, "schema.sql", "CREATE TABLE items (id INTEGER PRIMARY KEY);\n");
    write_file(
        &root,
        "scripts/search/query/spec.toml",
        r#"kind = "page"
route = "GET /api/search"
actor = "public"
format = "json"
timeout = "90s"

[input]
q = { type = "text", min = 1, max = 40 }

[output]
top = "text"

[errors]
upstream = 502

[effects]
env = ["SEARCH_HOST"]
http = [{ host_env = "SEARCH_HOST", allow_private = true, answer = { status = 200, body = '{"hits":[{"name":"Mocked Co"}]}' } }]

[[example]]
name = "queries env-configured host"
env = { SEARCH_HOST = "search.staging.internal:8108" }
input = { q = "demo" }
ok = { top = "Mocked Co" }
http_sent = 1
http_contains = ["GET http://search.staging.internal:8108/search?q=demo"]

[[example]]
name = "accepts full URL in host_env and retries transient 429"
env = { SEARCH_HOST = "https://search.staging.internal:8108/openai/v1" }
input = { q = "demo" }
http = [{ status = 429, body = "slow" }, { status = 200, body = '{"hits":[{"name":"Retried Co"}]}' }]
ok = { top = "Retried Co" }

[[example]]
name = "handles upstream failure"
env = { SEARCH_HOST = "search.staging.internal:8108" }
input = { q = "boom" }
http = [{ status = 500, body = "err" }]
err = "upstream"
"#,
    );
    write_file(
        &root,
        "scripts/search/query/body.rs",
        r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let raw = cx.env.get("SEARCH_HOST").unwrap_or("127.0.0.1:8108");
    let clean: String = input.q.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    let url = if raw.starts_with("http://") || raw.starts_with("https://") {
        format!("{}/search?q={clean}", raw.trim_end_matches('/'))
    } else {
        format!("http://{raw}/search?q={clean}")
    };
    let ans = cx.http.retries(2).get(&url);
    if ans.status != 200 {
        return Err(Error::Upstream);
    }
    let items = ans.items("hits");
    let top = items.first().and_then(|j| j.text("name")).unwrap_or("").to_string();
    Ok(Output { top })
}
"#,
    );
    let (ok, out) = kumi(&root, &["test", "--fresh"]);
    assert!(ok, "host_env test failed:\n{out}");

    let bin = build_plain(&root);
    let gen_main = std::fs::read_to_string(root.join(".kumi/gen/main.rs")).unwrap();
    assert!(gen_main.contains("declare_route_timeouts") && gen_main.contains("(\"search/query\", 90)"), "{gen_main}");
    let db = root.join("live.db");

    // 1. Missing SEARCH_HOST refuses to start.
    let bad_start = Command::new(&bin)
        .env("KUMI_ADDR", "127.0.0.1:0")
        .env("KUMI_DB", &db)
        .env("KUMI_DEV", "1")
        .env("KUMI_SECRET", "test-secret-host-env-0123456789")
        .env_remove("SEARCH_HOST")
        .output()
        .expect("run bin without SEARCH_HOST");
    let bad_err = format!("{}{}", String::from_utf8_lossy(&bad_start.stdout), String::from_utf8_lossy(&bad_start.stderr));
    assert!(!bad_start.status.success() && bad_err.contains("SEARCH_HOST"), "{bad_err}");

    // 2. Invalid SEARCH_HOST (non-http scheme or credentials) refuses to start.
    let bad_val = Command::new(&bin)
        .env("KUMI_ADDR", "127.0.0.1:0")
        .env("KUMI_DB", &db)
        .env("KUMI_DEV", "1")
        .env("KUMI_SECRET", "test-secret-host-env-0123456789")
        .env("SEARCH_HOST", "ftp://evil.example/path")
        .output()
        .expect("run bin with bad SEARCH_HOST");
    let bad_val_err = format!("{}{}", String::from_utf8_lossy(&bad_val.stdout), String::from_utf8_lossy(&bad_val.stderr));
    assert!(!bad_val.status.success() && bad_val_err.contains("not a valid host name"), "{bad_val_err}");

    // 3. Valid full URL SEARCH_HOST=http://127.0.0.1:<up_port>/openai/v1 starts and reaches the fake upstream live!
    let target = format!("http://127.0.0.1:{up_port}/openai/v1");
    let srv = LocalServer::start(&bin, &db, &[("SEARCH_HOST", target.as_str())]);
    let resp = http_raw(srv.port, "GET /api/search?q=widgets HTTP/1.1\r\nHost: 127.0.0.1\r\nAccept: application/json\r\nConnection: close\r\n\r\n");
    assert!(resp.starts_with("HTTP/1.1 200 ") && resp.contains("Nordic Widgets"), "{resp}");

    // 4. `host = { env = "X" }` gives a helpful E041 hint pointing to `host_env = "X"`.
    write_file(
        &root,
        "scripts/bad_tbl/q/spec.toml",
        r#"kind = "page"
route = "GET /api/bad"
actor = "public"
format = "json"
[output]
ok = "bool"
[effects]
http = [{ host = { env = "TYPESENSE_HOST" } }]
[[example]]
name = "ok"
ok = { ok = true }
"#,
    );
    write_file(&root, "scripts/bad_tbl/q/body.rs", "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> { Ok(Output { ok: true }) }\n");
    let (ok, out) = kumi(&root, &["check"]);
    assert!(!ok && out.contains("E041") && out.contains("host_env = \"TYPESENSE_HOST\""), "{out}");

    drop(srv);
    let _ = http_raw(up_port, "GET /?quit=1 HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n");
    let _ = up_handle.join();
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn app_wide_headers_cover_builtin_errors_and_cache_control_skips_errors() {
    let root = tmp("rest_api_app_headers");
    let _ = std::fs::remove_dir_all(&root);
    write_file(
        &root,
        "kumi.toml",
        r#"name = "hdrapp"

[headers]
"X-Robots-Tag" = "noindex, nofollow"
"X-App-Global" = "v1"

[api_keys]
query = "SELECT user_id, role FROM api_keys WHERE key_hash = :key_hash AND revoked = 0"
header = "x-api-key"
"#,
    );
    write_file(
        &root,
        "schema.sql",
        r#"CREATE TABLE api_keys (
    id INTEGER PRIMARY KEY,
    user_id INTEGER NOT NULL,
    role TEXT NOT NULL,
    key_hash TEXT NOT NULL UNIQUE,
    revoked INTEGER NOT NULL DEFAULT 0
);
"#,
    );
    write_file(
        &root,
        "scripts/api/data/spec.toml",
        r#"kind = "page"
route = "GET /api/data"
actor = "user"
format = "json"
limit = "1/minute per key"

[output]
ok = "bool"

[headers]
"Cache-Control" = "private, max-age=3600"
"X-App-Global" = "override"

[[example]]
name = "ok with app-wide and route headers"
ok = { ok = true }
headers_contain = ["x-robots-tag: noindex, nofollow", "x-app-global: override", "cache-control: private, max-age=3600"]
"#,
    );
    write_file(&root, "scripts/api/data/body.rs", "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> { Ok(Output { ok: true }) }\n");

    let (ok, out) = kumi(&root, &["test", "--fresh"]);
    assert!(ok, "app headers test failed:\n{out}");

    let bin = build_plain(&root);
    let db = root.join("live.db");
    let srv = LocalServer::start(&bin, &db, &[]);

    // 1. Built-in 401 gets app-wide X-Robots-Tag, and does NOT get route Cache-Control!
    let r401 = http_raw(srv.port, "GET /api/data HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n");
    let r401_low = r401.to_ascii_lowercase();
    assert!(
        r401.starts_with("HTTP/1.1 401 ") && r401_low.contains("x-robots-tag: noindex, nofollow") && !r401_low.contains("cache-control: private, max-age=3600"),
        "{r401}"
    );

    // 2. Built-in 404 also gets app-wide X-Robots-Tag!
    let r404 = http_raw(srv.port, "GET /no-such-route HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n");
    assert!(r404.starts_with("HTTP/1.1 404 ") && r404.to_ascii_lowercase().contains("x-robots-tag: noindex, nofollow"), "{r404}");

    // Seed API key.
    let key = "sk_hdr_0123456789abcdef";
    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.execute("INSERT INTO api_keys (user_id, role, key_hash, revoked) VALUES (1, 'api', ?1, 0)", rusqlite::params![kumi_rt::sha::sha256_hex(key)]).unwrap();
    drop(conn);

    // 3. 200 OK gets app-wide X-Robots-Tag, per-route override X-App-Global: override, AND Cache-Control.
    let r200 = http_raw(srv.port, &format!("GET /api/data HTTP/1.1\r\nHost: 127.0.0.1\r\nx-api-key: {key}\r\nConnection: close\r\n\r\n"));
    let r200_low = r200.to_ascii_lowercase();
    assert!(
        r200.starts_with("HTTP/1.1 200 ")
            && r200_low.contains("x-robots-tag: noindex, nofollow")
            && r200_low.contains("x-app-global: override")
            && !r200_low.contains("x-app-global: v1")
            && r200_low.contains("cache-control: private, max-age=3600"),
        "{r200}"
    );

    // 4. Built-in 429 gets app-wide X-Robots-Tag + Retry-After, and NO Cache-Control!
    let r429 = http_raw(srv.port, &format!("GET /api/data HTTP/1.1\r\nHost: 127.0.0.1\r\nx-api-key: {key}\r\nConnection: close\r\n\r\n"));
    let r429_low = r429.to_ascii_lowercase();
    assert!(
        r429.starts_with("HTTP/1.1 429 ")
            && r429_low.contains("x-robots-tag: noindex, nofollow")
            && r429_low.contains("retry-after:")
            && !r429_low.contains("cache-control: private, max-age=3600"),
        "{r429}"
    );

    drop(srv);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn action_declared_success_status_201_202_204_and_validation() {
    let root = tmp("rest_api_action_status");
    let _ = std::fs::remove_dir_all(&root);
    write_file(&root, "kumi.toml", "name = \"statusapp\"\n");
    write_file(&root, "schema.sql", "CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT NOT NULL);\n");
    write_file(
        &root,
        "scripts/items/create/spec.toml",
        r#"kind = "action"
route = "POST /v1/items"
actor = "public"
status = 201

[input]
name = { type = "text", min = 1, max = 40 }

[output]
id = "int"

[effects]
write = ["items"]

[query.insert]
sql = "INSERT INTO items (name) VALUES (:name)"
args = { name = "text" }
returns = "id"

[[example]]
name = "creates item"
input = { name = "Alpha" }
ok = { id = 1 }
"#,
    );
    write_file(
        &root,
        "scripts/items/create/body.rs",
        "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> { Ok(Output { id: cx.db.insert(&input.name)? }) }\n",
    );
    write_file(
        &root,
        "scripts/items/enqueue/spec.toml",
        r#"kind = "action"
route = "POST /v1/items/enqueue"
actor = "public"
status = 202

[output]
accepted = "bool"

[[example]]
name = "accepts async request"
ok = { accepted = true }
"#,
    );
    write_file(&root, "scripts/items/enqueue/body.rs", "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> { Ok(Output { accepted: true }) }\n");
    write_file(
        &root,
        "scripts/items/drop_all/spec.toml",
        r#"kind = "action"
route = "DELETE /v1/items"
actor = "public"
status = 204

[[example]]
name = "returns 204 no content"
ok = {}
"#,
    );
    write_file(&root, "scripts/items/drop_all/body.rs", "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> { Ok(Output {}) }\n");

    let (ok, out) = kumi(&root, &["test", "--fresh"]);
    assert!(ok, "action status test failed:\n{out}");

    let bin = build_plain(&root);
    let db = root.join("live.db");
    let srv = LocalServer::start(&bin, &db, &[]);

    let body = r#"{"name":"Widget"}"#;
    let r201 = http_raw(
        srv.port,
        &format!(
            "POST /v1/items HTTP/1.1\r\nHost: 127.0.0.1\r\nAccept: application/json\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        ),
    );
    assert!(r201.starts_with("HTTP/1.1 201 Created") && r201.contains(r#"{"id":1}"#), "{r201}");

    let r202 =
        http_raw(srv.port, "POST /v1/items/enqueue HTTP/1.1\r\nHost: 127.0.0.1\r\nAccept: application/json\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
    assert!(r202.starts_with("HTTP/1.1 202 Accepted") && r202.contains(r#"{"accepted":true}"#), "{r202}");

    let r204 = http_raw(srv.port, "DELETE /v1/items HTTP/1.1\r\nHost: 127.0.0.1\r\nAccept: application/json\r\nConnection: close\r\n\r\n");
    assert!(r204.starts_with("HTTP/1.1 204 No Content") && !r204.to_ascii_lowercase().contains("content-length:"), "{r204}");

    // 204 with output fields, or status on a page, or status = 418 must fail check with E004.
    write_file(
        &root,
        "scripts/bad_st/a/spec.toml",
        "kind = \"action\"\nroute = \"POST /v1/bad204\"\nactor = \"public\"\nstatus = 204\n[output]\nok = \"bool\"\n[[example]]\nname = \"x\"\nok = { ok = true }\n",
    );
    write_file(&root, "scripts/bad_st/a/body.rs", "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> { Ok(Output { ok: true }) }\n");
    write_file(
        &root,
        "scripts/bad_pg/p/spec.toml",
        "kind = \"page\"\nroute = \"GET /v1/badpg\"\nactor = \"public\"\nformat = \"json\"\nstatus = 201\n[output]\nok = \"bool\"\n[[example]]\nname = \"x\"\nok = { ok = true }\n",
    );
    write_file(&root, "scripts/bad_pg/p/body.rs", "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> { Ok(Output { ok: true }) }\n");
    let (ok, out) = kumi(&root, &["check"]);
    assert!(!ok && out.contains("`status = 204` (No Content) cannot declare [output] fields") && out.contains("`status` is only for actions"), "{out}");

    drop(srv);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn nullable_inputs_patch_tristate() {
    let root = tmp("nullable_inputs");
    write_file(&root, "kumi.toml", "name = \"patchapi\"\n");
    write_file(&root, "schema.sql", "CREATE TABLE feeds (id INTEGER PRIMARY KEY, hard_filters TEXT, description TEXT, max_share REAL, cap INTEGER);\n");
    write_file(
        &root,
        "scripts/feeds/patch/spec.toml",
        r#"kind = "action"
route = "PATCH /v1/feeds/:id"
actor = "public"

[input]
id = { type = "int", min = 1 }
hard_filters = { type = "json?", param = "hardFilters", nullable = true }
description = { type = "text?", max = 200, trim = true, nullable = true }
max_share = { type = "float?", min = 0.0, max = 1.0, param = "maxShare", nullable = true }
cap = { type = "int?", min = 1, nullable = true }

[output]
id = "int"
hard_filters = { type = "json?", param = "hardFilters" }
description = "text?"
max_share = { type = "float?", param = "maxShare" }
cap = "int?"

[errors]
not_found = 404

[effects]
read = ["feeds"]
write = ["feeds"]

[query.find]
sql = "SELECT id, hard_filters, description, max_share, cap FROM feeds WHERE id = :id"
args = { id = "int" }
returns = "one?"

[query.save]
sql = "UPDATE feeds SET hard_filters = :hard_filters, description = :description, max_share = :max_share, cap = :cap WHERE id = :id"
args = { id = "int", hard_filters = "json?", description = "text?", max_share = "float?", cap = "int?" }
returns = "exec"

[examples]
seed = "INSERT INTO feeds (id, hard_filters, description, max_share, cap) VALUES (1, '{\"min\":5}', 'initial', 0.25, 10);"

[[example]]
name = "omitted fields leave existing values unchanged"
input = { id = 1 }
ok = { id = 1, hard_filters = '{"min":5}', description = "initial", max_share = 0.25, cap = 10 }

[[example]]
name = "explicit nulls clear columns to SQL NULL and echo null"
input = { id = 1 }
nulls = ["hard_filters", "description", "max_share", "cap"]
ok = { id = 1 }
absent = ["hard_filters", "description", "max_share", "cap"]
json_contains = ['"hardFilters":null', '"description":null', '"maxShare":null', '"cap":null']
db = [{ sql = "SELECT COUNT(*) FROM feeds WHERE id = 1 AND hard_filters IS NULL AND description IS NULL AND max_share IS NULL AND cap IS NULL", is = 1 }]

[[example]]
name = "explicit values update and trim while leaving omitted fields intact"
input = { id = 1, hard_filters = { min = 20 }, description = "  trimmed  ", max_share = 0.5 }
ok = { id = 1, hard_filters = '{"min":20}', description = "trimmed", max_share = 0.5, cap = 10 }

[[example]]
name = "validation still rejects out-of-range nullable value"
input = { id = 1, max_share = 1.5 }
err = "invalid"

[[example]]
name = "missing feed returns not_found"
input = { id = 999 }
err = "not_found"
"#,
    );
    write_file(
        &root,
        "scripts/feeds/patch/body.rs",
        r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let row = cx.db.find(input.id)?.ok_or(Error::NotFound)?;
    let hard_filters = input.hard_filters.unwrap_or(row.hard_filters);
    let description = input.description.unwrap_or(row.description);
    let max_share = input.max_share.unwrap_or(row.max_share);
    let cap = input.cap.unwrap_or(row.cap);
    cx.db.save(input.id, hard_filters.as_deref(), description.as_deref(), max_share, cap)?;
    Ok(Output { id: input.id, hard_filters, description, max_share, cap })
}
"#,
    );

    write_file(
        &root,
        "scripts/feeds/patch_interp/spec.toml",
        r#"kind = "action"
route = "PATCH /v1/feeds-plain/:id"
actor = "public"

[input]
id = { type = "int", min = 1 }
hard_filters = { type = "json?", nullable = true }
description = { type = "text?", max = 200, trim = true, nullable = true }
cap = { type = "int?", min = 1, nullable = true }

[output]
id = "int"
hard_filters = "json?"
description = "text?"
cap = "int?"

[errors]
not_found = 404

[effects]
read = ["feeds"]
write = ["feeds"]

[query.find]
sql = "SELECT id, hard_filters, description, cap FROM feeds WHERE id = :id"
args = { id = "int" }
returns = "one?"

[query.save]
sql = "UPDATE feeds SET hard_filters = :hard_filters, description = :description, cap = :cap WHERE id = :id"
args = { id = "int", hard_filters = "json?", description = "text?", cap = "int?" }
returns = "exec"

[examples]
seed = "INSERT INTO feeds (id, hard_filters, description, cap) VALUES (1, '{\"min\":5}', 'initial', 10);"

[[example]]
name = "omitted keeps row"
input = { id = 1 }
ok = { id = 1, hard_filters = '{"min":5}', description = "initial", cap = 10 }

[[example]]
name = "nulls clear row"
input = { id = 1 }
nulls = ["hard_filters", "description", "cap"]
ok = { id = 1 }
absent = ["hard_filters", "description", "cap"]

[[example]]
name = "values update and trim"
input = { id = 1, hard_filters = { min = 9 }, description = "  hi  ", cap = 4 }
ok = { id = 1, hard_filters = '{"min":9}', description = "hi", cap = 4 }

[[example]]
name = "missing feed returns not_found"
input = { id = 999 }
err = "not_found"
"#,
    );
    write_file(
        &root,
        "scripts/feeds/patch_interp/body.rs",
        r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let row = cx.db.find(input.id)?.ok_or(Error::NotFound)?;
    let hard_filters = input.hard_filters.unwrap_or(row.hard_filters);
    let description = input.description.unwrap_or(row.description);
    let cap = input.cap.unwrap_or(row.cap);
    cx.db.save(input.id, hard_filters.as_deref(), description.as_deref(), cap)?;
    Ok(Output { id: input.id, hard_filters, description, cap })
}
"#,
    );

    // Fast interpreter runs `feeds/patch_interp` (including `nullable = true` + `nulls`), and compiled tests pass both.
    let (ok, out) = kumi(&root, &["test", "--quick", "--json"]);
    assert!(ok && out.contains("\"scripts_run\":1"), "quick interpreter failed:\n{out}");
    let (ok, out) = kumi(&root, &["test", "--fresh"]);
    assert!(ok, "compiled nullable test failed:\n{out}");

    // Live HTTP PATCH parity: omitted vs explicit null vs value.
    let bin = build_plain(&root);
    let db = root.join("live.db");
    let srv = LocalServer::start(&bin, &db, &[]);
    let r404 = http_raw(
        srv.port,
        "PATCH /v1/feeds/999 HTTP/1.1\r\nHost: 127.0.0.1\r\nAccept: application/json\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}",
    );
    assert!(r404.starts_with("HTTP/1.1 404 "), "{r404}");
    let seed_conn = rusqlite::Connection::open(&db).expect("open db");
    seed_conn.execute("INSERT INTO feeds (id, hard_filters, description, max_share, cap) VALUES (1, '{\"min\":5}', 'initial', 0.25, 10)", []).expect("seed");
    drop(seed_conn);

    let patch = |body: &str| {
        http_raw(
            srv.port,
            &format!(
                "PATCH /v1/feeds/1 HTTP/1.1\r\nHost: 127.0.0.1\r\nAccept: application/json\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            ),
        )
    };
    let r_noop = patch("{}");
    assert!(
        r_noop.starts_with("HTTP/1.1 200 OK")
            && r_noop.contains(r#""hardFilters":{"min":5}"#)
            && r_noop.contains(r#""description":"initial""#)
            && r_noop.contains(r#""maxShare":0.25"#)
            && r_noop.contains(r#""cap":10"#),
        "{r_noop}"
    );
    let r_clear = patch(r#"{"hardFilters":null,"description":null,"maxShare":null,"cap":null}"#);
    assert!(
        r_clear.starts_with("HTTP/1.1 200 OK")
            && r_clear.contains(r#""hardFilters":null"#)
            && r_clear.contains(r#""description":null"#)
            && r_clear.contains(r#""maxShare":null"#)
            && r_clear.contains(r#""cap":null"#),
        "{r_clear}"
    );
    let r_set = patch(r#"{"hardFilters":{"min":42},"description":"  ok  ","maxShare":0.75}"#);
    assert!(
        r_set.starts_with("HTTP/1.1 200 OK")
            && r_set.contains(r#""hardFilters":{"min":42}"#)
            && r_set.contains(r#""description":"ok""#)
            && r_set.contains(r#""maxShare":0.75"#)
            && r_set.contains(r#""cap":null"#),
        "{r_set}"
    );

    // Checker refusals: nullable on required field, list, file, [types.*], job; bad `nulls` in examples.
    write_file(
        &root,
        "scripts/bad_null/a/spec.toml",
        r#"kind = "action"
route = "POST /v1/badnull"
actor = "public"
[types.Meta]
label = { type = "text?", max = 20, nullable = true }
[input]
req = { type = "text", max = 20, nullable = true }
tags = { type = "list:text", max_items = 5, max = 20, nullable = true }
doc = { type = "file?", max_bytes = 1024, nullable = true }
note = { type = "text?", max = 20, nullable = true }
[[example]]
name = "bad nulls"
input = { req = "a", note = "b" }
nulls = ["note", "ghost"]
ok = {}
"#,
    );
    write_file(&root, "scripts/bad_null/a/body.rs", "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> { Ok(Output {}) }\n");
    write_file(
        &root,
        "scripts/bad_job/j/spec.toml",
        "kind = \"job\"\n[input]\nnote = { type = \"text?\", max = 20, nullable = true }\n[[example]]\nname = \"x\"\nok = {}\n",
    );
    write_file(&root, "scripts/bad_job/j/body.rs", "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> { Ok(Output {}) }\n");
    let (ok, out) = kumi(&root, &["check"]);
    assert!(
        !ok && out.contains("only applies to top-level `[input]` fields")
            && out.contains("only applies to optional (`?`) non-list input fields")
            && out.contains("does not apply to a file input")
            && out.contains("for HTTP route `[input]` fields, not jobs")
            && out.contains("appears in both `input` and `nulls`")
            && out.contains("`nulls` names `ghost`, which is not an input field"),
        "{out}"
    );

    drop(srv);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn shared_signed_in_response_cache_and_static_leak_guards() {
    let root = tmp("shared_cache");
    write_file(
        &root,
        "kumi.toml",
        r#"name = "sharedcache"

[api_keys]
query = "SELECT user_id, role FROM api_keys WHERE key_hash = :key_hash AND revoked = 0"
"#,
    );
    write_file(
        &root,
        "schema.sql",
        "CREATE TABLE api_keys (id INTEGER PRIMARY KEY, user_id INTEGER NOT NULL, role TEXT NOT NULL, key_hash TEXT NOT NULL, revoked INTEGER NOT NULL DEFAULT 0);\n\
         CREATE UNIQUE INDEX api_keys_hash ON api_keys (key_hash);\n\
         CREATE TABLE industries (id INTEGER PRIMARY KEY, code TEXT NOT NULL, label TEXT NOT NULL);\n",
    );
    write_file(
        &root,
        "scripts/catalog/industries/spec.toml",
        r#"kind = "page"
route = "GET /v1/industries"
actor = "user"
format = "json"
cache = { until = "hour", shared = true }

[output]
items = "rows:all"

[effects]
read = ["industries"]

[query.all]
sql = "SELECT id, code, label FROM industries ORDER BY id"
returns = "many"
allow_scan = true

[[example]]
name = "signed-in users share cached industry list"
seed = "INSERT INTO industries (id, code, label) VALUES (1, '6201', 'Software');"
actor = { id = 7, role = "member" }
ok = { items = 1 }
cache_hit = true
"#,
    );
    write_file(
        &root,
        "scripts/catalog/industries/body.rs",
        "pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> { Ok(Output { items: cx.db.all()? }) }\n",
    );
    write_file(
        &root,
        "scripts/catalog/admin_stats/spec.toml",
        r#"kind = "page"
route = "GET /v1/admin-stats"
actor = "role:admin"
format = "json"
cache = { shared = true }

[output]
total = "int"

[effects]
read = ["industries"]

[query.count]
sql = "SELECT COUNT(*) FROM industries"
returns = "scalar:int"
allow_scan = true

[[example]]
name = "admins share cached count"
seed = "INSERT INTO industries (id, code, label) VALUES (1, '6201', 'Software');"
actor = { id = 1, role = "admin" }
ok = { total = 1 }
cache_hit = true
"#,
    );
    write_file(
        &root,
        "scripts/catalog/admin_stats/body.rs",
        "pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> { Ok(Output { total: cx.db.count()? }) }\n",
    );
    write_file(
        &root,
        "scripts/catalog/add/spec.toml",
        r#"kind = "action"
route = "POST /v1/industries"
actor = "user"

[input]
code = { type = "text", min = 1, max = 20 }
label = { type = "text", min = 1, max = 100 }

[output]
id = "int"

[effects]
write = ["industries"]

[query.insert]
sql = "INSERT INTO industries (code, label) VALUES (:code, :label)"
args = { code = "text", label = "text" }
returns = "id"

[[example]]
name = "adds industry"
actor = { id = 7, role = "member" }
input = { code = "6202", label = "Consulting" }
ok = { id = 1 }
"#,
    );
    write_file(
        &root,
        "scripts/catalog/add/body.rs",
        "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> { Ok(Output { id: cx.db.insert(&input.code, &input.label)? }) }\n",
    );

    // Fast interpreter + compiled tests + property tests must all pass.
    let (ok, out) = kumi(&root, &["test", "--quick", "--json"]);
    assert!(ok && out.contains("\"scripts_run\":3"), "quick interpreter failed:\n{out}");
    let (ok, out) = kumi(&root, &["test", "--fresh"]);
    assert!(ok, "compiled shared cache test failed:\n{out}");

    // Live server verification: auth gates before cache, two users share cache, private headers, write invalidates.
    let bin = build_plain(&root);
    let db = root.join("live.db");
    let srv = LocalServer::start(&bin, &db, &[]);

    let r_anon = http_raw(srv.port, "GET /v1/industries HTTP/1.1\r\nHost: 127.0.0.1\r\nAccept: application/json\r\nConnection: close\r\n\r\n");
    assert!(r_anon.starts_with("HTTP/1.1 401 "), "anonymous must get 401: {r_anon}");

    let key_u1 = "sk_user1_0123456789abcdef";
    let key_u2 = "sk_user2_0123456789abcdef";
    let key_adm = "sk_admin_0123456789abcdef";
    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.execute(
        "INSERT INTO api_keys (user_id, role, key_hash, revoked) VALUES (1, 'member', ?1, 0), (2, 'member', ?2, 0), (3, 'admin', ?3, 0)",
        rusqlite::params![kumi_rt::sha::sha256_hex(key_u1), kumi_rt::sha::sha256_hex(key_u2), kumi_rt::sha::sha256_hex(key_adm)],
    )
    .unwrap();
    conn.execute("INSERT INTO industries (id, code, label) VALUES (1, '6201', 'Software')", []).unwrap();
    drop(conn);

    let get_with = |path: &str, key: &str, extra: &str| {
        http_raw(
            srv.port,
            &format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nAccept: application/json\r\nAuthorization: Bearer {key}\r\n{extra}Connection: close\r\n\r\n"),
        )
    };
    let etag_of = |resp: &str| {
        resp.lines().find_map(|l| l.split_once(':').filter(|(k, _)| k.eq_ignore_ascii_case("etag")).map(|(_, v)| v.trim().to_string())).expect("missing etag")
    };

    // User 1 warms shared cache -> private Cache-Control + Vary cookie/authorization.
    let r1 = get_with("/v1/industries", key_u1, "");
    let r1_low = r1.to_ascii_lowercase();
    assert!(
        r1.starts_with("HTTP/1.1 200 OK")
            && r1.contains("Software")
            && r1_low.contains("cache-control: private, no-cache")
            && r1_low.contains("vary:")
            && r1_low.contains("cookie")
            && r1_low.contains("authorization"),
        "{r1}"
    );
    let etag1 = etag_of(&r1);

    // User 2 (different actor id) hits the same shared entry and gets 304 on If-None-Match!
    let r2 = get_with("/v1/industries", key_u2, "");
    assert!(r2.starts_with("HTTP/1.1 200 OK") && etag_of(&r2) == etag1, "{r2}");
    let r304 = get_with("/v1/industries", key_u2, &format!("If-None-Match: {etag1}\r\n"));
    assert!(r304.starts_with("HTTP/1.1 304 "), "{r304}");

    // Anonymous caller still gets 401 even when cache is warm!
    let r_anon2 = http_raw(srv.port, "GET /v1/industries HTTP/1.1\r\nHost: 127.0.0.1\r\nAccept: application/json\r\nConnection: close\r\n\r\n");
    assert!(r_anon2.starts_with("HTTP/1.1 401 "), "warm shared cache must never serve anonymous: {r_anon2}");

    // Admin warms role-restricted shared cache; non-admin member still gets 403!
    let r_adm = get_with("/v1/admin-stats", key_adm, "");
    assert!(r_adm.starts_with("HTTP/1.1 200 OK") && r_adm.contains(r#"{"total":1}"#), "{r_adm}");
    let r_forbid = get_with("/v1/admin-stats", key_u1, "");
    assert!(r_forbid.starts_with("HTTP/1.1 403 "), "warm role-gated cache must never serve wrong role: {r_forbid}");

    // Writing to `industries` invalidates the shared cache immediately!
    let post_body = r#"{"code":"6202","label":"Consulting"}"#;
    let r_post = http_raw(
        srv.port,
        &format!(
            "POST /v1/industries HTTP/1.1\r\nHost: 127.0.0.1\r\nAccept: application/json\r\nAuthorization: Bearer {key_u1}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{post_body}",
            post_body.len()
        ),
    );
    assert!(r_post.starts_with("HTTP/1.1 200 OK"), "{r_post}");
    let r_after = get_with("/v1/industries", key_u2, "");
    assert!(r_after.starts_with("HTTP/1.1 200 OK") && r_after.contains("Consulting") && etag_of(&r_after) != etag1, "{r_after}");

    // Static E047 leak guards: public+shared, body reading cx.actor, body reading cx.api_key, layout reading actor, user without shared.
    write_file(&root, "layouts/authed.html", "<!doctype html><html><body>{% if actor %}Hi {{ actor.id }}{% end %}{{ content }}</body></html>\n");
    write_file(
        &root,
        "scripts/bad_cache/pub_shared/spec.toml",
        "kind = \"page\"\nroute = \"GET /bad1\"\nactor = \"public\"\nformat = \"json\"\ncache = { shared = true }\n[output]\nn = \"int\"\n[[example]]\nname = \"x\"\nok = { n = 1 }\n",
    );
    write_file(&root, "scripts/bad_cache/pub_shared/body.rs", "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> { Ok(Output { n: 1 }) }\n");
    write_file(
        &root,
        "scripts/bad_cache/reads_actor/spec.toml",
        "kind = \"page\"\nroute = \"GET /bad2\"\nactor = \"user\"\nformat = \"json\"\ncache = { shared = true }\n[output]\nn = \"int\"\n[[example]]\nname = \"x\"\nactor = { id = 1 }\nok = { n = 1 }\n",
    );
    write_file(
        &root,
        "scripts/bad_cache/reads_actor/body.rs",
        "pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> { Ok(Output { n: cx.actor.id }) }\n",
    );
    write_file(
        &root,
        "scripts/bad_cache/actor_layout/spec.toml",
        "kind = \"page\"\nroute = \"GET /bad3\"\nactor = \"user\"\nlayout = \"authed\"\ncache = { shared = true }\n[output]\nn = \"int\"\n[[example]]\nname = \"x\"\nactor = { id = 1 }\nok = { n = 1 }\n",
    );
    write_file(&root, "scripts/bad_cache/actor_layout/body.rs", "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> { Ok(Output { n: 1 }) }\n");
    write_file(&root, "scripts/bad_cache/actor_layout/view.html", "<p>{{ n }}</p>\n");
    write_file(
        &root,
        "scripts/bad_cache/no_shared/spec.toml",
        "kind = \"page\"\nroute = \"GET /bad4\"\nactor = \"user\"\nformat = \"json\"\ncache = true\n[output]\nn = \"int\"\n[[example]]\nname = \"x\"\nactor = { id = 1 }\nok = { n = 1 }\n",
    );
    write_file(&root, "scripts/bad_cache/no_shared/body.rs", "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> { Ok(Output { n: 1 }) }\n");

    let (ok, out) = kumi(&root, &["check"]);
    assert!(
        !ok && out.contains("`cache.shared = true` is for signed-in pages")
            && out.contains("cannot read `cx.actor` or `cx.api_key`")
            && out.contains("uses layout `layouts/authed.html`, which reads `actor`")
            && out.contains("can declare `cache` without `shared = true`"),
        "{out}"
    );

    drop(srv);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn per_actor_response_cache_isolation_and_guards() {
    let root = tmp("per_actor_cache");
    write_file(
        &root,
        "kumi.toml",
        r#"name = "actorcache"

[api_keys]
query = "SELECT user_id, role FROM api_keys WHERE key_hash = :key_hash AND revoked = 0"
"#,
    );
    write_file(
        &root,
        "schema.sql",
        "CREATE TABLE api_keys (id INTEGER PRIMARY KEY, user_id INTEGER NOT NULL, role TEXT NOT NULL, key_hash TEXT NOT NULL, revoked INTEGER NOT NULL DEFAULT 0);\n\
         CREATE UNIQUE INDEX api_keys_hash ON api_keys (key_hash);\n\
         CREATE TABLE scores (id INTEGER PRIMARY KEY, user_id INTEGER NOT NULL, points INTEGER NOT NULL);\n\
         CREATE INDEX scores_user ON scores (user_id);\n",
    );
    write_file(
        &root,
        "layouts/authed.html",
        "<!doctype html><html><body>{% if actor %}<header>Actor {{ actor.id }}</header>{% end %}{{ content }}</body></html>\n",
    );
    write_file(
        &root,
        "scripts/me/summary/spec.toml",
        r#"kind = "page"
route = "GET /v1/me/summary"
actor = "user"
format = "json"
cache = { until = "hour", per = "actor" }

[output]
me = "int"
total = "int"

[effects]
read = ["scores"]

[query.total_for]
sql = "SELECT COALESCE(SUM(points), 0) FROM scores WHERE user_id = :uid"
args = { uid = "int" }
returns = "scalar:int"

[[example]]
name = "caches per actor"
seed = "INSERT INTO scores (id, user_id, points) VALUES (1, 1, 10), (2, 2, 99);"
actor = { id = 1, role = "member" }
ok = { me = 1, total = 10 }
cache_hit = true
"#,
    );
    write_file(
        &root,
        "scripts/me/summary/body.rs",
        "pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> {\n    let total = cx.db.total_for(cx.actor.id)?;\n    Ok(Output { me: cx.actor.id, total })\n}\n",
    );
    write_file(
        &root,
        "scripts/me/home/spec.toml",
        r#"kind = "page"
route = "GET /me"
actor = "role:admin"
layout = "authed"
cache = { per = "actor" }

[output]
total = "int"

[effects]
read = ["scores"]

[query.total_for]
sql = "SELECT COALESCE(SUM(points), 0) FROM scores WHERE user_id = :uid"
args = { uid = "int" }
returns = "scalar:int"

[[example]]
name = "html page with actor layout caches per actor"
seed = "INSERT INTO scores (id, user_id, points) VALUES (1, 3, 42);"
actor = { id = 3, role = "admin" }
ok = { total = 42 }
html_contains = ["Actor 3", "Points: 42"]
cache_hit = true
"#,
    );
    write_file(
        &root,
        "scripts/me/home/body.rs",
        "pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> {\n    Ok(Output { total: cx.db.total_for(cx.actor.id)? })\n}\n",
    );
    write_file(&root, "scripts/me/home/view.html", "<main>Points: {{ total }}</main>\n");
    write_file(
        &root,
        "scripts/me/bump/spec.toml",
        r#"kind = "action"
route = "POST /v1/me/scores"
actor = "user"

[input]
points = { type = "int", min = 1 }

[output]
id = "int"

[effects]
write = ["scores"]

[query.add]
sql = "INSERT INTO scores (user_id, points) VALUES (:uid, :points)"
args = { uid = "int", points = "int" }
returns = "id"

[[example]]
name = "adds score"
actor = { id = 1, role = "member" }
input = { points = 5 }
ok = { id = 1 }
"#,
    );
    write_file(
        &root,
        "scripts/me/bump/body.rs",
        "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    Ok(Output { id: cx.db.add(cx.actor.id, input.points)? })\n}\n",
    );

    // Fast interpreter and compiled tests both pass.
    let (ok, out) = kumi(&root, &["test", "--quick", "--json"]);
    assert!(ok && out.contains("\"scripts_run\":3"), "quick interpreter failed:\n{out}");
    let (ok, out) = kumi(&root, &["test", "--fresh"]);
    assert!(ok, "compiled per-actor cache test failed:\n{out}");

    // Live server: strict per-actor isolation, auth/role gates, private headers, write invalidation.
    let bin = build_plain(&root);
    let db = root.join("live.db");
    let srv = LocalServer::start(&bin, &db, &[]);

    let r_anon = http_raw(srv.port, "GET /v1/me/summary HTTP/1.1\r\nHost: 127.0.0.1\r\nAccept: application/json\r\nConnection: close\r\n\r\n");
    assert!(r_anon.starts_with("HTTP/1.1 401 "), "{r_anon}");

    let key_u1 = "sk_actor1_0123456789abcdef";
    let key_u2 = "sk_actor2_0123456789abcdef";
    let key_adm = "sk_actor3_0123456789abcdef";
    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.execute(
        "INSERT INTO api_keys (user_id, role, key_hash, revoked) VALUES (1, 'member', ?1, 0), (2, 'member', ?2, 0), (3, 'admin', ?3, 0)",
        rusqlite::params![kumi_rt::sha::sha256_hex(key_u1), kumi_rt::sha::sha256_hex(key_u2), kumi_rt::sha::sha256_hex(key_adm)],
    )
    .unwrap();
    conn.execute("INSERT INTO scores (id, user_id, points) VALUES (1, 1, 10), (2, 2, 99), (3, 3, 42)", []).unwrap();
    drop(conn);

    let get_with = |path: &str, key: &str, accept: &str, extra: &str| {
        http_raw(
            srv.port,
            &format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nAccept: {accept}\r\nAuthorization: Bearer {key}\r\n{extra}Connection: close\r\n\r\n"),
        )
    };
    let etag_of = |resp: &str| {
        resp.lines().find_map(|l| l.split_once(':').filter(|(k, _)| k.eq_ignore_ascii_case("etag")).map(|(_, v)| v.trim().to_string())).expect("missing etag")
    };

    // User 1 and User 2 get isolated cached responses with distinct ETags and private Cache-Control.
    let r1 = get_with("/v1/me/summary", key_u1, "application/json", "");
    let r1_low = r1.to_ascii_lowercase();
    assert!(
        r1.starts_with("HTTP/1.1 200 OK")
            && r1.contains(r#"{"me":1,"total":10}"#)
            && r1_low.contains("cache-control: private, no-cache")
            && r1_low.contains("vary:")
            && r1_low.contains("cookie")
            && r1_low.contains("authorization"),
        "{r1}"
    );
    let etag1 = etag_of(&r1);

    let r2 = get_with("/v1/me/summary", key_u2, "application/json", "");
    assert!(r2.starts_with("HTTP/1.1 200 OK") && r2.contains(r#"{"me":2,"total":99}"#), "{r2}");
    let etag2 = etag_of(&r2);
    assert_ne!(etag1, etag2, "distinct actors must never share a cache entry");

    // User 1 hits its own cached entry with 304; User 2 presenting User 1's ETag does NOT match.
    let r1_304 = get_with("/v1/me/summary", key_u1, "application/json", &format!("If-None-Match: {etag1}\r\n"));
    assert!(r1_304.starts_with("HTTP/1.1 304 "), "{r1_304}");
    let r2_miss = get_with("/v1/me/summary", key_u2, "application/json", &format!("If-None-Match: {etag1}\r\n"));
    assert!(r2_miss.starts_with("HTTP/1.1 200 OK") && r2_miss.contains(r#"{"me":2,"total":99}"#), "{r2_miss}");

    // Role-gated HTML page with actor layout: admin gets cached HTML; member gets 403.
    let r_html = get_with("/me", key_adm, "text/html", "");
    assert!(r_html.starts_with("HTTP/1.1 200 OK") && r_html.contains("Actor 3") && r_html.contains("Points: 42"), "{r_html}");
    let r_forbid = get_with("/me", key_u1, "text/html", "");
    assert!(r_forbid.starts_with("HTTP/1.1 403 "), "{r_forbid}");

    // Table write invalidates cached per-actor entries immediately.
    let post_body = r#"{"points":5}"#;
    let r_post = http_raw(
        srv.port,
        &format!(
            "POST /v1/me/scores HTTP/1.1\r\nHost: 127.0.0.1\r\nAccept: application/json\r\nAuthorization: Bearer {key_u1}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{post_body}",
            post_body.len()
        ),
    );
    assert!(r_post.starts_with("HTTP/1.1 200 OK"), "{r_post}");
    let r1_after = get_with("/v1/me/summary", key_u1, "application/json", "");
    assert!(r1_after.starts_with("HTTP/1.1 200 OK") && r1_after.contains(r#"{"me":1,"total":15}"#) && etag_of(&r1_after) != etag1, "{r1_after}");

    // Static E047 guards: per="actor" on public, shared + per, per="actor" reading cx.api_key, unknown per value.
    write_file(
        &root,
        "scripts/bad_actor_cache/pub_per/spec.toml",
        "kind = \"page\"\nroute = \"GET /bad-per1\"\nactor = \"public\"\nformat = \"json\"\ncache = { per = \"actor\" }\n[output]\nn = \"int\"\n[[example]]\nname = \"x\"\nok = { n = 1 }\n",
    );
    write_file(&root, "scripts/bad_actor_cache/pub_per/body.rs", "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> { Ok(Output { n: 1 }) }\n");
    write_file(
        &root,
        "scripts/bad_actor_cache/both/spec.toml",
        "kind = \"page\"\nroute = \"GET /bad-per2\"\nactor = \"user\"\nformat = \"json\"\ncache = { shared = true, per = \"actor\" }\n[output]\nn = \"int\"\n[[example]]\nname = \"x\"\nactor = { id = 1 }\nok = { n = 1 }\n",
    );
    write_file(&root, "scripts/bad_actor_cache/both/body.rs", "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> { Ok(Output { n: 1 }) }\n");
    write_file(
        &root,
        "scripts/bad_actor_cache/reads_key/spec.toml",
        "kind = \"page\"\nroute = \"GET /bad-per3\"\nactor = \"user\"\nformat = \"json\"\ncache = { per = \"actor\" }\n[output]\nk = \"text\"\n[[example]]\nname = \"x\"\nactor = { id = 1 }\nok = { k = \"\" }\n",
    );
    write_file(
        &root,
        "scripts/bad_actor_cache/reads_key/body.rs",
        "pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> { Ok(Output { k: cx.api_key.as_ref().map(|a| a.id.to_string()).unwrap_or_default() }) }\n",
    );
    write_file(
        &root,
        "scripts/bad_actor_cache/bad_val/spec.toml",
        "kind = \"page\"\nroute = \"GET /bad-per4\"\nactor = \"user\"\nformat = \"json\"\ncache = { per = \"team\" }\n[output]\nn = \"int\"\n[[example]]\nname = \"x\"\nactor = { id = 1 }\nok = { n = 1 }\n",
    );
    write_file(&root, "scripts/bad_actor_cache/bad_val/body.rs", "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> { Ok(Output { n: 1 }) }\n");

    let (ok, out) = kumi(&root, &["check"]);
    assert!(
        !ok && out.contains("`cache.per = \"actor\"` is for signed-in pages")
            && out.contains("`cache` cannot set both `shared = true` and `per = \"actor\"`")
            && out.contains("cannot read `cx.api_key`")
            && out.contains("cache.per `team` is not supported"),
        "{out}"
    );

    drop(srv);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn view_compares_text_and_uuid_for_form_rerender() {
    let root = tmp("uuid_text_cmp");
    write_file(&root, "kumi.toml", "name = \"uuidcmp\"\n");
    write_file(&root, "schema.sql", "CREATE TABLE teams (id TEXT PRIMARY KEY, parent_id TEXT, name TEXT NOT NULL);\n");
    write_file(
        &root,
        "scripts/teams/pick/spec.toml",
        r#"kind = "page"
route = "GET /teams"
actor = "public"

[output]
teams = "rows:all"
selected_text = "text"

[effects]
read = ["teams"]

[query.all]
sql = "SELECT id, parent_id, name FROM teams ORDER BY name"
returns = "many"
allow_scan = true
cols = { id = "uuid", parent_id = "uuid?" }

[[example]]
name = "compares text and uuid in view"
seed = "INSERT INTO teams (id, parent_id, name) VALUES ('11111111-1111-4111-8111-111111111111', NULL, 'Alpha'), ('22222222-2222-4222-8222-222222222222', '11111111-1111-4111-8111-111111111111', 'Beta');"
ok = { teams = 2, selected_text = "11111111-1111-4111-8111-111111111111" }
html_contains = ["picked:Alpha", "other:Beta", "child-of-selected:Beta"]
"#,
    );
    write_file(
        &root,
        "scripts/teams/pick/body.rs",
        "pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> {\n    Ok(Output { teams: cx.db.all()?, selected_text: \"11111111-1111-4111-8111-111111111111\".into() })\n}\n",
    );
    write_file(
        &root,
        "scripts/teams/pick/view.html",
        r#"<form method="post" action="/teams/select">
<select name="team_id">
{% for t in teams %}
<option value="{{ t.id }}"{% if form.team_id == t.id %} selected{% end %}>{{ t.name }}</option>
{% if t.id == selected_text %}<span>picked:{{ t.name }}</span>{% end %}
{% if t.id != selected_text %}<span>other:{{ t.name }}</span>{% end %}
{% if t.parent_id == selected_text %}<span>child-of-selected:{{ t.name }}</span>{% end %}
{% end %}
</select>
{% for c in teams where c.parent_id = selected_text %}<p>where:{{ c.name }}</p>{% end %}
</form>
"#,
    );
    write_file(
        &root,
        "scripts/teams/select/spec.toml",
        r#"kind = "action"
route = "POST /teams/select"
actor = "public"
form = "teams/pick"
redirect = "/teams"

[input]
team_id = "uuid"
note = { type = "text", min = 5, max = 50 }

[output]
ok = "bool"

[[example]]
name = "accepts valid input"
input = { team_id = "22222222-2222-4222-8222-222222222222", note = "enough" }
ok = { ok = true }

[[example]]
name = "refuses short note and re-renders form with selected uuid"
seed = "INSERT INTO teams (id, parent_id, name) VALUES ('11111111-1111-4111-8111-111111111111', NULL, 'Alpha'), ('22222222-2222-4222-8222-222222222222', '11111111-1111-4111-8111-111111111111', 'Beta');"
input = { team_id = "22222222-2222-4222-8222-222222222222", note = "no" }
err = "invalid"
"#,
    );
    write_file(&root, "scripts/teams/select/body.rs", "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> { Ok(Output { ok: true }) }\n");

    // Fast interpreter and compiled tests must both pass.
    let (ok, out) = kumi(&root, &["test", "--quick", "--json"]);
    assert!(ok && out.contains("\"scripts_run\":2"), "quick interpreter failed:\n{out}");
    let (ok, out) = kumi(&root, &["test", "--fresh"]);
    assert!(ok, "compiled uuid/text comparison test failed:\n{out}");

    // Live form re-render keeps the posted uuid option selected on 422.
    let bin = build_plain(&root);
    let db = root.join("live.db");
    let srv = LocalServer::start(&bin, &db, &[]);
    let warm = http_raw(srv.port, "GET /teams HTTP/1.1\r\nHost: 127.0.0.1\r\nAccept: text/html\r\nConnection: close\r\n\r\n");
    assert!(warm.starts_with("HTTP/1.1 200 OK"), "{warm}");
    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.execute(
        "INSERT INTO teams (id, parent_id, name) VALUES ('11111111-1111-4111-8111-111111111111', NULL, 'Alpha'), ('22222222-2222-4222-8222-222222222222', '11111111-1111-4111-8111-111111111111', 'Beta')",
        [],
    )
    .unwrap();
    drop(conn);

    let form_body = "team_id=22222222-2222-4222-8222-222222222222&note=no";
    let r_422 = http_raw(
        srv.port,
        &format!(
            "POST /teams/select HTTP/1.1\r\nHost: 127.0.0.1\r\nAccept: text/html\r\nContent-Type: application/x-www-form-urlencoded\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{form_body}",
            form_body.len()
        ),
    );
    assert!(
        r_422.starts_with("HTTP/1.1 422 ")
            && r_422.contains(r#"<option value="22222222-2222-4222-8222-222222222222" selected>Beta</option>"#)
            && r_422.contains(r#"<option value="11111111-1111-4111-8111-111111111111">Alpha</option>"#)
            && r_422.contains("<p>where:Beta</p>"),
        "{r_422}"
    );

    // Unrelated type mismatch (uuid vs int) is still refused with E020.
    write_file(&root, "scripts/teams/pick/view.html", "{% for t in teams %}{% if t.id == 1 %}<p>bad</p>{% end %}{% end %}\n");
    let (ok, out) = kumi(&root, &["check"]);
    assert!(!ok && out.contains("E020") && out.contains("compares uuid `t.id` with an integer"), "{out}");

    drop(srv);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn markdown_filter_and_csp_data_script_blocks() {
    let root = tmp("md_and_csp");
    write_file(&root, "kumi.toml", "name = \"mdcsp\"\n");
    write_file(&root, "schema.sql", "CREATE TABLE articles (id INTEGER PRIMARY KEY, body TEXT NOT NULL, note TEXT);\n");
    write_file(
        &root,
        "scripts/news/show/spec.toml",
        r#"kind = "page"
route = "GET /news/:id"
actor = "public"

[input]
id = { type = "int", min = 1 }

[output]
article = "row:one"

[effects]
read = ["articles"]

[query.one]
sql = "SELECT id, body, note FROM articles WHERE id = :id"
args = { id = "int" }
returns = "one?"

[errors]
not_found = 404

[[example]]
name = "renders safe markdown and blocks xss"
seed = "INSERT INTO articles (id, body, note) VALUES (1, '## Nyhed\n\nSe **vigtig** [artikel](/a/1).\n\n| K | V |\n| - | - |\n| A | 1 |\n\n<script>alert(1)</script> [bad](javascript:alert(1))', '*Fodnote*');"
input = { id = 1 }
ok = { article = { id = 1 } }
html_contains = ["<h2>Nyhed</h2>", "<strong>vigtig</strong>", "<a href=\"/a/1\">artikel</a>", "<table>", "<th>K</th>", "<td>1</td>", "&lt;script&gt;alert(1)&lt;/script&gt;", "<em>Fodnote</em>"]
html_lacks = ["<script>alert(1)</script>", "javascript:alert"]

[[example]]
name = "missing article returns not_found"
input = { id = 99 }
err = "not_found"
"#,
    );
    write_file(
        &root,
        "scripts/news/show/body.rs",
        "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    let article = cx.db.one(input.id)?.ok_or(Error::NotFound)?;\n    Ok(Output { article })\n}\n",
    );
    write_file(
        &root,
        "scripts/news/show/view.html",
        r#"<article>{{ article.body | markdown }}</article>
{% if article.note %}<aside>{{ article.note | markdown }}</aside>{% end %}
<script id="sign-in-config" type="application/json">{"provider":"passkey"}</script>
<script type="application/ld+json">{"@type":"NewsArticle"}</script>
"#,
    );

    // `kumi check` must succeed with ZERO inline <script> CSP notes for JSON data blocks.
    let (ok, out) = kumi(&root, &["check"]);
    assert!(ok && !out.contains("inline <script>"), "JSON data script block should not trigger CSP note:\n{out}");

    // Both fast interpreter and compiled test suite must pass.
    let (ok, out) = kumi(&root, &["test", "--quick", "--json"]);
    assert!(ok && out.contains("\"scripts_run\":1"), "quick interpreter failed:\n{out}");
    let (ok, out) = kumi(&root, &["test", "--fresh"]);
    assert!(ok, "compiled markdown test failed:\n{out}");

    // Real executable inline <script> (and data-type trick) MUST still emit the CSP note,
    // and applying `| markdown` to a non-text field must fail with E020.
    write_file(&root, "scripts/news/show/view.html", "<p>{{ article.id | markdown }}</p><script data-type=\"application/json\">alert(1)</script>\n");
    let (ok, out) = kumi(&root, &["check"]);
    assert!(!ok && out.contains("E020") && out.contains("filter `markdown` does not apply to int") && out.contains("inline <script>"), "{out}");

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn http_json_secrets_wire_injection_and_guards() {
    use std::io::{Read, Write};
    use std::net::TcpListener;

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock server");
    let mock_port = listener.local_addr().unwrap().port();
    let captured = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
    let cap_clone = captured.clone();
    let mock = std::thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(3)));
            let mut buf = [0u8; 8192];
            let n = stream.read(&mut buf).unwrap_or(0);
            *cap_clone.lock().unwrap() = String::from_utf8_lossy(&buf[..n]).to_string();
            let resp = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 11\r\nConnection: close\r\n\r\n{\"ok\":true}";
            let _ = stream.write_all(resp.as_bytes());
        }
    });

    let root = tmp("json_secrets");
    write_file(&root, "kumi.toml", "name = \"jsonsec\"\n");
    write_file(&root, "schema.sql", "CREATE TABLE items (id INTEGER PRIMARY KEY);\n");
    write_file(
        &root,
        "scripts/storage/configure/spec.toml",
        &format!(
            r#"kind = "action"
route = "POST /v1/storage/configure"
actor = "public"

[input]
account_name = {{ type = "text", min = 1, max = 64 }}

[output]
configured = "bool"
has_key = "bool"

[effects]
http = [{{ host = "127.0.0.1", secret = "PROVIDER_TOKEN", json_secrets = {{ "configuration.account_key" = "STORAGE_KEY" }}, allow_private = true, answer = {{ status = 200, body = '{{"ok":true}}' }} }}]

[[example]]
name = "injects nested json secret placeholder alongside bearer auth"
input = {{ account_name = "recordings" }}
secrets = {{ STORAGE_KEY = "test-azure-secret" }}
ok = {{ configured = true, has_key = true }}
http_sent = 1
http_contains = ["PUT http://127.0.0.1:{mock_port}/v2/storage", "authorization: Bearer <PROVIDER_TOKEN>", "\"account_name\":\"recordings\"", "\"account_key\":\"<STORAGE_KEY>\""]
http_lacks = ["test-azure-secret"]
"#
        ),
    );
    write_file(
        &root,
        "scripts/storage/configure/body.rs",
        &format!(
            r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {{
    let has_key = cx.secrets.is_set("STORAGE_KEY");
    let body = Json::object(&[
        ("backend", Json::str("azure")),
        ("configuration", Json::object(&[("account_name", Json::str(&input.account_name))])),
    ])
    .to_text();
    let ans = cx.http.put_json("http://127.0.0.1:{mock_port}/v2/storage", &body);
    Ok(Output {{ configured: ans.ok(), has_key }})
}}
"#
        ),
    );

    // 1. Compiled test passes and verifies placeholder without leaking secret value.
    let (ok, out) = kumi(&root, &["test", "--fresh"]);
    assert!(ok, "json_secrets test failed:\n{out}");

    // 2. Live binary injects BOTH the real Bearer token AND the real nested JSON secret on the wire.
    let bin = build_plain(&root);
    let db = root.join("live.db");
    let srv = LocalServer::start(&bin, &db, &[("PROVIDER_TOKEN", "prov_live_tok_99"), ("STORAGE_KEY", "azure_acct_key_xyz")]);
    let req_body = r#"{"account_name":"recordings"}"#;
    let resp = http_raw(
        srv.port,
        &format!(
            "POST /v1/storage/configure HTTP/1.1\r\nHost: 127.0.0.1\r\nAccept: application/json\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{req_body}",
            req_body.len()
        ),
    );
    assert!(resp.starts_with("HTTP/1.1 200 OK") && resp.contains(r#"{"configured":true,"has_key":true}"#), "{resp}");
    let _ = mock.join();
    let wire = captured.lock().unwrap().clone();
    assert!(
        wire.to_ascii_lowercase().contains("authorization: bearer prov_live_tok_99")
            && wire.contains(r#""backend":"azure""#)
            && wire.contains(r#""account_name":"recordings""#)
            && wire.contains(r#""account_key":"azure_acct_key_xyz""#),
        "wire request did not carry both Bearer header and injected nested JSON secret:\n{wire}"
    );

    // 3. Static guards: json_secrets refused on "*" (E041) and with post_json_later (E042).
    write_file(
        &root,
        "scripts/bad_js/star/spec.toml",
        r#"kind = "job"
[effects]
http = [{ host = "*", json_secrets = { "a.b" = "MY_SECRET" } }]
[[example]]
name = "x"
ok = {}
"#,
    );
    write_file(&root, "scripts/bad_js/star/body.rs", "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> { Ok(Output {}) }\n");
    write_file(
        &root,
        "scripts/bad_js/later/spec.toml",
        r#"kind = "action"
route = "POST /v1/bad-later"
actor = "public"
[effects]
http = [{ host = "api.example.com", json_secrets = { "key" = "MY_SECRET" } }]
[[example]]
name = "x"
ok = {}
"#,
    );
    write_file(
        &root,
        "scripts/bad_js/later/body.rs",
        "pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> { cx.http.post_json_later(\"https://api.example.com/x\", \"{}\"); Ok(Output {}) }\n",
    );
    let (ok, out) = kumi(&root, &["check"]);
    assert!(!ok && out.contains("E041") && out.contains("cannot carry a secret") && out.contains("E042") && out.contains("declares `json_secrets`"), "{out}");

    drop(srv);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn cache_watch_false_ttl_only_and_external_migrations_no_triggers() {
    let root = tmp("cache_watch_false");
    write_file(
        &root,
        "kumi.toml",
        r#"name = "watchfalse"

[api_keys]
query = "SELECT user_id, role FROM api_keys WHERE key_hash = :key_hash AND revoked = 0"
"#,
    );
    write_file(
        &root,
        "schema.sql",
        "CREATE TABLE api_keys (id INTEGER PRIMARY KEY, user_id INTEGER NOT NULL, role TEXT NOT NULL, key_hash TEXT NOT NULL, revoked INTEGER NOT NULL DEFAULT 0);\n\
         CREATE UNIQUE INDEX api_keys_hash ON api_keys (key_hash);\n\
         CREATE TABLE scores (id INTEGER PRIMARY KEY, user_id INTEGER NOT NULL, points INTEGER NOT NULL);\n\
         CREATE INDEX scores_user ON scores (user_id);\n",
    );
    write_file(
        &root,
        "scripts/scoring/segments/spec.toml",
        r#"kind = "page"
route = "GET /v1/segments"
actor = "user"
format = "json"
cache = { until = "hour", per = "actor", watch = false }

[input]
run = { type = "text?", max = 32 }

[output]
me = "int"
run = "text"
total = "int"

[effects]
read = ["scores"]

[query.total_for]
sql = "SELECT COALESCE(SUM(points), 0) FROM scores WHERE user_id = :uid"
args = { uid = "int" }
returns = "scalar:int"

[[example]]
name = "ttl-only per-actor cache passes quick and compiled tests"
seed = "INSERT INTO scores (id, user_id, points) VALUES (1, 1, 10);"
actor = { id = 1, role = "member" }
input = { run = "r1" }
ok = { me = 1, run = "r1", total = 10 }
cache_hit = true
"#,
    );
    write_file(
        &root,
        "scripts/scoring/segments/body.rs",
        "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    Ok(Output { me: cx.actor.id, run: input.run.unwrap_or_default(), total: cx.db.total_for(cx.actor.id)? })\n}\n",
    );
    write_file(
        &root,
        "scripts/scoring/add/spec.toml",
        r#"kind = "action"
route = "POST /v1/scores"
actor = "user"

[input]
points = { type = "int", min = 1 }

[output]
id = "int"

[effects]
write = ["scores"]

[query.insert]
sql = "INSERT INTO scores (user_id, points) VALUES (:uid, :points)"
args = { uid = "int", points = "int" }
returns = "id"

[[example]]
name = "adds score"
actor = { id = 1, role = "member" }
input = { points = 5 }
ok = { id = 1 }
"#,
    );
    write_file(
        &root,
        "scripts/scoring/add/body.rs",
        "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    Ok(Output { id: cx.db.insert(cx.actor.id, input.points)? })\n}\n",
    );

    // 1. Both fast interpreter and compiled test suite pass.
    let (ok, out) = kumi(&root, &["test", "--quick", "--json"]);
    assert!(ok && out.contains("\"scripts_run\":2"), "quick interpreter failed:\n{out}");
    let (ok, out) = kumi(&root, &["test", "--fresh"]);
    assert!(ok, "compiled watch=false test failed:\n{out}");

    // 2. Build and verify generated `main.rs` has empty `WATCH` (zero DB triggers!) and empty cache `tables: &[]`.
    let bin = build_plain(&root);
    let gen_main = std::fs::read_to_string(root.join(".kumi/gen/main.rs")).expect("read generated main.rs");
    assert!(gen_main.contains("static WATCH: &[(&str, &[&str])] = &[\n];"), "watch=false must not add tables to WATCH:\n{gen_main}");
    assert!(gen_main.contains("tables: &[]"), "watch=false must emit empty cache tables:\n{gen_main}");

    // 3. Live server: table writes do NOT invalidate a `watch = false` entry; query param & actor still key distinct entries.
    let db = root.join("live.db");
    let srv = LocalServer::start(&bin, &db, &[]);
    let warm_401 = http_raw(srv.port, "GET /v1/segments?run=r1 HTTP/1.1\r\nHost: 127.0.0.1\r\nAccept: application/json\r\nConnection: close\r\n\r\n");
    assert!(warm_401.starts_with("HTTP/1.1 401 "), "{warm_401}");
    let key_u1 = "sk_wf1_0123456789abcdef";
    let key_u2 = "sk_wf2_0123456789abcdef";
    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.execute(
        "INSERT INTO api_keys (user_id, role, key_hash, revoked) VALUES (1, 'member', ?1, 0), (2, 'member', ?2, 0)",
        rusqlite::params![kumi_rt::sha::sha256_hex(key_u1), kumi_rt::sha::sha256_hex(key_u2)],
    )
    .unwrap();
    conn.execute("INSERT INTO scores (id, user_id, points) VALUES (1, 1, 10), (2, 2, 99)", []).unwrap();
    drop(conn);

    let get_with = |path: &str, key: &str| {
        http_raw(
            srv.port,
            &format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nAccept: application/json\r\nAuthorization: Bearer {key}\r\nConnection: close\r\n\r\n"),
        )
    };
    let r1 = get_with("/v1/segments?run=r1", key_u1);
    assert!(r1.starts_with("HTTP/1.1 200 OK") && r1.contains(r#"{"me":1,"run":"r1","total":10}"#), "{r1}");

    // Write +5 points for user 1.
    let post_body = r#"{"points":5}"#;
    let r_post = http_raw(
        srv.port,
        &format!(
            "POST /v1/scores HTTP/1.1\r\nHost: 127.0.0.1\r\nAccept: application/json\r\nAuthorization: Bearer {key_u1}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{post_body}",
            post_body.len()
        ),
    );
    assert!(r_post.starts_with("HTTP/1.1 200 OK"), "{r_post}");

    // Same query `?run=r1` STILL returns the cached `total: 10` (not thrashed by write).
    let r1_cached = get_with("/v1/segments?run=r1", key_u1);
    assert!(r1_cached.starts_with("HTTP/1.1 200 OK") && r1_cached.contains(r#"{"me":1,"run":"r1","total":10}"#), "{r1_cached}");
    // New scoring-run marker `?run=r2` misses cache and reads fresh `total: 15`.
    let r1_new = get_with("/v1/segments?run=r2", key_u1);
    assert!(r1_new.starts_with("HTTP/1.1 200 OK") && r1_new.contains(r#"{"me":1,"run":"r2","total":15}"#), "{r1_new}");
    // User 2 gets isolated `total: 99`.
    let r2 = get_with("/v1/segments?run=r1", key_u2);
    assert!(r2.starts_with("HTTP/1.1 200 OK") && r2.contains(r#"{"me":2,"run":"r1","total":99}"#), "{r2}");

    // 4. Static guard: `watch = false` without `until` is refused with E047.
    write_file(
        &root,
        "scripts/bad_wf/no_until/spec.toml",
        "kind = \"page\"\nroute = \"GET /bad-wf\"\nactor = \"user\"\nformat = \"json\"\ncache = { per = \"actor\", watch = false }\n[output]\nn = \"int\"\n[[example]]\nname = \"x\"\nactor = { id = 1 }\nok = { n = 1 }\n",
    );
    write_file(&root, "scripts/bad_wf/no_until/body.rs", "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> { Ok(Output { n: 1 }) }\n");
    let (ok, out) = kumi(&root, &["check"]);
    assert!(!ok && out.contains("E047") && out.contains("`cache.watch = false` requires `until`"), "{out}");
    let _ = std::fs::remove_dir_all(root.join("scripts/bad_wf"));

    // 5. External migrations mode (`[db] migrations = "external"`) NEVER puts cached tables into `WATCH`
    // even when `watch = true` (default), AND emits `bump_tables_static` for in-process writes.
    write_file(
        &root,
        "kumi.toml",
        r#"name = "watchfalse"

[db]
migrations = "external"

[api_keys]
query = "SELECT user_id, role FROM api_keys WHERE key_hash = :key_hash AND revoked = 0"
"#,
    );
    write_file(
        &root,
        "scripts/scoring/segments/spec.toml",
        r#"kind = "page"
route = "GET /v1/segments"
actor = "user"
format = "json"
cache = { until = "hour", per = "actor" }

[input]
run = { type = "text?", max = 32 }

[output]
me = "int"
run = "text"
total = "int"

[effects]
read = ["scores"]

[query.total_for]
sql = "SELECT COALESCE(SUM(points), 0) FROM scores WHERE user_id = :uid"
args = { uid = "int" }
returns = "scalar:int"

[[example]]
name = "external migrations cache passes"
seed = "INSERT INTO scores (id, user_id, points) VALUES (1, 1, 10);"
actor = { id = 1, role = "member" }
input = { run = "r1" }
ok = { me = 1, run = "r1", total = 10 }
cache_hit = true
"#,
    );
    let _bin2 = build_plain(&root);
    let gen_main2 = std::fs::read_to_string(root.join(".kumi/gen/main.rs")).expect("read external main.rs");
    let has_bump = std::fs::read_dir(root.join(".kumi/gen"))
        .unwrap()
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "rs"))
        .any(|e| std::fs::read_to_string(e.path()).is_ok_and(|s| s.contains("bump_tables_static(&[\"scores\"])")));
    assert!(gen_main2.contains("static WATCH: &[(&str, &[&str])] = &[\n];"), "external migrations must never add cached tables to WATCH:\n{gen_main2}");
    assert!(has_bump, "external migrations must emit bump_tables_static for written tables");

    drop(srv);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn dynamic_action_status_http_error_kinds_list_uuid_and_bigint_json() {
    use std::net::TcpListener;

    let root = tmp("status_http_err_uuid");
    write_file(&root, "kumi.toml", "name = \"statuserr\"\n");
    write_file(&root, "schema.sql", "CREATE TABLE watches (id TEXT PRIMARY KEY, label TEXT NOT NULL);\n");

    // 1. Dynamic `cx.status(201 | 200)` + `[[example]]` `status = ...` + `hmac_sha256_hex` + `list:uuid` query arg.
    write_file(
        &root,
        "scripts/watches/upsert/spec.toml",
        r#"kind = "action"
route = "POST /v1/watches"
actor = "public"

[input]
id = "uuid"
label = { type = "text", min = 1, max = 64 }
secret_key = { type = "text?", max = 64 }

[output]
id = "uuid"
created = "bool"
sig = "text"

[effects]
read = ["watches"]
write = ["watches"]

[query.find_many]
sql = "SELECT id, label FROM watches WHERE id IN (:ids)"
args = { ids = "list:uuid" }
returns = "many"

[query.insert]
sql = "INSERT INTO watches (id, label) VALUES (:id, :label)"
args = { id = "uuid", label = "text" }
returns = "exec"

[[example]]
name = "creates new watch with 201"
input = { id = "11111111-1111-4111-8111-111111111111", label = "Alpha", secret_key = "k" }
ok = { id = "11111111-1111-4111-8111-111111111111", created = true }
status = 201

[[example]]
name = "returns 200 when watch already exists"
seed = "INSERT INTO watches (id, label) VALUES ('11111111-1111-4111-8111-111111111111', 'Alpha');"
input = { id = "11111111-1111-4111-8111-111111111111", label = "Alpha" }
ok = { id = "11111111-1111-4111-8111-111111111111", created = false }
status = 200
"#,
    );
    write_file(
        &root,
        "scripts/watches/upsert/body.rs",
        r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let ids = vec![input.id.clone()];
    let existing = cx.db.find_many(&ids)?;
    let sig = hmac_sha256_hex(input.secret_key.as_deref().unwrap_or(""), &input.label);
    if !existing.is_empty() {
        cx.status(200);
        return Ok(Output { id: input.id, created: false, sig });
    }
    cx.db.insert(&input.id, &input.label)?;
    cx.status(201);
    Ok(Output { id: input.id, created: true, sig })
}
"#,
    );

    // 2. `HttpAnswer.error` (staged + live private_address / invalid_url / connect / timeout) + u64::MAX Json::parse.
    let dead_port = {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let slow_listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let slow_port = slow_listener.local_addr().unwrap().port();
    let slow_srv = std::thread::spawn(move || {
        if let Ok((_stream, _)) = slow_listener.accept() {
            std::thread::sleep(std::time::Duration::from_secs(3));
        }
    });

    write_file(
        &root,
        "scripts/probe/call/spec.toml",
        r#"kind = "action"
route = "POST /v1/probe"
actor = "public"

[input]
url = { type = "text", min = 1, max = 256 }

[output]
status = "int"
error = "text"
big_ok = "bool"

[effects]
http = [
  { host = "127.0.0.1", allow_private = true, timeout_secs = 1 },
  { host = "*" }
]

[[example]]
name = "staged status 0 carries explicit error kind"
input = { url = "https://hooks.example.org/test" }
http = [{ status = 0, error = "timeout" }]
ok = { status = 0, error = "timeout", big_ok = false }

[[example]]
name = "parses u64::MAX integer in JSON response"
input = { url = "https://hooks.example.org/ok" }
http = [{ status = 200, body = '{"num_tokens_dropped":18446744073709551615}' }]
ok = { status = 200, error = "", big_ok = true }
"#,
    );
    write_file(
        &root,
        "scripts/probe/call/body.rs",
        r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let ans = cx.http.get(&input.url);
    let big_ok = if ans.ok() {
        Json::parse(&ans.body).ok().and_then(|v| v.float("num_tokens_dropped")).is_some_and(|f| f > 1.8e19)
    } else {
        false
    };
    Ok(Output { status: ans.status, error: ans.error, big_ok })
}
"#,
    );

    // The interpreter runs `watches/upsert` (`cx.status`, `status = 201/200`, `list:uuid`, `hmac_sha256_hex`)
    // and `probe/call` (staged answers with an error and a large number).
    let (ok, out) = kumi(&root, &["test", "--quick", "--json"]);
    assert!(ok && out.contains("\"scripts_run\":2"), "quick interpreter failed:\n{out}");
    // Compiled suite runs both scripts cleanly.
    let (ok, out) = kumi(&root, &["test", "--fresh"]);
    assert!(ok, "compiled test failed:\n{out}");

    // Live HTTP server verification.
    let bin = build_plain(&root);
    let db = root.join("live.db");
    let srv = LocalServer::start(&bin, &db, &[]);

    let post_json = |path: &str, body: &str| {
        http_raw(
            srv.port,
            &format!(
                "POST {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nAccept: application/json\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            ),
        )
    };

    // Upsert returns 201 first time, 200 second time.
    let r_create = post_json("/v1/watches", r#"{"id":"11111111-1111-4111-8111-111111111111","label":"Alpha"}"#);
    assert!(r_create.starts_with("HTTP/1.1 201 ") && r_create.contains(r#""created":true"#), "{r_create}");
    let r_dup = post_json("/v1/watches", r#"{"id":"11111111-1111-4111-8111-111111111111","label":"Alpha"}"#);
    assert!(r_dup.starts_with("HTTP/1.1 200 OK") && r_dup.contains(r#""created":false"#), "{r_dup}");

    // Live HttpAnswer.error kinds: private_address, invalid_url, connect, timeout.
    let r_priv = post_json("/v1/probe", r#"{"url":"https://10.0.0.1/hook"}"#);
    assert!(r_priv.starts_with("HTTP/1.1 200 OK") && r_priv.contains(r#""status":0,"error":"private_address""#), "{r_priv}");
    let r_inv = post_json("/v1/probe", r#"{"url":"http://example.com/plain"}"#);
    assert!(r_inv.starts_with("HTTP/1.1 200 OK") && r_inv.contains(r#""status":0,"error":"invalid_url""#), "{r_inv}");
    let r_conn = post_json("/v1/probe", &format!(r#"{{"url":"http://127.0.0.1:{dead_port}/dead"}}"#));
    assert!(r_conn.starts_with("HTTP/1.1 200 OK") && r_conn.contains(r#""status":0,"error":"connect""#), "{r_conn}");
    let r_to = post_json("/v1/probe", &format!(r#"{{"url":"http://127.0.0.1:{slow_port}/slow"}}"#));
    assert!(r_to.starts_with("HTTP/1.1 200 OK") && r_to.contains(r#""status":0,"error":"timeout""#), "{r_to}");

    let _ = slow_srv.join();
    drop(srv);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn file_get_insert_metering_and_custom_x_headers() {
    let root = tmp("file_get_meter_hdr");
    write_file(&root, "kumi.toml", "name = \"filemeter\"\n");
    write_file(
        &root,
        "schema.sql",
        "CREATE TABLE companies (id INTEGER PRIMARY KEY, name TEXT NOT NULL);\n\
         CREATE TABLE usage_records (id INTEGER PRIMARY KEY, kind TEXT NOT NULL, units INTEGER NOT NULL);\n",
    );
    write_file(
        &root,
        "scripts/lists/export/spec.toml",
        r#"kind = "page"
route = "GET /v1/export"
actor = "public"

[output]
file = { types = ["text/csv"], max_bytes = 1048576 }

[effects]
read = ["companies"]
write = ["usage_records"]

[query.rows]
sql = "SELECT id, name FROM companies ORDER BY id"
returns = "many"
allow_scan = true

[query.meter]
sql = "INSERT INTO usage_records (kind, units) VALUES (:kind, :units)"
args = { kind = "text", units = "int" }
returns = "exec"

[[example]]
name = "exports csv, meters two usage rows, and sets x-row-count"
seed = "INSERT INTO companies (id, name) VALUES (1, 'Alpha'), (2, 'Beta');"
ok = {}
file_name = "companies.csv"
file_type = "text/csv"
file_text_contains = ["id,name", "1,Alpha", "2,Beta"]
headers_contain = ["x-row-count: 2", "x-export-kind: csv"]
db = [
  { sql = "SELECT COUNT(*) FROM usage_records WHERE kind = 'api_call' AND units = 1", is = 1 },
  { sql = "SELECT COUNT(*) FROM usage_records WHERE kind = 'export' AND units = 2", is = 1 },
]
"#,
    );
    write_file(
        &root,
        "scripts/lists/export/body.rs",
        r#"pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> {
    let rows = cx.db.rows()?;
    let mut csv = Csv::new();
    csv.row(&["id", "name"]);
    for r in &rows {
        csv.row(&[&r.id.to_string(), &r.name]);
    }
    cx.db.meter("api_call", 1)?;
    cx.db.meter("export", rows.len() as i64)?;
    Ok(Output {
        file: FileAnswer::csv("companies.csv", csv)
            .header("X-Row-Count", &rows.len().to_string())
            .header("x-export-kind", "csv"),
    })
}
"#,
    );

    // 1. Compiled test suite passes (including headers_contain and db metering checks).
    let (ok, out) = kumi(&root, &["test", "--fresh"]);
    assert!(ok, "file GET metering & header test failed:\n{out}");

    // 2. Live HTTP server sends dynamic x-* headers and commits both usage_records rows.
    let bin = build_plain(&root);
    let db = root.join("live.db");
    let srv = LocalServer::start(&bin, &db, &[]);
    let warm = http_raw(srv.port, "GET /v1/export HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n");
    assert!(warm.starts_with("HTTP/1.1 200 OK"), "{warm}");
    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.execute("DELETE FROM usage_records", []).unwrap();
    conn.execute("INSERT INTO companies (id, name) VALUES (1, 'Alpha'), (2, 'Beta')", []).unwrap();
    drop(conn);

    let resp = http_raw(srv.port, "GET /v1/export HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n");
    let low = resp.to_ascii_lowercase();
    assert!(
        resp.starts_with("HTTP/1.1 200 OK")
            && low.contains("content-type: text/csv")
            && low.contains("x-row-count: 2")
            && low.contains("x-export-kind: csv")
            && resp.contains("1,Alpha")
            && resp.contains("2,Beta"),
        "{resp}"
    );
    let conn = rusqlite::Connection::open(&db).unwrap();
    let count: i64 = conn.query_row("SELECT SUM(units) FROM usage_records", [], |r| r.get(0)).unwrap();
    assert_eq!(count, 3, "expected api_call(1) + export(2) = 3 units");
    drop(conn);

    // 3. Security & static guards:
    //    - UPDATE/DELETE on a file GET page is still refused with E015.
    //    - write on a cached file GET page is still refused with E015.
    //    - Non-`x-` header in FileAnswer::header fails check_answer in tests.
    write_file(
        &root,
        "scripts/bad_fg_upd/upd/spec.toml",
        r#"kind = "page"
route = "GET /v1/bad-upd"
actor = "public"
[output]
file = { types = ["text/plain"], max_bytes = 1024 }
[effects]
write = ["companies"]
[query.upd_row]
sql = "UPDATE companies SET name = 'x' WHERE id = 1"
returns = "exec"
[[example]]
name = "x"
ok = {}
file_name = "a.txt"
"#,
    );
    write_file(
        &root,
        "scripts/bad_fg_upd/upd/body.rs",
        "pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> { cx.db.upd_row()?; Ok(Output { file: FileAnswer::text(\"a.txt\", \"text/plain\", \"hi\".into()) }) }\n",
    );
    write_file(
        &root,
        "scripts/bad_fg_cached/cached/spec.toml",
        r#"kind = "page"
route = "GET /v1/bad-cached"
actor = "public"
cache = true
[output]
file = { types = ["text/plain"], max_bytes = 1024 }
[effects]
write = ["usage_records"]
[query.m]
sql = "INSERT INTO usage_records (kind, units) VALUES ('a', 1)"
returns = "exec"
[[example]]
name = "x"
ok = {}
file_name = "a.txt"
"#,
    );
    write_file(
        &root,
        "scripts/bad_fg_cached/cached/body.rs",
        "pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> { cx.db.m()?; Ok(Output { file: FileAnswer::text(\"a.txt\", \"text/plain\", \"hi\".into()) }) }\n",
    );
    let (ok, out) = kumi(&root, &["check"]);
    assert!(!ok && out.contains("E015") && out.contains("must be an `INSERT`") && out.contains("HTML, live, and cached pages may not declare write"), "{out}");
    let _ = std::fs::remove_dir_all(root.join("scripts/bad_fg_upd"));
    let _ = std::fs::remove_dir_all(root.join("scripts/bad_fg_cached"));

    // Verify FileAnswer::header refuses non-`x-` headers and CRLF values.
    let rule = kumi_rt::files::Answers { types: &["text/plain"], max_bytes: 1024 };
    assert!(kumi_rt::files::check_answer(&rule, &kumi_rt::files::FileAnswer::text("a.txt", "text/plain", "ok".into()).header("x-row-count", "42")).is_ok());
    assert!(kumi_rt::files::check_answer(&rule, &kumi_rt::files::FileAnswer::text("a.txt", "text/plain", "ok".into()).header("set-cookie", "a=b")).is_err());
    assert!(kumi_rt::files::check_answer(&rule, &kumi_rt::files::FileAnswer::text("a.txt", "text/plain", "ok".into()).header("x-bad", "a\r\nb")).is_err());

    drop(srv);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn upload_only_app_needs_no_store_and_accepts_raw_file_body() {
    let root = tmp("rest_api_raw_file_upload_only");
    let _ = std::fs::remove_dir_all(&root);
    write_file(&root, "kumi.toml", "name = \"importer\"\n");
    write_file(&root, "schema.sql", "CREATE TABLE items (id INTEGER PRIMARY KEY, list_id INTEGER NOT NULL, val TEXT NOT NULL);\n");
    write_file(
        &root,
        "scripts/lists/import/spec.toml",
        r#"kind = "action"
route = "POST /v1/lists/:id/import"
actor = "public"

[input]
id = { type = "int", min = 1 }
dry_run = "bool?"
items = { type = "list:text", max_items = 20, max = 64 }
file = { type = "file?", max_bytes = 256, accept = ["text/csv", "text/plain"] }

[output]
source = "text"
count = "int"
dry_run = "bool"
is_raw = "bool"
file_name = "text?"

[errors]
empty = 400

[effects]
write = ["items"]

[query.add]
sql = "INSERT INTO items (list_id, val) VALUES (:list_id, :val)"
args = { list_id = "int", val = "text" }
returns = "exec"

[[example]]
name = "imports from uploaded CSV file"
input = { id = 7, file = { name = "a.csv", type = "text/csv", text = "cvr\n10000001\n10000002\n" } }
ok = { source = "file", count = 2, dry_run = false, is_raw = false, file_name = "a.csv" }
db = [{ sql = "SELECT COUNT(*) FROM items WHERE list_id = 7", is = 2 }]

[[example]]
name = "imports from raw CSV body"
input = { id = 7, file = { raw = true, type = "text/csv", text = "cvr\n10000004\n" } }
ok = { source = "file", count = 1, dry_run = false, is_raw = true, file_name = "upload" }
db = [{ sql = "SELECT COUNT(*) FROM items WHERE list_id = 7", is = 1 }]

[[example]]
name = "imports from JSON list"
input = { id = 7, items = ["10000003"], dry_run = true }
ok = { source = "json", count = 1, dry_run = true, is_raw = false }
db = [{ sql = "SELECT COUNT(*) FROM items", is = 0 }]

[[example]]
name = "rejects empty import"
input = { id = 7 }
err = "empty"
"#,
    );
    write_file(
        &root,
        "scripts/lists/import/body.rs",
        r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let dry = input.dry_run.unwrap_or(false);
    if let Some(file) = input.file {
        let text = file.text(256).ok_or(Error::Empty)?;
        let mut count = 0i64;
        for line in text.lines().skip(1) {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if !dry {
                cx.db.add(input.id, trimmed)?;
            }
            count += 1;
        }
        return Ok(Output {
            source: "file".to_string(),
            count,
            dry_run: dry,
            is_raw: file.raw,
            file_name: Some(file.name),
        });
    }
    if input.items.is_empty() {
        return Err(Error::Empty);
    }
    let mut count = 0i64;
    for item in &input.items {
        if !dry {
            cx.db.add(input.id, item)?;
        }
        count += 1;
    }
    Ok(Output { source: "json".to_string(), count, dry_run: dry, is_raw: false, file_name: None })
}
"#,
    );

    let (ok, out) = kumi(&root, &["test", "--fresh"]);
    assert!(ok, "upload-only import tests failed:\n{out}");

    let bin = build_plain(&root);
    // Generated main.rs must NOT call declare_keeps(true) when no script has [effects] files = true.
    let gen_main = std::fs::read_to_string(root.join(".kumi/gen/main.rs")).unwrap();
    assert!(gen_main.contains("::kumi_rt::files::declare(FILES)"), "{gen_main}");
    assert!(!gen_main.contains("declare_keeps(true)"), "unexpected declare_keeps in upload-only app:\n{gen_main}");

    // Start without KUMI_FILES: server starts cleanly and creates no <db>.files directory.
    let db = root.join("live.db");
    let srv = LocalServer::start(&bin, &db, &[]);
    assert!(!root.join("live.db.files").exists(), "upload-only app should not create <db>.files");

    // 1. Raw `Content-Type: text/csv; charset=utf-8` body (including `%` that would break form-urlencoded).
    let csv = "cvr,note\n10000001,50% off\n10000002,plain\n";
    let resp = http_raw(
        srv.port,
        &format!(
            "POST /v1/lists/7/import?dry_run=true HTTP/1.1\r\nHost: 127.0.0.1\r\nAccept: application/json\r\nContent-Type: text/csv; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{csv}",
            csv.len()
        ),
    );
    assert!(
        resp.starts_with("HTTP/1.1 200 ")
            && resp.contains("\"source\":\"file\"")
            && resp.contains("\"count\":2")
            && resp.contains("\"dry_run\":true")
            && resp.contains("\"is_raw\":true")
            && resp.contains("\"file_name\":\"upload\""),
        "{resp}"
    );

    // 1b. Multipart upload literally named "upload" has `file.raw == false` so scripts can distinguish it from a raw body.
    let boundary = "----kumi-raw-test-boundary";
    let mp_body = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"upload\"\r\nContent-Type: text/csv\r\n\r\n{csv}\r\n--{boundary}--\r\n"
    );
    let resp_mp = http_raw(
        srv.port,
        &format!(
            "POST /v1/lists/7/import?dry_run=true HTTP/1.1\r\nHost: 127.0.0.1\r\nAccept: application/json\r\nContent-Type: multipart/form-data; boundary={boundary}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{mp_body}",
            mp_body.len()
        ),
    );
    assert!(
        resp_mp.starts_with("HTTP/1.1 200 ")
            && resp_mp.contains("\"source\":\"file\"")
            && resp_mp.contains("\"count\":2")
            && resp_mp.contains("\"is_raw\":false")
            && resp_mp.contains("\"file_name\":\"upload\""),
        "{resp_mp}"
    );

    // 1c. Live JSON file upload cannot spoof `raw: true`.
    let b64_csv = kumi_rt::files::base64_encode(csv.as_bytes());
    let json_file = format!(r#"{{"dry_run":true,"file":{{"name":"upload","type":"text/csv","base64":"{b64_csv}","raw":true}}}}"#);
    let resp_jfile = http_raw(
        srv.port,
        &format!(
            "POST /v1/lists/7/import HTTP/1.1\r\nHost: 127.0.0.1\r\nAccept: application/json\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{json_file}",
            json_file.len()
        ),
    );
    assert!(
        resp_jfile.starts_with("HTTP/1.1 200 ")
            && resp_jfile.contains("\"source\":\"file\"")
            && resp_jfile.contains("\"is_raw\":false")
            && resp_jfile.contains("\"file_name\":\"upload\""),
        "{resp_jfile}"
    );

    // 2. Raw `text/csv` actually writes rows when dry_run is absent.
    let resp_write = http_raw(
        srv.port,
        &format!(
            "POST /v1/lists/7/import HTTP/1.1\r\nHost: 127.0.0.1\r\nAccept: application/json\r\nContent-Type: text/csv\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{csv}",
            csv.len()
        ),
    );
    assert!(resp_write.starts_with("HTTP/1.1 200 ") && resp_write.contains("\"count\":2") && resp_write.contains("\"dry_run\":false"), "{resp_write}");

    // 3. Same route still accepts JSON normally.
    let json_body = r#"{"items":["20000001","20000002","20000003"]}"#;
    let resp_json = http_raw(
        srv.port,
        &format!(
            "POST /v1/lists/7/import HTTP/1.1\r\nHost: 127.0.0.1\r\nAccept: application/json\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{json_body}",
            json_body.len()
        ),
    );
    assert!(resp_json.starts_with("HTTP/1.1 200 ") && resp_json.contains("\"source\":\"json\"") && resp_json.contains("\"count\":3"), "{resp_json}");

    // 4. Disallowed raw Content-Type is rejected by `accept` (422).
    let pdf = b"%PDF-1.4\nhello\n";
    let resp_pdf = http_raw(
        srv.port,
        &format!(
            "POST /v1/lists/7/import HTTP/1.1\r\nHost: 127.0.0.1\r\nAccept: application/json\r\nContent-Type: application/pdf\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            pdf.len(),
            std::str::from_utf8(pdf).unwrap()
        ),
    );
    assert!(resp_pdf.starts_with("HTTP/1.1 422 ") && resp_pdf.contains("application/pdf"), "{resp_pdf}");

    // 5. Raw body over `max_bytes` (256) is rejected (422).
    let big = format!("cvr\n{}\n", "9".repeat(300));
    let resp_big = http_raw(
        srv.port,
        &format!(
            "POST /v1/lists/7/import HTTP/1.1\r\nHost: 127.0.0.1\r\nAccept: application/json\r\nContent-Type: text/csv\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{big}",
            big.len()
        ),
    );
    assert!(resp_big.starts_with("HTTP/1.1 422 ") && resp_big.contains("256"), "{resp_big}");

    // 6. Spoofed `text/csv` carrying PDF magic bytes is caught by byte sniffing and rejected (422).
    let resp_spoof = http_raw(
        srv.port,
        &format!(
            "POST /v1/lists/7/import HTTP/1.1\r\nHost: 127.0.0.1\r\nAccept: application/json\r\nContent-Type: text/csv\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            pdf.len(),
            std::str::from_utf8(pdf).unwrap()
        ),
    );
    assert!(resp_spoof.starts_with("HTTP/1.1 422 ") && resp_spoof.contains("application/pdf"), "{resp_spoof}");

    drop(srv);
    let _ = std::fs::remove_dir_all(&root);
}

fn b64url(bytes: &[u8]) -> String {
    kumi_rt::files::base64_encode(bytes).replace('+', "-").replace('/', "_").trim_end_matches('=').to_string()
}

/// Generate a fresh RSA-2048 keypair via `openssl` and sign an RS256 JWT with `exp = now + 3600`,
/// returning `(jwks_json, signed_jwt)`.
fn mint_test_rs256_jwt(dir: &Path, kid: &str, issuer: &str, audience: &str, sub: &str) -> (String, String) {
    let key_path = dir.join("rsa.pem");
    let st = Command::new("openssl")
        .args(["genpkey", "-algorithm", "RSA", "-pkeyopt", "rsa_keygen_bits:2048", "-out", key_path.to_str().unwrap()])
        .output()
        .expect("openssl genpkey");
    assert!(st.status.success(), "openssl genpkey failed: {}", String::from_utf8_lossy(&st.stderr));

    // Extract modulus hex via `openssl rsa -modulus -noout`.
    let mod_out = Command::new("openssl").args(["rsa", "-in", key_path.to_str().unwrap(), "-modulus", "-noout"]).output().expect("openssl modulus");
    assert!(mod_out.status.success());
    let mod_str = String::from_utf8(mod_out.stdout).unwrap();
    let hex = mod_str.trim().strip_prefix("Modulus=").expect("Modulus= prefix");
    let mut n_bytes = Vec::with_capacity(hex.len() / 2);
    for i in (0..hex.len()).step_by(2) {
        n_bytes.push(u8::from_str_radix(&hex[i..i + 2], 16).unwrap());
    }
    let jwks = format!(r#"{{"keys":[{{"kty":"RSA","use":"sig","alg":"RS256","kid":"{kid}","n":"{}","e":"AQAB"}}]}}"#, b64url(&n_bytes));

    let now_sec = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64;
    let header = format!(r#"{{"alg":"RS256","typ":"JWT","kid":"{kid}"}}"#);
    let payload = format!(r#"{{"sub":"{sub}","iss":"{issuer}","aud":"{audience}","role":"member","exp":{}}}"#, now_sec + 3600);
    let signing_input = format!("{}.{}", b64url(header.as_bytes()), b64url(payload.as_bytes()));
    let msg_path = dir.join("jwt.in");
    std::fs::write(&msg_path, signing_input.as_bytes()).unwrap();
    let sig_out =
        Command::new("openssl").args(["dgst", "-sha256", "-sign", key_path.to_str().unwrap(), msg_path.to_str().unwrap()]).output().expect("openssl sign");
    assert!(sig_out.status.success(), "openssl sign failed: {}", String::from_utf8_lossy(&sig_out.stderr));
    let jwt = format!("{signing_input}.{}", b64url(&sig_out.stdout));
    (jwks, jwt)
}

#[test]
fn jwt_jwks_cors_custom_401_and_cached_http_page() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    let root = tmp("rest_api_jwt_cors_401_cache");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();

    let issuer = "https://auth.example.com";
    let audience = "https://api.example.com";
    let (jwks_json, valid_jwt) = mint_test_rs256_jwt(&root, "key-2026", issuer, audience, "user_oauth_42");
    let api_key_raw = "kumi_test_api_key_9999";
    let api_key_hash = kumi_rt::sha::sha256_hex(api_key_raw);

    // Local mock server serving both `/.well-known/jwks.json` and `/meta.json`, counting requests to `/meta.json`.
    let up = TcpListener::bind("127.0.0.1:0").unwrap();
    let up_port = up.local_addr().unwrap().port();
    let meta_hits = Arc::new(AtomicUsize::new(0));
    let meta_hits_srv = Arc::clone(&meta_hits);
    let jwks_srv = jwks_json.clone();
    let up_handle = std::thread::spawn(move || {
        for mut stream in up.incoming().flatten() {
            let mut buf = [0u8; 2048];
            let n = stream.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]);
            if req.contains("quit=1") {
                let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok");
                break;
            }
            let body = if req.contains("GET /.well-known/jwks.json") {
                jwks_srv.clone()
            } else if req.contains("GET /meta.json") {
                let hit = meta_hits_srv.fetch_add(1, Ordering::SeqCst) + 1;
                format!(r#"{{"issuer":"https://auth.example.com","hits":{hit}}}"#)
            } else {
                r#"{"ok":true}"#.to_string()
            };
            let resp = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            let _ = stream.write_all(resp.as_bytes());
        }
    });

    write_file(
        &root,
        "kumi.toml",
        r#"name = "mcp_api"

[api_keys]
query = "SELECT user_id, role FROM api_keys WHERE key_hash = :key_hash"
header = "x-api-key"

[jwt]
jwks_url_env = "TEST_JWKS_URL"
issuer_env = "TEST_JWT_ISSUER"
audience = "https://api.example.com"
role_claim = "role"
resource_metadata = "/.well-known/oauth-protected-resource"
"#,
    );
    write_file(&root, "schema.sql", "CREATE TABLE api_keys (id INTEGER PRIMARY KEY, user_id INTEGER NOT NULL, role TEXT NOT NULL, key_hash TEXT NOT NULL);\n");

    // 1. Public MCP action with custom JSON-RPC 401 body and full CORS policy.
    write_file(
        &root,
        "scripts/mcp/call/spec.toml",
        r#"kind = "action"
route = "POST /mcp"
actor = "public"
cors = { origins = "*", headers = ["accept", "mcp-session-id", "mcp-protocol-version"], max_age = 86400 }

[input]
method = { type = "text", max = 64 }

[output]
who = "text"
role = "text"
method = "text"

[errors]
unauthorized = { status = 401, json = true }

[[example]]
name = "unauthenticated returns JSON-RPC 401"
input = { method = "tools/list" }
err = "unauthorized"

[[example]]
name = "authenticated returns caller"
actor = { sub = "user_oauth_42", role = "member" }
input = { method = "tools/list" }
ok = { who = "user_oauth_42", role = "member", method = "tools/list" }
"#,
    );
    write_file(
        &root,
        "scripts/mcp/call/body.rs",
        r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let Some(actor) = &cx.actor else {
        let body = Json::object(&[
            ("jsonrpc", Json::str("2.0")),
            ("error", Json::object(&[("code", Json::Int(-32001)), ("message", Json::str("Unauthorized"))])),
        ])
        .to_text();
        return Err(Error::Unauthorized(body));
    };
    let who = if actor.sub.is_empty() { actor.id.to_string() } else { actor.sub.clone() };
    Ok(Output { who, role: actor.role.clone(), method: input.method })
}
"#,
    );

    // 2. Actor-gated JSON page to verify built-in 401 also gets WWW-Authenticate and accepts JWT.
    write_file(
        &root,
        "scripts/me/show/spec.toml",
        r#"kind = "page"
route = "GET /v1/me"
actor = "user"
format = "json"

[output]
sub = "text"
role = "text"

[[example]]
name = "returns signed-in sub"
actor = { sub = "user_1", role = "member" }
ok = { sub = "user_1", role = "member" }
"#,
    );
    write_file(
        &root,
        "scripts/me/show/body.rs",
        r#"pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> {
    Ok(Output { sub: cx.actor.sub.clone(), role: cx.actor.role.clone() })
}
"#,
    );

    // 3. TTL-only cached JSON page with waited HTTP GET.
    write_file(
        &root,
        "scripts/meta/auth/spec.toml",
        r#"kind = "page"
route = "GET /.well-known/oauth-authorization-server"
actor = "public"
format = "json"
cache = { until = "hour", watch = false }

[output]
issuer = "text"
hits = "int"

[effects]
http = [{ host = "127.0.0.1", answer = { status = 200, body = '{"issuer":"https://auth.example.com","hits":1}' } }]

[[example]]
name = "fetches upstream metadata"
ok = { issuer = "https://auth.example.com", hits = 1 }
"#,
    );
    write_file(
        &root,
        "scripts/meta/auth/body.rs",
        &format!(
            r#"pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> {{
    let ans = cx.http.get("http://127.0.0.1:{up_port}/meta.json");
    let issuer = ans.text("issuer").unwrap_or_default();
    let hits = ans.int("hits").unwrap_or(0);
    Ok(Output {{ issuer, hits }})
}}
"#
        ),
    );

    let (ok, out) = kumi(&root, &["test", "--fresh"]);
    assert!(ok, "jwt/cors/401/cached-http tests failed:\n{out}");

    let bin = build_plain(&root);
    let db = root.join("live.db");
    let jwks_url = format!("http://127.0.0.1:{up_port}/.well-known/jwks.json");
    let srv = LocalServer::start(&bin, &db, &[("TEST_JWKS_URL", &jwks_url), ("TEST_JWT_ISSUER", issuer)]);

    // A. CORS preflight on /mcp: includes custom headers, auto `x-api-key`, and `max-age: 86400`.
    let pre = http_raw(
        srv.port,
        "OPTIONS /mcp HTTP/1.1\r\nHost: api.example.com\r\nOrigin: https://claude.ai\r\nAccess-Control-Request-Method: POST\r\nConnection: close\r\n\r\n",
    );
    let pre_low = pre.to_ascii_lowercase();
    assert!(
        pre.starts_with("HTTP/1.1 204 ")
            && pre_low.contains("access-control-allow-origin: *")
            && pre_low.contains("access-control-max-age: 86400")
            && pre_low.contains("x-api-key")
            && pre_low.contains("mcp-session-id")
            && pre_low.contains("mcp-protocol-version")
            && pre_low.contains("accept"),
        "unexpected CORS preflight:\n{pre}"
    );

    // B. Unauthenticated POST /mcp: custom JSON-RPC 401 + dynamic RFC 9728 WWW-Authenticate header.
    let req_body = r#"{"method":"tools/list"}"#;
    let r_unauth = http_raw(
        srv.port,
        &format!(
            "POST /mcp HTTP/1.1\r\nHost: api.example.com\r\nContent-Type: application/json\r\nAccept: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{req_body}",
            req_body.len()
        ),
    );
    assert!(
        r_unauth.starts_with("HTTP/1.1 401 ")
            && r_unauth.contains(r#""code":-32001"#)
            && r_unauth
                .to_ascii_lowercase()
                .contains(r#"www-authenticate: bearer resource_metadata="https://api.example.com/.well-known/oauth-protected-resource""#),
        "unexpected unauth /mcp response:\n{r_unauth}"
    );

    // Seed an API key row so we can verify [jwt] + [api_keys] coexistence.
    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.execute("INSERT INTO api_keys (id, user_id, role, key_hash) VALUES (1, 77, 'api', ?1)", [&api_key_hash]).unwrap();
    drop(conn);

    // C. Authenticated POST /mcp with real RS256 Bearer JWT verified via live JWKS server.
    let r_jwt = http_raw(
        srv.port,
        &format!(
            "POST /mcp HTTP/1.1\r\nHost: api.example.com\r\nAuthorization: Bearer {valid_jwt}\r\nContent-Type: application/json\r\nAccept: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{req_body}",
            req_body.len()
        ),
    );
    assert!(r_jwt.starts_with("HTTP/1.1 200 ") && r_jwt.contains(r#""who":"user_oauth_42""#) && r_jwt.contains(r#""role":"member""#), "{r_jwt}");

    // D. Authenticated POST /mcp with x-api-key coexists cleanly with [jwt].
    let r_key = http_raw(
        srv.port,
        &format!(
            "POST /mcp HTTP/1.1\r\nHost: api.example.com\r\nx-api-key: {api_key_raw}\r\nContent-Type: application/json\r\nAccept: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{req_body}",
            req_body.len()
        ),
    );
    assert!(r_key.starts_with("HTTP/1.1 200 ") && r_key.contains(r#""who":"77""#) && r_key.contains(r#""role":"api""#), "{r_key}");

    // E. Tampered JWT (both non-canonical tail and flipped middle byte) fails closed with 401 + WWW-Authenticate.
    let mut bad_bytes = valid_jwt.as_bytes().to_vec();
    let mid = bad_bytes.len() - 20;
    bad_bytes[mid] = if bad_bytes[mid] == b'A' { b'B' } else { b'A' };
    let bad_jwt = String::from_utf8(bad_bytes).unwrap();
    let r_bad = http_raw(
        srv.port,
        &format!("GET /v1/me HTTP/1.1\r\nHost: api.example.com\r\nAuthorization: Bearer {bad_jwt}\r\nAccept: application/json\r\nConnection: close\r\n\r\n"),
    );
    assert!(
        r_bad.starts_with("HTTP/1.1 401 ")
            && r_bad
                .to_ascii_lowercase()
                .contains(r#"www-authenticate: bearer resource_metadata="https://api.example.com/.well-known/oauth-protected-resource""#),
        "{r_bad}"
    );
    let r_me = http_raw(
        srv.port,
        &format!("GET /v1/me HTTP/1.1\r\nHost: api.example.com\r\nAuthorization: Bearer {valid_jwt}\r\nAccept: application/json\r\nConnection: close\r\n\r\n"),
    );
    assert!(r_me.starts_with("HTTP/1.1 200 ") && r_me.contains(r#""sub":"user_oauth_42""#), "{r_me}");

    // F. TTL-only cached HTTP JSON page hits upstream only once across two GETs.
    let m1 = http_raw(srv.port, "GET /.well-known/oauth-authorization-server HTTP/1.1\r\nHost: api.example.com\r\nConnection: close\r\n\r\n");
    let m2 = http_raw(srv.port, "GET /.well-known/oauth-authorization-server HTTP/1.1\r\nHost: api.example.com\r\nConnection: close\r\n\r\n");
    assert!(m1.starts_with("HTTP/1.1 200 ") && m1.contains(r#""hits":1"#), "{m1}");
    assert!(m2.starts_with("HTTP/1.1 200 ") && m2.contains(r#""hits":1"#), "{m2}");
    assert_eq!(meta_hits.load(Ordering::SeqCst), 1, "TTL-only cached HTTP page should only call upstream once");

    // G. Dynamic `unauthorized = { status = 401, json = true }` on non-public route is refused with E018.
    write_file(
        &root,
        "scripts/bad_401/check/spec.toml",
        r#"kind = "action"
route = "POST /bad-401"
actor = "user"
[output]
ok = "bool"
[errors]
unauthorized = { status = 401, json = true }
[[example]]
name = "ok"
ok = { ok = true }
"#,
    );
    write_file(&root, "scripts/bad_401/check/body.rs", "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> { Ok(Output { ok: true }) }\n");
    let (ok, out) = kumi(&root, &["check"]);
    assert!(!ok && out.contains("E018") && out.contains("actor = \"public\""), "{out}");

    drop(srv);
    let _ = http_raw(up_port, "GET /?quit=1 HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n");
    let _ = up_handle.join();
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn jwt_skip_query_generic_helper_isolation_and_payload_bool() {
    let root = tmp("jwt_skip_query_interp_generics_bool");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();

    let issuer = "https://auth.example.com";
    let audience = "https://api.example.com";
    let (jwks_json, locked_jwt) = mint_test_rs256_jwt(&root, "k-lock", issuer, audience, "user_locked_1");

    let up = TcpListener::bind("127.0.0.1:0").unwrap();
    let up_port = up.local_addr().unwrap().port();
    let jwks_srv = jwks_json.clone();
    let up_handle = std::thread::spawn(move || {
        for mut stream in up.incoming().flatten() {
            let mut buf = [0u8; 2048];
            let n = stream.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]);
            if req.contains("quit=1") {
                let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok");
                break;
            }
            let resp =
                format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{jwks_srv}", jwks_srv.len());
            let _ = stream.write_all(resp.as_bytes());
        }
    });

    write_file(
        &root,
        "kumi.toml",
        r#"name = "lockout_app"

[jwt]
jwks_url_env = "TEST_JWKS_URL"
issuer_env = "TEST_JWT_ISSUER"
audience = "https://api.example.com"
role = "user"
role_claim = "role"
query = "SELECT user_id, role FROM users WHERE user_id = :sub AND locked = 0"
"#,
    );
    write_file(&root, "schema.sql", "CREATE TABLE users (user_id TEXT PRIMARY KEY, role TEXT NOT NULL, locked INTEGER NOT NULL DEFAULT 0);\n");
    // Helper module containing BOTH a normal function and generic items: scripts that only call
    // `label_lock` must still run in the fast interpreter without skipping the whole module.
    write_file(
        &root,
        "helpers/util.rs",
        r#"pub struct Boxed<T>(pub T);

impl<T> Boxed<T> {
    pub fn into_inner(self) -> T {
        self.0
    }
}

pub fn pick_first<T: Clone>(items: &[T]) -> Option<T> {
    items.first().cloned()
}

pub fn label_lock(locked: bool) -> String {
    if locked { "locked".to_string() } else { "active".to_string() }
}
"#,
    );
    // Normal route: `[jwt].query` rejects locked users with 401.
    write_file(
        &root,
        "scripts/me/show/spec.toml",
        r#"kind = "page"
route = "GET /v1/me"
actor = "user"
format = "json"

[output]
sub = "text"

[[example]]
name = "returns sub"
actor = { sub = "user_active_1", role = "member" }
ok = { sub = "user_active_1" }
"#,
    );
    write_file(
        &root,
        "scripts/me/show/body.rs",
        "pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> { Ok(Output { sub: cx.actor.sub.clone() }) }\n",
    );

    // Claim-only JWT route (`jwt_skip_query = true`): verifies RS256 JWKS/iss/aud/exp and populates
    // `cx.actor.sub` without running `[jwt].query`, so locked users can read their own lockout state.
    write_file(
        &root,
        "scripts/me/lockout/spec.toml",
        r#"kind = "page"
route = "GET /v1/lockout"
actor = "user"
format = "json"
jwt_skip_query = true

[output]
sub = "text"
role = "text"
locked = "bool"
state = "text"

[effects]
read = ["users"]

[query.by_sub]
sql = "SELECT locked FROM users WHERE user_id = :sub"
args = { sub = "text" }
returns = "one?"

[[example]]
name = "reports lockout state using non-generic helper"
seed = "INSERT INTO users (user_id, role, locked) VALUES ('user_locked_1', 'member', 1);"
actor = { sub = "user_locked_1", role = "member" }
ok = { sub = "user_locked_1", role = "member", locked = true, state = "locked" }
"#,
    );
    write_file(
        &root,
        "scripts/me/lockout/body.rs",
        r#"pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> {
    let locked = cx.db.by_sub(&cx.actor.sub)?.is_some_and(|r| r.locked != 0);
    let state = helpers::util::label_lock(locked);
    Ok(Output { sub: cx.actor.sub.clone(), role: cx.actor.role.clone(), locked, state })
}
"#,
    );

    // Webhook action using `cx.payload.bool(...)`, `cx.secrets.hmac_sha256_base64`, and
    // `cx.secrets.hmac_sha256_base64_key` in both engines.
    write_file(
        &root,
        "scripts/hooks/sync/spec.toml",
        r#"kind = "action"
route = "POST /hooks/sync"
actor = "public"

[webhook]
scheme = "none"

[effects]
secrets = ["RAW_SIGNING_KEY", "BLOB_KEY_B64"]

[output]
active = "bool"
nested = "bool"
raw_sig = "text"
b64_sig = "text"

[[example]]
name = "reads bool alias on payload and signs with base64 HMAC helpers"
payload = '{"data":{"active":true,"meta":{"ok":false}}}'
secrets = { RAW_SIGNING_KEY = "Jefe", BLOB_KEY_B64 = "SmVmZQ==" }
ok = { active = true, nested = false, raw_sig = "W9zBRr9gdU5qBCQmCJV1x1oAPwidJzmDnexYuWTsOEM=", b64_sig = "W9zBRr9gdU5qBCQmCJV1x1oAPwidJzmDnexYuWTsOEM=" }
"#,
    );
    write_file(
        &root,
        "scripts/hooks/sync/body.rs",
        r#"pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> {
    let active = cx.payload.bool("data.active").unwrap_or(false);
    let nested = cx.payload.bool("data.meta.ok").unwrap_or(true);
    let msg = "what do ya want for nothing?";
    let raw_sig = cx.secrets.hmac_sha256_base64("RAW_SIGNING_KEY", msg).unwrap_or_else(String::new);
    let b64_sig = cx.secrets.hmac_sha256_base64_key("BLOB_KEY_B64", msg).unwrap_or_else(String::new);
    Ok(Output { active, nested, raw_sig, b64_sig })
}
"#,
    );

    // Both engines agree with ZERO scripts skipped despite generic items in `helpers/util.rs`.
    let (ok, eng) = kumi(&root, &["engines", "--json"]);
    assert!(ok, "kumi engines failed:\n{eng}");
    assert!(eng.contains("\"different\":[]") && eng.contains("\"not_run\":[]"), "expected 0 diffs and 0 skipped scripts:\n{eng}");

    // Live server: verify locked user is blocked on /v1/me (401), allowed on /v1/lockout (200),
    // and forged JWT is still refused on /v1/lockout (401).
    let bin = build_plain(&root);
    let db = root.join("live.db");
    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.execute_batch(
        "CREATE TABLE users (user_id TEXT PRIMARY KEY, role TEXT NOT NULL, locked INTEGER NOT NULL DEFAULT 0);
         INSERT INTO users (user_id, role, locked) VALUES ('user_locked_1', 'member', 1);",
    )
    .unwrap();
    drop(conn);
    let jwks_url = format!("http://127.0.0.1:{up_port}/.well-known/jwks.json");
    let mut srv = LocalServer::start(&bin, &db, &[("TEST_JWKS_URL", &jwks_url), ("TEST_JWT_ISSUER", issuer), ("KUMI_BASELINE", "schema.sql")]);

    let r_me = http_raw(
        srv.port,
        &format!("GET /v1/me HTTP/1.1\r\nHost: api.example.com\r\nAuthorization: Bearer {locked_jwt}\r\nAccept: application/json\r\nConnection: close\r\n\r\n"),
    );
    if !r_me.starts_with("HTTP/1.1 401 ") {
        let mut err_buf = String::new();
        let _ = srv.child.kill();
        if let Some(mut se) = srv.child.stderr.take() {
            let _ = se.read_to_string(&mut err_buf);
        }
        panic!("locked user must be rejected on normal [jwt].query route:\nr_me={r_me:?}\nstderr:\n{err_buf}");
    }

    let r_lock = http_raw(
        srv.port,
        &format!(
            "GET /v1/lockout HTTP/1.1\r\nHost: api.example.com\r\nAuthorization: Bearer {locked_jwt}\r\nAccept: application/json\r\nConnection: close\r\n\r\n"
        ),
    );
    assert!(
        r_lock.starts_with("HTTP/1.1 200 ")
            && r_lock.contains(r#""sub":"user_locked_1""#)
            && r_lock.contains(r#""role":"member""#)
            && r_lock.contains(r#""locked":true"#)
            && r_lock.contains(r#""state":"locked""#),
        "jwt_skip_query route must allow valid JWT and populate cx.actor.sub:\n{r_lock}"
    );

    let mut bad_bytes = locked_jwt.as_bytes().to_vec();
    let mid = bad_bytes.len() - 20;
    bad_bytes[mid] = if bad_bytes[mid] == b'A' { b'B' } else { b'A' };
    let bad_jwt = String::from_utf8(bad_bytes).unwrap();
    let r_forged = http_raw(
        srv.port,
        &format!(
            "GET /v1/lockout HTTP/1.1\r\nHost: api.example.com\r\nAuthorization: Bearer {bad_jwt}\r\nAccept: application/json\r\nConnection: close\r\n\r\n"
        ),
    );
    assert!(r_forged.starts_with("HTTP/1.1 401 "), "forged JWT must still fail closed on jwt_skip_query route:\n{r_forged}");

    drop(srv);
    let _ = http_raw(up_port, "GET /?quit=1 HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n");
    let _ = up_handle.join();
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn helper_qualified_unit_enum_self_and_imported_patterns_match_in_both_engines() {
    let root = tmp("helper-enum-parity");
    write_file(&root, "kumi.toml", "name = \"acl_app\"\nformat = 1\ndatabase = \"sqlite\"\nschema = \"schema.sql\"\n");
    write_file(&root, "schema.sql", "CREATE TABLE items (id INTEGER PRIMARY KEY);\n");
    write_file(
        &root,
        "helpers/acl.rs",
        r#"#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum AccessLevel {
    None,
    View,
    Edit,
    Manage,
}

impl AccessLevel {
    pub fn from_str(raw: &str) -> Self {
        match raw {
            "view" => Self::View,
            "edit" => Self::Edit,
            "manage" => Self::Manage,
            _ => Self::None,
        }
    }

    pub fn can_edit(self) -> bool {
        self >= Self::Edit
    }
}
"#,
    );
    write_file(
        &root,
        "helpers/guard.rs",
        r#"use super::acl::AccessLevel;

pub fn effective(raw: &str) -> AccessLevel {
    let lvl = AccessLevel::from_str(raw);
    if lvl == AccessLevel::None {
        AccessLevel::None
    } else {
        lvl
    }
}
"#,
    );
    write_file(
        &root,
        "scripts/access/check/spec.toml",
        r#"kind = "page"
route = "GET /v1/access"
actor = "public"
format = "json"

[input]
level = { type = "text", max = 32 }

[output]
label = "text"
is_none = "bool"
can_view = "bool"
can_edit = "bool"

[[example]]
name = "none level matches qualified helper enum pattern"
input = { level = "unknown" }
ok = { label = "none", is_none = true, can_view = false, can_edit = false }

[[example]]
name = "edit level passes ordering and method checks"
input = { level = "edit" }
ok = { label = "edit", is_none = false, can_view = true, can_edit = true }
"#,
    );
    write_file(
        &root,
        "scripts/access/check/body.rs",
        r#"pub fn run(_cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let lvl = helpers::guard::effective(&input.level);
    let label = match lvl {
        helpers::acl::AccessLevel::None => "none",
        helpers::acl::AccessLevel::View => "view",
        helpers::acl::AccessLevel::Edit => "edit",
        helpers::acl::AccessLevel::Manage => "manage",
    }
    .to_string();
    let is_none = lvl == helpers::acl::AccessLevel::None;
    let can_view = lvl >= helpers::acl::AccessLevel::View;
    let can_edit = lvl.can_edit();
    Ok(Output { label, is_none, can_view, can_edit })
}
"#,
    );

    let (ok, eng) = kumi(&root, &["engines", "--json"]);
    let _ = std::fs::remove_dir_all(&root);
    assert!(ok, "kumi engines failed:\n{eng}");
    assert!(
        eng.contains("\"scripts_identical\":1") && eng.contains("\"different\":[]") && eng.contains("\"not_run\":[]"),
        "expected 0 diffs and 0 skipped scripts for helper-qualified enum patterns:\n{eng}"
    );
}
