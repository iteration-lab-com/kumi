//! Integration tests for Batch 5 (per-page SEO head, optional secrets, auto-mounted islands, TikTok webhook):
//! 1. Islands auto-mount: `export function mount(root, props)` is invoked automatically with parsed props.
//! 2. `optional = true` on `[effects] http` & `[webhook]` + `cx.secrets.is_set("NAME")` lets server start cleanly without unset secrets.
//! 3. Per-page `head.html` (auto-injected before `</head>` and via `{{ head }}`) + `| json_ld` filter (unescaped JSON, `</` broken).
//! 4. `Json::to_pretty_text()` inside script bodies.
use crate::pgkit;
use pgkit::*;

#[test]
fn per_page_head_json_ld_and_pretty_json() {
    let dir = tmp("batch5-head-jsonld");
    let _ = std::fs::remove_dir_all(&dir);
    write(&dir, "kumi.toml", "name = \"seoapp\"\ndefault_layout = \"site\"\n");
    write(&dir, "schema.sql", "CREATE TABLE items (id INTEGER PRIMARY KEY);\n");
    write(
        &dir,
        "layouts/site.html",
        r#"<!doctype html>
<html lang="da">
<head>
<meta charset="utf-8">
<title>{{ title }}</title>
</head>
<body>{{ content }}</body>
</html>
"#,
    );
    script(
        &dir,
        "pages/webinar",
        r#"kind = "page"
route = "GET /webinar/:slug"
actor = "public"
title = "{{ name }}"

[input]
slug = { type = "text", max = 100 }

[output]
name = "text"
canonical = "text"
description = "text"
schema_json = "json"
pretty = "text"

[[example]]
name = "renders head.html meta tags and safe unescaped JSON-LD"
input = { slug = "ai-2026" }
ok = { name = "AI </script> Webinar" }
html_contains = [
    "<meta name=\"description\" content=\"Gratis webinar om AI\">",
    "<link rel=\"canonical\" href=\"https://example.dk/webinar/ai-2026\">",
    "<script type=\"application/ld+json\">{\"@context\":\"https://schema.org\",\"@type\":\"Event\",\"name\":\"AI <\\/script> Webinar\"}</script>",
    "\n  &quot;@type&quot;: &quot;Event&quot;,",
]
html_lacks = ["<script type=\"application/ld+json\">{&quot;"]
"#,
        r#"pub fn run(_cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let doc = Json::Obj(vec![
        ("@context".to_string(), Json::Str("https://schema.org".to_string())),
        ("@type".to_string(), Json::Str("Event".to_string())),
        ("name".to_string(), Json::Str("AI </script> Webinar".to_string())),
    ]);
    Ok(Output {
        name: "AI </script> Webinar".to_string(),
        canonical: format!("https://example.dk/webinar/{}", input.slug),
        description: "Gratis webinar om AI".to_string(),
        schema_json: doc.to_text(),
        pretty: doc.to_pretty_text(),
    })
}
"#,
    );
    write(
        &dir,
        "scripts/pages/webinar/head.html",
        r#"<meta name="description" content="{{ description }}">
<link rel="canonical" href="{{ canonical }}">
<script type="application/ld+json">{{ schema_json | json_ld }}</script>
"#,
    );
    write(&dir, "scripts/pages/webinar/view.html", "<main><h1>{{ name }}</h1><pre>{{ pretty }}</pre></main>\n");

    // Both interpreter (`--quick`) and compiled tests must pass and agree.
    let (ok, out) = kumi(&dir, &["test", "--quick"]);
    assert!(ok, "kumi test --quick failed:\n{out}");
    let (ok, out) = kumi(&dir, &["test"]);
    assert!(ok, "kumi test failed:\n{out}");
}

#[test]
fn optional_secrets_allow_server_start_and_is_set_works() {
    let dir = tmp("batch5-opt-secrets");
    let _ = std::fs::remove_dir_all(&dir);
    write(&dir, "kumi.toml", "name = \"optsec\"\n");
    write(&dir, "schema.sql", "CREATE TABLE items (id INTEGER PRIMARY KEY);\n");
    script(
        &dir,
        "integrations/status",
        r#"kind = "action"
route = "POST /status"
actor = "public"

[output]
configured = "bool"

[effects]
secrets = ["OPTIONAL_API_KEY"]
http = [{ host = "api.example.com", secret = "OPTIONAL_API_KEY", optional = true }]

[[example]]
name = "reports false when secret is unset"
ok = { configured = false }

[[example]]
name = "reports true when secret is staged"
secrets = { OPTIONAL_API_KEY = "sk_test_1" }
ok = { configured = true }
"#,
        r#"pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> {
    Ok(Output { configured: cx.secrets.is_set("OPTIONAL_API_KEY") })
}
"#,
    );
    script(
        &dir,
        "hooks/stripe",
        r#"kind = "action"
route = "POST /hooks/stripe"
actor = "public"

[webhook]
secret = "OPTIONAL_STRIPE_HOOK"
scheme = "stripe"
optional = true

[output]
ok = "bool"

[[example]]
name = "signed request succeeds"
payload = '{"id":"evt_1"}'
ok = { ok = true }

[[example]]
name = "unsigned request refused"
signed = false
payload = '{"id":"evt_1"}'
err = "unauthorized"
"#,
        r#"pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> {
    Ok(Output { ok: true })
}
"#,
    );

    let (ok, out) = kumi(&dir, &["test"]);
    assert!(ok, "kumi test failed:\n{out}");

    // Build and start the server WITHOUT OPTIONAL_API_KEY or OPTIONAL_STRIPE_HOOK set!
    let (ok, out) = kumi(&dir, &["build"]);
    assert!(ok, "kumi build failed:\n{out}");
    let bin = dir.join(".kumi/dev/optsec");
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let addr = listener.local_addr().expect("addr");
    drop(listener);
    let mut child = std::process::Command::new(&bin)
        .env("KUMI_ADDR", addr.to_string())
        .env("KUMI_DB", dir.join("live.db"))
        .env("KUMI_DEV", "1")
        .env_remove("OPTIONAL_API_KEY")
        .env_remove("OPTIONAL_STRIPE_HOOK")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("spawn built binary");
    let mut raw_status = String::new();
    let mut raw_hook = String::new();
    for _ in 0..40 {
        if let Ok(mut sock) = std::net::TcpStream::connect(addr) {
            use std::io::{Read, Write};
            let _ = sock.set_read_timeout(Some(std::time::Duration::from_secs(2)));
            let _ = sock
                .write_all(b"POST /status HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}");
            let _ = sock.read_to_string(&mut raw_status);
            if !raw_status.is_empty() {
                break;
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    if let Ok(mut sock) = std::net::TcpStream::connect(addr) {
        use std::io::{Read, Write};
        let _ = sock.set_read_timeout(Some(std::time::Duration::from_secs(2)));
        let _ = sock
            .write_all(b"POST /hooks/stripe HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}");
        let _ = sock.read_to_string(&mut raw_hook);
    }
    let _ = child.kill();
    let _ = child.wait();
    assert!(raw_status.contains("HTTP/1.1 200 OK") && raw_status.contains("\"configured\":false"), "status failed:\n{raw_status}");
    assert!(raw_hook.contains("HTTP/1.1 401"), "unconfigured optional webhook must answer 401:\n{raw_hook}");
}

#[test]
fn island_export_mount_is_auto_invoked_in_bundle() {
    let has_bundler = ["bun", "esbuild"].into_iter().any(|bin| std::process::Command::new(bin).arg("--version").output().is_ok_and(|o| o.status.success()));
    if !has_bundler {
        eprintln!("skipped: neither bun nor esbuild found on PATH (island bundling test skipped)");
        return;
    }
    let dir = tmp("batch5-island-mount");
    let _ = std::fs::remove_dir_all(&dir);
    write(&dir, "kumi.toml", "name = \"islemnt\"\n");
    write(&dir, "schema.sql", "CREATE TABLE items (id INTEGER PRIMARY KEY);\n");
    script(
        &dir,
        "pages/cat",
        r#"kind = "page"
route = "GET /"
actor = "public"
title = "Catalogue"

[output]
count = "int"

[[example]]
name = "renders page with island"
ok = { count = 42 }
html_contains = ["data-island", "kumi-island-props", "/_kumi/islands/"]
"#,
        r#"pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> {
    Ok(Output { count: 42 })
}
"#,
    );
    write(&dir, "scripts/pages/cat/view.html", "<div data-island>{{ count }}</div>\n");
    write(
        &dir,
        "scripts/pages/cat/island.ts",
        r#"export function mount(root: HTMLElement, props: { count: number }) {
    root.setAttribute("data-mounted-count", String(props.count));
}
"#,
    );
    let (ok, out) = kumi(&dir, &["test"]);
    assert!(ok, "kumi test failed:\n{out}");
    let js_file = std::fs::read_dir(dir.join(".kumi/islands"))
        .expect("islands dir")
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .find(|p| p.extension().is_some_and(|x| x == "js"))
        .expect("bundled island js");
    let js = std::fs::read_to_string(&js_file).expect("read island js");
    assert!(js.contains("kumi-island-props") && js.contains("data-mounted-count"), "bundled island must auto-mount `export function mount`:\n{js}");
}
