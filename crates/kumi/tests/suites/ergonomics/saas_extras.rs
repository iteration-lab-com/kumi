//! Integration tests for flagship SaaS readiness capabilities:
//! 1. Nested/expanded static assets + root well-known files (`/favicon.ico`, `/robots.txt`, `/sitemap.xml`).
//! 2. `GET` redirects & custom 3xx status (`301`/`302`/`303`/`307`/`308`) including external URLs and safety refusal.
//! 3. Opt-in request metadata (`[effects] request_meta = true`, `cx.meta`, `[[example]] meta = { ... }`).
//! 4. Islands shared-file cache invalidation (`package.json`, `bun.lock`, `shared/`, `lib/`).
//! 5. `cx.http` extensions (`put_json`, `patch_json`, `delete`, `res.header()`, per-host `timeout_secs` & `max_bytes`).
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

fn header_val(headers: &str, name: &str) -> Option<String> {
    headers.lines().find_map(|l| l.split_once(':').filter(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.trim().to_string()))
}

#[test]
fn static_assets_nested_expanded_and_root_well_known() {
    let dir = tmp("saas-static");
    let _ = std::fs::remove_dir_all(&dir);
    write(&dir, "kumi.toml", "name = \"staticapp\"\n");
    write(&dir, "schema.sql", "CREATE TABLE items (id INTEGER PRIMARY KEY);\n");
    script(
        &dir,
        "home/index",
        r#"kind = "page"
route = "GET /"
actor = "public"

[output]
ok = "bool"

[[example]]
name = "ok"
input = {}
ok = { ok = true }
"#,
        "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> {\n    Ok(Output { ok: true })\n}\n",
    );
    write(&dir, "scripts/home/index/view.html", "<p>hi</p>\n");
    // Dynamic route claiming /robots.txt should take precedence over static/robots.txt root alias.
    script(
        &dir,
        "home/robots",
        r#"kind = "page"
route = "GET /robots.txt"
actor = "public"

[output]
note = "text"

[[example]]
name = "ok"
input = {}
ok = { note = "dynamic-robots" }
"#,
        "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> {\n    Ok(Output { note: \"dynamic-robots\".to_string() })\n}\n",
    );
    write(&dir, "scripts/home/robots/view.html", "{{ note }}");

    // Nested static files + expanded extensions + root well-known files.
    write(&dir, "static/fonts/inter.woff2", "woff2-bytes");
    write(&dir, "static/img/hero.webp", "webp-bytes");
    write(&dir, "static/img/pic.avif", "avif-bytes");
    write(&dir, "static/img/photo.jpg", "jpg-bytes");
    write(&dir, "static/data/manifest.json", "{\"name\":\"demo\"}");
    write(&dir, "static/feeds/rss.xml", "<rss/>");
    write(&dir, "static/favicon.ico", "ico-bytes");
    write(&dir, "static/robots.txt", "User-agent: *\nDisallow:\n");
    write(&dir, "static/sitemap.xml", "<urlset/>");
    // Hidden files and directories must be skipped safely.
    write(&dir, "static/.hidden.css", "body{}");
    write(&dir, "static/.secret/leak.txt", "secret");
    // Symlinks inside static/ must be skipped safely.
    #[cfg(unix)]
    {
        write(&dir, "outside.txt", "outside-secret");
        let _ = std::os::unix::fs::symlink(dir.join("outside.txt"), dir.join("static/link.txt"));
    }

    let (ok, out) = kumi(&dir, &["check"]);
    assert!(ok, "kumi check failed:\n{out}");

    let db = tmp("saas-static.db");
    let server = Server::start(&build_bin(&dir, "staticapp"), db.to_str().unwrap(), "static", &[]).unwrap();

    for (path, want_ct, want_body) in [
        ("/static/fonts/inter.woff2", "font/woff2", "woff2-bytes"),
        ("/static/img/hero.webp", "image/webp", "webp-bytes"),
        ("/static/img/pic.avif", "image/avif", "avif-bytes"),
        ("/static/img/photo.jpg", "image/jpeg", "jpg-bytes"),
        ("/static/data/manifest.json", "application/json", "{\"name\":\"demo\"}"),
        ("/static/feeds/rss.xml", "application/xml", "<rss/>"),
        ("/static/favicon.ico", "image/x-icon", "ico-bytes"),
        ("/favicon.ico", "image/x-icon", "ico-bytes"),
        ("/static/sitemap.xml", "application/xml", "<urlset/>"),
        ("/sitemap.xml", "application/xml", "<urlset/>"),
        ("/static/robots.txt", "text/plain", "User-agent: *\nDisallow:\n"),
    ] {
        let (status, head, body) = request(&server.addr, "GET", path, &[], "");
        assert_eq!(status, 200, "GET {path}: {head}\n{body}");
        assert_eq!(header_val(&head, "content-type").as_deref(), Some(want_ct), "GET {path}: {head}");
        assert_eq!(body, want_body, "GET {path}");
    }

    // Dynamic GET /robots.txt script route won over static root alias.
    let (status, _, body) = request(&server.addr, "GET", "/robots.txt", &[], "");
    assert_eq!(status, 200);
    assert!(body.contains("dynamic-robots"), "expected dynamic script at /robots.txt, got: {body}");

    // Hidden files and symlinks are not exposed.
    for path in ["/static/.hidden.css", "/static/.secret/leak.txt", "/static/link.txt"] {
        let (status, _, _) = request(&server.addr, "GET", path, &[], "");
        assert_eq!(status, 404, "expected 404 for {path}");
    }

    drop(server);
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_file(&db);
}

#[test]
fn get_redirects_custom_status_external_urls_and_safety() {
    let dir = tmp("saas-redirects");
    let _ = std::fs::remove_dir_all(&dir);
    write(&dir, "kumi.toml", "name = \"redirapp\"\n");
    write(&dir, "schema.sql", "CREATE TABLE links (id INTEGER PRIMARY KEY, code TEXT NOT NULL, url TEXT NOT NULL);\n");

    // GET page with table redirect = { to = "{url}", status = 302 } and NO view.html.
    script(
        &dir,
        "links/go",
        r#"kind = "page"
route = "GET /go/:code"
actor = "public"
redirect = { to = "{url}", status = 302 }

[input]
code = { type = "text", min = 1, max = 32 }

[output]
url = "text"

[[example]]
name = "external url"
input = { code = "ext" }
ok = { url = "https://example.com/landing?ref=abc" }

[[example]]
name = "unsafe javascript url"
input = { code = "xss" }
ok = { url = "javascript:alert(1)" }
"#,
        r#"pub fn run(_cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let url = match input.code.as_str() {
        "ext" => "https://example.com/landing?ref=abc",
        "xss" => "javascript:alert(1)",
        "crlf" => "https://ok.example/\r\nX-Injected: 1",
        "proto" => "//evil.example/phish",
        _ => "/fallback",
    };
    Ok(Output { url: url.to_string() })
}
"#,
    );

    // GET page with fixed 301 external redirect and NO view.html.
    script(
        &dir,
        "links/perm",
        r#"kind = "page"
route = "GET /perm"
actor = "public"
redirect = { to = "https://example.com/moved", status = 301 }

[output]
ok = "bool"

[[example]]
name = "perm"
input = {}
ok = { ok = true }
"#,
        "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> {\n    Ok(Output { ok: true })\n}\n",
    );

    // POST action with custom 307 redirect and segment interpolation.
    script(
        &dir,
        "links/create",
        r#"kind = "action"
route = "POST /links"
actor = "public"
redirect = { to = "/go/{code}", status = 307 }

[input]
code = { type = "text", min = 1, max = 32 }

[output]
code = "text"

[[example]]
name = "creates"
input = { code = "hello" }
ok = { code = "hello" }
"#,
        "pub fn run(_cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    Ok(Output { code: input.code })\n}\n",
    );

    // Interpreter (--quick), compiled tests, and engine parity all pass!
    let (ok, out) = kumi(&dir, &["test", "--quick"]);
    assert!(ok, "test --quick failed:\n{out}");
    let (ok, out) = kumi(&dir, &["test"]);
    assert!(ok, "test failed:\n{out}");
    let (ok, out) = kumi(&dir, &["engines"]);
    assert!(ok, "engines failed:\n{out}");

    // Build and verify HTTP redirect statuses, Location headers, JSON override, and unsafe refusal.
    let db = tmp("saas-redirects.db");
    let server = Server::start(&build_bin(&dir, "redirapp"), db.to_str().unwrap(), "redir", &[]).unwrap();

    let (status, head, _) = request(&server.addr, "GET", "/go/ext", &[], "");
    assert_eq!(status, 302, "{head}");
    assert_eq!(header_val(&head, "location").as_deref(), Some("https://example.com/landing?ref=abc"));

    // Accept: application/json returns 200 JSON instead of redirecting.
    let (status, _, body) = request(&server.addr, "GET", "/go/ext", &[("accept", "application/json")], "");
    assert_eq!(status, 200);
    assert!(body.contains("https://example.com/landing?ref=abc"), "{body}");

    let (status, head, _) = request(&server.addr, "GET", "/perm", &[], "");
    assert_eq!(status, 301, "{head}");
    assert_eq!(header_val(&head, "location").as_deref(), Some("https://example.com/moved"));

    // Unsafe URLs (javascript:, CRLF header injection, protocol-relative //) are refused with 500 and no Location.
    for path in ["/go/xss", "/go/crlf", "/go/proto"] {
        let (status, head, _) = request(&server.addr, "GET", path, &[], "");
        assert_eq!(status, 500, "{path}: {head}");
        assert_eq!(header_val(&head, "location"), None, "{path} must not emit Location:\n{head}");
    }

    let (status, head, _) =
        request(&server.addr, "POST", "/links", &[("accept", "text/html"), ("content-type", "application/x-www-form-urlencoded")], "code=hello");
    assert_eq!(status, 307, "{head}");
    assert_eq!(header_val(&head, "location").as_deref(), Some("/go/hello"));

    drop(server);

    // Spec validation: invalid status, job redirect, and view.html on redirecting page all emit E016.
    let bad = tmp("saas-redirects-bad");
    let _ = std::fs::remove_dir_all(&bad);
    write(&bad, "kumi.toml", "name = \"badredir\"\n");
    write(&bad, "schema.sql", "CREATE TABLE t (id INTEGER PRIMARY KEY);\n");
    script(
        &bad,
        "a/bad_status",
        r#"kind = "page"
route = "GET /bad"
actor = "public"
redirect = { to = "/ok", status = 200 }
[output]
ok = "bool"
[[example]]
name = "x"
input = {}
ok = { ok = true }
"#,
        "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> { Ok(Output { ok: true }) }\n",
    );
    script(
        &bad,
        "a/job_redir",
        r#"kind = "job"
redirect = "/ok"
[output]
ok = "bool"
[[example]]
name = "x"
input = {}
ok = { ok = true }
"#,
        "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> { Ok(Output { ok: true }) }\n",
    );
    script(
        &bad,
        "a/with_view",
        r#"kind = "page"
route = "GET /wv"
actor = "public"
redirect = "/ok"
[output]
ok = "bool"
[[example]]
name = "x"
input = {}
ok = { ok = true }
"#,
        "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> { Ok(Output { ok: true }) }\n",
    );
    write(&bad, "scripts/a/with_view/view.html", "<p>nope</p>");

    let (ok, out) = kumi(&bad, &["check"]);
    assert!(!ok);
    assert!(out.contains("error[E016]") && out.contains("301, 302, 303, 307 or 308"), "{out}");
    assert!(out.contains("a job cannot have a redirect"), "{out}");
    assert!(out.contains("must not have view.html"), "{out}");

    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&bad);
    let _ = std::fs::remove_file(&db);
}

#[test]
fn request_meta_in_examples_interpreter_and_live_http() {
    let dir = tmp("saas-meta");
    let _ = std::fs::remove_dir_all(&dir);
    write(&dir, "kumi.toml", "name = \"metaapp\"\n");
    write(&dir, "schema.sql", "CREATE TABLE clicks (id INTEGER PRIMARY KEY, ua TEXT NOT NULL, referer TEXT NOT NULL, ip_hash TEXT NOT NULL);\n");

    script(
        &dir,
        "meta/inspect",
        r#"kind = "page"
route = "GET /inspect"
actor = "public"

[output]
is_bot = "bool"
referer = "text"
ip_hash = "text"

[effects]
request_meta = true

[[example]]
name = "bot detected from user agent"
meta = { user_agent = "Googlebot/2.1", referer = "https://t.co/xyz", ip_hash = "hash_bot" }
input = {}
ok = { is_bot = true, referer = "https://t.co/xyz", ip_hash = "hash_bot" }

[[example]]
name = "normal browser"
meta = { user_agent = "Mozilla/5.0", referer = "", ip_hash = "hash_human" }
input = {}
ok = { is_bot = false, referer = "", ip_hash = "hash_human" }
"#,
        r#"pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> {
    let is_bot = cx.meta.user_agent.to_ascii_lowercase().contains("bot");
    Ok(Output { is_bot, referer: cx.meta.referer.clone(), ip_hash: cx.meta.ip_hash.clone() })
}
"#,
    );
    write(&dir, "scripts/meta/inspect/view.html", "<p>{{ ip_hash }}</p>");

    script(
        &dir,
        "meta/track",
        r#"kind = "action"
route = "POST /track"
actor = "public"

[output]
id = "int"
ip_hash = "text"

[effects]
write = ["clicks"]
request_meta = true

[query.insert]
sql = "INSERT INTO clicks (ua, referer, ip_hash) VALUES (:ua, :referer, :ip_hash)"
args = { ua = "text", referer = "text", ip_hash = "text" }
returns = "id"

[[example]]
name = "records click metadata"
meta = { user_agent = "Safari/18", referer = "https://ig.me/1", ip_hash = "h99" }
input = {}
ok = { id = 1, ip_hash = "h99" }
db = [{ sql = "SELECT ua FROM clicks WHERE id = 1", is = "Safari/18" }]
"#,
        r#"pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> {
    let id = cx.db.insert(&cx.meta.user_agent, &cx.meta.referer, &cx.meta.ip_hash)?;
    Ok(Output { id, ip_hash: cx.meta.ip_hash.clone() })
}
"#,
    );

    // Interpreter (--quick), compiled tests, and engine parity all pass!
    let (ok, out) = kumi(&dir, &["test", "--quick"]);
    assert!(ok, "test --quick failed:\n{out}");
    let (ok, out) = kumi(&dir, &["test"]);
    assert!(ok, "test failed:\n{out}");
    let (ok, out) = kumi(&dir, &["engines"]);
    assert!(ok, "engines failed:\n{out}");

    // Server populates RequestMeta and hashes peer IP with HMAC-SHA-256 under KUMI_SECRET.
    let secret = "0123456789abcdef0123456789abcdef";
    let expected_hash = kumi_rt::sha::hmac_sha256_hex(secret, "127.0.0.1");
    let db = tmp("saas-meta.db");
    let server = Server::start(&build_bin(&dir, "metaapp"), db.to_str().unwrap(), "meta", &[("KUMI_SECRET", secret)]).unwrap();

    let (status, _, body) =
        request(&server.addr, "GET", "/inspect", &[("accept", "application/json"), ("user-agent", "SaaSBot/1.0"), ("referer", "https://ref.example/p")], "");
    assert_eq!(status, 200, "{body}");
    assert!(body.contains("\"is_bot\":true"), "{body}");
    assert!(body.contains("\"referer\":\"https://ref.example/p\""), "{body}");
    assert!(body.contains(&format!("\"ip_hash\":\"{expected_hash}\"")), "{body}");
    assert!(!body.contains("127.0.0.1"), "raw IP must not leak: {body}");

    // Also verify write action (SQLite fast-write path) receives RequestMeta.
    let (status, _, body) =
        request(&server.addr, "POST", "/track", &[("content-type", "application/json"), ("user-agent", "AgentX/2"), ("referer", "https://x.com")], "{}");
    assert_eq!(status, 200, "{body}");
    assert!(body.contains(&format!("\"ip_hash\":\"{expected_hash}\"")), "{body}");
    drop(server);

    // Refusing request_meta = true on a job with E040.
    let bad = tmp("saas-meta-job");
    let _ = std::fs::remove_dir_all(&bad);
    write(&bad, "kumi.toml", "name = \"badmeta\"\n");
    write(&bad, "schema.sql", "CREATE TABLE t (id INTEGER PRIMARY KEY);\n");
    script(
        &bad,
        "jobs/bg",
        r#"kind = "job"
[output]
ok = "bool"
[effects]
request_meta = true
[[example]]
name = "x"
input = {}
ok = { ok = true }
"#,
        "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> { Ok(Output { ok: true }) }\n",
    );
    let (ok, out) = kumi(&bad, &["check"]);
    assert!(!ok && out.contains("error[E040]") && out.contains("request_meta"), "{out}");

    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&bad);
    let _ = std::fs::remove_file(&db);
}

#[test]
fn islands_shared_file_cache_invalidation() {
    let dir = tmp("saas-island-cache");
    let _ = std::fs::remove_dir_all(&dir);
    write(&dir, "kumi.toml", "name = \"islcache\"\n");
    write(&dir, "schema.sql", "CREATE TABLE items (id INTEGER PRIMARY KEY);\n");
    write(&dir, "package.json", "{\"name\":\"islcache\",\"version\":\"1.0.0\"}\n");
    write(&dir, "shared/greet.ts", "export const GREET = \"hello-v1\";\n");
    write(&dir, "lib/helper.ts", "export const HELPER = \"lib-v1\";\n");
    script(
        &dir,
        "home/index",
        r#"kind = "page"
route = "GET /"
actor = "public"

[output]
title = "text"

[[example]]
name = "ok"
input = {}
ok = { title = "hi" }
html_contains = ["/_kumi/islands/home_index."]
"#,
        "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> {\n    Ok(Output { title: \"hi\".to_string() })\n}\n",
    );
    write(&dir, "scripts/home/index/view.html", "<div id=\"root\">{{ title }}</div>");
    write(
        &dir,
        "scripts/home/index/island.ts",
        "import { GREET } from \"../../../shared/greet\";\nimport { HELPER } from \"../../../lib/helper\";\nconsole.log(GREET, HELPER);\n",
    );

    let (ok, out) = kumi(&dir, &["check"]);
    assert!(ok, "first check failed:\n{out}");
    let islands_dir = dir.join(".kumi/islands");
    let js_files = || -> Vec<PathBuf> {
        let mut v: Vec<PathBuf> =
            std::fs::read_dir(&islands_dir).unwrap().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "js")).collect();
        v.sort();
        v
    };
    let meta_files = || -> Vec<PathBuf> {
        let mut v: Vec<PathBuf> =
            std::fs::read_dir(&islands_dir).unwrap().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "meta")).collect();
        v.sort();
        v
    };

    let js1 = js_files();
    assert_eq!(js1.len(), 1, "{js1:?}");
    assert!(std::fs::read_to_string(&js1[0]).unwrap().contains("hello-v1"));
    let meta1 = meta_files();
    assert_eq!(meta1.len(), 1);

    // Editing shared/greet.ts must bust the cache and produce a new bundle with "hello-v2".
    write(&dir, "shared/greet.ts", "export const GREET = \"hello-v2\";\n");
    let (ok, out) = kumi(&dir, &["check"]);
    assert!(ok, "second check failed:\n{out}");
    let js2 = js_files();
    assert_eq!(js2.len(), 2, "expected new hashed bundle after editing shared/greet.ts: {js2:?}");
    let new_js = js2.iter().find(|p| *p != &js1[0]).unwrap();
    assert!(std::fs::read_to_string(new_js).unwrap().contains("hello-v2"));
    let meta2 = meta_files();
    assert_eq!(meta2.len(), 2);

    // Editing lib/helper.ts must also bust the cache.
    write(&dir, "lib/helper.ts", "export const HELPER = \"lib-v2\";\n");
    let (ok, out) = kumi(&dir, &["check"]);
    assert!(ok, "third check failed:\n{out}");
    let meta3 = meta_files();
    assert_eq!(meta3.len(), 3, "expected new cache key after editing lib/helper.ts");

    // Editing package.json must also bust the cache key.
    write(&dir, "package.json", "{\"name\":\"islcache\",\"version\":\"2.0.0\"}\n");
    let (ok, out) = kumi(&dir, &["check"]);
    assert!(ok, "fourth check failed:\n{out}");
    let meta4 = meta_files();
    assert_eq!(meta4.len(), 4, "expected new cache key after editing package.json");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn cx_http_put_patch_delete_headers_and_host_limits() {
    // 1. E041 validation on out-of-range timeout_secs / max_bytes and E042 on put_json/patch_json/delete.
    let bad = tmp("saas-http-bad");
    let _ = std::fs::remove_dir_all(&bad);
    write(&bad, "kumi.toml", "name = \"badhttp\"\n");
    write(&bad, "schema.sql", "CREATE TABLE t (id INTEGER PRIMARY KEY);\n");
    script(
        &bad,
        "a/bad_timeout",
        r#"kind = "action"
route = "POST /t"
actor = "public"
[output]
ok = "bool"
[effects]
http = [{ host = "127.0.0.1", timeout_secs = 301, max_bytes = 512 }]
[[example]]
name = "x"
input = {}
ok = { ok = true }
"#,
        r#"pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> {
    let _ = cx.http.put_json("https://evil.example/a", "{}");
    let _ = cx.http.patch_json("https://evil.example/b", "{}");
    let _ = cx.http.delete("https://evil.example/c");
    Ok(Output { ok: true })
}
"#,
    );
    let (ok, out) = kumi(&bad, &["check"]);
    assert!(!ok);
    assert!(out.contains("error[E041]") && out.contains("timeout_secs"), "{out}");
    assert!(out.contains("max_bytes"), "{out}");
    assert!(out.contains("error[E042]") && out.contains("cx.http.put_json"), "{out}");
    assert!(out.contains("cx.http.patch_json"), "{out}");
    assert!(out.contains("cx.http.delete"), "{out}");
    let _ = std::fs::remove_dir_all(&bad);

    // 2. End-to-end live HTTP test with PUT, PATCH, DELETE, res.header(), custom max_bytes & timeout_secs.
    let dir = tmp("saas-http-live");
    let _ = std::fs::remove_dir_all(&dir);
    write(&dir, "kumi.toml", "name = \"httplive\"\n");
    write(&dir, "schema.sql", "CREATE TABLE t (id INTEGER PRIMARY KEY);\n");
    script(
        &dir,
        "api/crud",
        r#"kind = "action"
route = "POST /crud"
actor = "public"

[input]
port = { type = "int", min = 1, max = 65535 }

[output]
put_trace = "text"
patch_trace = "text"
del_status = "int"
del_trace = "text"

[effects]
http = [{ host = "127.0.0.1", timeout_secs = 5, max_bytes = 2000000 }]

[[example]]
name = "runs put patch delete in test stubs"
input = { port = 9 }
http = [
  { status = 200, body = '{"op":"put"}' },
  { status = 200, body = '{"op":"patch"}' },
  { status = 204, body = '' },
]
ok = { put_trace = "", patch_trace = "", del_status = 204, del_trace = "" }
http_sent = 3
http_contains = ["PUT http://127.0.0.1:9/item", "PATCH http://127.0.0.1:9/item", "DELETE http://127.0.0.1:9/item"]
"#,
        r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let url = format!("http://127.0.0.1:{}/item", input.port);
    let r1 = cx.http.put_json(&url, "{\"v\":1}");
    let r2 = cx.http.patch_json(&url, "{\"v\":2}");
    let r3 = cx.http.delete(&url);
    Ok(Output {
        put_trace: r1.header("X-Trace").unwrap_or("").to_string(),
        patch_trace: r2.header("x-trace").unwrap_or("").to_string(),
        del_status: r3.status,
        del_trace: r3.header("x-trace").unwrap_or("").to_string(),
    })
}
"#,
    );
    script(
        &dir,
        "api/capped",
        r#"kind = "action"
route = "POST /capped"
actor = "public"

[input]
port = { type = "int", min = 1, max = 65535 }
path = { type = "text", one_of = ["big", "slow"] }

[output]
status = "int"

[effects]
http = [{ host = "127.0.0.1", timeout_secs = 1, max_bytes = 1024 }]

[[example]]
name = "stubbed"
input = { port = 9, path = "big" }
ok = { status = 200 }
"#,
        r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let r = cx.http.get(&format!("http://127.0.0.1:{}/{}", input.port, input.path));
    Ok(Output { status: r.status })
}
"#,
    );

    let (ok, out) = kumi(&dir, &["test"]);
    assert!(ok, "kumi test failed:\n{out}");

    // Spin up a local mock HTTP server answering 5 requests: PUT, PATCH, DELETE, /big (2048B), /slow (1.5s).
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mock_port = listener.local_addr().unwrap().port();
    let mock = std::thread::spawn(move || {
        for _ in 0..5 {
            let Ok((mut sock, _)) = listener.accept() else { break };
            let _ = sock.set_read_timeout(Some(Duration::from_secs(3)));
            let mut buf = [0u8; 4096];
            let n = sock.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]);
            let first = req.lines().next().unwrap_or("");
            if first.starts_with("PUT /item") {
                let _ = sock.write_all(b"HTTP/1.1 200 OK\r\nX-Trace: put-ok\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}");
            } else if first.starts_with("PATCH /item") {
                let _ = sock.write_all(b"HTTP/1.1 200 OK\r\nX-Trace: patch-ok\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}");
            } else if first.starts_with("DELETE /item") {
                let _ = sock.write_all(b"HTTP/1.1 204 No Content\r\nX-Trace: del-ok\r\nConnection: close\r\n\r\n");
            } else if first.starts_with("GET /big") {
                let body = vec![b'a'; 2048];
                let _ = sock.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).as_bytes());
                let _ = sock.write_all(&body);
            } else if first.starts_with("GET /slow") {
                std::thread::sleep(Duration::from_millis(1500));
                let _ = sock.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}");
            }
        }
    });

    let db = tmp("saas-http-live.db");
    let server = Server::start(&build_bin(&dir, "httplive"), db.to_str().unwrap(), "httplive", &[]).unwrap();

    let (status, _, body) = request(&server.addr, "POST", "/crud", &[("content-type", "application/json")], &format!("{{\"port\":{mock_port}}}"));
    assert_eq!(status, 200, "{body}");
    assert!(body.contains("\"put_trace\":\"put-ok\""), "{body}");
    assert!(body.contains("\"patch_trace\":\"patch-ok\""), "{body}");
    assert!(body.contains("\"del_status\":204"), "{body}");
    assert!(body.contains("\"del_trace\":\"del-ok\""), "{body}");

    // Exceeds per-host max_bytes = 1024 -> status 0.
    let (status, _, body) =
        request(&server.addr, "POST", "/capped", &[("content-type", "application/json")], &format!("{{\"port\":{mock_port},\"path\":\"big\"}}"));
    assert_eq!(status, 200, "{body}");
    assert!(body.contains("\"status\":0"), "expected status 0 when exceeding max_bytes=1024: {body}");

    // Exceeds per-host timeout_secs = 1 -> status 0.
    let (status, _, body) =
        request(&server.addr, "POST", "/capped", &[("content-type", "application/json")], &format!("{{\"port\":{mock_port},\"path\":\"slow\"}}"));
    assert_eq!(status, 200, "{body}");
    assert!(body.contains("\"status\":0"), "expected status 0 when exceeding timeout_secs=1: {body}");

    drop(server);
    let _ = mock.join();
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_file(&db);
}
