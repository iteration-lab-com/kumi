//! Integration tests for Batch 6 production upgrades:
//! 1. Per-page `frame_ancestors = "*"` (CSP frame-ancestors + omits X-Frame-Options: DENY)
//! 2. `application/xml` script file answers (passes E091, sandboxed CSP)
//! 3. `login = "/login?next={path}"` path+query preservation
//! 4. Layout `{{ query.<name> }}`, `@layer base` preflight + utility CSS after app CSS + in `layouts/error.html`
//! 5. Nested `{% for %}` loops inside `[types.<Name>]` objects + struct field recursion false-positive fix
//! 6. `[effects] crypto = true` (`cx.crypto.seal`/`open`), `Mail::new` + `List-Unsubscribe`,
//!    `cx.meta.{dnt,sec_gpc,accept_language}`, auto-exposed `http` secret names on `cx.secrets`,
//!    and per-host `user_agent` + `follow_redirects`.
use crate::pgkit;
use pgkit::*;

#[test]
fn embed_frame_ancestors_xml_sitemap_login_next_and_layout_query() {
    let dir = tmp("batch6-embed-xml-login");
    let _ = std::fs::remove_dir_all(&dir);
    write(
        &dir,
        "kumi.toml",
        r#"name = "b6app"
login = "/login?next={path}"
default_layout = "site"

[ui]
tailwind = true
"#,
    );
    write(&dir, "schema.sql", "CREATE TABLE items (id INTEGER PRIMARY KEY);\n");
    write(&dir, "static/site.css", "h1 { font-size: 2rem; }\n.btn { display: inline-flex; }\n");
    write(
        &dir,
        "layouts/site.html",
        r#"<!doctype html>
<html>
<head>
<meta charset="utf-8">
<title>{{ title }}</title>
<link rel="stylesheet" href="/static/site.css">
</head>
<body>
<nav>{% if query.provider %}provider={{ query.provider }}{% end %}</nav>
{{ content }}
</body>
</html>
"#,
    );
    write(&dir, "layouts/error.html", "<!doctype html><html><head><title>{{ status }}</title></head><body><h1>{{ message }}</h1></body></html>\n");
    script(
        &dir,
        "site/embed",
        r#"kind = "page"
route = "GET /embed"
actor = "public"
frame_ancestors = "*"

[output]
label = "text"

[[example]]
name = "embed page sets frame-ancestors and omits X-Frame-Options"
ok = { label = "Widget" }
html_contains = ["Widget", "hidden"]
headers_contain = ["frame-ancestors *"]
"#,
        r#"pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> {
    Ok(Output { label: "Widget".to_string() })
}
"#,
    );
    write(&dir, "scripts/site/embed/view.html", "<div class=\"btn hidden\">{{ label }}</div>\n");

    script(
        &dir,
        "site/sitemap",
        r#"kind = "page"
route = "GET /sitemap.xml"
actor = "public"

[output]
file = { types = ["application/xml"], max_bytes = 65536 }

[[example]]
name = "serves XML sitemap"
ok = {}
file_name = "sitemap.xml"
file_type = "application/xml"
file_text_contains = ["<urlset>"]
"#,
        r#"pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> {
    Ok(Output {
        file: FileAnswer::inline_text("sitemap.xml", "application/xml", "<?xml version=\"1.0\"?><urlset></urlset>".to_string()),
    })
}
"#,
    );

    script(
        &dir,
        "site/secret",
        r#"kind = "page"
route = "GET /app/secret"
actor = "user"

[output]
ok = "bool"

[[example]]
name = "signed-in caller sees page"
actor = { id = 1, role = "user" }
ok = { ok = true }
"#,
        r#"pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> {
    Ok(Output { ok: true })
}
"#,
    );
    write(&dir, "scripts/site/secret/view.html", "<p>secret</p>\n");

    let (ok, out) = kumi(&dir, &["test"]);
    assert!(ok, "kumi test failed:\n{out}");

    // Verify default preflight is wrapped in `@layer base{...}`.
    let css_file = std::fs::read_dir(dir.join(".kumi/css"))
        .expect("css dir")
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .find(|p| p.extension().is_some_and(|x| x == "css"))
        .expect("compiled css");
    let css = std::fs::read_to_string(&css_file).expect("read css");
    assert!(css.starts_with("@layer base{"), "preflight must be wrapped in @layer base:\n{css}");
    assert!(css.contains(".hidden{display:none}"), "utilities must be emitted unlayered:\n{css}");

    // Build and verify live HTTP behavior for embed headers, layout query, login?next={path}, XML, and error page CSS.
    let (ok, out) = kumi(&dir, &["build"]);
    assert!(ok, "kumi build failed:\n{out}");
    let bin = dir.join(".kumi/dev/b6app");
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

    let embed = fetch("GET /embed?provider=acme HTTP/1.1\r\nHost: localhost\r\nAccept: text/html\r\nConnection: close\r\n\r\n");
    let xml = fetch("GET /sitemap.xml HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
    let login = fetch("GET /app/secret?tab=2 HTTP/1.1\r\nHost: localhost\r\nAccept: text/html\r\nConnection: close\r\n\r\n");
    let not_found = fetch("GET /does-not-exist HTTP/1.1\r\nHost: localhost\r\nAccept: text/html\r\nConnection: close\r\n\r\n");

    let _ = child.kill();
    let _ = child.wait();

    assert!(embed.contains("HTTP/1.1 200 OK"), "embed failed:\n{embed}");
    assert!(embed.contains("frame-ancestors *"), "embed missing frame-ancestors:\n{embed}");
    assert!(!embed.to_ascii_lowercase().contains("x-frame-options: deny"), "embed must omit X-Frame-Options: DENY:\n{embed}");
    assert!(embed.contains("provider=acme"), "layout query.provider missing:\n{embed}");

    assert!(xml.contains("HTTP/1.1 200 OK"), "xml failed:\n{xml}");
    assert!(xml.contains("content-type: application/xml"), "xml wrong content-type:\n{xml}");
    assert!(xml.contains("sandbox"), "xml must be sandboxed:\n{xml}");

    assert!(login.contains("HTTP/1.1 303"), "login redirect expected 303:\n{login}");
    assert!(login.contains("location: /login?next=%2Fapp%2Fsecret%3Ftab%3D2"), "login redirect must preserve path and query:\n{login}");

    assert!(not_found.contains("HTTP/1.1 404"), "404 expected:\n{not_found}");
    assert!(not_found.contains("/_kumi/app."), "error layout should receive utility CSS link:\n{not_found}");
}

#[test]
fn nested_view_loops_and_struct_field_recursion_fix() {
    let dir = tmp("batch6-nested-loops");
    let _ = std::fs::remove_dir_all(&dir);
    write(&dir, "kumi.toml", "name = \"quizapp\"\n");
    write(&dir, "schema.sql", "CREATE TABLE items (id INTEGER PRIMARY KEY);\n");
    script(
        &dir,
        "quiz/show",
        r#"kind = "page"
route = "GET /quiz"
actor = "public"

[types.Choice]
label = { type = "text", max = 80 }

[types.Question]
prompt = { type = "text", max = 200 }
options = { type = "list:Choice", max_items = 10 }

[output]
questions = "list:Question"
flag = "bool"

[[example]]
name = "renders nested loops over options inside questions"
ok = { flag = true }
html_contains = ["Q1", "Opt A", "Opt B"]
"#,
        r#"struct Policy {
    members_only: bool,
}

fn members_only(p: &Policy) -> bool {
    p.members_only
}

pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> {
    let p = Policy { members_only: true };
    Ok(Output {
        questions: vec![Question {
            prompt: "Q1".to_string(),
            options: vec![
                Choice { label: "Opt A".to_string() },
                Choice { label: "Opt B".to_string() },
            ],
        }],
        flag: members_only(&p),
    })
}
"#,
    );
    write(
        &dir,
        "scripts/quiz/show/view.html",
        "{% for q in questions %}<section><h2>{{ q.prompt }}</h2><ul>{% for opt in q.options %}<li>{{ opt.label }}</li>{% end %}</ul></section>{% end %}\n",
    );

    let (ok, out) = kumi(&dir, &["test", "--quick"]);
    assert!(ok, "kumi test --quick failed:\n{out}");
    let (ok, out) = kumi(&dir, &["test"]);
    assert!(ok, "kumi test failed:\n{out}");
}

#[test]
fn crypto_mail_builder_meta_signals_and_http_user_agent() {
    let dir = tmp("batch6-crypto-mail-http");
    let _ = std::fs::remove_dir_all(&dir);
    write(&dir, "kumi.toml", "name = \"opsapp\"\n");
    write(&dir, "schema.sql", "CREATE TABLE tokens (id INTEGER PRIMARY KEY, cipher TEXT NOT NULL);\n");
    script(
        &dir,
        "sync/connect",
        r#"kind = "action"
route = "POST /sync/connect"
actor = "public"

[input]
email = { type = "text", max = 120 }
raw_token = { type = "text", max = 120, secret = true }

[output]
decrypted = "text"
has_partner = "bool"
dnt = "bool"
gpc = "bool"
lang = "text"

[effects]
write = ["tokens"]
mail = true
crypto = true
request_meta = true
http = [{ host = "api.example.com", secret = "PARTNER_KEY", optional = true, user_agent = "CatalogBot/1.0", follow_redirects = true }]

[query.save]
sql = "INSERT INTO tokens (cipher) VALUES (:cipher)"
args = { cipher = "text" }
returns = "exec"

[[example]]
name = "seals token, checks optional http secret, sends List-Unsubscribe mail, reads privacy meta, sets User-Agent"
input = { email = "ada@example.com", raw_token = "tok_secret_123" }
meta = { user_agent = "TestUA", referer = "https://ref.example", ip_hash = "h1", dnt = true, sec_gpc = true, accept_language = "da-DK,da;q=0.9" }
secrets = { PARTNER_KEY = "pk_live_123" }
http = [{ status = 200, body = "{\"ok\":true}" }]
ok = { decrypted = "tok_secret_123", has_partner = true, dnt = true, gpc = true, lang = "da-DK,da;q=0.9" }
mails = 1
mail_contains = ["https://example.com/unsub?e=ada", "<p>Connected</p>", "reply@example.com"]
http_sent = 1
http_contains = ["user-agent: CatalogBot/1.0"]
"#,
        r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = cx.http.get("https://api.example.com/ping");
    let cipher = cx.crypto.seal(&input.raw_token);
    cx.db.save(&cipher)?;
    let decrypted = cx.crypto.open(&cipher).unwrap_or_default();
    cx.mail.send_mail(
        Mail::new(&input.email, "Connected", "Plain text")
            .html("<p>Connected</p>")
            .reply_to("reply@example.com")
            .list_unsubscribe("<https://example.com/unsub?e=ada>"),
    );
    Ok(Output {
        decrypted,
        has_partner: cx.secrets.is_set("PARTNER_KEY"),
        dnt: cx.meta.dnt,
        gpc: cx.meta.sec_gpc,
        lang: cx.meta.accept_language.clone(),
    })
}
"#,
    );

    let (ok, out) = kumi(&dir, &["test"]);
    assert!(ok, "kumi test failed:\n{out}");
}
