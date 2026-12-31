//! What someone without an account can do to a server with one request, or a few: headers cut
//! inside a character, and an address signed with what everyone knows.
use crate::capkit::{self, app};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;

const LIST: &str = "kind = \"page\"\nroute = \"GET /count\"\nactor = \"public\"\n\n[output]\nn = \"int\"\n\n[effects]\nread = [\"notes\"]\n\n[query.count]\nsql = \"SELECT COUNT(*) FROM notes\"\nreturns = \"scalar:int\"\nallow_scan = true\n\n[[example]]\nname = \"none\"\ninput = {}\nok = { n = 0 }\n";
const LIST_BODY: &str = "pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> {\n    Ok(Output { n: cx.db.count()? })\n}\n";
const ADD: &str = "kind = \"action\"\nroute = \"POST /notes\"\nactor = \"public\"\n\n[input]\nbody = { type = \"text\", min = 1, max = 100 }\n\n[output]\nid = \"int\"\n\n[effects]\nwrite = [\"notes\"]\n\n[query.insert]\nsql = \"INSERT INTO notes (owner_id, body) VALUES (1, :body)\"\nargs = { body = \"text\" }\nreturns = \"id\"\n\n[[example]]\nname = \"adds\"\ninput = { body = \"x\" }\nok = {}\n";
const ADD_BODY: &str = "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    Ok(Output { id: cx.db.insert(&input.body)? })\n}\n";

/// Send `bytes` on a connection of their own; the status of the answer, and 0 for none.
fn status(addr: &str, bytes: &[u8]) -> u16 {
    let mut c = TcpStream::connect(addr).unwrap();
    c.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    c.write_all(bytes).unwrap();
    let mut head = [0u8; 12];
    match c.read_exact(&mut head) {
        Ok(()) => std::str::from_utf8(&head[9..]).unwrap().parse().unwrap(),
        Err(_) => 0,
    }
}

/// `Authorization: abcdé` ended the thread that read it, and that thread went on being given
/// connections. As many requests as there are threads, and the server answered nobody.
#[test]
fn a_header_cut_inside_a_character_does_not_stop_the_server() {
    let dir = app(
        "cut-header",
        &[
            ("kumi.toml", "name = \"notes\"\n\n[api_keys]\nquery = \"SELECT owner_id, 'bot' FROM notes WHERE body = :key_hash\"\n"),
            ("scripts/notes/count/spec.toml", LIST),
            ("scripts/notes/count/body.rs", LIST_BODY),
            ("scripts/notes/count/view.html", "<p>{{ n }}</p>\n"),
            ("scripts/notes/add/spec.toml", ADD),
            ("scripts/notes/add/body.rs", ADD_BODY),
        ],
    );
    let server = capkit::serve(&dir, "cut-header", &[("KUMI_CONCURRENCY", "2")]);
    let get = |header: &str| format!("GET /count HTTP/1.1\r\nhost: localhost\r\n{header}connection: close\r\n\r\n");
    let post = |header: &str| {
        let body = r#"{"body":"x"}"#;
        format!(
            "POST /notes HTTP/1.1\r\nhost: localhost\r\ncontent-type: application/json\r\ncontent-length: {}\r\n{header}connection: close\r\n\r\n{body}",
            body.len()
        )
    };
    for _ in 0..4 {
        for scheme in ["abcde\u{e9}", "beare\u{e9} x"] {
            let header = format!("authorization: {scheme}\r\n");
            assert_eq!(status(&server.addr, get(&header).as_bytes()), 200, "{scheme}");
            assert_eq!(status(&server.addr, post(&header).as_bytes()), 200, "{scheme}");
        }
    }
    assert_eq!(status(&server.addr, get("").as_bytes()), 200);
    assert_eq!(server.sql_int("SELECT COUNT(*) FROM notes"), 8);
    let _ = std::fs::remove_dir_all(&dir);
}

/// An app that answers with a file it builds keeps none and has no secret to sign addresses
/// with. An upload address signed with the stand-in for it let anyone send 128 MiB.
#[test]
fn an_upload_address_anyone_can_sign_raises_no_limit() {
    let export = "kind = \"page\"\nroute = \"GET /notes.csv\"\nactor = \"public\"\n\n[output]\nfile = { types = [\"text/csv\"], max_bytes = 1000 }\n\n[effects]\nread = []\n\n[[example]]\nname = \"a line\"\nok = {}\nfile_name = \"notes.csv\"\n";
    let body = "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> {\n    let mut csv = Csv::new();\n    csv.row(&[\"id\"]);\n    Ok(Output { file: FileAnswer::csv(\"notes.csv\", csv) })\n}\n";
    let dir = app("signed-by-anyone", &[("scripts/notes/export/spec.toml", export), ("scripts/notes/export/body.rs", body)]);
    let server = capkit::serve(&dir, "signed-by-anyone", &[]);
    let (tok, until, most) = ("0123456789abcdef0123456789abcdef", kumi_rt::run::now_ms() / 1000 + 600, 128 << 20);
    let text = format!("upload\n{tok}\n{until}\ntext/plain\n{most}");
    let sig = kumi_rt::sha::hex(&kumi_rt::sha::hmac(b"kumi files, no server", text.as_bytes()));
    let head = format!(
        "PUT /_kumi/upload/{tok}?e={until}&m={most}&s={} HTTP/1.1\r\nhost: localhost\r\ncontent-type: text/plain\r\ncontent-length: 100000000\r\n\r\n",
        &sig[..32]
    );
    assert_eq!(status(&server.addr, head.as_bytes()), 413);
    assert_eq!(server.request("GET", "/notes.csv", &[], "").status, 200);
    let _ = std::fs::remove_dir_all(&dir);
}
