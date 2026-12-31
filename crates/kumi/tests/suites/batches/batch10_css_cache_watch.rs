//! End-to-end tests for Batch 10:
//! - Tailwind arbitrary values with breakpoints & composable `ring-*` / `shadow-*`
//! - Zero-staleness, table-generation-invalidated response cache (`cache = true` / `cache = { until = "..." }`)
//! - `kumi serve --env <name> --watch` reload without false "address is in use" failure
use crate::tmpkit;

use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

fn kumi() -> &'static str {
    env!("CARGO_BIN_EXE_kumi")
}

fn write(root: &Path, rel: &str, body: &str) {
    let p = root.join(rel);
    if let Some(parent) = p.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(p, body).unwrap();
}

struct Kill(Child);
impl Drop for Kill {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn free_port() -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    l.local_addr().unwrap().port()
}

fn send_http_bytes(port: u16, req: &str) -> Vec<u8> {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    s.write_all(req.as_bytes()).unwrap();
    let mut buf = Vec::new();
    let _ = s.read_to_end(&mut buf);
    buf
}

fn send_http(port: u16, req: &str) -> String {
    String::from_utf8_lossy(&send_http_bytes(port, req)).into_owned()
}

fn wait_ready(port: u16, path: &str, needle: &str, timeout: Duration) -> String {
    let deadline = Instant::now() + timeout;
    let mut last = String::new();
    while Instant::now() < deadline {
        if let Ok(mut s) = TcpStream::connect(("127.0.0.1", port)) {
            let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
            let req = format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n");
            if s.write_all(req.as_bytes()).is_ok() {
                let mut buf = String::new();
                let _ = s.read_to_string(&mut buf);
                if buf.contains(needle) {
                    return buf;
                }
                last = buf;
            }
        }
        std::thread::sleep(Duration::from_millis(120));
    }
    panic!("server on port {port} did not answer `{needle}` within {timeout:?}; last response:\n{last}");
}

fn header_value<'a>(resp: &'a str, name: &str) -> Option<&'a str> {
    let head = resp.split("\r\n\r\n").next()?;
    for line in head.lines().skip(1) {
        if let Some((k, v)) = line.split_once(':')
            && k.trim().eq_ignore_ascii_case(name)
        {
            return Some(v.trim());
        }
    }
    None
}

#[test]
fn batch10_cache_static_refusals() {
    let dir = tmpkit::own(std::env::temp_dir().join(format!("kumi-batch10-refuse-{}", std::process::id())));
    write(&dir, "kumi.toml", "name = \"refuse\"\nformat = 1\nschema = \"schema.sql\"\n");
    write(&dir, "schema.sql", "CREATE TABLE items (id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL);\n");

    // 1. Non-public page with cache = true -> E047
    write(
        &dir,
        "scripts/a/priv/spec.toml",
        "kind = \"page\"\nroute = \"GET /priv\"\nactor = \"user\"\ncache = true\n[output]\nx = \"int\"\n[[example]]\nname = \"ok\"\nactor = \"1:user\"\nok = { x = 1 }\n",
    );
    write(&dir, "scripts/a/priv/body.rs", "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> { Ok(Output { x: 1 }) }\n");
    write(&dir, "scripts/a/priv/view.html", "<p>{{ x }}</p>\n");

    // 2. Public page reading cx.now with cache = true (no `until`) -> E047
    write(
        &dir,
        "scripts/a/clock/spec.toml",
        "kind = \"page\"\nroute = \"GET /clock\"\nactor = \"public\"\ncache = true\n[output]\nnow = \"int\"\n[[example]]\nname = \"ok\"\nok = { now = 1 }\n",
    );
    write(&dir, "scripts/a/clock/body.rs", "pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> { Ok(Output { now: cx.now }) }\n");
    write(&dir, "scripts/a/clock/view.html", "<p>{{ now }}</p>\n");

    // 3. Public page calling cx.rng with cache = { until = "minute" } -> E047
    write(
        &dir,
        "scripts/a/rand/spec.toml",
        "kind = \"page\"\nroute = \"GET /rand\"\nactor = \"public\"\ncache = { until = \"minute\" }\n[output]\ntok = \"text\"\n[[example]]\nname = \"ok\"\nok = { tok = \"x\" }\n",
    );
    write(&dir, "scripts/a/rand/body.rs", "pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> { Ok(Output { tok: cx.rng.token() }) }\n");
    write(&dir, "scripts/a/rand/view.html", "<p>{{ tok }}</p>\n");

    // 4. Public page with request_meta = true -> E047
    write(
        &dir,
        "scripts/a/meta/spec.toml",
        "kind = \"page\"\nroute = \"GET /meta\"\nactor = \"public\"\ncache = true\n[effects]\nrequest_meta = true\n[output]\nua = \"text\"\n[[example]]\nname = \"ok\"\nok = { ua = \"\" }\n",
    );
    write(
        &dir,
        "scripts/a/meta/body.rs",
        "pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> { Ok(Output { ua: cx.meta.user_agent.clone() }) }\n",
    );
    write(&dir, "scripts/a/meta/view.html", "<p>{{ ua }}</p>\n");

    let out = Command::new(kumi()).arg("check").current_dir(&dir).output().unwrap();
    let combined = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(!out.status.success(), "expected kumi check to fail on unsafe cached pages:\n{combined}");
    assert!(combined.contains("only a public page"), "{combined}");
    assert!(combined.contains("reads the clock"), "{combined}");
    assert!(combined.contains("cannot call `cx.rng`"), "{combined}");
    assert!(combined.contains("effects.request_meta"), "{combined}");
}

#[test]
fn batch10_live_response_cache_invalidation_etag_gzip_and_css_arbitrary() {
    let dir = tmpkit::own(std::env::temp_dir().join(format!("kumi-batch10-live-{}", std::process::id())));
    write(
        &dir,
        "kumi.toml",
        r#"name = "batch10"
format = 1
schema = "schema.sql"
seed = "seed.sql"
default_layout = "site"

[ui]
tailwind = true
"#,
    );
    write(
        &dir,
        "schema.sql",
        r#"CREATE TABLE articles (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    title TEXT NOT NULL
);
CREATE TABLE notes (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    body TEXT NOT NULL
);
"#,
    );
    write(&dir, "seed.sql", "INSERT INTO articles (title) VALUES ('Article One');\n");
    write(
        &dir,
        "layouts/site.html",
        r#"<!doctype html><html><head><title>{{ title }}</title></head><body><header>{% if actor %}SIGNED-IN:{{ actor.id }}{% else %}ANON-NAV{% end %}</header>{{ content }}</body></html>"#,
    );

    // Cached public page reading `articles` and using arbitrary Tailwind + ring-1 + shadow-md.
    write(
        &dir,
        "scripts/site/home/spec.toml",
        r#"kind = "page"
route = "GET /"
actor = "public"
title = "Articles"
cache = true

[effects]
read = ["articles"]

[query.list]
sql = "SELECT id, title FROM articles ORDER BY id ASC"
returns = "many"
allow_scan = true

[output]
articles = "rows:list"

[[example]]
name = "lists seeded article"
seed = "INSERT INTO articles (title) VALUES ('Article One');"
ok = {}
html_contains = ["Article One", "ANON-NAV"]
"#,
    );
    write(
        &dir,
        "scripts/site/home/body.rs",
        "pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> {\n    let _doc_sample = \"const ts = Date.now(); // cx.now inside string must not trip E047\";\n    Ok(Output { articles: cx.db.list()? })\n}\n",
    );
    // Long enough (>256 bytes) to exercise pre-compressed gzip in response cache.
    write(
        &dir,
        "scripts/site/home/view.html",
        r#"<section class="isolate -z-10 basis-full grid grid-cols-1 lg:grid-cols-[minmax(0,0.95fr)_minmax(0,1.1fr)] gap-4 p-6 bg-[#f6f5ff]">
{% for a in articles %}<article class="rounded-xl p-4 ring-1 ring-[var(--accent)]/40 shadow-md text-[0.95rem]"><h2>{{ a.title }}</h2><p>Repeated catalogue copy to make sure the rendered HTML easily exceeds the 256-byte response cache gzip compression threshold for every test request.</p></article>{% end %}
</section>
"#,
    );

    // Timed cached page reading `cx.now` with `cache = { until = "minute" }`.
    write(
        &dir,
        "scripts/site/clock/spec.toml",
        r#"kind = "page"
route = "GET /clock"
actor = "public"
title = "Clock"
cache = { until = "minute" }

[output]
now = "int"

[[example]]
name = "returns clock"
ok = {}
"#,
    );
    write(&dir, "scripts/site/clock/body.rs", "pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> { Ok(Output { now: cx.now }) }\n");
    write(&dir, "scripts/site/clock/view.html", "<p>Now: {{ now }}</p>\n");

    // Action writing `articles`.
    write(
        &dir,
        "scripts/site/add_article/spec.toml",
        r#"kind = "action"
route = "POST /articles"
actor = "public"

[input]
title = { type = "text", min = 1, max = 120 }

[output]
id = "int"

[effects]
write = ["articles"]

[query.insert]
sql = "INSERT INTO articles (title) VALUES (:title)"
args = { title = "text" }
returns = "id"

[[example]]
name = "adds article"
input = { title = "Hello" }
ok = {}
"#,
    );
    write(
        &dir,
        "scripts/site/add_article/body.rs",
        "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> { Ok(Output { id: cx.db.insert(&input.title)? }) }\n",
    );

    // Action writing unrelated table `notes`.
    write(
        &dir,
        "scripts/site/add_note/spec.toml",
        r#"kind = "action"
route = "POST /notes"
actor = "public"

[input]
body = { type = "text", min = 1, max = 120 }

[output]
id = "int"

[effects]
write = ["notes"]

[query.insert]
sql = "INSERT INTO notes (body) VALUES (:body)"
args = { body = "text" }
returns = "id"

[[example]]
name = "adds note"
input = { body = "Ping" }
ok = {}
"#,
    );
    write(
        &dir,
        "scripts/site/add_note/body.rs",
        "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> { Ok(Output { id: cx.db.insert(&input.body)? }) }\n",
    );

    // Both `kumi test --quick` (interpreter) and compiled `kumi test` must pass.
    let quick = Command::new(kumi()).args(["test", "--quick"]).current_dir(&dir).output().unwrap();
    assert!(quick.status.success(), "kumi test --quick failed:\n{}{}", String::from_utf8_lossy(&quick.stdout), String::from_utf8_lossy(&quick.stderr));
    let full = Command::new(kumi()).arg("test").current_dir(&dir).output().unwrap();
    assert!(full.status.success(), "kumi test failed:\n{}{}", String::from_utf8_lossy(&full.stdout), String::from_utf8_lossy(&full.stderr));

    let port = free_port();
    let _srv = Kill(
        Command::new(kumi())
            .arg("serve")
            .current_dir(&dir)
            .env("KUMI_ADDR", format!("127.0.0.1:{port}"))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );

    let first = wait_ready(port, "/", "Article One", Duration::from_secs(120));
    assert!(first.starts_with("HTTP/1.1 200"), "{first}");
    assert!(first.contains("ANON-NAV"), "{first}");
    let etag1 = header_value(&first, "etag").expect("cached page must send strong ETag").to_string();

    // Check generated CSS includes arbitrary breakpoint rule + composable ring/shadow.
    let css_href = first
        .split("href=\"")
        .skip(1)
        .find_map(|s| s.split('"').next().filter(|h| h.starts_with("/_kumi/app.") && h.ends_with(".css")))
        .expect("expected generated /_kumi/app.<hash>.css link");
    let css_resp = send_http(port, &format!("GET {css_href} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"));
    assert!(
        css_resp.contains("@media (min-width:1024px){.lg\\:grid-cols-\\[minmax\\(0\\,0\\.95fr\\)_minmax\\(0\\,1\\.1fr\\)\\]{grid-template-columns:minmax(0,0.95fr) minmax(0,1.1fr)}}"),
        "{css_resp}"
    );
    assert!(css_resp.contains("@property --tw-shadow{syntax:\"*\";inherits:false;initial-value:0 0 #0000}"), "{css_resp}");
    assert!(css_resp.contains(".isolate{isolation:isolate}"), "{css_resp}");
    assert!(css_resp.contains(".-z-10{z-index:-10}"), "{css_resp}");
    assert!(css_resp.contains(".basis-full{flex-basis:100%}"), "{css_resp}");
    assert!(css_resp.contains("--tw-ring-shadow"), "{css_resp}");
    assert!(css_resp.contains("--tw-shadow"), "{css_resp}");

    // Conditional GET returns 304 Not Modified.
    let not_mod = send_http(port, &format!("GET / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nIf-None-Match: {etag1}\r\nConnection: close\r\n\r\n"));
    assert!(not_mod.starts_with("HTTP/1.1 304"), "expected 304 on matching ETag:\n{not_mod}");

    // Gzipped GET returns pre-compressed gzip bytes with -gzip ETag.
    let gz_raw = send_http_bytes(port, &format!("GET / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAccept-Encoding: gzip\r\nConnection: close\r\n\r\n"));
    let gz_head_end = gz_raw.windows(4).position(|w| w == b"\r\n\r\n").expect("HTTP headers");
    let gz_head = String::from_utf8_lossy(&gz_raw[..gz_head_end]);
    assert!(gz_head.to_ascii_lowercase().contains("content-encoding: gzip"), "{gz_head}");
    assert!(gz_head.contains("-gzip\""), "{gz_head}");
    assert!(gz_raw[gz_head_end + 4..].starts_with(&[0x1f, 0x8b]), "body must be valid gzip");

    // Signed-in request bypasses the anonymous cache and shows SIGNED-IN:7.
    let signed_in = send_http(port, &format!("GET / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nX-Kumi-Actor: 7:user\r\nConnection: close\r\n\r\n"));
    assert!(signed_in.contains("SIGNED-IN:7"), "{signed_in}");
    // Anonymous cache stays clean (still 304 on etag1!).
    let anon_again = send_http(port, &format!("GET / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nIf-None-Match: {etag1}\r\nConnection: close\r\n\r\n"));
    assert!(anon_again.starts_with("HTTP/1.1 304"), "signed-in request must not pollute anonymous cache:\n{anon_again}");

    // Writing to UNRELATED table `notes` keeps `articles` cache warm (304 still hits).
    let note_body = r#"{"body":"unrelated"}"#;
    let post_note = send_http(
        port,
        &format!(
            "POST /notes HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nAccept: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{note_body}",
            note_body.len()
        ),
    );
    assert!(post_note.starts_with("HTTP/1.1 200"), "{post_note}");
    let still_warm = send_http(port, &format!("GET / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nIf-None-Match: {etag1}\r\nConnection: close\r\n\r\n"));
    assert!(still_warm.starts_with("HTTP/1.1 304"), "unrelated table write must not invalidate cache:\n{still_warm}");

    // Writing to READ table `articles` IMMEDIATELY invalidates the cache (zero staleness!).
    let art_body = r#"{"title":"Article Two"}"#;
    let post_art = send_http(
        port,
        &format!(
            "POST /articles HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nAccept: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{art_body}",
            art_body.len()
        ),
    );
    assert!(post_art.starts_with("HTTP/1.1 200"), "{post_art}");
    let fresh = send_http(port, &format!("GET / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nIf-None-Match: {etag1}\r\nConnection: close\r\n\r\n"));
    assert!(fresh.starts_with("HTTP/1.1 200"), "write to read table must invalidate cache immediately:\n{fresh}");
    assert!(fresh.contains("Article Two"), "{fresh}");
    let etag2 = header_value(&fresh, "etag").expect("new ETag").to_string();
    assert_ne!(etag1, etag2);

    // Out-of-process SQLite write (e.g. sqlite3 CLI) also invalidates within ~250 ms!
    {
        let ext_db = rusqlite::Connection::open(dir.join(".kumi/dev.db")).unwrap();
        ext_db.execute("INSERT INTO articles (title) VALUES ('Article Three External')", []).unwrap();
    }
    // A subsequent local write to an unrelated table must not hide that external change.
    let post_note = send_http(
        port,
        &format!(
            "POST /notes HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nAccept: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{note_body}",
            note_body.len()
        ),
    );
    assert!(post_note.starts_with("HTTP/1.1 200"), "{post_note}");
    std::thread::sleep(Duration::from_millis(320));
    let after_ext = send_http(port, &format!("GET / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nIf-None-Match: {etag2}\r\nConnection: close\r\n\r\n"));
    assert!(after_ext.starts_with("HTTP/1.1 200"), "external sqlite write must invalidate cache:\n{after_ext}");
    assert!(after_ext.contains("Article Three External"), "{after_ext}");
}

#[test]
fn batch10_serve_env_watch_reloads_without_port_in_use() {
    let dir = tmpkit::own(std::env::temp_dir().join(format!("kumi-batch10-watch-{}", std::process::id())));
    write(&dir, "kumi.toml", "name = \"watchdemo\"\nformat = 1\nschema = \"schema.sql\"\n");
    write(&dir, "schema.sql", "CREATE TABLE items (id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL);\n");
    write(
        &dir,
        "scripts/site/home/spec.toml",
        "kind = \"page\"\nroute = \"GET /\"\nactor = \"public\"\n[output]\nmsg = \"text\"\n[[example]]\nname = \"ok\"\nok = { msg = \"hi\" }\n",
    );
    write(&dir, "scripts/site/home/body.rs", "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> { Ok(Output { msg: \"hi\".into() }) }\n");
    write(&dir, "scripts/site/home/view.html", "<p>VERSION-ONE {{ msg }}</p>\n");

    let port = free_port();
    let _srv = Kill(
        Command::new(kumi())
            .args(["serve", "--env", "demo", "--watch"])
            .current_dir(&dir)
            .env("KUMI_ADDR", format!("127.0.0.1:{port}"))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );

    let v1 = wait_ready(port, "/", "VERSION-ONE", Duration::from_secs(120));
    assert!(v1.contains("VERSION-ONE"), "{v1}");

    // Modify view.html and confirm `--env demo --watch` reloads on the SAME port.
    std::thread::sleep(Duration::from_millis(300));
    write(&dir, "scripts/site/home/view.html", "<p>VERSION-TWO {{ msg }}</p>\n");
    let v2 = wait_ready(port, "/", "VERSION-TWO", Duration::from_secs(120));
    assert!(v2.contains("VERSION-TWO"), "{v2}");
}
