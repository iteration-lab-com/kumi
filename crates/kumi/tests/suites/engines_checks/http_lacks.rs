//! `http_lacks` in an `[[example]]`: text that must appear in no request the call sent (a
//! token that must never reach a host, a field that must be absent). An example that holds it
//! passes; one whose request carries the text fails, naming the text and the request.
//!
//!   cargo test -p kumi --test http_lacks
use crate::pgkit;
use pgkit::*;
use std::path::PathBuf;

const SPEC: &str = r#"kind = "action"
route = "POST /ping"
actor = "user"

[input]
note = { type = "text", max = 50 }

[output]
sent = "int"

[effects]
http = [{ host = "127.0.0.1", headers = ["x-trace"] }]

[[example]]
name = "the note goes out and the private token stays home"
input = { note = "hello" }
http_sent = 1
http_contains = ["POST http://127.0.0.1:9/ping", "note=hello", "x-trace: t-1"]
LACKS
ok = { sent = 1 }
"#;

const BODY: &str = r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let private = "tok_private";
    let _kept = private.len();
    let _answer = cx.http.header("x-trace", "t-1").post_form("http://127.0.0.1:9/ping", &[("note", &input.note)]);
    Ok(Output { sent: 1 })
}
"#;

fn app(name: &str, lacks: &str) -> PathBuf {
    let dir = tmp(name);
    write(&dir, "kumi.toml", "name = \"pinger\"\n");
    write(&dir, "schema.sql", "CREATE TABLE pings (id INTEGER PRIMARY KEY, note TEXT NOT NULL);\n");
    script(&dir, "outbox/ping", &SPEC.replace("LACKS", lacks), BODY);
    dir
}

#[test]
fn an_example_whose_requests_lack_the_text_passes() {
    let dir = app("lacks-ok", r#"http_lacks = ["tok_private", "password=", "authorization:"]"#);
    let (ok, out) = kumi(&dir, &["test"]);
    assert!(ok && out.contains("tests passed"), "expected the example to pass:\n{out}");
}

#[test]
fn an_example_whose_request_holds_the_text_fails_naming_the_text_and_the_request() {
    let dir = app("lacks-fails", r#"http_lacks = ["password=", "note=hello"]"#);
    let (ok, out) = kumi(&dir, &["test"]);
    assert!(!ok, "expected the example to fail:\n{out}");
    for needle in ["http_lacks", "\"note=hello\"", "POST http://127.0.0.1:9/ping", "the note goes out"] {
        assert!(out.contains(needle), "the failure should mention {needle:?}:\n{out}");
    }
    // Only the text that was there is named.
    assert!(!out.contains("\"password=\""), "a text the requests lack was named:\n{out}");
}

/// `http_lacks` is a list of strings, as `http_contains` is.
#[test]
fn http_lacks_must_be_a_list_of_strings() {
    let dir = app("lacks-shape", "http_lacks = 3");
    let (ok, out) = kumi(&dir, &["check"]);
    assert!(!ok && out.contains("http_lacks"), "expected `http_lacks = 3` to be refused:\n{out}");
}
