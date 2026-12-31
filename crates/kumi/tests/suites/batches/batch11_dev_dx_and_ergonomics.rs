//! End-to-end tests for Batch 11 developer DX & ergonomics:
//! - `kumi serve --port <PORT>` and live-from-disk `/static/*` (`KUMI_DEV_STATIC`, 0 ms CSS edits)
//! - `| year` template filter, `mail_lacks`, `cache = { until = "midnight", tz = "Europe/Copenhagen" }`
//! - Local-variable shadowing in E010 recursion check
//! - Static `E042` check for waited `cx.http` after top-level `cx.db` write
//! - Accurate `http_not_contains` -> `http_lacks` typo hint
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

fn send_http(port: u16, req: &str) -> String {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    s.write_all(req.as_bytes()).unwrap();
    let mut buf = String::new();
    let _ = s.read_to_string(&mut buf);
    buf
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
    panic!("server on port {port} did not answer `{needle}` within {timeout:?}; last:\n{last}");
}

#[test]
fn batch11_dev_static_live_from_disk_and_serve_port_flag() {
    let dir = tmpkit::own(std::env::temp_dir().join(format!("kumi-batch11-devstatic-{}", std::process::id())));
    write(&dir, "kumi.toml", "name = \"devstatic\"\nformat = 1\nschema = \"schema.sql\"\n");
    write(&dir, "schema.sql", "CREATE TABLE items (id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL);\n");
    write(&dir, "static/site.css", "body { color: #111111; }\n");
    write(
        &dir,
        "scripts/site/home/spec.toml",
        "kind = \"page\"\nroute = \"GET /\"\nactor = \"public\"\n[output]\nmsg = \"text\"\n[[example]]\nname = \"ok\"\nok = { msg = \"ok\" }\n",
    );
    write(&dir, "scripts/site/home/body.rs", "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> { Ok(Output { msg: \"ok\".into() }) }\n");
    write(&dir, "scripts/site/home/view.html", "<link rel=\"stylesheet\" href=\"/static/site.css\"><p>{{ msg }}</p>\n");

    let port = free_port();
    let _srv =
        Kill(Command::new(kumi()).args(["serve", "--port", &port.to_string()]).current_dir(&dir).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap());

    let css1 = wait_ready(port, "/static/site.css", "#111111", Duration::from_secs(120));
    assert!(css1.to_ascii_lowercase().contains("cache-control: public, no-cache"), "{css1}");

    // Edit static/site.css AND add a brand-new static/extra.txt on disk without restarting!
    write(&dir, "static/site.css", "body { color: #22aa55; }\n");
    write(&dir, "static/extra.txt", "live-from-disk-new-file\n");

    let css2 = send_http(port, &format!("GET /static/site.css HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"));
    assert!(css2.starts_with("HTTP/1.1 200") && css2.contains("#22aa55"), "expected instant live CSS update:\n{css2}");

    let extra = send_http(port, &format!("GET /static/extra.txt HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"));
    assert!(extra.starts_with("HTTP/1.1 200") && extra.contains("live-from-disk-new-file"), "expected new static file live from disk:\n{extra}");

    // Traversal must remain blocked.
    let trav = send_http(port, &format!("GET /static/../kumi.toml HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"));
    assert!(!trav.starts_with("HTTP/1.1 200"), "path traversal must be blocked:\n{trav}");
}

#[test]
fn batch11_year_filter_mail_lacks_tz_cache_and_shadowed_local() {
    let dir = tmpkit::own(std::env::temp_dir().join(format!("kumi-batch11-ergo-{}", std::process::id())));
    write(&dir, "kumi.toml", "name = \"b11ergo\"\nformat = 1\nschema = \"schema.sql\"\n");
    write(&dir, "schema.sql", "CREATE TABLE items (id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL);\n");

    // 1. Page using `| year`, `cache = { until = "midnight", tz = "Europe/Copenhagen" }`, and local shadowing a fn name.
    write(
        &dir,
        "scripts/site/home/spec.toml",
        r#"kind = "page"
route = "GET /"
actor = "public"
cache = { until = "midnight", tz = "Europe/Copenhagen" }

[output]
ts = "int"
day = "date"
dt = "datetime"
doubled = "int"

[[example]]
name = "renders year filter and local shadow"
now = 1796860800000
ok = { doubled = 14 }
html_contains = ["TS:2026", "DATE:2026", "DT:2026"]
"#,
    );
    write(
        &dir,
        "scripts/site/home/body.rs",
        r#"fn helper(n: i64) -> i64 {
    let helper = n + 1;
    helper * 2
}

pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> {
    let dt = DateTime::from_ms(cx.now);
    Ok(Output { ts: cx.now, day: dt.date(), dt, doubled: helper(6) })
}
"#,
    );
    write(&dir, "scripts/site/home/view.html", "<p>TS:{{ ts | year }} DATE:{{ day | year }} DT:{{ dt | year }} V:{{ doubled }}</p>\n");

    // 2. Action testing `mail_lacks` (in both interpreter and compiled test).
    write(
        &dir,
        "scripts/site/notify/spec.toml",
        r#"kind = "action"
route = "POST /notify"
actor = "public"

[input]
email = { type = "text", min = 3, max = 120 }

[output]
sent = "bool"

[effects]
mail = true

[[example]]
name = "sends clean mail without secret"
input = { email = "ada@example.com" }
ok = { sent = true }
mails = 1
mail_contains = ["ada@example.com", "Welcome"]
mail_lacks = ["super-secret-token"]
"#,
    );
    write(
        &dir,
        "scripts/site/notify/body.rs",
        "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    cx.mail.send(&input.email, \"Welcome\", \"Hello from Kumi\");\n    Ok(Output { sent: true })\n}\n",
    );

    for args in [&["test", "--quick"][..], &["test"][..]] {
        let out = Command::new(kumi()).args(args).current_dir(&dir).output().unwrap();
        assert!(out.status.success(), "kumi {:?} failed:\n{}{}", args, String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    }
}

#[test]
fn batch11_static_checks_http_after_write_tz_validation_and_typo_hints() {
    let dir = tmpkit::own(std::env::temp_dir().join(format!("kumi-batch11-checks-{}", std::process::id())));
    write(&dir, "kumi.toml", "name = \"b11checks\"\nformat = 1\nschema = \"schema.sql\"\n");
    write(&dir, "schema.sql", "CREATE TABLE items (id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL);\n");

    // 1. Typo `http_not_contains` -> must hint `http_lacks`, AND waited HTTP after top-level DB write -> E042.
    write(
        &dir,
        "scripts/a/bad_http/spec.toml",
        r#"kind = "action"
route = "POST /bad"
actor = "public"

[input]
name = { type = "text", min = 1, max = 40 }

[output]
id = "int"

[effects]
write = ["items"]
http = ["api.example.com"]

[query.insert]
sql = "INSERT INTO items (name) VALUES (:name)"
args = { name = "text" }
returns = "id"

[[example]]
name = "typo and write before http"
input = { name = "x" }
ok = {}
http_not_contains = ["secret"]
"#,
    );
    write(
        &dir,
        "scripts/a/bad_http/body.rs",
        r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let id = cx.db.insert(&input.name)?;
    let _ = cx.http.get("https://api.example.com/ping");
    Ok(Output { id })
}
"#,
    );

    // 2. Invalid cache timezone -> E047.
    write(
        &dir,
        "scripts/a/bad_tz/spec.toml",
        "kind = \"page\"\nroute = \"GET /tz\"\nactor = \"public\"\ncache = { until = \"midnight\", tz = \"Mars/Olympus\" }\n[output]\nx = \"int\"\n[[example]]\nname = \"ok\"\nok = { x = 1 }\n",
    );
    write(&dir, "scripts/a/bad_tz/body.rs", "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> { Ok(Output { x: 1 }) }\n");
    write(&dir, "scripts/a/bad_tz/view.html", "<p>{{ x }}</p>\n");

    let out = Command::new(kumi()).arg("check").current_dir(&dir).output().unwrap();
    let combined = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(!out.status.success(), "expected kumi check to fail:\n{combined}");
    assert!(combined.contains("did you mean `http_lacks`?"), "{combined}");
    assert!(combined.contains("runs after a database write in `run`"), "{combined}");
    assert!(combined.contains("not a supported IANA time zone"), "{combined}");
}
