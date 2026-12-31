//! Integration tests for Batch 7 polish:
//! 1. `[messages]` localized built-in error text overrides + `layouts/error.html` `{% if status == 404 %}` rendering + `E020` validation
//! 2. `[static] root = ["badge.svg", "embed.js"]` custom root static aliases
//! 3. Repeated `cx.jobs.<name>_once` with the same key deduplicates in-call (so `jobs = 1` in examples)
//! 4. Per-file `helpers/*_test.rs` isolation (one broken helper test file does not block `kumi test helpers/<other>`)
//! 5. Unused `[ui] tailwind = true` emits a clear preflight-only note on stderr
use crate::pgkit;
use pgkit::*;

#[test]
fn messages_error_template_static_roots_and_unused_tailwind_note() {
    let dir = tmp("batch7-messages-static-error");
    let _ = std::fs::remove_dir_all(&dir);
    write(
        &dir,
        "kumi.toml",
        r#"name = "b7app"
default_layout = "site"

[ui]
tailwind = true

[messages]
not_found = "Siden blev ikke fundet."
unauthorized = "Log ind for at fortsætte."

[static]
root = ["badge.svg", "embed.js"]
"#,
    );
    write(&dir, "schema.sql", "CREATE TABLE items (id INTEGER PRIMARY KEY);\n");
    write(&dir, "static/badge.svg", "<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>\n");
    write(&dir, "static/embed.js", "console.log('embed');\n");
    write(&dir, "layouts/site.html", "<!doctype html><html><head><title>{{ title }}</title></head><body>{{ content }}</body></html>\n");
    write(
        &dir,
        "layouts/error.html",
        r#"<!doctype html>
<html>
<head><title>{{ status }}</title></head>
<body>
{% if status == 404 %}<h1>404-CUSTOM</h1>{% else %}<h1>OTHER-{{ status }}</h1>{% end %}
<p>{{ message }}</p>
</body>
</html>
"#,
    );
    script(
        &dir,
        "site/home",
        r#"kind = "page"
route = "GET /"
actor = "public"

[output]
ok = "bool"

[[example]]
name = "renders plain page with no tailwind utilities"
ok = { ok = true }
"#,
        r#"pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> {
    Ok(Output { ok: true })
}
"#,
    );
    write(&dir, "scripts/site/home/view.html", "<p>Hej</p>\n");

    script(
        &dir,
        "site/private",
        r#"kind = "page"
route = "GET /private"
actor = "user"

[output]
ok = "bool"

[[example]]
name = "signed-in caller passes"
actor = { id = 1, role = "user" }
ok = { ok = true }
"#,
        r#"pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> {
    Ok(Output { ok: true })
}
"#,
    );
    write(&dir, "scripts/site/private/view.html", "<p>Secret</p>\n");

    let (ok, out) = kumi(&dir, &["check"]);
    assert!(ok, "kumi check failed:\n{out}");
    assert!(out.contains("matched 0 utility classes") && out.contains("preflight = false"), "expected unused-tailwind note on stderr:\n{out}");

    let (ok, out) = kumi(&dir, &["build"]);
    assert!(ok, "kumi build failed:\n{out}");
    let bin = dir.join(".kumi/dev/b7app");
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let addr = listener.local_addr().expect("addr");
    drop(listener);
    let mut child = std::process::Command::new(&bin)
        .env("KUMI_ADDR", addr.to_string())
        .env("KUMI_DB", dir.join("live.db"))
        .env("KUMI_DEV", "1")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("spawn built binary");

    let fetch = |req: &str| -> String {
        use std::io::{Read, Write};
        for _ in 0..40 {
            if let Ok(mut sock) = std::net::TcpStream::connect(addr) {
                let _ = sock.set_read_timeout(Some(std::time::Duration::from_secs(2)));
                let _ = sock.write_all(req.as_bytes());
                let mut buf = String::new();
                let _ = sock.read_to_string(&mut buf);
                if !buf.is_empty() {
                    return buf;
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        String::new()
    };

    let not_found_html = fetch("GET /missing HTTP/1.1\r\nHost: localhost\r\nAccept: text/html\r\nConnection: close\r\n\r\n");
    let unauth_json = fetch("GET /private HTTP/1.1\r\nHost: localhost\r\nAccept: application/json\r\nConnection: close\r\n\r\n");
    let badge = fetch("GET /badge.svg HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
    let embed_js = fetch("GET /embed.js HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");

    let _ = child.kill();
    let _ = child.wait();

    assert!(not_found_html.contains("HTTP/1.1 404"), "expected 404:\n{not_found_html}");
    assert!(not_found_html.contains("<h1>404-CUSTOM</h1>"), "error template if-status-404 failed:\n{not_found_html}");
    assert!(!not_found_html.contains("{% if"), "raw template tag leaked:\n{not_found_html}");
    assert!(not_found_html.contains("Siden blev ikke fundet."), "custom [messages] not_found missing:\n{not_found_html}");

    assert!(unauth_json.contains("HTTP/1.1 401"), "expected 401:\n{unauth_json}");
    assert!(unauth_json.contains("Log ind for at fortsætte."), "custom [messages] unauthorized missing:\n{unauth_json}");

    assert!(badge.contains("HTTP/1.1 200 OK") && badge.contains("image/svg+xml"), "badge.svg root alias failed:\n{badge}");
    assert!(embed_js.contains("HTTP/1.1 200 OK") && embed_js.contains("console.log('embed')"), "embed.js root alias failed:\n{embed_js}");

    // Invalid tag in layouts/error.html must be caught by kumi check (E020).
    write(&dir, "layouts/error.html", "<p>{{ message }}</p>{% if actor %}hi{% end %}\n");
    let (ok, out) = kumi(&dir, &["check"]);
    assert!(!ok && out.contains("E020"), "expected E020 for unsupported tag in error.html:\n{out}");
}

#[test]
fn once_job_dedupes_in_call_and_helper_test_files_are_isolated() {
    let dir = tmp("batch7-once-and-helper-isolation");
    let _ = std::fs::remove_dir_all(&dir);
    write(&dir, "kumi.toml", "name = \"dedupeapp\"\n");
    write(&dir, "schema.sql", "CREATE TABLE items (id INTEGER PRIMARY KEY);\n");
    write(&dir, "helpers/math.rs", "pub fn double(x: i64) -> i64 { x * 2 }\n");
    write(&dir, "helpers/good_test.rs", "#[test]\nfn doubles_cleanly() {\n    assert_eq!(helpers::math::double(21), 42);\n}\n");
    write(&dir, "helpers/broken_test.rs", "#[test]\nfn fails_compile() {\n    let _: i64 = \"not an int\";\n}\n");
    script(
        &dir,
        "work/ping",
        r#"kind = "job"

[input]
id = "int"

[[example]]
name = "runs ping job"
input = { id = 1 }
ok = {}
"#,
        "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> { Ok(Output {}) }\n",
    );
    script(
        &dir,
        "work/enqueue",
        r#"kind = "action"
route = "POST /enqueue"
actor = "public"

[effects]
jobs = ["work/ping"]

[[example]]
name = "repeated _once with same key counts as 1 job"
ok = {}
jobs = 1
"#,
        r#"pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> {
    cx.jobs.work_ping_once(0, "same-key", 1);
    cx.jobs.work_ping_once(0, "same-key", 1);
    Ok(Output {})
}
"#,
    );

    // `_once` deduplication must pass in both interpreter (`--quick`) and compiled tests!
    let (ok, out) = kumi(&dir, &["test", "--quick", "work"]);
    assert!(ok, "kumi test --quick work failed:\n{out}");
    let (ok, out) = kumi(&dir, &["test", "work"]);
    assert!(ok, "kumi test work failed:\n{out}");

    // Isolated helper tests: `helpers/good` must still pass even while `helpers/broken_test.rs` has a compile error!
    let (ok, out) = kumi(&dir, &["test", "helpers/good"]);
    assert!(ok, "kumi test helpers/good failed despite isolation:\n{out}");
}
