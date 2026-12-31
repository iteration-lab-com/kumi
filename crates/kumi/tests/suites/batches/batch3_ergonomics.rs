//! Integration tests for Batch 3 SaaS ergonomics:
//! 1. App-wide `[security]` CSP in `kumi.toml` + `headers_contain` in `[[example]]`.
//! 2. Utility CSS link ordering (before layout `<link rel="stylesheet">`) + `[ui] preflight = false`.
//! 3. Constant-time `cx.secrets.equals("NAME", candidate)` via `[effects] secrets = [...]` + staged test secrets.
//! 4. Timezone-aware schedules (`schedule = "daily 05:00 Europe/Copenhagen"`).
//! 5. Multipart HTML email + `Reply-To` via `cx.mail.send_html` and `cx.mail.send_with`.
use crate::pgkit;
use pgkit::*;

#[test]
fn security_csp_and_tailwind_preflight_order() {
    let dir = tmp("batch3-csp-ui");
    let _ = std::fs::remove_dir_all(&dir);
    write(
        &dir,
        "kumi.toml",
        r#"name = "cspui"
default_layout = "site"

[ui]
tailwind = true
preflight = false

[security]
img_src = ["https://cdn.example.com"]
media_src = ["https://media.example.com"]
connect_src = ["https://api.example.com"]
"#,
    );
    write(&dir, "schema.sql", "CREATE TABLE items (id INTEGER PRIMARY KEY);\n");
    write(&dir, "static/site.css", "h1 { font-size: 2rem; }\n");
    write(
        &dir,
        "layouts/site.html",
        r#"<!doctype html>
<html lang="da">
<head>
<meta charset="utf-8">
<title>{{ title }}</title>
<link rel="stylesheet" href="/static/site.css">
</head>
<body>{{ content }}</body>
</html>
"#,
    );
    script(
        &dir,
        "pages/home",
        r#"kind = "page"
route = "GET /"
actor = "public"
title = "Forside æøå"

[output]
heading = "text"

[[example]]
name = "renders with app CSP and utility CSS before site.css"
ok = { heading = "Velkommen" }
html_contains = ["/_kumi/app.", "/static/site.css", "Velkommen"]
headers_contain = [
    "img-src 'self' data: https://cdn.example.com",
    "media-src 'self' https://media.example.com",
    "connect-src 'self' https://api.example.com",
]
"#,
        r#"pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> {
    Ok(Output { heading: "Velkommen".to_string() })
}
"#,
    );
    write(&dir, "scripts/pages/home/view.html", "<h1 class=\"text-lg font-bold\">{{ heading }}</h1>\n");

    // Verify compiled + interpreter tests pass.
    let (ok, out) = kumi(&dir, &["test", "--quick"]);
    assert!(ok, "kumi test --quick failed:\n{out}");
    let (ok, out) = kumi(&dir, &["test"]);
    assert!(ok, "kumi test failed:\n{out}");

    // Verify preflight = false omitted the built-in reset from generated app.<hash>.css.
    let css_dir = dir.join(".kumi/css");
    let css_file = std::fs::read_dir(&css_dir)
        .expect("css dir")
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .find(|p| p.extension().is_some_and(|x| x == "css"))
        .expect("compiled css");
    let css = std::fs::read_to_string(&css_file).expect("read css");
    assert!(!css.contains("h1,h2,h3,h4,h5,h6{font-size:inherit"), "preflight = false must omit reset:\n{css}");
    assert!(css.contains(".font-bold"), "utility classes still emitted:\n{css}");

    // Verify utility CSS link is emitted BEFORE /static/site.css in the actual rendered page,
    // AND verify the live server sends the merged app-wide `[security]` CSP header!
    let (ok, out) = kumi(&dir, &["build"]);
    assert!(ok, "kumi build failed:\n{out}");
    let bin = dir.join(".kumi/dev/cspui");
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
    let mut raw = String::new();
    for _ in 0..40 {
        if let Ok(mut sock) = std::net::TcpStream::connect(addr) {
            use std::io::{Read, Write};
            let _ = sock.set_read_timeout(Some(std::time::Duration::from_secs(2)));
            let _ = sock.write_all(b"GET / HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
            let _ = sock.read_to_string(&mut raw);
            if !raw.is_empty() {
                break;
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let _ = child.kill();
    let _ = child.wait();
    assert!(raw.contains("HTTP/1.1 200 OK"), "live GET / failed:\n{raw}");
    assert!(raw.contains("img-src 'self' data: https://cdn.example.com"), "missing img-src CSP:\n{raw}");
    assert!(raw.contains("media-src 'self' https://media.example.com"), "missing media-src CSP:\n{raw}");
    assert!(raw.contains("connect-src 'self' https://api.example.com"), "missing connect-src CSP:\n{raw}");
    let app_pos = raw.find("/_kumi/app.").expect("app css href in live HTML");
    let site_pos = raw.find("/static/site.css").expect("site.css href in live HTML");
    assert!(app_pos > site_pos, "utility CSS must be injected AFTER layout stylesheets ({app_pos} vs {site_pos}) while preflight lives in @layer base:\n{raw}");

    // Verify unsafe-inline in script_src is refused at kumi check (both direct and space-smuggled),
    // and commas cannot split CSP policies.
    for (label, cfg) in [
        ("direct unsafe-inline", "script_src = [\"'unsafe-inline'\"]"),
        ("space-smuggled unsafe-inline", "script_src = [\"https://cdn.example.com 'unsafe-inline'\"]"),
        ("comma policy split", "img_src = [\"https://cdn.example.com,default-src\"]"),
    ] {
        write(&dir, "kumi.toml", &format!("name = \"cspui\"\n[security]\n{cfg}\n"));
        let (ok, out) = kumi(&dir, &["check"]);
        assert!(!ok && out.contains("E003"), "{label} must be refused:\n{out}");
    }
}

#[test]
fn secrets_equals_rich_mail_and_tz_schedule() {
    let dir = tmp("batch3-sec-mail");
    let _ = std::fs::remove_dir_all(&dir);
    write(&dir, "kumi.toml", "name = \"secmail\"\n");
    write(&dir, "schema.sql", "CREATE TABLE items (id INTEGER PRIMARY KEY);\n");
    script(
        &dir,
        "hooks/verify",
        r#"kind = "page"
route = "GET /hook"
actor = "public"

[input]
token = { type = "text", max = 200, param = "hub.verify_token" }
challenge = { type = "text", max = 200, param = "hub.challenge" }

[output]
file = { types = ["text/plain"], max_bytes = 1024 }

[effects]
secrets = ["META_VERIFY_TOKEN"]

[[example]]
name = "matching verify token succeeds"
secrets = { META_VERIFY_TOKEN = "dk-verify-99" }
input = { token = "dk-verify-99", challenge = "chal-123" }
ok = {}
file_text_contains = ["chal-123"]

[[example]]
name = "wrong verify token is refused"
secrets = { META_VERIFY_TOKEN = "dk-verify-99" }
input = { token = "wrong", challenge = "chal-123" }
err = "forbidden"
"#,
        r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    if !cx.secrets.equals("META_VERIFY_TOKEN", &input.token) {
        return Err(Error::Forbidden);
    }
    Ok(Output { file: FileAnswer::inline_text("challenge.txt", "text/plain", input.challenge) })
}
"#,
    );
    script(
        &dir,
        "mail/digest",
        r#"kind = "job"
schedule = "daily 05:00 Europe/Copenhagen"

[effects]
mail = true

[[example]]
name = "queues multipart HTML mail with reply_to"
ok = {}
mails = 1
mail_contains = ["<h1>Mandagsmail</h1>", "svar@example.com"]
"#,
        r#"pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> {
    cx.mail.send_with(
        "ada@example.com",
        "Mandagsmail",
        "Hej Ada",
        Some("<h1>Mandagsmail</h1>"),
        Some("svar@example.com"),
    );
    Ok(Output {})
}
"#,
    );

    // Quick interpreter + full compiled test must both pass.
    let (ok, out) = kumi(&dir, &["test", "--quick"]);
    assert!(ok, "kumi test --quick failed:\n{out}");
    let (ok, out) = kumi(&dir, &["test"]);
    assert!(ok, "kumi test failed:\n{out}");

    // Unknown time zone in schedule must fail kumi check cleanly.
    write(
        &dir,
        "scripts/mail/digest/spec.toml",
        r#"kind = "job"
schedule = "daily 05:00 Mars/Olympus"

[effects]
mail = true
"#,
    );
    let (ok, out) = kumi(&dir, &["check"]);
    assert!(!ok && out.contains("unknown time zone"), "unknown tz must fail check:\n{out}");
}
