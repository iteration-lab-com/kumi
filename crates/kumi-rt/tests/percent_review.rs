//! Percent-decoding between the wire and a script's input (the part of the fourth review,
//! 2026-12-05, that was left unread). Read end to end: the request target is split at `?`,
//! the path is split on `/` and each segment decoded once (`http::normalize_path`), the
//! router matches the decoded segments and hands the ones under a `:name` on as they are,
//! and a query string or form is decoded once by `http::pairs`. Nothing found; this test
//! holds what was read, against the real server (this binary started a second time with an
//! app written by hand, as `wire_review.rs` does):
//!
//! - an escape is decoded once, nowhere twice: `%252e%252e` is the text `%2e%2e`;
//! - what the escapes decode to is UTF-8 or the request is refused: overlong forms, half a
//!   surrogate pair, a sequence cut short, a byte no UTF-8 has;
//! - `+` is a space in a query string and a form, and a plus in a path;
//! - a zero byte: `400` in a path, an invalid field in a query string;
//! - no spelling of `/`, `\`, `.` or `..` reaches the router as part of a path parameter;
//! - a broken escape (`%zz`, `%4`, a `%` at the end) is `400` in a path, and in a query
//!   string or form it is the text as written, which is what a browser's own reader of
//!   forms does, so no second reader comes to another value.
//!
//!   cargo test -p kumi-rt --test percent_review
#[path = "../../kumi/tests/tmpkit/mod.rs"]
mod tmpkit;
use kumi_rt::http::{Fields, Req, Resp};
use kumi_rt::run::{Actor, Env};
use kumi_rt::server::{App, Handled, Route, Seg};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::process::{Child, Command, Stdio};

/// What a script would read: the path parameter `name` and the field `q`, as JSON.
fn show(_env: &mut Env, req: &Req, _actor: Option<Actor>) -> Handled {
    let resp = match Fields::from_req(req) {
        Err(why) => Resp::json(400, format!("{{\"refused\":{}}}", lit(&why))),
        Ok(fields) => {
            let field = |name: &str| match fields.text(name) {
                Ok(Some(text)) => lit(&text),
                Ok(None) => "null".to_string(),
                Err(_) => "\"<invalid>\"".to_string(),
            };
            Resp::json(200, format!("{{\"name\":{},\"q\":{}}}", field("name"), field("q")))
        }
    };
    Handled { resp, session: None, cookies: Vec::new(), queued: false, code: None }
}

fn lit(text: &str) -> String {
    let mut out = String::new();
    kumi_rt::json::str_into(&mut out, text);
    out
}

static APP: App = App {
    name: "percent",
    database: "sqlite",
    schema: "CREATE TABLE things (id INTEGER PRIMARY KEY);",
    migrations: &[],
    routes: &[
        Route {
            method: "GET",
            path: &[Seg::Lit("items"), Seg::Param("name")],
            script: "items/show",
            actor: "public",
            doc: "",
            handle: show,
            live: None,
            shared: false,
        },
        Route {
            method: "POST",
            path: &[Seg::Lit("items"), Seg::Param("name")],
            script: "items/change",
            actor: "public",
            doc: "",
            handle: show,
            live: None,
            shared: false,
        },
        Route { method: "GET", path: &[Seg::Lit("items")], script: "items/list", actor: "public", doc: "", handle: show, live: None, shared: false },
    ],
    jobs: &[],
    watch: &[],
    statics: &[],
    error_page: None,
};

/// Not a test of its own: the test starts this binary again with `KUMI_PERCENT_SERVE`
/// set, and then this function is the server.
#[test]
#[ignore = "the server side of this file's test"]
fn serve_child() {
    if std::env::var("KUMI_PERCENT_SERVE").is_ok()
        && let Err(e) = kumi_rt::server::serve(&APP)
    {
        eprintln!("serve: {e}");
        std::process::exit(1);
    }
}

struct Server {
    child: Child,
    addr: String,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn serve() -> Server {
    let db = tmpkit::own(std::env::temp_dir().join(format!("kumi-percent-{}.db", std::process::id())));
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["serve_child", "--exact", "--ignored", "--nocapture"])
        .env("KUMI_PERCENT_SERVE", "1")
        .env("KUMI_DEV", "1")
        .env("KUMI_ADDR", "127.0.0.1:0")
        .env("KUMI_DB", &db)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("start the server");
    let mut out = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    while !line.contains("listening on") {
        line.clear();
        assert!(out.read_line(&mut line).unwrap() > 0, "the server ended before it listened");
    }
    let addr = line.trim().rsplit("http://").next().unwrap().to_string();
    std::thread::spawn(move || {
        let _ = std::io::copy(&mut out, &mut std::io::sink());
    });
    Server { child, addr }
}

/// One request with the target as written; the status and the body of the answer.
fn ask(s: &Server, method: &str, target: &str, form: &str) -> (u16, String) {
    let mut c = TcpStream::connect(&s.addr).unwrap();
    let head = format!(
        "{method} {target} HTTP/1.1\r\nhost: {}\r\norigin: http://{}\r\nconnection: close\r\ncontent-type: application/x-www-form-urlencoded\r\ncontent-length: {}\r\n\r\n{form}",
        s.addr,
        s.addr,
        form.len()
    );
    c.write_all(head.as_bytes()).unwrap();
    let mut text = String::new();
    let _ = c.read_to_string(&mut text);
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
    (head.split(' ').nth(1).and_then(|x| x.parse().ok()).unwrap_or(0), body.to_string())
}

#[test]
fn an_escape_is_decoded_once_and_never_to_text_nobody_sent() {
    let s = serve();
    let read = |target: &str| ask(&s, "GET", target, "");
    let shows = |name: &str, q: &str| (200, format!("{{\"name\":{},\"q\":{}}}", lit(name), if q == "\0" { "null".to_string() } else { lit(q) }));

    // Decoded, once. A plus is a plus in a path and a space in a query string.
    for (target, name, q) in [
        ("/items/a+b?q=a+b", "a+b", "a b"),
        ("/items/%2B%20%25?q=%2B%20%25", "+ %", "+ %"),
        ("/items/%41%c3%A9?q=%41%c3%A9", "A\u{e9}", "A\u{e9}"),
        ("/items/%252e%252e?q=%252e%252e", "%2e%2e", "%2e%2e"),
        ("/items/%252F..%252F?q=%252F", "%2F..%2F", "%2F"),
        ("/items/%2541?q=%2541", "%41", "%41"),
        ("/items/%25252e?q=%25252e", "%252e", "%252e"),
        ("/items/..hidden?q=..", "..hidden", ".."),
        ("/items/...?q=.", "...", "."),
        ("/items/%3Fq%3D1%26x?q=%26q%3D2%23", "?q=1&x", "&q=2#"),
        ("/items/a;b=c?q=a;b", "a;b=c", "a;b"),
        ("/items/x/?q=%2F..%2F..%2Fetc", "x", "/../../etc"),
        ("/items/x", "x", "\0"),
        // A name of the query string is decoded like a value.
        ("/items/x?%71=1", "x", "1"),
        // The path decides alone: a field of its name elsewhere is not read.
        ("/items/a?name=b&q=1", "a", "1"),
    ] {
        assert_eq!(read(target), shows(name, q), "{target}");
    }
    // A form is read like a query string.
    assert_eq!(ask(&s, "POST", "/items/a+b", "q=a%2Bb+c%252e"), shows("a+b", "a+b c%2e"));

    // In a path: no `/`, `\`, `.` or `..` by any spelling, no control character, nothing
    // that is not UTF-8 once decoded, no broken escape. Each is refused before the router.
    for name in [
        "..",
        ".",
        "%2e%2e",
        "%2E%2E",
        ".%2e",
        "%2e.",
        "%2e",
        "%2f",
        "%2F",
        "a%2Fb",
        "..%2f",
        "%2e%2e%2f",
        "%5c",
        "%5C",
        "a%5cb",
        "%00",
        "a%00",
        "%00.css",
        "%0a",
        "%0d%0a",
        "%09",
        "%1f",
        "%7f",
        // Overlong forms of `.`, `/` and of a zero byte; half a surrogate pair; beyond the
        // last character; a sequence cut short; bytes no UTF-8 has.
        "%c0%ae%c0%ae",
        "%c0%ae",
        "%c0%af",
        "%e0%80%af",
        "%f0%80%80%af",
        "%c0%80",
        "%ed%a0%80",
        "%ed%bf%bf",
        "%f4%90%80%80",
        "%c3",
        "%e2%82",
        "a%c3",
        "%80",
        "%ff",
        "%fe%ff",
        "%",
        "%4",
        "%zz",
        "%+1",
        "%-1",
        "a%",
        "%%34",
        "%4g",
        "%g4",
        "%u0041",
    ] {
        let target = format!("/items/{name}?q=1");
        assert_eq!(read(&target).0, 400, "{target}");
    }
    for target in [
        "/items//x",
        "/items/a/../b",
        "/items/a/%2e%2e/b",
        "/items/x/..",
        "/items/x/%2e",
        "//items/x",
        "/items/a\\b",
        "/%2e%2e/items/x",
        "/items%2Fx",
        "/items/x%2F",
    ] {
        assert_eq!(read(target).0, 400, "{target}");
    }
    // In a query string or a form: what the escapes decode to is UTF-8, or the request is
    // refused as a whole; nothing is replaced.
    for q in ["%c0%ae%c0%ae", "%c0%af", "%e0%80%af", "%c0%80", "%ed%a0%80", "%f4%90%80%80", "%c3", "a%e2%82", "%80", "%ff", "caf%e9"] {
        let (status, body) = read(&format!("/items/x?q={q}"));
        assert!(status == 400 && body.contains("not UTF-8"), "?q={q}: {status} {body}");
        assert_eq!(read(&format!("/items/x?{q}=1")).0, 400, "?{q}=1");
        assert_eq!(ask(&s, "POST", "/items/x", &format!("q={q}")).0, 400, "a form with q={q}");
    }
    // A zero byte and the other control characters make the field invalid; tab and line
    // ends are text.
    for q in ["%00", "a%00b", "%01", "%1b", "%08"] {
        assert_eq!(read(&format!("/items/x?q={q}")), shows("x", "<invalid>"), "?q={q}");
    }
    assert_eq!(read("/items/x?q=a%09b%0d%0ac"), shows("x", "a\tb\r\nc"));
    // A broken escape in a query string is the text as written, never another character.
    for (q, text) in [("%zz", "%zz"), ("100%", "100%"), ("%4", "%4"), ("%+1", "% 1"), ("%-1", "%-1"), ("%%34", "%4"), ("%u0041", "%u0041"), ("%4g", "%4g")] {
        assert_eq!(read(&format!("/items/x?q={q}")), shows("x", text), "?q={q}");
    }
    // One field, one value: a name that decodes to one already given is that name again.
    assert_eq!(read("/items/x?q=1&%71=2"), shows("x", "<invalid>"));
}
