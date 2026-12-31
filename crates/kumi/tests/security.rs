//! Boundaries that `docs/security.md` names and that had no test of their own: what the
//! session cookie looks like and who it lets in, the rule against posts from other sites,
//! escaping in pages, the response headers, and where the built-in development secret may be
//! used. All of it against the example app's binary, over a socket.
use crate::tmpkit;
use kumi_rt::http::sign_session;
use kumi_rt::run::Actor;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::OnceLock;

const SECRET: &str = "a secret for the security tests";

fn app_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/invoicing").canonicalize().unwrap()
}

/// The example app's binary, built once for all tests in this file.
fn binary() -> &'static str {
    static BIN: OnceLock<String> = OnceLock::new();
    BIN.get_or_init(|| {
        let out = Command::new(env!("CARGO_BIN_EXE_kumi")).arg("build").arg("--dir").arg(app_dir()).output().expect("run kumi build");
        assert!(out.status.success(), "{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).lines().last().unwrap().to_string()
    })
}

struct Server {
    child: Child,
    _out: BufReader<std::process::ChildStdout>,
    addr: String,
    db: PathBuf,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        for ext in ["", "-wal", "-shm", "-lock"] {
            let _ = std::fs::remove_file(format!("{}{ext}", self.db.display()));
        }
    }
}

fn command(name: &str, env: &[(&str, &str)]) -> (Command, PathBuf) {
    let db = tmpkit::own(std::env::temp_dir().join(format!("kumi-security-{}-{name}.db", std::process::id())));
    for ext in ["", "-wal", "-shm", "-lock"] {
        let _ = std::fs::remove_file(format!("{}{ext}", db.display()));
    }
    let mut cmd = Command::new(binary());
    for gone in ["KUMI_DEV", "KUMI_SECRET", "KUMI_DASHBOARD", "KUMI_ADDR", "KUMI_MAIL"] {
        cmd.env_remove(gone);
    }
    cmd.env("KUMI_ADDR", "127.0.0.1:0").env("KUMI_DB", &db).env("KUMI_SEED", app_dir().join("seed.sql"));
    for (k, v) in env {
        cmd.env(k, v);
    }
    (cmd, db)
}

/// Start the example app. Without `KUMI_DEV` in `env` it runs as in production.
fn start(name: &str, env: &[(&str, &str)]) -> Server {
    let (mut cmd, db) = command(name, env);
    let mut child = cmd.stdout(Stdio::piped()).stderr(Stdio::null()).spawn().expect("start the app");
    let mut line = String::new();
    let mut out = BufReader::new(child.stdout.take().unwrap());
    out.read_line(&mut line).unwrap();
    assert!(line.contains("listening on"), "unexpected first line: {line}");
    let addr = line.trim().rsplit("http://").next().unwrap().to_string();
    Server { child, _out: out, addr, db }
}

struct Reply {
    status: u16,
    head: String,
    body: String,
}

impl Reply {
    fn header(&self, name: &str) -> Option<&str> {
        self.head.lines().find_map(|l| l.strip_prefix(name).and_then(|rest| rest.strip_prefix(": ")))
    }
    /// Every line of that name, in the order sent.
    fn headers(&self, name: &str) -> Vec<&str> {
        self.head.lines().filter_map(|l| l.strip_prefix(name).and_then(|rest| rest.strip_prefix(": "))).collect()
    }
}

/// One request on its own connection, as a browser sends it.
fn request(s: &Server, method: &str, path: &str, headers: &[(&str, &str)], body: &str) -> Reply {
    let mut c = TcpStream::connect(&s.addr).unwrap();
    let mut req = format!("{method} {path} HTTP/1.1\r\nhost: {}\r\nconnection: close\r\ncontent-length: {}\r\n", s.addr, body.len());
    if !headers.iter().any(|(k, _)| *k == "accept") {
        req.push_str("accept: text/html\r\n");
    }
    if method == "POST" {
        req.push_str("content-type: application/x-www-form-urlencoded\r\n");
    }
    for (k, v) in headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    req.push_str("\r\n");
    req.push_str(body);
    c.write_all(req.as_bytes()).unwrap();
    let mut text = String::new();
    c.read_to_string(&mut text).unwrap();
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
    Reply { status: head.split(' ').nth(1).and_then(|x| x.parse().ok()).unwrap_or(0), head: head.to_string(), body: body.to_string() }
}

/// Sign in as one of the seed's users; the `Set-Cookie` line and the cookie itself.
fn sign_in(s: &Server, email: &str) -> (String, String) {
    let reply = request(s, "POST", "/login", &[], &format!("email={email}&password=invoicing-demo"));
    assert_eq!(reply.status, 303, "{}", reply.body);
    let set = reply.header("set-cookie").expect("a session cookie").to_string();
    let cookie = set.split(';').next().unwrap().to_string();
    (set, cookie)
}

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64
}

#[test]
fn the_session_cookie_is_kept_from_scripts_and_other_sites_and_plain_http() {
    let s = start("cookie", &[("KUMI_SECRET", SECRET)]);
    let reply = request(&s, "POST", "/login", &[], "email=ada%40example.com&password=invoicing-demo");
    let lines = reply.headers("set-cookie");
    let (set, cookie) = (lines[0].to_string(), lines[0].split(';').next().unwrap().to_string());
    // The `__Host-` name: a browser takes such a cookie only from the host itself over HTTPS,
    // with `Secure`, `Path=/` and no `Domain`, so a sibling subdomain cannot set one.
    assert!(cookie.starts_with("__Host-kumi_session=1.user."), "{set}");
    for attribute in ["Path=/", "HttpOnly", "SameSite=Lax", "Max-Age=2592000", "Secure"] {
        assert!(set.split("; ").any(|a| a == attribute), "the cookie lacks {attribute}: {set}");
    }
    assert!(!set.to_lowercase().contains("domain"), "{set}");
    // The cookie of the name servers used before is ended in the same answer: one session, one name.
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(lines[1].starts_with("kumi_session=;") && lines[1].contains("Max-Age=0") && lines[1].contains("Secure"), "{lines:?}");
    // Signing out takes both back with the same attributes.
    let out = request(&s, "POST", "/logout", &[("cookie", &cookie)], "");
    let gone = out.headers("set-cookie");
    assert_eq!(gone.len(), 2, "{gone:?}");
    assert!(gone[0].starts_with("__Host-kumi_session=;") && gone[1].starts_with("kumi_session=;"), "{gone:?}");
    for line in &gone {
        assert!(line.contains("Max-Age=0") && line.contains("HttpOnly") && line.contains("Secure") && line.contains("Path=/"), "{line}");
    }
    // In development mode there is no HTTPS, so no `Secure` and no `__Host-`; the rest is the same.
    let dev = start("cookie-dev", &[("KUMI_DEV", "1")]);
    let reply = request(&dev, "POST", "/login", &[], "email=ada%40example.com&password=invoicing-demo");
    let lines = reply.headers("set-cookie");
    assert_eq!(lines.len(), 1, "{lines:?}");
    let set = lines[0];
    assert!(set.starts_with("kumi_session=1.user.") && !set.contains("Secure") && set.contains("HttpOnly") && set.contains("SameSite=Lax"), "{set}");
}

/// Outside development mode, only `__Host-kumi_session` is accepted: a session cookie
/// under the plain `kumi_session` name (which a sibling subdomain could plant) is ignored.
#[test]
fn a_session_under_the_plain_cookie_name_is_refused_outside_development_mode() {
    let s = start("renamed", &[("KUMI_SECRET", SECRET)]);
    let (_, cookie) = sign_in(&s, "ada%40example.com");
    let value = cookie.strip_prefix("__Host-kumi_session=").unwrap();
    let json = ("accept", "application/json");
    // Under the `__Host-` name: signed in, and nothing is set again.
    let reply = request(&s, "GET", "/customers", &[json, ("cookie", &cookie)], "");
    assert_eq!((reply.status, reply.headers("set-cookie").len()), (200, 0), "{}", reply.head);
    // Under the plain `kumi_session` name alone: refused outside development mode, even when validly signed.
    let reply = request(&s, "GET", "/customers", &[json, ("cookie", &format!("kumi_session={value}"))], "");
    assert_eq!((reply.status, reply.headers("set-cookie").len()), (401, 0), "{}", reply.head);
    // Somebody else's session planted under the plain name beside the real `__Host-` cookie is ignored.
    let admin = sign_session(SECRET, &Actor::new(3, "admin"), now_ms());
    for both in [format!("kumi_session={admin}; {cookie}"), format!("{cookie}; kumi_session={admin}")] {
        let reply = request(&s, "GET", "/admin", &[json, ("cookie", &both)], "");
        assert_eq!(reply.status, 403, "the planted cookie was taken: {both}");
        assert!(reply.headers("set-cookie").is_empty(), "{}", reply.head);
    }
}

#[test]
fn only_a_cookie_this_server_signed_names_a_caller_and_its_role() {
    let s = start("signed", &[("KUMI_SECRET", SECRET)]);
    let (_, cookie) = sign_in(&s, "ada%40example.com");
    let json = [("accept", "application/json")];
    let get = |path: &str, cookie: &str| request(&s, "GET", path, &[json[0], ("cookie", cookie)], "").status;
    assert_eq!(get("/customers", &cookie), 200);
    // Nobody: no cookie, an empty one, the development header outside development mode.
    assert_eq!(request(&s, "GET", "/customers", &json, "").status, 401);
    assert_eq!(get("/customers", "kumi_session="), 401);
    assert_eq!(get("/customers", "__Host-kumi_session="), 401);
    assert_eq!(request(&s, "GET", "/customers", &[json[0], ("x-kumi-actor", "1:user")], "").status, 401);
    // Changed in any part, cut short, or signed with another secret: nobody.
    let value = cookie.strip_prefix("__Host-kumi_session=").unwrap();
    let (body, signature) = value.rsplit_once('.').unwrap();
    for forged in [
        format!("3{}.{signature}", &body[1..]),
        format!("{}.{signature}", body.replace(".user.", ".admin.")),
        format!("{body}9.{signature}"),
        format!("{body}.{}", signature.to_uppercase()),
        format!("{body}.{}", "0".repeat(64)),
        value[..value.len() - 1].to_string(),
        body.to_string(),
        sign_session("another secret, sixteen long", &Actor::new(1, "user"), now_ms()),
        sign_session("another secret, sixteen long", &Actor::new(3, "admin"), now_ms()),
    ] {
        // Under the cookie's name, and under the one it had before.
        for name in ["__Host-kumi_session", "kumi_session"] {
            assert_eq!(get("/customers", &format!("{name}={forged}")), 401, "{name}={forged}");
            assert_eq!(get("/admin", &format!("{name}={forged}")), 401, "{name}={forged}");
        }
    }
    // The role a script requires is compared with the role in the cookie, as it was signed.
    assert_eq!(get("/admin", &cookie), 403);
    let admin = sign_session(SECRET, &Actor::new(3, "admin"), now_ms());
    assert_eq!(get("/admin", &format!("__Host-kumi_session={admin}")), 200);
    // A cookie whose thirty days are over names nobody.
    let old = sign_session(SECRET, &Actor::new(3, "admin"), now_ms() - 31 * 86_400_000);
    assert_eq!(get("/admin", &format!("__Host-kumi_session={old}")), 401);
    // Of two cookies of that name the first counts. A browser sends the most specific first.
    assert_eq!(get("/customers", &format!("__Host-kumi_session=junk; {cookie}")), 401);
    assert_eq!(get("/customers", &format!("{cookie}; __Host-kumi_session=junk")), 200);
}

#[test]
fn a_post_from_another_site_that_carries_the_session_is_refused() {
    let s = start("origin", &[("KUMI_SECRET", SECRET)]);
    let (_, cookie) = sign_in(&s, "ada%40example.com");
    let customers = |s: &Server| request(s, "GET", "/customers", &[("cookie", &cookie)], "").body.matches("<tr><td>").count();
    let before = customers(&s);
    let form = "name=Tailspin&email=pay%40tailspin.example";
    for origin in [
        "http://evil.example",
        "https://evil.example",
        "null",
        &format!("http://{}.evil.example", s.addr),
        &format!("http://evil.example@{}", s.addr),
        "http://127.0.0.1:1",
    ] {
        let reply = request(&s, "POST", "/customers", &[("cookie", &cookie), ("origin", origin)], form);
        assert_eq!(reply.status, 403, "{origin}: {}", reply.body);
        let api = request(&s, "POST", "/customers", &[("cookie", &cookie), ("origin", origin), ("accept", "application/json")], form);
        assert!(api.status == 403 && api.body.contains("cross_origin"), "{origin}: {}", api.body);
    }
    assert_eq!(customers(&s), before, "a refused post changed something");
    // The page's own origin, and a client that sends none, are let through.
    assert_eq!(request(&s, "POST", "/customers", &[("cookie", &cookie), ("origin", &format!("http://{}", s.addr))], form).status, 303);
    assert_eq!(request(&s, "POST", "/customers", &[("cookie", &cookie)], form).status, 303);
    assert_eq!(customers(&s), before + 2);
    // Reading is not refused: a GET changes nothing.
    assert_eq!(request(&s, "GET", "/customers", &[("cookie", &cookie), ("origin", "http://evil.example")], "").status, 200);
    // Without the cookie there is no session to ride on: the request is an anonymous one.
    assert_eq!(request(&s, "POST", "/customers", &[("origin", "http://evil.example"), ("accept", "application/json")], form).status, 401);
}

#[test]
fn text_from_a_caller_is_escaped_in_pages_and_in_json() {
    let s = start("escape", &[("KUMI_SECRET", SECRET)]);
    let (_, cookie) = sign_in(&s, "ada%40example.com");
    // <script>alert(1)</script>"'& as a customer's name.
    let name = "%3Cscript%3Ealert(1)%3C%2Fscript%3E%22%27%26";
    assert_eq!(request(&s, "POST", "/customers", &[("cookie", &cookie)], &format!("name={name}&email=x%40y.example")).status, 303);
    let page = request(&s, "GET", "/customers", &[("cookie", &cookie)], "");
    assert!(page.body.contains("&lt;script&gt;alert(1)&lt;/script&gt;&quot;&#39;&amp;"), "{}", page.body);
    assert!(!page.body.contains("<script>alert(1)"), "{}", page.body);
    let api = request(&s, "GET", "/customers", &[("cookie", &cookie), ("accept", "application/json")], "");
    assert!(api.body.contains(r#""<script>alert(1)</script>\"'&""#), "{}", api.body);
    assert_eq!(api.header("content-type"), Some("application/json"));
}

#[test]
fn responses_say_how_a_browser_may_use_them() {
    let s = start("headers", &[("KUMI_SECRET", SECRET)]);
    let page = request(&s, "GET", "/login", &[], "");
    assert_eq!(page.status, 200);
    assert_eq!(page.header("x-content-type-options"), Some("nosniff"));
    assert_eq!(page.header("x-frame-options"), Some("DENY"));
    assert_eq!(page.header("referrer-policy"), Some("same-origin"));
    let policy = page.header("content-security-policy").unwrap_or_default();
    for part in ["default-src 'self'", "base-uri 'none'", "form-action 'self'"] {
        assert!(policy.contains(part), "{policy}");
    }
    assert!(!policy.contains("script-src") || !policy.contains("'unsafe-inline' "), "{policy}");
    // JSON and errors are never to be sniffed into something else.
    let api = request(&s, "GET", "/nothing-here", &[("accept", "application/json")], "");
    assert_eq!((api.status, api.header("x-content-type-options")), (404, Some("nosniff")));
    // A header value from a request cannot start a header of its own in the answer.
    let back = request(&s, "POST", "/logout", &[("referer", "http://x/%0d%0aset-cookie:%20a=b")], "");
    assert!(!back.head.to_ascii_lowercase().contains("\nset-cookie: a=b"), "{}", back.head);
}

#[test]
fn the_built_in_secret_is_used_on_a_loopback_address_only() {
    let refused = |name: &str, env: &[(&str, &str)]| {
        let (mut cmd, _) = command(name, env);
        let out = cmd.output().expect("start the app");
        assert!(!out.status.success(), "{env:?}: the server started");
        String::from_utf8_lossy(&out.stderr).into_owned()
    };
    // Development mode on an address others can reach, with the secret everybody knows.
    for addr in ["0.0.0.0:0", "[::]:0"] {
        let said = refused("secret-open", &[("KUMI_DEV", "1"), ("KUMI_ADDR", addr)]);
        assert!(said.contains("KUMI_SECRET") && said.contains("loopback"), "{said}");
    }
    // Outside development mode a secret is always needed, and a short one is none.
    assert!(refused("secret-none", &[]).contains("KUMI_SECRET"));
    assert!(refused("secret-short", &[("KUMI_SECRET", "short")]).contains("at least 16"));
    // On this machine alone, and with a secret of one's own anywhere, development mode starts.
    drop(start("secret-loopback", &[("KUMI_DEV", "1")]));
    drop(start("secret-own", &[("KUMI_DEV", "1"), ("KUMI_ADDR", "0.0.0.0:0"), ("KUMI_SECRET", SECRET)]));
}
