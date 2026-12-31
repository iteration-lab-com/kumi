//! Findings of the security review that needed code, each with the request or the text that
//! showed it: a form post with no page to go to follows `Referer` only within the app; a
//! query string or form with bytes that are not UTF-8 is refused; a role a cookie cannot hold
//! is refused at sign-in, in both engines; the generated clients and app shells know the
//! session cookie under both of its names; the iOS shell takes a session only from a cookie
//! of the app's own host; neither shell opens a `data:` or `blob:` address as the app.
//!
//!   cargo test -p kumi --test hardening2 -- --nocapture
use crate::tmpkit;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

fn kumi(dir: &Path, args: &[&str]) -> (bool, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_kumi")).args(args).arg("--dir").arg(dir).output().expect("run kumi");
    (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

fn write(dir: &Path, file: &str, text: &str) {
    let path = dir.join(file);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// A sign-in whose role is what the caller sends, and a form post that names no page to go to.
fn app() -> PathBuf {
    let dir = tmpkit::own(std::env::temp_dir().join(format!("kumi-hardening2-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&dir);
    write(&dir, "kumi.toml", "name = \"h2\"\n");
    write(&dir, "schema.sql", "CREATE TABLE notes (id INTEGER PRIMARY KEY, body TEXT NOT NULL);\n");
    write(
        &dir,
        "scripts/acct/login/spec.toml",
        r#"kind = "action"
route = "POST /login"
actor = "public"

[input]
role = { type = "text", max = 40 }

[output]
id = "int"

[effects]
session = true

[[example]]
name = "signs in with a plain role"
input = { role = "admin" }
ok = { id = 1 }
session = "signed_in"
"#,
    );
    write(
        &dir,
        "scripts/acct/login/body.rs",
        "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    cx.session.sign_in(1, &input.role);\n    Ok(Output { id: 1 })\n}\n",
    );
    write(
        &dir,
        "scripts/acct/add/spec.toml",
        r#"kind = "action"
route = "POST /notes"
actor = "public"

[input]
body = { type = "text", max = 100 }

[output]
id = "int"

[effects]
write = ["notes"]

[query.insert]
sql = "INSERT INTO notes (body) VALUES (:body)"
args = { body = "text" }
returns = "id"

[[example]]
name = "adds a note"
input = { body = "hello" }
ok = { id = 1 }
"#,
    );
    write(
        &dir,
        "scripts/acct/add/body.rs",
        "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    Ok(Output { id: cx.db.insert(&input.body)? })\n}\n",
    );
    dir
}

struct Server {
    child: Child,
    _out: BufReader<std::process::ChildStdout>,
    addr: String,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn start(binary: &str, db: &Path) -> Server {
    let mut cmd = Command::new(binary);
    cmd.env("KUMI_DEV", "1").env("KUMI_ADDR", "127.0.0.1:0").env("KUMI_DB", db).env_remove("KUMI_SECRET").env_remove("KUMI_SEED");
    let mut child = cmd.stdout(Stdio::piped()).stderr(Stdio::null()).spawn().expect("start the app");
    let mut line = String::new();
    let mut out = BufReader::new(child.stdout.take().unwrap());
    out.read_line(&mut line).unwrap();
    assert!(line.contains("listening on"), "unexpected first line: {line}");
    Server { child, _out: out, addr: line.trim().rsplit("http://").next().unwrap().to_string() }
}

/// A form post as a browser sends it. Returns the status and the head of the answer.
fn post(s: &Server, path: &str, headers: &[(&str, &str)], body: &[u8]) -> (u16, String) {
    let mut c = TcpStream::connect(&s.addr).unwrap();
    let mut req = format!(
        "POST {path} HTTP/1.1\r\nhost: {}\r\nconnection: close\r\naccept: text/html\r\ncontent-type: application/x-www-form-urlencoded\r\ncontent-length: {}\r\n",
        s.addr,
        body.len()
    );
    for (k, v) in headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    req.push_str("\r\n");
    c.write_all(req.as_bytes()).unwrap();
    c.write_all(body).unwrap();
    let mut answer = Vec::new();
    c.read_to_end(&mut answer).unwrap();
    let text = String::from_utf8_lossy(&answer).into_owned();
    let head = text.split("\r\n\r\n").next().unwrap_or("").to_string();
    (head.split(' ').nth(1).and_then(|x| x.parse().ok()).unwrap_or(0), head)
}

fn header<'a>(head: &'a str, name: &str) -> Option<&'a str> {
    head.lines().find_map(|l| l.strip_prefix(name).and_then(|rest| rest.strip_prefix(": ")))
}

#[test]
fn a_post_goes_back_within_the_app_only_and_odd_bytes_and_odd_roles_are_refused() {
    let dir = app();
    let (ok, out) = kumi(&dir, &["test"]);
    assert!(ok && out.contains("4 tests passed"), "{out}");
    // The property test signs in with whatever texts it draws, roles with `;` in them too:
    // the two engines agree on every call, the refused ones included.
    let (ok, out) = kumi(&dir, &["engines", "--json"]);
    assert!(ok && out.contains("\"different\":[]") && out.contains("\"not_run\":[]"), "{out}");
    let (ok, out) = kumi(&dir, &["build"]);
    assert!(ok, "{out}");
    let binary = out.lines().rev().find(|l| l.contains(".kumi")).unwrap().to_string();
    let db = tmpkit::own(std::env::temp_dir().join(format!("kumi-hardening2-{}.db", std::process::id())));
    let s = start(&binary, &db);
    let here = format!("http://{}", s.addr);

    // ---- a form post with no page to go to: back to where it came from, inside the app only.
    let goes = |referer: Option<&str>| {
        let headers: Vec<(&str, &str)> = referer.map(|r| ("referer", r)).into_iter().collect();
        let (status, head) = post(&s, "/notes", &headers, b"body=x");
        assert_eq!(status, 303, "{head}");
        header(&head, "location").unwrap_or_else(|| panic!("no location in:\n{head}")).to_string()
    };
    assert_eq!(goes(Some(&format!("{here}/list?page=2#top"))), "/list?page=2");
    assert_eq!(goes(Some(&format!("{here}/"))), "/");
    assert_eq!(goes(None), "/");
    for other in [
        "https://evil.example/login".to_string(),
        format!("http://{}.evil.example/a", s.addr),
        format!("http://evil.example@{}/a", s.addr),
        format!("{here}//evil.example/a"),
        "//evil.example/a".to_string(),
        "javascript:alert(1)".to_string(),
    ] {
        assert_eq!(goes(Some(&other)), "/", "a post was sent on to where `Referer: {other}` says");
    }

    // ---- bytes that are not UTF-8 in a form or a query string: 400, and nothing is stored.
    let (status, head) = post(&s, "/notes", &[], b"body=caf%E9");
    assert_eq!(status, 400, "{head}");
    let (status, head) = post(&s, "/notes?tag=%FF", &[], b"body=x");
    assert_eq!(status, 400, "{head}");
    let (status, _) = post(&s, "/notes", &[], "body=caf%C3%A9".as_bytes());
    assert_eq!(status, 303);

    // ---- a role with `;` in it: no session, and the call fails as a whole.
    let (status, head) = post(&s, "/login", &[], b"role=admin%3B+Domain%3Devil.example");
    assert_eq!(status, 500, "{head}");
    assert!(header(&head, "set-cookie").is_none(), "{head}");
    let (status, head) = post(&s, "/login", &[], b"role=admin");
    assert_eq!(status, 303, "{head}");
    assert!(header(&head, "set-cookie").is_some_and(|c| c.starts_with("kumi_session=1.admin.")), "{head}");
    drop(s);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The generated clients and app shells, as text: what cannot be run here is at least written
/// as it should be. (The TypeScript and Swift clients and the iOS project are also compiled
/// and run by `clients.rs` and `mobile.rs`; the Kotlin side where its tools are installed, and
/// there `clients_kotlin.rs` shows the Kotlin client's cookie names as the bytes it sends.)
#[test]
fn clients_and_shells_know_both_names_of_the_cookie_and_the_shells_open_no_page_of_nobodys() {
    let ts = include_str!("../src/client/ts.rs");
    let swift = include_str!("../src/client/swift.rs");
    let kotlin = include_str!("../src/client/kotlin.rs");
    for (name, text) in [("ts", ts), ("swift", swift), ("kotlin", kotlin)] {
        // Sent under both names: a server in production reads the first, one in development the second.
        assert!(text.contains("__Host-kumi_session=") && text.contains("; kumi_session="), "{name}: the session is not sent under both names of its cookie");
    }
    // Read: the `__Host-` cookie first, because the answer that sets it ends the plain one.
    assert!(ts.contains("for (const prefix of [\"__Host-kumi_session=\", \"kumi_session=\"])"));
    assert!(kotlin.contains("it.startsWith(\"__Host-kumi_session=\") } ?: values.firstOrNull { it.startsWith(\"kumi_session=\") }"));

    let ios = include_str!("../templates/ios/Shell.swift");
    let android = include_str!("../templates/android/Shell.kt");
    // The iOS shell: a cookie of the app's own host, not of any name that ends like it.
    assert!(!ios.contains("domain.hasSuffix(host)"), "the session is still taken from a cookie whose domain only ends with the host");
    assert!(ios.contains("domain == host || domain == \".\" + host"));
    assert!(ios.contains("$0.name == \"__Host-kumi_session\" } ?? ours.first { $0.name == \"kumi_session\" }"));
    assert!(ios.contains("base.scheme?.lowercased() == \"https\" ? \"__Host-kumi_session\" : \"kumi_session\""));
    assert!(android.contains("it.startsWith(\"__Host-kumi_session=\") } ?: parts.firstOrNull { it.startsWith(\"kumi_session=\") }"));
    assert!(android.contains("val name = if (https) \"__Host-kumi_session\" else \"kumi_session\""));
    // Both shells: `about:blank` is let through, and nothing else that is not an address of a server.
    assert!(ios.contains("if target.absoluteString.lowercased() == \"about:blank\" {\n                decisionHandler(.allow)"));
    assert!(ios.contains("if scheme == \"about\" || scheme == \"data\" || scheme == \"blob\" {\n                decisionHandler(.cancel)"));
    assert!(android.contains("if (target.toString().lowercase() == \"about:blank\") return false\n        if (scheme == \"about\" || scheme == \"data\" || scheme == \"blob\") return true"));
    for (name, text) in [("ios", ios), ("android", android)] {
        assert_eq!(text.matches("\"data\"").count(), 1, "{name}: `data:` is named in one place, where it is refused");
    }
}
