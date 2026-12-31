//! Integration tests for:
//! 1. Shared pure Rust helpers (`helpers/*.rs`) + cross-helper DAG + cycle & sandbox rejection.
//! 2. Local time & IANA time zone / DST helpers (`DateTime::in_tz`, `LocalDateTime`, `tz_offset_mins`) in script bodies.
//! 3. Wire parameter aliases (`param = "hub.mode"`) for dotted query/form parameters (Meta webhook verify).
//! 4. Counted GET redirects (`kind = "page"` with `redirect` + `effects.jobs`) vs non-redirecting page refusal.
//! 5. Compact preliminary interpreter output when >3 scripts are skipped.
use crate::pgkit;
use pgkit::*;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::time::Duration;

fn build_bin(dir: &std::path::Path, name: &str) -> PathBuf {
    let (ok, out) = kumi(dir, &["build"]);
    assert!(ok, "kumi build failed:\n{out}");
    let bin = dir.join(".kumi/dev").join(name);
    assert!(bin.is_file(), "expected built binary at {}:\n{out}", bin.display());
    bin
}

#[test]
fn shared_pure_helpers_and_timezone_in_bodies() {
    let dir = tmp("helpers-tz");
    let _ = std::fs::remove_dir_all(&dir);
    write(&dir, "kumi.toml", "name = \"helptz\"\n");
    write(&dir, "schema.sql", "CREATE TABLE items (id INTEGER PRIMARY KEY);\n");
    write(
        &dir,
        "helpers/format.rs",
        r#"pub fn kr(ore: i64) -> String {
    format!("{},{:02} kr.", ore / 100, (ore % 100).abs())
}
"#,
    );
    write(
        &dir,
        "helpers/invoice.rs",
        r#"pub fn label(ore: i64, now_ms: i64) -> String {
    let local = DateTime::from_ms(now_ms).in_tz("Europe/Copenhagen").unwrap_or_else(|| DateTime::from_ms(now_ms).in_offset(60));
    format!("{} ({})", helpers::format::kr(ore), local.format_ymd_hm())
}
"#,
    );
    script(
        &dir,
        "billing/quote",
        r#"kind = "action"
route = "POST /quote"
actor = "public"

[input]
ore = { type = "int", min = 0, max = 1000000 }

[output]
text = "text"
offset = "int"

[[example]]
name = "summer copenhagen time"
now = 1783685700000
input = { ore = 12550 }
ok = { text = "125,50 kr. (2026-07-10 14:15)", offset = 120 }

[[example]]
name = "winter copenhagen time"
now = 1768519800000
input = { ore = 500 }
ok = { text = "5,00 kr. (2026-01-16 00:30)", offset = 60 }
"#,
        r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let text = helpers::invoice::label(input.ore, cx.now);
    let offset = tz_offset_mins("Europe/Copenhagen", cx.now).unwrap_or(0);
    Ok(Output { text, offset })
}
"#,
    );

    let (ok, out) = kumi(&dir, &["test"]);
    assert!(ok, "kumi test failed:\n{out}");

    // Helper unit tests (`helpers/*_test.rs`) may call `.unwrap()` / `.expect()` without hitting E010.
    write(
        &dir,
        "helpers/format_test.rs",
        r#"#[test]
fn formats_kr() {
    let parsed: i64 = "12550".parse().expect("valid int");
    assert_eq!(helpers::format::kr(parsed), "125,50 kr.");
    assert_eq!(Some(1).unwrap(), 1);
}
"#,
    );
    let (ok_ut, out_ut) = kumi(&dir, &["test"]);
    assert!(ok_ut, "helper unit test with unwrap/expect failed:\n{out_ut}");

    // Production helper (`helpers/*.rs`) still rejects `.unwrap()` with E010.
    write(&dir, "helpers/panic_bad.rs", "pub fn boom(s: &str) -> i64 { s.parse().unwrap() }\n");
    let (ok_pb, out_pb) = kumi(&dir, &["check"]);
    assert!(!ok_pb && out_pb.contains("E010"), "expected E010 for unwrap in production helper:\n{out_pb}");
    let _ = std::fs::remove_file(dir.join("helpers/panic_bad.rs"));

    // Cycle across helpers must be rejected with E010.
    write(&dir, "helpers/a.rs", "pub fn f(x: i64) -> i64 { helpers::b::g(x) }\n");
    write(&dir, "helpers/b.rs", "pub fn g(x: i64) -> i64 { helpers::a::f(x) }\n");
    let (ok_cyc, out_cyc) = kumi(&dir, &["check"]);
    assert!(!ok_cyc && out_cyc.contains("E010") && out_cyc.contains("cycle"), "expected E010 cycle:\n{out_cyc}");
    let _ = std::fs::remove_file(dir.join("helpers/a.rs"));
    let _ = std::fs::remove_file(dir.join("helpers/b.rs"));

    // Impure helper (std::fs) must be rejected with E010.
    write(&dir, "helpers/bad.rs", "pub fn leak() -> String { std::fs::read_to_string(\"/etc/hosts\").unwrap_or_default() }\n");
    let (ok_bad, out_bad) = kumi(&dir, &["check"]);
    assert!(!ok_bad && out_bad.contains("E010"), "expected E010 for impure helper:\n{out_bad}");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn dotted_query_param_and_counted_redirect_page() {
    let dir = tmp("param-redir-jobs");
    let _ = std::fs::remove_dir_all(&dir);
    write(&dir, "kumi.toml", "name = \"hooklink\"\n");
    write(
        &dir,
        "schema.sql",
        r#"CREATE TABLE links (
    code TEXT PRIMARY KEY,
    url TEXT NOT NULL
);
CREATE TABLE clicks (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    code TEXT NOT NULL,
    ua TEXT NOT NULL
);
"#,
    );
    write(&dir, "seed.sql", "INSERT INTO links (code, url) VALUES ('go1', 'https://example.org/landing');\n");
    // Meta webhook GET verification with dotted query params returning plain text challenge.
    script(
        &dir,
        "hooks/meta_verify",
        r#"kind = "page"
route = "GET /webhooks/meta"
actor = "public"

[input]
hub_mode = { type = "text", param = "hub.mode", max = 64 }
hub_verify_token = { type = "text", param = "hub.verify_token", max = 128 }
hub_challenge = { type = "text", param = "hub.challenge", max = 128 }

[output]
file = { types = ["text/plain"], max_bytes = 4096 }

[[example]]
name = "valid meta challenge"
input = { hub_mode = "subscribe", hub_verify_token = "ok-token", hub_challenge = "987654" }
ok = {}
file_type = "text/plain"
file_text_contains = ["987654"]

[[example]]
name = "wrong token"
input = { hub_mode = "subscribe", hub_verify_token = "nope", hub_challenge = "987654" }
err = "forbidden"
"#,
        r#"pub fn run(_cx: &mut Cx, input: Input) -> Result<Output, Error> {
    if input.hub_mode != "subscribe" || input.hub_verify_token != "ok-token" {
        return Err(Error::Forbidden);
    }
    Ok(Output { file: FileAnswer::text("challenge.txt", "text/plain", input.hub_challenge) })
}
"#,
    );
    // Click recording job.
    script(
        &dir,
        "links/record_click",
        r#"kind = "job"

[input]
code = { type = "text", max = 64 }
ua = { type = "text", max = 200 }

[output]
ok = "bool"

[effects]
write = ["clicks"]

[query.insert_click]
sql = "INSERT INTO clicks (code, ua) VALUES (:code, :ua)"
args = { code = "text", ua = "text" }
returns = "exec"

[[example]]
name = "records click"
input = { code = "go1", ua = "TestAgent/1.0" }
ok = { ok = true }
"#,
        r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    cx.db.insert_click(&input.code, &input.ua)?;
    Ok(Output { ok: true })
}
"#,
    );
    // Action to create a short link so the live HTTP test can exercise `/l/:code` end-to-end.
    script(
        &dir,
        "links/create",
        r#"kind = "action"
route = "POST /links"
actor = "public"

[input]
code = { type = "text", max = 64 }
url = { type = "text", max = 300 }

[output]
ok = "bool"

[effects]
write = ["links"]

[query.insert_link]
sql = "INSERT INTO links (code, url) VALUES (:code, :url)"
args = { code = "text", url = "text" }
returns = "exec"

[[example]]
name = "creates link"
input = { code = "go2", url = "https://example.org/x" }
ok = { ok = true }
"#,
        r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    cx.db.insert_link(&input.code, &input.url)?;
    Ok(Output { ok: true })
}
"#,
    );
    // Counted short link: redirecting GET page queuing `links/record_click`.
    script(
        &dir,
        "links/go",
        r#"kind = "page"
route = "GET /l/:code"
actor = "public"
redirect = { to = "{url}", status = 302 }

[input]
code = { type = "text", max = 64 }

[output]
url = "text"

[effects]
read = ["links"]
jobs = ["links/record_click"]
request_meta = true

[query.find_link]
sql = "SELECT url FROM links WHERE code = :code"
args = { code = "text" }
returns = "one?"

[errors]
not_found = 404

[[example]]
name = "redirects and queues click"
seed = "INSERT INTO links (code, url) VALUES ('go1', 'https://example.org/landing');"
meta = { user_agent = "Mozilla/5.0" }
input = { code = "go1" }
ok = { url = "https://example.org/landing" }
jobs = 1

[[example]]
name = "missing code"
input = { code = "missing" }
err = "not_found"
"#,
        r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let Some(row) = cx.db.find_link(&input.code)? else {
        return Err(Error::NotFound);
    };
    cx.jobs.links_record_click(0, &input.code, &cx.meta.user_agent);
    Ok(Output { url: row.url })
}
"#,
    );

    let (ok, out) = kumi(&dir, &["test"]);
    assert!(ok, "kumi test failed:\n{out}");

    // Build and exercise live HTTP for BOTH dotted query params and counted 302 redirect.
    let bin = build_bin(&dir, "hooklink");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let db = dir.join("live.db");
    let mut child = std::process::Command::new(&bin)
        .env("KUMI_ADDR", format!("127.0.0.1:{port}"))
        .env("KUMI_DB", db.to_str().unwrap())
        .env("KUMI_SECRET", "test-secret-0123456789abcdef")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();

    // Wait for server to answer.
    let mut meta_resp = String::new();
    for _ in 0..40 {
        if let Ok(mut s) = std::net::TcpStream::connect(format!("127.0.0.1:{port}")) {
            let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
            let req = format!(
                "GET /webhooks/meta?hub.mode=subscribe&hub.verify_token=ok-token&hub.challenge=987654 HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
            );
            let _ = s.write_all(req.as_bytes());
            let _ = s.read_to_string(&mut meta_resp);
            if !meta_resp.is_empty() {
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(meta_resp.starts_with("HTTP/1.1 200"), "meta verify response:\n{meta_resp}");
    assert!(meta_resp.ends_with("\r\n\r\n987654"), "expected raw challenge body:\n{meta_resp}");

    // Create link `go1`, then hit `/l/go1` -> expect 302 Location: https://example.org/landing.
    {
        let body = r#"{"code":"go1","url":"https://example.org/landing"}"#;
        let mut s = std::net::TcpStream::connect(format!("127.0.0.1:{port}")).unwrap();
        let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
        let req = format!(
            "POST /links HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        s.write_all(req.as_bytes()).unwrap();
        let mut resp = String::new();
        s.read_to_string(&mut resp).unwrap();
        assert!(resp.starts_with("HTTP/1.1 200"), "POST /links failed:\n{resp}");
    }
    let mut redir_resp = String::new();
    {
        let mut s = std::net::TcpStream::connect(format!("127.0.0.1:{port}")).unwrap();
        let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
        let req = format!("GET /l/go1 HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nUser-Agent: CurlTest/1.0\r\nConnection: close\r\n\r\n");
        s.write_all(req.as_bytes()).unwrap();
        s.read_to_string(&mut redir_resp).unwrap();
    }
    let _ = child.kill();
    let _ = child.wait();
    assert!(redir_resp.starts_with("HTTP/1.1 302"), "expected 302 redirect:\n{redir_resp}");
    assert!(redir_resp.to_ascii_lowercase().contains("location: https://example.org/landing"), "missing Location:\n{redir_resp}");

    // Non-redirecting page with effects.jobs must STILL be rejected with E015.
    script(
        &dir,
        "links/bad_page",
        r#"kind = "page"
route = "GET /bad"
actor = "public"

[output]
ok = "bool"

[effects]
jobs = ["links/record_click"]

[[example]]
name = "ok"
input = {}
ok = { ok = true }
"#,
        "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> { Ok(Output { ok: true }) }\n",
    );
    write(&dir, "scripts/links/bad_page/view.html", "<p>bad</p>\n");
    let (ok_bad, out_bad) = kumi(&dir, &["check"]);
    assert!(!ok_bad && out_bad.contains("E015"), "expected E015 for non-redirecting page with jobs:\n{out_bad}");

    // Duplicate wire names must be rejected with E004.
    let _ = std::fs::remove_dir_all(dir.join("scripts/links/bad_page"));
    script(
        &dir,
        "hooks/dup",
        r#"kind = "page"
route = "GET /dup"
actor = "public"

[input]
a = { type = "text", param = "x.y", max = 20 }
b = { type = "text", param = "x.y", max = 20 }

[output]
ok = "bool"

[[example]]
name = "ok"
input = { a = "1", b = "2" }
ok = { ok = true }
"#,
        "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> { Ok(Output { ok: true }) }\n",
    );
    write(&dir, "scripts/hooks/dup/view.html", "<p>dup</p>\n");
    let (ok_dup, out_dup) = kumi(&dir, &["check"]);
    assert!(!ok_dup && out_dup.contains("E004"), "expected E004 for duplicate param:\n{out_dup}");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn preliminary_caps_not_run_noise() {
    let dir = tmp("prelim-cap");
    let _ = std::fs::remove_dir_all(&dir);
    write(&dir, "kumi.toml", "name = \"capapp\"\n");
    write(&dir, "schema.sql", "CREATE TABLE items (id INTEGER PRIMARY KEY);\n");
    write(&dir, "helpers/math.rs", "pub fn double(x: i64) -> i64 { x.saturating_mul(2) }\n");
    for i in 1..=5 {
        script(
            &dir,
            &format!("ops/s{i}"),
            &format!(
                r#"kind = "action"
route = "POST /s{i}"
actor = "public"

[input]
n = "int"

[output]
v = "int"

[[example]]
name = "ok"
input = {{ n = {i} }}
ok = {{ v = {} }}
"#,
                i * 2
            ),
            "pub fn run(_cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    Ok(Output { v: helpers::math::double(input.n) })\n}\n",
        );
    }
    let (ok, out) = kumi(&dir, &["test", "--fresh"]);
    assert!(ok, "kumi test failed:\n{out}");
    // If the preliminary interpreter finished before compiled tests, it must cap per-script lines at 3.
    let not_run_lines = out.lines().filter(|l| l.contains("was not run by kumi's interpreter:")).count();
    assert!(not_run_lines <= 3, "preliminary printed {not_run_lines} not-run lines (>3):\n{out}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn keyed_jobs_once_works_in_both_engines_and_deduplicates_in_db() {
    let dir = tmp("jobs-once");
    let _ = std::fs::remove_dir_all(&dir);
    write(&dir, "kumi.toml", "name = \"jobsonce\"\n");
    write(&dir, "schema.sql", "CREATE TABLE orders (id INTEGER PRIMARY KEY);\n");
    script(
        &dir,
        "billing/receipt",
        r#"kind = "job"

[input]
order_id = { type = "int", min = 1 }

[output]
ok = "bool"

[[example]]
name = "ok"
input = { order_id = 1 }
ok = { ok = true }
"#,
        "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> { Ok(Output { ok: true }) }\n",
    );
    script(
        &dir,
        "billing/complete",
        r#"kind = "action"
route = "POST /orders/:order_id/complete"
actor = "public"

[input]
order_id = { type = "int", min = 1 }

[output]
ok = "bool"

[effects]
jobs = ["billing/receipt"]

[[example]]
name = "deduplicates repeated once calls in same tx"
input = { order_id = 42 }
ok = { ok = true }
jobs = 1
db = [{ sql = "SELECT COUNT(*) FROM kumi_jobs WHERE script = 'billing/receipt'", is = 1 }]
"#,
        r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let key = format!("order:{}", input.order_id);
    cx.jobs.billing_receipt_once(0, &key, input.order_id);
    cx.jobs.billing_receipt_once(0, &key, input.order_id);
    Ok(Output { ok: true })
}
"#,
    );
    let (ok, out) = kumi(&dir, &["test", "--fresh"]);
    assert!(ok, "kumi test failed:\n{out}");
    assert!(!out.contains("E901"), "engines disagreed on _once job:\n{out}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn helpers_are_pruned_per_unit_and_keep_unrelated_shards_cached() {
    let dir = tmp("prune-helpers");
    let _ = std::fs::remove_dir_all(&dir);
    write(&dir, "kumi.toml", "name = \"pruneh\"\n");
    write(&dir, "schema.sql", "CREATE TABLE items (id INTEGER PRIMARY KEY);\n");
    // Transitive helper chain: a -> super::b and use super::{c, d::bump}; plus an unrelated `heavy` helper.
    write(&dir, "helpers/d.rs", "pub fn bump(x: i64) -> i64 { x.saturating_add(1) }\n");
    write(&dir, "helpers/c.rs", "pub fn twice(x: i64) -> i64 { x.saturating_mul(2) }\n");
    write(&dir, "helpers/b.rs", "use super::c::twice;\npub fn calc(x: i64) -> i64 { super::d::bump(twice(x)) }\n");
    write(&dir, "helpers/a.rs", "pub fn run_calc(x: i64) -> i64 { super::b::calc(x) }\n");
    write(&dir, "helpers/heavy.rs", "pub fn only_in_news(x: i64) -> i64 { x.saturating_add(100) }\n");
    script(
        &dir,
        "news/check",
        r#"kind = "action"
route = "POST /news/check"
actor = "public"
[input]
n = "int"
[output]
v = "int"
[[example]]
name = "uses heavy"
input = { n = 5 }
ok = { v = 105 }
"#,
        "pub fn run(_cx: &mut Cx, input: Input) -> Result<Output, Error> { Ok(Output { v: helpers::heavy::only_in_news(input.n) }) }\n",
    );
    script(
        &dir,
        "core/chain",
        r#"kind = "action"
route = "POST /core/chain"
actor = "public"
[input]
n = "int"
[output]
v = "int"
[[example]]
name = "uses transitive helpers a -> b -> {c, d}"
input = { n = 3 }
ok = { v = 7 }
"#,
        "pub fn run(_cx: &mut Cx, input: Input) -> Result<Output, Error> { Ok(Output { v: helpers::a::run_calc(input.n) }) }\n",
    );
    script(
        &dir,
        "core/plain",
        r#"kind = "action"
route = "POST /core/plain"
actor = "public"
[input]
n = "int"
[output]
v = "int"
[[example]]
name = "uses no helpers"
input = { n = 4 }
ok = { v = 4 }
"#,
        "pub fn run(_cx: &mut Cx, input: Input) -> Result<Output, Error> { Ok(Output { v: input.n }) }\n",
    );

    // Full test + check pass, including transitive helper chain a -> b -> {c, d}.
    let (ok, out) = kumi(&dir, &["test", "--fresh"]);
    assert!(ok, "kumi test failed:\n{out}");
    let (ok, out) = kumi(&dir, &["check"]);
    assert!(ok, "kumi check failed:\n{out}");

    // Verify generated code for `core/plain` links no helper crates, and `core/chain` links `a`..`d` but not `heavy`.
    let gen_plain = std::fs::read_to_string(dir.join(".kumi/gen/s_shard_core_plain_t.rs")).expect("plain gen");
    assert!(!gen_plain.contains("extern crate kumi_h_"), "plain script should link no helpers:\n{gen_plain}");
    let gen_chain = std::fs::read_to_string(dir.join(".kumi/gen/s_shard_core_chain_t.rs")).expect("chain gen");
    assert!(gen_chain.contains("extern crate kumi_h_a;") && gen_chain.contains("extern crate kumi_h_d;") && !gen_chain.contains("kumi_h_heavy"), "{gen_chain}");

    // Now break `helpers/heavy.rs` with a Rust type error: `kumi test core` must STILL pass
    // AND hit the cache with 0 units compiled!
    write(&dir, "helpers/heavy.rs", "pub fn only_in_news(x: i64) -> String { x }\n");
    let (ok, out) = kumi(&dir, &["test", "core"]);
    assert!(ok && out.contains("0 units compiled"), "unrelated shard `core` was invalidated or failed when `helpers/heavy.rs` changed:\n{out}");

    let _ = std::fs::remove_dir_all(&dir);
}
