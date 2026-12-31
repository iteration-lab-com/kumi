//! A text input may allow far more than a test should build. The property test makes its longest
//! text as long as the field's `max`, up to 65,536 characters: with `max = 2000000000` it used to
//! build two billion characters for every edge case. A throwaway app records the length of every
//! text it is called with; its invariants say what the generated calls may have sent.
use crate::pgkit;
use pgkit::{kumi, tmpkit};
use std::io::{BufRead, BufReader, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::time::Duration;

/// An app with one action that stores how long its text was, and one invariant on those lengths.
fn app(name: &str, rules: &str, invariant: &str) -> PathBuf {
    let dir = tmpkit::own(std::env::temp_dir().join(format!("kumi-longtext-{}-{name}", std::process::id())));
    let _ = std::fs::remove_dir_all(&dir);
    let s = dir.join("scripts/notes/add");
    std::fs::create_dir_all(&s).unwrap();
    std::fs::write(dir.join("kumi.toml"), format!("name = \"longtext\"\n\n[[invariant]]\nname = \"lengths\"\nsql = \"{invariant}\"\nis = 0\n")).unwrap();
    std::fs::write(dir.join("schema.sql"), "CREATE TABLE notes (id INTEGER PRIMARY KEY, length INTEGER NOT NULL);\n").unwrap();
    std::fs::write(
        s.join("spec.toml"),
        format!(
            r#"kind = "action"
route = "POST /notes"
actor = "public"

[input]
body = {{ type = "text", {rules} }}

[output]
length = "int"

[effects]
write = ["notes"]

[query.add]
sql = "INSERT INTO notes (length) VALUES (:length)"
args = {{ length = "int" }}
returns = "id"

[[example]]
name = "stores the length"
input = {{ body = "abcdefghij" }}
ok = {{ length = 10 }}
"#
        ),
    )
    .unwrap();
    std::fs::write(
        s.join("body.rs"),
        "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    let length = input.body.chars().count() as i64;\n    cx.db.add(length)?;\n    Ok(Output { length })\n}\n",
    )
    .unwrap();
    dir
}

#[test]
fn a_very_large_max_does_not_make_the_property_test_build_texts_of_that_size() {
    // Nothing longer than 65,536 characters reaches the script, however much the rule allows.
    let dir = app("huge", "min = 1, max = 2000000000", "SELECT COUNT(*) FROM notes WHERE length > 65536");
    let (ok, out) = kumi(&dir, &["test"]);
    assert!(ok && out.contains("2 tests passed"), "{out}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_longest_text_is_still_the_fields_max_where_that_is_small_and_its_min_where_that_is_large() {
    // A small max is reached exactly: an invariant that forbids a text of 50 characters is broken.
    let dir = app("edge", "min = 1, max = 50", "SELECT COUNT(*) FROM notes WHERE length = 50");
    let (ok, out) = kumi(&dir, &["test"]);
    assert!(!ok && out.contains("property_random_inputs") && out.contains("lengths"), "{out}");
    let _ = std::fs::remove_dir_all(&dir);
    // A min above the cap wins over it: texts of at least `min` characters are still generated,
    // so an invariant that forbids them is broken by the property test.
    let dir = app("floor", "min = 70000, max = 2000000000", "SELECT COUNT(*) FROM notes WHERE length >= 70000");
    let spec = dir.join("scripts/notes/add/spec.toml");
    let text = std::fs::read_to_string(&spec).unwrap();
    std::fs::write(&spec, text.replace("ok = { length = 10 }", "err = \"invalid\"")).unwrap();
    let (ok, out) = kumi(&dir, &["test"]);
    assert!(!ok && out.contains("property_random_inputs") && out.contains("lengths"), "{out}");
    let _ = std::fs::remove_dir_all(&dir);
}

// Check both sides of the HTTP boundary without sending an oversized body.
fn check_limit(addr: &str, limit: usize) {
    for (len, status) in [(limit, "100"), (limit + 1, "413")] {
        let mut c = TcpStream::connect(addr).unwrap();
        c.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        write!(c, "POST /notes HTTP/1.1\r\nhost: t\r\ncontent-type: application/json\r\ncontent-length: {len}\r\nexpect: 100-continue\r\n\r\n").unwrap();
        let mut line = String::new();
        BufReader::new(c).read_line(&mut line).unwrap();
        assert_eq!(line.split_whitespace().nth(1), Some(status), "{len}: {line}");
    }
}

#[test]
fn the_server_allows_large_text_with_headroom_unless_overridden() {
    let dir = app("large-http", "max = 2_000_000", "SELECT COUNT(*) FROM notes WHERE length < 0");
    let bin = pgkit::build_plain(&dir);
    let db = dir.join("notes.db");
    let server = pgkit::Server::start(&bin, db.to_str().unwrap(), "large-default", &[]).unwrap();
    let json = format!(r#"{{"body":"{}"}}"#, "x".repeat(1536 * 1024));
    let (status, _, body) = pgkit::request(&server.addr, "POST", "/notes", &[pgkit::JSON], &json);
    assert_eq!(status, 200, "{body}");
    assert!(body.contains(r#""length":1572864"#), "{body}");
    check_limit(&server.addr, 2_000_000 + 256 * 1024);
    drop(server);
    let limited = pgkit::Server::start(&bin, db.to_str().unwrap(), "large-override", &[("KUMI_MAX_BODY", "8192")]).unwrap();
    check_limit(&limited.addr, 8192);
}

#[test]
fn the_default_tracks_nested_text_but_ignores_file_and_numeric_bounds() {
    for (name, max, expected) in [("small", 100, 1 << 20), ("nested", 3_000_000, 3_000_000 + (256 << 10)), ("capped", 100_000_000, 64 << 20)] {
        let dir = app(name, "max = 100", "SELECT COUNT(*) FROM notes WHERE length < 0");
        let spec = dir.join("scripts/notes/add/spec.toml");
        let fields = format!(
            r#"[types.Line]
note = {{ type = "text", max = {max} }}

[input]
line = "Line?"
count = {{ type = "int?", max = 1000000000 }}
doc = {{ type = "file", optional = true, max_bytes = 100000000 }}"#
        );
        std::fs::write(&spec, std::fs::read_to_string(&spec).unwrap().replace("[input]", &fields)).unwrap();
        let server = pgkit::Server::start(&pgkit::build_plain(&dir), dir.join("notes.db").to_str().unwrap(), name, &[]).unwrap();
        check_limit(&server.addr, expected);
    }
}
