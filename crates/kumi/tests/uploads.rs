//! File uploads against a running server: a form with a file in it, what is kept and where,
//! how a kept file is served, and what is refused. On SQLite, and on PostgreSQL where one is
//! installed.
//!
//!   cargo test -p kumi --test uploads -- --nocapture
use crate::kotlin;
use crate::pgkit;
use pgkit::*;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01\0\0\0\x01\x08\x06\0\0\0\x1f\x15\xc4\x89";

/// Keep one document: a picture, a PDF or plain text, with a title.
const ADD: &str = r#"kind = "action"
route = "POST /docs"
actor = "user"

[input]
title = { type = "text", max = 80 }
doc = { type = "file", max_bytes = 100000, accept = ["image/png", "application/pdf", "text/plain"] }

[output]
id = "int"
file = "int"
name = "text"
size = "int"
kind = "text"

[errors]

[effects]
write = ["docs"]
files = true

[query.insert]
sql = "INSERT INTO docs (owner_id, title, file) VALUES (:owner_id, :title, :file)RETURNING"
args = { owner_id = "int", title = "text", file = "int" }
returns = "id"

[[example]]
name = "keeps a text file"
input = { title = "Notes", doc = { name = "../notes.txt", text = "hello" } }
ok = { id = 1, name = "notes.txt", size = 5, kind = "text/plain" }
db = [{ sql = "SELECT COUNT(*) FROM kumi_files WHERE name = 'notes.txt' AND size = 5 AND type = 'text/plain' AND script = 'docs/add'", is = 1 }]

[[example]]
name = "keeps a picture from the app folder, whatever its sender calls it"
input = { title = "Pixel", doc = { file = "fixtures/pixel.png", type = "text/plain" } }
ok = { id = 1, name = "pixel.png", kind = "image/png" }
db = [{ sql = "SELECT COUNT(*) FROM kumi_files", is = 1 }]

[[example]]
name = "a page said to be a picture is refused"
input = { title = "No", doc = { name = "a.png", type = "image/png", text = "<html><script>alert(1)</script>" } }
err = "invalid"
db = [{ sql = "SELECT COUNT(*) FROM kumi_files", is = 0 }]

[[example]]
name = "no file is no call"
input = { title = "No" }
err = "invalid"
"#;
const ADD_BODY: &str = "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    let file = cx.files.keep(&input.doc)?;\n    let id = cx.db.insert(cx.actor.id, &input.title, file)?;\n    Ok(Output { id, file, name: input.doc.name.clone(), size: input.doc.size, kind: input.doc.content_type.clone() })\n}\n";

/// Read a small text file and count its lines: an import keeps nothing.
const IMPORT: &str = r#"kind = "action"
route = "POST /import"
actor = "public"

[input]
rows = { type = "file", max_bytes = 2000, accept = ["text/csv", "text/plain"] }

[output]
lines = "int"

[errors]
not_text = 422

[effects]

[[example]]
name = "counts the lines"
input = { rows = { name = "rows.csv", type = "text/csv", text = "a,b\n1,2\n3,4\n" } }
ok = { lines = 3 }

[[example]]
name = "bytes that are not text are not a CSV"
input = { rows = { name = "rows.csv", type = "text/csv", base64 = "//79/A==" } }
err = "invalid"

[[example]]
name = "when not_text happens"
input = { rows = { name = "empty.csv", type = "text/csv", text = "" } }
err = "not_text"
"#;
const IMPORT_BODY: &str = "pub fn run(_cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    let Some(text) = input.rows.text(2000) else { return Err(Error::NotText) };\n    if text.is_empty() {\n        return Err(Error::NotText);\n    }\n    let mut lines = 0;\n    for _ in text.lines() {\n        lines += 1;\n    }\n    Ok(Output { lines })\n}\n";

/// Up to three pictures at once, and an optional cover.
const GALLERY: &str = r#"kind = "action"
route = "POST /gallery"
actor = "user"

[input]
photos = { type = "list:file", max_items = 3, max_bytes = 5000, accept = ["image/png"] }
cover = { type = "file", max_bytes = 5000, accept = ["image/png"], optional = true }

[output]
kept = "int"
cover = "bool"

[errors]

[effects]
files = true

[[example]]
name = "keeps what it is given"
input = { photos = [{ file = "fixtures/pixel.png" }, { file = "fixtures/pixel.png", name = "again.png" }] }
ok = { kept = 2, cover = false }
db = [{ sql = "SELECT COUNT(*) FROM kumi_files", is = 2 }, { sql = "SELECT COUNT(DISTINCT hash) FROM kumi_files", is = 1 }]

[[example]]
name = "nothing is fine too"
input = {}
ok = { kept = 0, cover = false }
"#;
const GALLERY_BODY: &str = "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    let mut kept = 0;\n    for photo in &input.photos {\n        cx.files.keep(photo)?;\n        kept += 1;\n    }\n    if let Some(cover) = &input.cover {\n        cx.files.keep(cover)?;\n    }\n    Ok(Output { kept, cover: input.cover.is_some() })\n}\n";

/// Any file at all, up to three megabytes; and forgetting one.
const ANY: &str = r#"kind = "action"
route = "POST /any"
actor = "user"

[input]
blob = { type = "file", max_bytes = 3000000 }

[output]
file = "int"
kind = "text"
hash = "text"

[errors]

[effects]
files = true

[[example]]
name = "keeps bytes it knows nothing about"
input = { blob = { name = "x.bin", base64 = "AAECAw==" } }
ok = { kind = "application/octet-stream", hash = "054edec1d0211f624fed0cbca9d4f9400b0e491c43742af2c5b0abebf0c990d8" }
"#;
const ANY_BODY: &str = "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    let file = cx.files.keep(&input.blob)?;\n    Ok(Output { file, kind: input.blob.content_type.clone(), hash: input.blob.sha256.clone() })\n}\n";

const FORGET: &str = r#"kind = "action"
route = "POST /forget/:file"
actor = "user"

[input]
file = { type = "int", min = 1 }

[output]
forgotten = "bool"

[errors]

[effects]
files = true

[[example]]
name = "forgets"
input = { file = 5 }
ok = { forgotten = true }
"#;
const FORGET_BODY: &str =
    "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    cx.files.forget(input.file);\n    Ok(Output { forgotten: true })\n}\n";

const SHOW: &str = r#"kind = "page"
route = "GET /docs/:id"
actor = "user"
title = "Document"

[input]
id = { type = "int", min = 1 }

[output]
doc = "row?:doc"

[effects]
read = ["docs"]

[query.doc]
sql = "SELECT title, file FROM docs WHERE id = :id AND owner_id = :owner_id"
args = { id = "int", owner_id = "int" }
returns = "one?"

[[example]]
name = "shows a link to the file"
seed = "INSERT INTO docs (id, owner_id, title, file) VALUES (1, 1, 'Notes', 77)"
actor = { id = 1, role = "user" }
input = { id = 1 }
ok = {}
html_contains = ["/_kumi/files/77?e=", "&amp;s="]
"#;
const SHOW_BODY: &str = "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    Ok(Output { doc: cx.db.doc(input.id, cx.actor.id)? })\n}\n";

/// The address of any kept file by its id: what a page that shows a file does, and nothing more.
const LINK: &str = r#"kind = "page"
route = "GET /file/:file"
actor = "user"
title = "File"

[input]
file = { type = "int", min = 1 }

[output]
file = "int"

[effects]

[[example]]
name = "links"
actor = { id = 1, role = "user" }
input = { file = 9 }
ok = { file = 9 }
html_contains = ["/_kumi/files/9?e="]
"#;
const LINK_BODY: &str = "pub fn run(_cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    Ok(Output { file: input.file })\n}\n";

fn app(name: &str, postgres: bool) -> PathBuf {
    let dir = tmp(name);
    write(&dir, "kumi.toml", if postgres { "name = \"uploads\"\ndatabase = \"postgres\"\n" } else { "name = \"uploads\"\n" });
    let id = if postgres { "BIGINT GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY" } else { "INTEGER PRIMARY KEY" };
    write(
        &dir,
        "schema.sql",
        &format!(
            "CREATE TABLE docs (id {id}, owner_id BIGINT NOT NULL, title TEXT NOT NULL, file BIGINT NOT NULL);\nCREATE INDEX docs_owner ON docs (owner_id);\n"
        ),
    );
    std::fs::create_dir_all(dir.join("fixtures")).unwrap();
    std::fs::write(dir.join("fixtures/pixel.png"), PNG).unwrap();
    script(&dir, "docs/add", &ADD.replace("RETURNING", if postgres { " RETURNING id" } else { "" }), ADD_BODY);
    script(&dir, "docs/import", IMPORT, IMPORT_BODY);
    script(&dir, "docs/gallery", GALLERY, GALLERY_BODY);
    script(&dir, "docs/any", ANY, ANY_BODY);
    script(&dir, "docs/forget", FORGET, FORGET_BODY);
    script(&dir, "docs/show", SHOW, SHOW_BODY);
    script(&dir, "docs/link", LINK, LINK_BODY);
    write(&dir, "scripts/docs/link/view.html", "<main><a href=\"{{ file | file_url }}\">the file</a></main>\n");
    write(&dir, "scripts/docs/show/view.html", "<main>{% if doc %}<a href=\"{{ doc.file | file_url }}\">{{ doc.title }}</a>{% else %}gone{% end %}</main>\n");
    dir
}

/// One part of a form: a field (`file` is `None`) or a file with its name and declared type.
struct Part<'a> {
    name: &'a str,
    file: Option<(&'a str, &'a str)>,
    bytes: &'a [u8],
}

fn field<'a>(name: &'a str, text: &'a str) -> Part<'a> {
    Part { name, file: None, bytes: text.as_bytes() }
}

fn file<'a>(name: &'a str, file_name: &'a str, ctype: &'a str, bytes: &'a [u8]) -> Part<'a> {
    Part { name, file: Some((file_name, ctype)), bytes }
}

struct Reply {
    status: u16,
    head: String,
    body: Vec<u8>,
}

impl Reply {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
    fn header(&self, name: &str) -> String {
        self.head.lines().find_map(|l| l.split_once(':').filter(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.trim().to_string())).unwrap_or_default()
    }
    /// A number out of a JSON answer.
    fn int(&self, key: &str) -> i64 {
        let text = self.text();
        let rest = text.split(&format!("\"{key}\":")).nth(1).unwrap_or_else(|| panic!("no {key} in {text}"));
        rest.split(|c: char| !c.is_ascii_digit()).next().unwrap().parse().unwrap()
    }
}

fn send(addr: &str, head: &str, body: &[u8]) -> Reply {
    let mut c = TcpStream::connect(addr).unwrap();
    c.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    // A server that refuses a body while it arrives closes the connection: what was not
    // written yet is then lost, and the answer is what counts.
    let _ = c.write_all(head.as_bytes()).and_then(|()| c.write_all(body));
    let mut all = Vec::new();
    let _ = c.read_to_end(&mut all);
    let split = all.windows(4).position(|w| w == b"\r\n\r\n").map_or(all.len(), |at| at + 4);
    let head = String::from_utf8_lossy(&all[..split]).into_owned();
    let status = head.split(' ').nth(1).and_then(|s| s.parse().ok()).unwrap_or(0);
    Reply { status, head, body: all[split..].to_vec() }
}

/// Post a form with files in it, as a browser does, as user 1.
fn post(addr: &str, path: &str, parts: &[Part]) -> Reply {
    let boundary = "----kumitest7MA4YWxkTrZu0gW";
    let mut body = Vec::new();
    for p in parts {
        body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
        match p.file {
            Some((file_name, ctype)) => body.extend_from_slice(
                format!("Content-Disposition: form-data; name=\"{}\"; filename=\"{file_name}\"\r\nContent-Type: {ctype}\r\n\r\n", p.name).as_bytes(),
            ),
            None => body.extend_from_slice(format!("Content-Disposition: form-data; name=\"{}\"\r\n\r\n", p.name).as_bytes()),
        }
        body.extend_from_slice(p.bytes);
        body.extend_from_slice(b"\r\n");
    }
    body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    let head = format!(
        "POST {path} HTTP/1.1\r\nhost: localhost\r\nconnection: close\r\nx-kumi-actor: 1:user\r\naccept: application/json\r\ncontent-type: multipart/form-data; boundary={boundary}\r\ncontent-length: {}\r\n\r\n",
        body.len()
    );
    send(addr, &head, &body)
}

fn get(addr: &str, target: &str) -> Reply {
    send(addr, &format!("GET {target} HTTP/1.1\r\nhost: localhost\r\nconnection: close\r\nx-kumi-actor: 1:user\r\n\r\n"), b"")
}

fn json(addr: &str, path: &str, body: &str) -> Reply {
    let head = format!(
        "POST {path} HTTP/1.1\r\nhost: localhost\r\nconnection: close\r\nx-kumi-actor: 1:user\r\naccept: application/json\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n",
        body.len()
    );
    send(addr, &head, body.as_bytes())
}

/// Every file under `dir`, as paths relative to it.
fn files_under(dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let mut walk = vec![dir.to_path_buf()];
    while let Some(d) = walk.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            if e.path().is_dir() {
                walk.push(e.path());
            } else {
                out.push(e.path().strip_prefix(dir).unwrap().to_string_lossy().into_owned());
            }
        }
    }
    out.sort();
    out
}

/// The address of a kept file as the page of document `doc` shows it.
fn address(addr: &str, doc: i64) -> String {
    let page = get(addr, &format!("/docs/{doc}")).text();
    let href = page.split("href=\"").nth(1).and_then(|r| r.split('"').next()).unwrap_or_else(|| panic!("no link in {page}"));
    href.replace("&amp;", "&")
}

/// The address of the kept file `file`, as a page makes one.
fn address_of(addr: &str, file: i64) -> String {
    let page = get(addr, &format!("/file/{file}")).text();
    page.split("href=\"").nth(1).and_then(|r| r.split('"').next()).unwrap_or_else(|| panic!("no link in {page}")).replace("&amp;", "&")
}

/// What must hold on either database. `store` is the folder the server keeps files in.
fn uploads_work(addr: &str, store: &Path) {
    // A form with a picture in it, under a name that tries to be a path.
    let r = post(addr, "/docs", &[field("title", "Pixel & co"), file("doc", "../../../etc/passwd.png", "image/png", PNG)]);
    assert_eq!(r.status, 200, "{}", r.text());
    assert!(r.text().contains(r#""name":"passwd.png""#) && r.text().contains(r#""kind":"image/png""#), "{}", r.text());
    assert_eq!(r.int("size"), PNG.len() as i64);
    let kept = files_under(store);
    assert_eq!(kept.len(), 1, "{kept:?}");
    let hash = kept[0].rsplit('/').next().unwrap();
    assert!(hash.len() == 64 && kept[0] == format!("{}/{hash}", &hash[..2]), "a kept file lies under its hash and nothing else: {kept:?}");
    assert_eq!(std::fs::read(store.join(&kept[0])).unwrap(), PNG);

    // The page shows it at an address the server signed, and a safe picture is shown in place.
    let at = address(addr, r.int("id"));
    assert!(at.starts_with(&format!("/_kumi/files/{}?e=", r.int("file"))), "{at}");
    let served = get(addr, &at);
    assert_eq!((served.status, served.body.as_slice()), (200, PNG), "{}", served.head);
    assert_eq!(served.header("content-type"), "image/png");
    assert!(served.header("content-disposition").starts_with("inline; filename=\"passwd.png\""), "{}", served.head);
    assert_eq!(served.header("x-content-type-options"), "nosniff");
    assert_eq!(served.head.to_ascii_lowercase().matches("x-content-type-options").count(), 1, "the header is sent twice:\n{}", served.head);
    assert!(served.header("content-security-policy").contains("sandbox"), "{}", served.head);
    // The address is the whole right to read it, and nothing else is one: not signed in is
    // fine, another file's id is not, a signature changed is not, one that ran out is not.
    assert_eq!(send(addr, &format!("GET {at} HTTP/1.1\r\nhost: localhost\r\nconnection: close\r\n\r\n"), b"").status, 200);
    let (path, query) = at.split_once('?').unwrap();
    let id = r.int("file");
    for (bad, status) in [
        (path.to_string(), 404),
        (format!("/_kumi/files/{}?{query}", id + 1), 403),
        (format!("{path}?{}", query.replace("s=", "s=0")), 403),
        (format!("{path}?e=1&{}", query.split_once('&').unwrap().1), 403),
        (format!("/_kumi/files/../../etc/passwd?{query}"), 400),
        (format!("/_kumi/files/abc?{query}"), 404),
    ] {
        assert_eq!(get(addr, &bad).status, status, "{bad}");
    }

    // A type that lies: a page said to be a picture is not taken where pictures are asked for,
    let lie = b"<html><script>alert(document.cookie)</script></html>";
    let r = post(addr, "/docs", &[field("title", "x"), file("doc", "cute.png", "image/png", lie)]);
    assert!(
        r.status == 422 && r.text().contains("doc: is application/octet-stream, and this field takes image/png, application/pdf, text/plain"),
        "{}",
        r.text()
    );
    // and where anything is taken it is kept as bytes that are nothing in particular.
    let r = post(addr, "/any", &[file("blob", "cute.png", "image/png", lie)]);
    assert!(r.status == 200 && r.text().contains(r#""kind":"application/octet-stream""#), "{}", r.text());
    // An SVG keeps `image/svg+xml` so `<img src>` can render it (scripts disabled by spec), while
    // direct navigation is forced to download and locked in a scriptless opaque sandbox.
    // HTML pages and spoofed files (including HTML claimed as SVG) are always plain-byte downloads.
    let svg = &b"<svg xmlns=\"http://www.w3.org/2000/svg\" onload=\"alert(1)\"/>"[..];
    let avif = &b"\0\0\0\x1cftypavif\0\0\0\0avifmif1"[..];
    for (name, ctype, bytes, want_ctype, want_disp) in [
        ("logo.svg", "image/svg+xml", svg, "image/svg+xml", "attachment;"),
        ("photo.avif", "image/avif", avif, "image/avif", "inline;"),
        ("fake.svg", "image/svg+xml", &lie[..], "application/octet-stream", "attachment;"),
        ("index.html", "text/html", &lie[..], "application/octet-stream", "attachment;"),
        ("cute.png", "image/png", &lie[..], "application/octet-stream", "attachment;"),
    ] {
        let r = post(addr, "/any", &[file("blob", name, ctype, bytes)]);
        assert_eq!(r.status, 200, "{}", r.text());
        let served = get(addr, &address_of(addr, r.int("file")));
        assert_eq!((served.status, served.body.as_slice()), (200, bytes), "{name}: {}", served.head);
        assert_eq!(served.header("content-type"), want_ctype, "{name}");
        assert!(served.header("content-disposition").starts_with(want_disp), "{name}: {}", served.head);
        assert_eq!(served.header("content-security-policy"), "default-src 'none'; sandbox", "{name}");
        assert_eq!(served.header("x-content-type-options"), "nosniff", "{name}");
    }

    // A file larger than its field takes is refused while it arrives, and nothing is kept.
    let before = files_under(store).len();
    let big = vec![b'x'; 100_001];
    let r = post(addr, "/docs", &[field("title", "big"), file("doc", "big.txt", "text/plain", &big)]);
    assert_eq!(r.status, 413, "{}", r.text());
    let r = post(addr, "/import", &[file("rows", "rows.csv", "text/csv", &vec![b'1'; 2001])]);
    assert_eq!(r.status, 413);
    // A file under a name the script does not take, and a file for a script that takes none.
    assert_eq!(post(addr, "/docs", &[field("title", "x"), file("other", "a.png", "image/png", PNG)]).status, 400);
    assert_eq!(post(addr, "/forget/1", &[file("doc", "a.png", "image/png", PNG)]).status, 400);
    // A fourth picture where three are taken.
    let four: Vec<Part> = (0..4).map(|_| file("photos", "p.png", "image/png", PNG)).collect();
    assert_eq!(post(addr, "/gallery", &four).status, 413);
    assert_eq!(files_under(store).len(), before, "a refused upload keeps nothing");
    let r = post(
        addr,
        "/gallery",
        &[file("photos", "a.png", "image/png", PNG), file("photos", "b.png", "image/png", PNG), file("cover", "c.png", "image/png", PNG)],
    );
    assert!(r.status == 200 && r.text().contains(r#""kept":2"#) && r.text().contains(r#""cover":true"#), "{}", r.text());
    // A form whose file field was left empty: the optional file is absent, the list empty.
    let r = post(addr, "/gallery", &[file("photos", "", "application/octet-stream", b""), file("cover", "", "application/octet-stream", b"")]);
    assert!(r.status == 200 && r.text().contains(r#""kept":0"#) && r.text().contains(r#""cover":false"#), "{}", r.text());
    // And a required one left empty is the field's own error.
    let r = post(addr, "/docs", &[field("title", "x"), file("doc", "", "application/octet-stream", b"")]);
    assert!(r.status == 422 && r.text().contains("doc: is required"), "{}", r.text());

    // An import reads its file and keeps nothing.
    let before = files_under(store).len();
    let r = post(addr, "/import", &[file("rows", "rows.csv", "text/csv", b"a,b\n1,2\n")]);
    assert!(r.status == 200 && r.text().contains(r#""lines":2"#), "{}", r.text());
    assert_eq!(files_under(store).len(), before);

    // Two and a half megabytes, more than a request body may be: read onto the disk as it comes.
    let large: Vec<u8> = (0..2_500_000u32).map(|i| (i % 251) as u8).collect();
    let r = post(addr, "/any", &[file("blob", "large.bin", "application/octet-stream", &large)]);
    assert_eq!(r.status, 200, "{}", r.text());
    let hash = r.text().split("\"hash\":\"").nth(1).unwrap()[..64].to_string();
    assert_eq!(std::fs::read(store.join(&hash[..2]).join(&hash)).unwrap(), large);
    // The same bytes again are one file on the disk, and two rows.
    let before = files_under(store).len();
    assert_eq!(post(addr, "/any", &[file("blob", "again.bin", "application/octet-stream", &large)]).status, 200);
    assert_eq!(files_under(store).len(), before);
    // A zip is bytes: a megabyte of zeros in one is kept as it came and nothing is unpacked.
    let mut zip = b"PK\x03\x04".to_vec();
    zip.extend(std::iter::repeat_n(0u8, 1_000_000));
    let before = files_under(store).len();
    let r = post(addr, "/any", &[file("blob", "bomb.zip", "application/zip", &zip)]);
    assert!(r.status == 200 && r.text().contains(r#""kind":"application/zip""#), "{}", r.text());
    assert_eq!(files_under(store).len(), before + 1);

    // A JSON caller sends a small file as base64, and one that is too large is the field's error.
    let r = json(addr, "/import", r#"{"rows":{"name":"r.csv","type":"text/csv","base64":"YSxiCjEsMgozLDQK"}}"#);
    assert!(r.status == 200 && r.text().contains(r#""lines":3"#), "{}", r.text());
    let r = json(addr, "/import", &format!(r#"{{"rows":{{"name":"r.csv","type":"text/csv","base64":"{}"}}}}"#, "YWFh".repeat(700)));
    assert!(r.status == 422 && r.text().contains("rows: is larger than the 2000 bytes"), "{}", r.text());
    let r = json(addr, "/import", r#"{"rows":"not a file"}"#);
    assert!(r.status == 422 && r.text().contains("rows: must be a file"), "{}", r.text());

    // Nothing was written outside the store by any of it, under any name a sender chose.
    assert!(files_under(store).iter().all(|f| f.len() == 67 && !f.contains("..") && !f.contains("passwd")), "{:?}", files_under(store));
}

/// A text file and an SVG as they are served: downloads, never run.
fn dangerous_files_are_downloads(addr: &str) {
    // The document's file is text here; its page gives the address.
    let r = json(addr, "/docs", r#"{"title":"t","doc":{"name":"résumé \"1\".txt","type":"text/plain","base64":"aGVsbG8="}}"#);
    assert_eq!(r.status, 200, "{}", r.text());
    let served = get(addr, &address(addr, r.int("id")));
    assert_eq!((served.status, served.text().as_str()), (200, "hello"));
    assert_eq!(served.header("content-type"), "text/plain; charset=utf-8");
    let disposition = served.header("content-disposition");
    assert!(disposition.starts_with("attachment; filename=\"r_sum_ _1_.txt\"; filename*=UTF-8''r%C3%A9sum%C3%A9%20%221%22.txt"), "{disposition}");
}

#[test]
fn a_form_with_files_is_read_kept_and_served() {
    let dir = app("uploads", false);
    let (ok, out) = kumi(&dir, &["test"]);
    assert!(ok, "{out}");
    // The interpreter runs non-upload `effects.files` scripts (like `forget`), while scripts
    // taking a multipart `file` input still report that they are not run by the interpreter.
    let (_, out) = kumi(&dir, &["engines"]);
    assert!(out.contains("3 identical") && out.contains("0 different") && out.contains("4 not run by the interpreter"), "{out}");
    assert!(out.contains("`docs/add` is not run by the interpreter: spec.toml: `input.*.type` is `file`"), "{out}");
    let binary = build_plain(&dir);
    let db = tmp("uploads.db");
    let store = PathBuf::from(format!("{}.files", db.display()));
    let s = Server::start(&binary, db.to_str().unwrap(), "uploads", &[]).unwrap();
    uploads_work(&s.addr, &store);
    dangerous_files_are_downloads(&s.addr);
    // The limit of a plain body is as it was: a megabyte of form is refused.
    let head = "POST /import HTTP/1.1\r\nhost: localhost\r\nconnection: close\r\nx-kumi-actor: 1:user\r\ncontent-type: application/x-www-form-urlencoded\r\ncontent-length: 1200000\r\n\r\n";
    assert_eq!(send(&s.addr, head, &vec![b'a'; 1_200_000]).status, 413);
    drop(s);
    // What was kept is there after a restart, under an address made then.
    let s = Server::start(&binary, db.to_str().unwrap(), "uploads-again", &[]).unwrap();
    assert_eq!(get(&s.addr, &address(&s.addr, 1)).body, PNG);
    // A file that is forgotten has no row, and its address answers 404 from then on.
    let at = address(&s.addr, 1);
    let id: i64 = at.strip_prefix("/_kumi/files/").unwrap().split('?').next().unwrap().parse().unwrap();
    assert_eq!(json(&s.addr, &format!("/forget/{id}"), "{}").status, 200);
    assert_eq!(get(&s.addr, &at).status, 404);
    drop(s);
    let _ = std::fs::remove_dir_all(&store);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn on_postgres_the_folder_is_named_and_everything_else_is_the_same() {
    let Some(pg) = Pg::start("uploads") else { return };
    let dir = app("uploads-pg", true);
    let (ok, out) = pg.kumi(&dir, &["test"]);
    assert!(ok, "{out}");
    let binary = build(&pg, &dir);
    pg.schema("uploads");
    let db = pg.db("uploads");
    // Where the files live is not something to guess next to a database server.
    let refused = Server::start(&binary, &db, "uploads-pg-nowhere", &[]).err().unwrap_or_default();
    assert!(refused.contains("this app keeps files, and KUMI_FILES does not say where"), "{refused}");
    let store = tmp("uploads-pg-store");
    let s = Server::start(&binary, &db, "uploads-pg", &[("KUMI_FILES", store.to_str().unwrap())]).unwrap();
    uploads_work(&s.addr, &store);
    dangerous_files_are_downloads(&s.addr);
    let _ = std::fs::remove_dir_all(dir);
}

const TS_SCENARIO: &str = r#"import { KumiClient, kumiFile } from "./client";

declare const process: { argv: string[]; exit(code: number): never };

const client = new KumiClient({ baseUrl: process.argv[2] ?? "" });
let steps = 0;
function ok(what: string, holds: boolean, got: unknown) {
  if (!holds) {
    console.error(`FAILED: ${what}: ${JSON.stringify(got)}`);
    process.exit(1);
  }
  steps++;
  console.log(`ok: ${what}`);
}

const csv = new TextEncoder().encode("a,b\n1,2\n3,4\n");
const fromBytes = await client.docsImport({ rows: await kumiFile(csv, "rows.csv", "text/csv") });
ok("bytes travel as base64 in the call", fromBytes.ok && fromBytes.value.lines === 3, fromBytes);

const blob = new Blob(["x\ny\n"], { type: "text/plain" });
const fromBlob = await client.docsImport({ rows: await kumiFile(blob, "notes.txt") });
ok("a Blob brings its own type", fromBlob.ok && fromBlob.value.lines === 2, fromBlob);

const large = await client.docsImport({ rows: await kumiFile(new Uint8Array(3000).fill(97), "big.csv", "text/csv") });
ok("a file over its limit is `invalid`, with the field", !large.ok && large.error === "invalid" && (large.detail ?? "").startsWith("rows:"), large);

const lies = await client.docsImport({ rows: await kumiFile(new Uint8Array([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]), "rows.csv", "text/csv") });
ok("a picture called a CSV is `invalid`", !lies.ok && lies.error === "invalid", lies);

console.log(`typescript: all ${steps} steps passed`);
"#;

const SWIFT_SCENARIO: &str = r#"import Foundation

@main
struct Scenario {
    static func main() async {
        guard CommandLine.arguments.count > 1 else { fatalError("usage: scenario <the address the server printed, as http://host:port>") }
        let client = KumiClient(baseURL: CommandLine.arguments[1])
        do {
            let rows = KumiFile(name: "rows.csv", type: "text/csv", data: Data("a,b\n1,2\n3,4\n".utf8))
            let out = try await client.docsImport(DocsImportInput(rows: rows))
            guard out.lines == 3 else { print("FAILED: \(out.lines) lines"); exit(1) }
            print("ok: bytes travel as base64 in the call")
        } catch {
            print("FAILED: \(error)")
            exit(1)
        }
        do {
            let big = KumiFile(name: "big.csv", type: "text/csv", data: Data(repeating: 97, count: 3000))
            _ = try await client.docsImport(DocsImportInput(rows: big))
            print("FAILED: a file over its limit was taken")
            exit(1)
        } catch {
            if case .invalid = error {
                print("ok: a file over its limit is `invalid`")
            } else {
                print("FAILED: \(error)")
                exit(1)
            }
        }
        print("swift: all steps passed")
    }
}
"#;

const KOTLIN_SCENARIO: &str = r#"import kumi.client.DocsImportError
import kumi.client.DocsImportInput
import kumi.client.KumiClient
import kumi.client.KumiFile
import kumi.client.KumiResult
import kotlin.system.exitProcess

fun ok(what: String, holds: Boolean, got: Any?) {
    if (!holds) {
        println("FAILED: $what: $got")
        exitProcess(1)
    }
    println("ok: $what")
}

fun main(args: Array<String>) {
    val client = KumiClient(args[0])
    val csv = "a,b\n1,2\n3,4\n".toByteArray(Charsets.UTF_8)
    val fromBytes = client.docsImport(DocsImportInput(rows = KumiFile("rows.csv", "text/csv", csv)))
    ok("bytes travel as base64 in the call", fromBytes is KumiResult.Ok && fromBytes.value.lines == 3L, fromBytes)

    // A name that needs escaping inside JSON, and another type the field takes.
    val named = client.docsImport(DocsImportInput(rows = KumiFile("my \"notes\"\\2027.txt", "text/plain", "x\ny\n".toByteArray(Charsets.UTF_8))))
    ok("a file under a name with quotes in it", named is KumiResult.Ok && named.value.lines == 2L, named)

    val large = client.docsImport(DocsImportInput(rows = KumiFile("big.csv", "text/csv", ByteArray(3000) { 97 })))
    ok("a file over its limit is `INVALID`, with the field", large is KumiResult.Failed && large.error == DocsImportError.INVALID && (large.failure.detail ?: "").startsWith("rows:"), large)

    val png = byteArrayOf(0x89.toByte(), 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a)
    val lies = client.docsImport(DocsImportInput(rows = KumiFile("rows.csv", "text/csv", png)))
    ok("a picture called a CSV is `INVALID`", lies is KumiResult.Failed && lies.error == DocsImportError.INVALID, lies)

    println("kotlin: all 4 steps passed")
    exitProcess(0)
}
"#;

fn has(program: &str) -> bool {
    tool(program).arg("--version").output().is_ok_and(|o| o.status.success())
}

fn run_in(dir: &Path, program: &str, args: &[&str]) -> (bool, String) {
    let out = tool(program).args(args).current_dir(dir).output().unwrap_or_else(|e| panic!("run {program}: {e}"));
    (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

#[test]
fn the_typed_clients_send_a_file() {
    let dir = app("uploads-clients", false);
    let binary = build_plain(&dir);
    let db = tmp("uploads-clients.db");
    let s = Server::start(&binary, db.to_str().unwrap(), "uploads-clients", &[]).unwrap();
    let out = tmp("uploads-clients-out");
    std::fs::create_dir_all(&out).unwrap();
    let generate = |lang: &str, file: &str| {
        let (ok, said) = kumi(&dir, &["client", lang, "--out", out.to_str().unwrap()]);
        assert!(ok, "{said}");
        std::fs::read_to_string(out.join(file)).unwrap()
    };
    // The three clients give a file the same shape: its name, its type, its bytes as base64.
    let ts = generate("ts", "client.ts");
    assert!(
        ts.contains("rows: KumiFile;")
            && ts.contains("photos: KumiFile[];")
            && ts.contains("cover?: KumiFile;")
            && ts.contains("export async function kumiFile("),
        "{ts}"
    );
    let swift = generate("swift", "Client.swift");
    assert!(
        swift.contains("public var rows: KumiFile") && swift.contains("public var photos: [KumiFile]") && swift.contains("public struct KumiFile: Codable"),
        "{swift}"
    );
    let kotlin = generate("kotlin", "Client.kt");
    // The type, with its comment standing directly above it.
    assert!(
        kotlin.contains(" */\ndata class KumiFile(val name: String, val type: String?, val base64: String)") && kotlin.contains("    val rows: KumiFile,"),
        "{kotlin}"
    );

    if has("bun") {
        std::fs::write(out.join("scenario.ts"), TS_SCENARIO).unwrap();
        std::fs::write(out.join("tsconfig.json"), r#"{ "compilerOptions": { "strict": true, "noEmit": true, "target": "es2022", "module": "esnext", "moduleResolution": "bundler", "lib": ["es2022", "dom"], "noUncheckedIndexedAccess": true, "exactOptionalPropertyTypes": true }, "files": ["client.ts", "scenario.ts"] }"#).unwrap();
        // Checked with the TypeScript compiler where one can be had, as the other client tests do.
        let checked = if run_in(&out, "bun", &["x", "--package", "typescript", "tsc", "--version"]).0 {
            let (ok, said) = run_in(&out, "bun", &["x", "--package", "typescript", "tsc", "-p", "."]);
            assert!(ok, "tsc does not accept the generated client and its scenario:\n{said}");
            "type-checked with tsc"
        } else {
            "NOT type-checked (tsc could not be had)"
        };
        let (ok, said) = run_in(&out, "bun", &["scenario.ts", &format!("http://{}", s.addr)]);
        assert!(ok && said.contains("typescript: all 4 steps passed"), "{said}");
        println!("uploads: typescript: {checked}, 4 steps passed against the served app");
    } else {
        println!("skipped: bun not found (the TypeScript client's file was not sent)");
    }
    if cfg!(target_os = "macos") && has("swiftc") {
        std::fs::write(out.join("scenario.swift"), SWIFT_SCENARIO).unwrap();
        let (ok, said) = run_in(&out, "swiftc", &["-parse-as-library", "Client.swift", "scenario.swift", "-o", "scenario"]);
        assert!(ok, "swiftc does not compile the generated client and its scenario:\n{said}");
        let (ok, said) = run_in(&out, out.join("scenario").to_str().unwrap(), &[&format!("http://{}", s.addr)]);
        assert!(ok && said.contains("swift: all steps passed"), "{said}");
        println!("uploads: swift: compiled with swiftc, 2 steps passed against the served app");
    } else {
        println!("skipped: swiftc not found (the Swift client's file was not compiled or sent)");
    }
    if let Some(kotlinc) = kotlin::Kotlinc::find(|p| tool(p)) {
        std::fs::write(out.join("Scenario.kt"), KOTLIN_SCENARIO).unwrap();
        let (ok, said) = kotlinc.compile(&out, &["Client.kt", "Scenario.kt"], "scenario.jar");
        assert!(ok, "kotlinc does not compile the generated client and its scenario without a warning:\n{said}");
        let (ok, said) = kotlinc.run(&out, "scenario.jar", &[&format!("http://{}", s.addr)]);
        assert!(ok && said.contains("kotlin: all 4 steps passed"), "{said}");
        println!("uploads: kotlin: compiled with kotlinc {} (warnings are errors), 4 steps passed against the served app", kotlinc.version());
    } else {
        println!("{}", kotlin::Kotlinc::skipped("the Kotlin client was generated and holds the file type; its file was NOT compiled or sent"));
    }
    drop(s);
    let _ = std::fs::remove_dir_all(format!("{}.files", db.display()));
    for d in [dir, out] {
        let _ = std::fs::remove_dir_all(d);
    }
}
