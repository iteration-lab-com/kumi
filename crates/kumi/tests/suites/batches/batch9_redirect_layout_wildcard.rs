//! End-to-end tests for Batch 9 ergonomics:
//! - Conditional page redirect (`Err(Error::Redirect("/target".into()))`) in tests, interpreter, and live HTTP
//! - Layout `{{ page.<field> }}` / `{% if page.<field> %}` shared across pages with and without those fields
//! - Action `redirect = { back = "/fallback" }` (same-origin Referer vs fallback)
//! - Wildcard `{ host = "*" }` graceful `status == 0` on plain `http://` / malformed user URLs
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

fn send_http(port: u16, req: &str) -> String {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    s.write_all(req.as_bytes()).unwrap();
    let mut buf = String::new();
    let _ = s.read_to_string(&mut buf);
    buf
}

#[test]
fn batch9_page_redirect_layout_page_vars_back_fallback_and_wildcard_http() {
    let dir = tmpkit::own(std::env::temp_dir().join(format!("kumi-batch9-{}", std::process::id())));
    write(
        &dir,
        "kumi.toml",
        r#"name = "batch9"
format = 1
schema = "schema.sql"
default_layout = "app"
"#,
    );
    write(&dir, "schema.sql", "CREATE TABLE items (id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL);\n");
    // Layout using `page.lean_shell`, `page.pending_count`, and `page.tab == "billing"`.
    write(
        &dir,
        "layouts/app.html",
        r#"<!doctype html><html><head><title>{{ title }}</title></head><body class="{% if page.lean_shell %}lean{% else %}full{% end %}">{% if page.pending_count %}<span class="badge">{{ page.pending_count }}</span>{% end %}{% if page.tab == "billing" %}<span class="tab-billing">BILL</span>{% end %}{{ content }}</body></html>"#,
    );

    // Page 1: declares `lean_shell`, `pending_count`, `tab` AND conditionally returns `Error::Redirect`.
    write(
        &dir,
        "scripts/portal/home/spec.toml",
        r#"kind = "page"
route = "GET /portal"
actor = "public"
title = "Portal"

[input]
go = { type = "text", max = 60, optional = true }

[output]
lean_shell = "bool"
pending_count = "int"
tab = "text"

[[example]]
name = "renders layout vars from page output"
input = {}
ok = { lean_shell = true, pending_count = 7, tab = "billing" }
html_contains = ["class=\"lean\"", "<span class=\"badge\">7</span>", "BILL"]

[[example]]
name = "redirects conditionally when go is set"
input = { go = "/welcome" }
err = "redirect"
headers_contain = ["location: /welcome"]
"#,
    );
    write(
        &dir,
        "scripts/portal/home/body.rs",
        r#"pub fn run(_cx: &mut Cx, input: Input) -> Result<Output, Error> {
    if let Some(target) = input.go {
        if target.starts_with('/') && !target.starts_with("//") {
            return Err(Error::Redirect(target));
        }
    }
    Ok(Output { lean_shell: true, pending_count: 7, tab: "billing".to_string() })
}
"#,
    );
    write(&dir, "scripts/portal/home/view.html", "<main>Portal body</main>");

    // Page 2: uses the EXACT SAME layout `app.html` without declaring ANY of those layout fields!
    write(
        &dir,
        "scripts/portal/plain/spec.toml",
        r#"kind = "page"
route = "GET /plain"
actor = "public"
title = "Plain"

[output]
note = "text"

[[example]]
name = "renders full shell cleanly when page layout fields are absent"
ok = { note = "hi" }
html_contains = ["class=\"full\"", "hi"]
html_lacks = ["class=\"badge\"", "BILL"]
"#,
    );
    write(
        &dir,
        "scripts/portal/plain/body.rs",
        r#"pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> {
    Ok(Output { note: "hi".to_string() })
}
"#,
    );
    write(&dir, "scripts/portal/plain/view.html", "<main>{{ note }}</main>");

    // Action with `redirect = { back = "/portal" }`.
    write(
        &dir,
        "scripts/portal/ping/spec.toml",
        r#"kind = "action"
route = "POST /portal/ping"
actor = "public"
redirect = { back = "/portal" }

[output]
ok = "bool"

[[example]]
name = "succeeds"
ok = { ok = true }
"#,
    );
    write(&dir, "scripts/portal/ping/body.rs", "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> { Ok(Output { ok: true }) }\n");

    // Wildcard `{ host = "*" }` job receiving plain `http://` URL gracefully gets status 0 (not internal error).
    write(
        &dir,
        "scripts/crawler/fetch/spec.toml",
        r#"kind = "job"

[input]
url = { type = "text", min = 1, max = 300 }

[output]
status = "int"

[effects]
http = [{ host = "*" }]

[[example]]
name = "plain http url under wildcard returns status 0 instead of internal error"
input = { url = "http://example.com/feed.xml" }
ok = { status = 0 }

[[example]]
name = "https url succeeds"
input = { url = "https://example.com/feed.xml" }
http = [{ status = 200, body = "ok" }]
ok = { status = 200 }
"#,
    );
    write(
        &dir,
        "scripts/crawler/fetch/body.rs",
        r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let ans = cx.http.get(&input.url);
    Ok(Output { status: ans.status })
}
"#,
    );

    // 1. Run `kumi test` (compiled + interpreter).
    let out = Command::new(kumi()).args(["test", "--dir", dir.to_str().unwrap()]).env("KUMI_INCREMENTAL", "0").output().unwrap();
    let combined = format!("{}\n{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(out.status.success(), "kumi test failed:\n{combined}");

    // 2. Verify interpreter parity on `portal` shard (`Error::Redirect` + `page.<field>`).
    let quick = Command::new(kumi()).args(["test", "--quick", "portal", "--dir", dir.to_str().unwrap()]).output().unwrap();
    let quick_out = format!("{}\n{}", String::from_utf8_lossy(&quick.stdout), String::from_utf8_lossy(&quick.stderr));
    assert!(quick.status.success(), "kumi test --quick portal failed:\n{quick_out}");
    assert!(!quick_out.contains("not run by the interpreter"), "portal scripts should run in interpreter:\n{quick_out}");

    // 3. Build dev binary and verify live HTTP behavior of `Error::Redirect` and `redirect = { back = "/portal" }`.
    let built = Command::new(kumi()).args(["build", "--dir", dir.to_str().unwrap()]).env("KUMI_INCREMENTAL", "0").output().unwrap();
    assert!(built.status.success(), "kumi build failed:\n{}", String::from_utf8_lossy(&built.stderr));
    let bin = dir.join(".kumi/dev/batch9");
    let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let child = Command::new(&bin)
        .env("KUMI_ADDR", format!("127.0.0.1:{port}"))
        .env("KUMI_DB", dir.join("live.db"))
        .env("KUMI_SECRET", "batch9-test-secret-key-at-least-32-bytes")
        .env("KUMI_DEV", "1")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let _kill = Kill(child);

    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if TcpStream::connect(("127.0.0.1", port)).is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }

    // Conditional page redirect returns 303 -> /welcome.
    let r1 = send_http(port, &format!("GET /portal?go=/welcome HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAccept: text/html\r\nConnection: close\r\n\r\n"));
    assert!(r1.starts_with("HTTP/1.1 303 ") && r1.to_ascii_lowercase().contains("location: /welcome\r\n"), "unexpected redirect resp:\n{r1}");

    // Action `redirect = { back = "/portal" }` with same-origin Referer -> /plain.
    let r2 = send_http(
        port,
        &format!(
            "POST /portal/ping HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: http://127.0.0.1:{port}\r\nReferer: http://127.0.0.1:{port}/plain\r\nAccept: text/html\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        ),
    );
    assert!(r2.starts_with("HTTP/1.1 303 ") && r2.to_ascii_lowercase().contains("location: /plain\r\n"), "unexpected back-referer resp:\n{r2}");

    // Action `redirect = { back = "/portal" }` without Referer -> fallback /portal.
    let r3 = send_http(
        port,
        &format!(
            "POST /portal/ping HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: http://127.0.0.1:{port}\r\nAccept: text/html\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        ),
    );
    assert!(r3.starts_with("HTTP/1.1 303 ") && r3.to_ascii_lowercase().contains("location: /portal\r\n"), "unexpected back-fallback resp:\n{r3}");
}
