//! A script that answers a file (`[output] file = { types = [..], max_bytes = .. }`): what
//! `kumi check` says, what examples and the property test hold, what `kumi show` prints,
//! and a built app answering files over HTTP: bytes the body built, and a kept file sent
//! from the store.
//!
//!   cargo test -p kumi --test file_answers
use crate::capkit;
use crate::tmpkit;
use capkit::{ADA, JSON, kumi, serve};
use std::path::PathBuf;

const SCHEMA: &str = "CREATE TABLE notes (id INTEGER PRIMARY KEY, owner_id INTEGER NOT NULL, body TEXT NOT NULL, file_id INTEGER);\n";

/// The caller's notes as CSV: a page (GET) whose answer is the file.
const EXPORT: &str = r#"kind = "page"
route = "GET /notes.csv"
actor = "user"
doc = "The caller's notes as a CSV file."

[output]
file = { types = ["text/csv"], max_bytes = 100000 }

[effects]
read = ["notes"]

[query.mine]
sql = "SELECT id, body FROM notes WHERE owner_id = :owner ORDER BY id"
args = { owner = "int" }
returns = "many"
allow_scan = true

[[example]]
name = "a caller's notes, quoted, and no cell a formula"
seed = "INSERT INTO notes (id, owner_id, body) VALUES (1, 1, 'plain'), (2, 1, 'a, b'), (3, 1, '=1+1'), (4, 2, 'not mine')"
ok = {}
file_name = "notes.csv"
file_type = "text/csv"
file_text_contains = ["id,body\r\n", "1,plain\r\n", "2,\"a, b\"\r\n", "3,'=1+1\r\n"]
file_bytes = 40

[[example]]
name = "nobody signed in"
anonymous = true
err = "unauthorized"
"#;

const EXPORT_BODY: &str = r#"pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> {
    let mut csv = Csv::new();
    csv.row(&["id", "body"]);
    for note in cx.db.mine(cx.actor.id)? {
        csv.row(&[&note.id.to_string(), &note.body]);
    }
    Ok(Output { file: FileAnswer::csv("notes.csv", csv) })
}
"#;

/// Keep a file with a note.
const ATTACH: &str = r#"kind = "action"
route = "POST /notes"
actor = "user"

[input]
body = { type = "text", max = 200 }
doc = { type = "file", max_bytes = 3000000 }

[output]
id = "int"

[effects]
write = ["notes"]
files = true

[query.insert]
sql = "INSERT INTO notes (owner_id, body, file_id) VALUES (:owner, :body, :file)"
args = { owner = "int", body = "text", file = "int" }
returns = "id"

[[example]]
name = "keeps the file"
input = { body = "with a file", doc = { name = "a.txt", text = "hello" } }
ok = { id = 1 }
"#;

const ATTACH_BODY: &str = "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    let file = cx.files.keep(&input.doc)?;\n    Ok(Output { id: cx.db.insert(cx.actor.id, &input.body, file)? })\n}\n";

/// A note's file, to its owner: the kept file itself, from the store.
const ATTACHMENT: &str = r#"kind = "page"
route = "GET /notes/:id/file"
actor = "user"

[input]
id = { type = "int", min = 1 }

[output]
file = { types = ["application/pdf", "text/plain", "image/png"], max_bytes = 1000 }

[errors]
not_found = 404

[effects]
read = ["notes"]

[query.file_of]
sql = "SELECT file_id FROM notes WHERE id = :id AND owner_id = :owner AND file_id IS NOT NULL"
args = { id = "int", owner = "int" }
returns = "scalar:int?"

[[example]]
name = "the owner gets the kept file"
seed = "INSERT INTO notes (id, owner_id, body, file_id) VALUES (1, 1, 'x', 77)"
input = { id = 1 }
ok = {}
file_kept = 77

[[example]]
name = "nobody else's"
seed = "INSERT INTO notes (id, owner_id, body, file_id) VALUES (1, 2, 'x', 77)"
input = { id = 1 }
err = "not_found"
"#;

const ATTACHMENT_BODY: &str = "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    let Some(file) = cx.db.file_of(input.id, cx.actor.id)? else { return Err(Error::NotFound) };\n    Ok(Output { file: FileAnswer::kept(file) })\n}\n";

/// An action that builds a file of the kind it is asked for, right and wrong ones.
const CARD: &str = r#"kind = "action"
route = "POST /card"
actor = "user"

[input]
kind = { type = "text", one_of = ["calendar", "png", "lie", "other", "large", "named"] }

[output]
file = { types = ["text/calendar", "image/png", "text/plain"], max_bytes = 2000 }

[effects]

[[example]]
name = "a calendar entry"
input = { kind = "calendar" }
ok = {}
file_name = "meeting.ics"
file_type = "text/calendar"
file_text_contains = ["BEGIN:VCALENDAR"]
"#;

const CARD_BODY: &str = r#"pub fn run(_cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let png: Vec<u8> = vec![0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n', 0, 0, 0, 13];
    // A type that is worked out, as a body may: the checker cannot read it.
    let worked_out = format!("application/{}", "zip");
    let file = match input.kind.as_str() {
        "calendar" => FileAnswer::text("meeting.ics", "text/calendar", "BEGIN:VCALENDAR\r\nEND:VCALENDAR\r\n".to_string()),
        "png" => FileAnswer::bytes("dot.png", "image/png", png),
        "lie" => FileAnswer::bytes("dot.png", "image/png", "<script>alert(1)</script>".to_string().into_bytes()),
        "other" => FileAnswer::bytes("a.zip", &worked_out, png),
        "large" => FileAnswer::text("large.txt", "text/plain", "x".repeat(2001)),
        _ => FileAnswer::text("../Übersicht \"Q4\"\r\n.txt", "text/plain", "named".to_string()),
    };
    Ok(Output { file })
}
"#;

/// A report that is made once and kept: an action here (a job does the same), then answered
/// by the page above as any kept file.
const REPORT: &str = r#"kind = "action"
route = "POST /report"
actor = "user"

[output]
id = "int"

[effects]
write = ["notes"]
files = true

[query.mine]
sql = "SELECT id, body FROM notes WHERE owner_id = :owner ORDER BY id"
args = { owner = "int" }
returns = "many"
allow_scan = true

[query.insert]
sql = "INSERT INTO notes (owner_id, body, file_id) VALUES (:owner, 'report', :file)"
args = { owner = "int", file = "int" }
returns = "id"

[[example]]
name = "keeps what it made"
seed = "INSERT INTO notes (id, owner_id, body) VALUES (1, 1, 'plain')"
ok = { id = 2 }
db = [{ sql = "SELECT COUNT(*) FROM kumi_files WHERE name = 'report.txt' AND type = 'text/plain' AND size = 8", is = 1 }]
"#;

const REPORT_BODY: &str = "pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> {\n    let mut text = String::new();\n    for note in cx.db.mine(cx.actor.id)? {\n        text.push_str(&format!(\"{} {}\\n\", note.id, note.body));\n    }\n    let file = cx.files.keep_text(\"report.txt\", \"text/plain\", text)?;\n    Ok(Output { id: cx.db.insert(cx.actor.id, file)? })\n}\n";

fn app(name: &str, scripts: &[(&str, &str, &str)]) -> PathBuf {
    let mut files: Vec<(String, String)> = vec![("schema.sql".to_string(), SCHEMA.to_string())];
    for (id, spec, body) in scripts {
        files.push((format!("scripts/{id}/spec.toml"), spec.to_string()));
        files.push((format!("scripts/{id}/body.rs"), body.to_string()));
    }
    let borrowed: Vec<(&str, &str)> = files.iter().map(|(p, t)| (p.as_str(), t.as_str())).collect();
    tmpkit::own(capkit::app(&format!("file-{name}"), &borrowed))
}

fn check_fails(name: &str, spec: &str, body: &str) -> String {
    let dir = app(name, &[("notes/export", spec, body)]);
    let (ok, out) = kumi(&dir, &["check"]);
    assert!(!ok, "{name}: expected a failure, got:\n{out}");
    out
}

#[test]
fn examples_and_the_property_test_hold_the_file_and_show_says_what_the_body_has() {
    let dir = app("ok", &[("notes/export", EXPORT, EXPORT_BODY), ("notes/attachment", ATTACHMENT, ATTACHMENT_BODY), ("notes/card", CARD, CARD_BODY)]);
    // The card script answers wrong files for some inputs, and the property test finds one.
    let (ok, out) = kumi(&dir, &["test", "notes/export"]);
    assert!(ok && out.contains("3 tests passed"), "{out}");
    let (ok, out) = kumi(&dir, &["test", "notes/attachment"]);
    assert!(ok && out.contains("3 tests passed"), "{out}");
    let (ok, out) = kumi(&dir, &["test", "notes/card"]);
    assert!(!ok && out.contains("the script answered a file"), "{out}");
    // The interpreter runs such a script too, and holds its file to the same rules.
    let (ok, out) = kumi(&dir, &["test", "--quick", "notes/export", "notes/attachment"]);
    assert!(ok && out.contains("behaved as the spec says in kumi's interpreter") && !out.contains("was not run"), "{out}");
    let (ok, quick) = kumi(&dir, &["test", "--quick", "notes/card"]);
    assert!(!ok && quick.contains("the script answered a file") && !quick.contains("was not run"), "{quick}");
    let (_, out) = kumi(&dir, &["engines", "--json"]);
    assert!(out.contains("\"scripts_identical\":3") && out.contains("\"different\":[]") && out.contains("\"not_run\":[]"), "{out}");
    let (ok, out) = kumi(&dir, &["show", "notes/export"]);
    assert!(ok, "{out}");
    for line in [
        "struct Output { file: FileAnswer }   // the answer is this file and nothing else; its type is one of: text/csv; a file the body builds has at most 100000 bytes",
        "FileAnswer::text(name: &str, content_type: &str, text: String) -> FileAnswer",
        "FileAnswer::kept(id: i64) -> FileAnswer",
        "FileAnswer::csv(name: &str, csv: Csv) -> FileAnswer   // text/csv",
        "Csv::new() -> Csv",
    ] {
        assert!(out.contains(line), "`kumi show` does not print {line:?}:\n{out}");
    }
    // An example that expects another file says what the file was.
    let wrong = EXPORT.replace("file_name = \"notes.csv\"", "file_name = \"other.csv\"").replace("\"1,plain\\r\\n\"", "\"1,fancy\"");
    std::fs::write(dir.join("scripts/notes/export/spec.toml"), wrong).unwrap();
    let (ok, out) = kumi(&dir, &["test", "notes/export"]);
    assert!(!ok && out.contains("the file's name") && out.contains("other.csv") && out.contains("notes.csv"), "{out}");
    let only_text = EXPORT.replace("\"1,plain\\r\\n\"", "\"1,fancy\"");
    std::fs::write(dir.join("scripts/notes/export/spec.toml"), only_text).unwrap();
    let (ok, out) = kumi(&dir, &["test", "notes/export"]);
    assert!(!ok && out.contains("the file does not contain \"1,fancy\"") && out.contains("2,\\\"a, b\\\"") || out.contains("2,\"a, b\""), "{out}");
}

#[test]
fn what_the_check_says_about_a_file_answer() {
    let says = |name: &str, spec: String, body: &str, code: &str, parts: &[&str]| {
        let out = check_fails(name, &spec, body);
        assert!(out.contains(&format!("error[{code}]")), "{name}: expected {code}:\n{out}");
        for part in parts {
            assert!(out.contains(part), "{name}: the diagnostic does not say {part:?}:\n{out}");
        }
    };
    let file_line = "file = { types = [\"text/csv\"], max_bytes = 100000 }";
    // E090: the shape of the declaration.
    says(
        "e090-name",
        EXPORT.replace(file_line, "report = { types = [\"text/csv\"], max_bytes = 100000 }"),
        EXPORT_BODY,
        "E090",
        &["only `file` or `{ type, param }` is allowed under [output]", "fix:"],
    );
    says("e090-types", EXPORT.replace(file_line, "file = { max_bytes = 100000 }"), EXPORT_BODY, "E090", &["needs `types`"]);
    says("e090-bytes", EXPORT.replace(file_line, "file = { types = [\"text/csv\"] }"), EXPORT_BODY, "E090", &["needs `max_bytes`", "FileAnswer::kept(id)"]);
    says("e090-most", EXPORT.replace("max_bytes = 100000", "max_bytes = 100000001"), EXPORT_BODY, "E090", &["from 1 to 100000000"]);
    says(
        "e090-key",
        EXPORT.replace(file_line, "file = { types = [\"text/csv\"], max_bytes = 100000, inline = true }"),
        EXPORT_BODY,
        "E090",
        &["has the key `inline`"],
    );
    says("e090-more", EXPORT.replace(file_line, &format!("{file_line}\nrows = \"int\"")), EXPORT_BODY, "E090", &["has no other output", "rows"]);
    // E091: a type that is never answered.
    for ty in ["text/html", "image/svg+xml", "application/xhtml+xml", "text/javascript", "text/css"] {
        says(
            "e091-runs",
            EXPORT.replace("\"text/csv\"]", &format!("\"text/csv\", \"{ty}\"]")),
            EXPORT_BODY,
            "E091",
            &[&format!("no script answers a file as `{ty}`"), "{{ id | file_url }}"],
        );
    }
    for ty in ["csv", "Text/CSV", "text/csv; charset=utf-8", "text/", ""] {
        says("e091-form", EXPORT.replace("\"text/csv\"]", &format!("\"text/csv\", \"{ty}\"]")), EXPORT_BODY, "E091", &["is not a content type", "lower case"]);
    }
    // E092: where a file answer cannot be, and example keys on the wrong kind of script.
    says(
        "e092-job",
        EXPORT.replace("kind = \"page\"\nroute = \"GET /notes.csv\"\nactor = \"user\"", "kind = \"job\""),
        EXPORT_BODY,
        "E092",
        &["a job answers nobody", "FileAnswer::kept(id)"],
    );
    says("e092-layout", EXPORT.replace("actor = \"user\"", "actor = \"user\"\ntitle = \"Notes\""), EXPORT_BODY, "E092", &["no layout or title"]);
    says("e092-live", EXPORT.replace("actor = \"user\"", "actor = \"user\"\nwatch = [\"notes\"]"), EXPORT_BODY, "E092", &["no live updates"]);
    says("e092-ok", EXPORT.replace("ok = {}", "ok = { rows = 3 }"), EXPORT_BODY, "E092", &["`ok` names output fields", "ok = {}"]);
    says(
        "e092-html",
        EXPORT.replace("file_bytes = 40", "html_contains = [\"plain\"]"),
        EXPORT_BODY,
        "E092",
        &["`html_contains` is about a page", "file_text_contains"],
    );
    says(
        "e092-type",
        EXPORT.replace("file_type = \"text/csv\"", "file_type = \"text/plain\""),
        EXPORT_BODY,
        "E092",
        &["file_type is `text/plain`", "text/csv"],
    );
    says("e092-kept", EXPORT.replace("file_bytes = 40", "file_kept = 3"), EXPORT_BODY, "E092", &["`file_kept` stands alone"]);
    let plain = EXPORT.replace(file_line, "rows = \"int\"").replace("ok = {}", "ok = { rows = 3 }");
    says(
        "e092-not-a-file",
        plain,
        "pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> {\n    Ok(Output { rows: cx.db.mine(cx.actor.id)?.len() as i64 })\n}\n",
        "E092",
        &["`file_name` is for a script that answers a file"],
    );
    // E093: a type the body writes down that the spec does not list.
    let tsv = EXPORT_BODY.replace(
        "FileAnswer::csv(\"notes.csv\", csv)",
        "FileAnswer::text(&format!(\"{}, {}.tsv\", 1, 2), \"text/tab-separated-values\", csv.text().to_string())",
    );
    says("e093-text", EXPORT.to_string(), &tsv, "E093", &["line 7", "`text/tab-separated-values`", "text/csv", "add \"text/tab-separated-values\" to `types`"]);
    says(
        "e093-csv",
        EXPORT.replace("\"text/csv\"]", "\"text/plain\"]").replace("file_type = \"text/csv\"\n", ""),
        EXPORT_BODY,
        "E093",
        &["FileAnswer::csv answers `text/csv`"],
    );
}

#[test]
fn a_built_app_answers_files_over_http() {
    let dir = app(
        "http",
        &[
            ("notes/export", EXPORT, EXPORT_BODY),
            ("notes/attach", ATTACH, ATTACH_BODY),
            ("notes/attachment", ATTACHMENT, ATTACHMENT_BODY),
            ("notes/card", CARD, CARD_BODY),
            ("notes/report", REPORT, REPORT_BODY),
        ],
    );
    let store = tmpkit::own(std::env::temp_dir().join(format!("kumi-file-answers-{}-store", std::process::id())));
    let s = serve(&dir, "file-answers", &[("KUMI_FILES", store.to_str().unwrap())]);
    let get = |path: &str| s.request("GET", path, &[ADA], "");
    let header = |a: &capkit::Answer, name: &str| a.header(name).unwrap_or("").to_string();

    // A page that answers a file: the file is the whole answer, as a download.
    let a = s.request("POST", "/notes", &[JSON, ADA], r#"{"body":"=SUM(A1), \"x\"","doc":{"name":"a.txt","type":"text/plain","base64":"aGVsbG8="}}"#);
    assert_eq!(a.status, 200, "{}", a.body);
    let a = get("/notes.csv");
    assert_eq!((a.status, header(&a, "content-type").as_str()), (200, "text/csv; charset=utf-8"), "{}", a.head);
    assert_eq!(header(&a, "content-disposition"), "attachment; filename=\"notes.csv\"; filename*=UTF-8''notes.csv");
    assert!(a.head.contains("x-content-type-options: nosniff") && a.head.contains("content-security-policy: default-src 'none'; sandbox"), "{}", a.head);
    assert_eq!(header(&a, "cache-control"), "private, no-cache");
    assert_eq!(a.body, "\u{feff}id,body\r\n1,\"'=SUM(A1), \"\"x\"\"\"\r\n");
    // The caller rules of any script: nobody signed in is 401 as JSON, and a browser is told in a page.
    let anonymous = s.request("GET", "/notes.csv", &[("accept", "application/json")], "");
    assert!(anonymous.status == 401 && anonymous.body.contains("\"error\":\"unauthorized\""), "{} {}", anonymous.status, anonymous.body);
    // Another caller's file has other rows.
    assert_eq!(s.request("GET", "/notes.csv", &[("x-kumi-actor", "2:user")], "").body, "\u{feff}id,body\r\n");
    // HEAD: the head and no bytes.
    let head = s.request("HEAD", "/notes.csv", &[ADA], "");
    assert!(head.status == 200 && head.bytes.is_empty() && header(&head, "content-length") == a.bytes.len().to_string(), "{}", head.head);

    // A kept file, answered by a script that checks who asks: sent from the store.
    let a = get("/notes/1/file");
    assert_eq!((a.status, header(&a, "content-type").as_str(), a.body.as_str()), (200, "text/plain; charset=utf-8", "hello"), "{}", a.head);
    assert_eq!(header(&a, "content-disposition"), "attachment; filename=\"a.txt\"; filename*=UTF-8''a.txt");
    assert!(a.head.contains("x-content-type-options: nosniff") && a.head.contains("content-security-policy: default-src 'none'; sandbox"), "{}", a.head);
    assert_eq!(s.request("GET", "/notes/1/file", &[("x-kumi-actor", "2:user"), ("accept", "application/json")], "").status, 404);
    // A large one arrives whole, and is never the script's to hold (max_bytes is 1000 here).
    let large = "line of a large text file\n".repeat(16_000);
    let doc = format!(r#"{{"body":"large","doc":{{"name":"large.txt","type":"text/plain","base64":"{}"}}}}"#, kumi_rt::files::base64_encode(large.as_bytes()));
    let a = s.request("POST", "/notes", &[JSON, ADA], &doc);
    assert_eq!(a.status, 200, "{}", a.body);
    let a = get("/notes/2/file");
    assert!(a.status == 200 && a.bytes == large.as_bytes(), "{} bytes of {}", a.bytes.len(), large.len());
    // A kept file of a type the script does not list is not handed out: the script's fault.
    let a = s.request("POST", "/notes", &[JSON, ADA], r#"{"body":"zip","doc":{"name":"a.zip","type":"application/zip","base64":"UEsDBAAAAAA="}}"#);
    assert_eq!(a.status, 200, "{}", a.body);
    let refused = get("/notes/3/file");
    assert!(refused.status == 500 && !refused.body.contains("PK"), "{} {}", refused.status, refused.body);
    // A picture is shown in place, under its own type.
    let a = s.request("POST", "/notes", &[JSON, ADA], r#"{"body":"png","doc":{"name":"dot.png","base64":"iVBORw0KGgoAAAANSUhEUg=="}}"#);
    assert_eq!(a.status, 200, "{}", a.body);
    let a = get("/notes/4/file");
    assert_eq!((a.status, header(&a, "content-type").as_str()), (200, "image/png"));
    assert!(header(&a, "content-disposition").starts_with("inline; filename=\"dot.png\""), "{}", a.head);

    // A file a script made and kept (what a job does for a large export) is answered the same way.
    let made = s.request("POST", "/report", &[JSON, ADA], "{}");
    assert_eq!(made.status, 200, "{}", made.body);
    let id = made.body.trim_start_matches("{\"id\":").trim_end_matches('}').to_string();
    let a = get(&format!("/notes/{id}/file"));
    assert_eq!((a.status, header(&a, "content-type").as_str()), (200, "text/plain; charset=utf-8"), "{}", a.head);
    assert!(a.body.starts_with("1 =SUM(A1)") && header(&a, "content-disposition").starts_with("attachment; filename=\"report.txt\""), "{} {}", a.head, a.body);

    // An action that builds files: each under its declared type, as a download unless it is a picture.
    let card = |kind: &str| s.request("POST", "/card", &[JSON, ADA], &format!("{{\"kind\":\"{kind}\"}}"));
    let a = card("calendar");
    assert_eq!((a.status, header(&a, "content-type").as_str()), (200, "text/calendar; charset=utf-8"), "{}", a.head);
    assert!(header(&a, "content-disposition").starts_with("attachment; filename=\"meeting.ics\"") && a.body.starts_with("BEGIN:VCALENDAR"), "{}", a.head);
    let a = card("png");
    assert_eq!((a.status, header(&a, "content-type").as_str()), (200, "image/png"));
    assert!(header(&a, "content-disposition").starts_with("inline; filename=\"dot.png\""), "{}", a.head);
    // A name is a label: no path, no line break, no quote in the plain form, the rest encoded.
    let a = card("named");
    assert_eq!(a.status, 200, "{}", a.head);
    assert_eq!(header(&a, "content-disposition"), "attachment; filename=\"_bersicht _Q4_.txt\"; filename*=UTF-8''%C3%9Cbersicht%20%22Q4%22.txt", "{}", a.head);
    // What the spec does not allow is the script's fault and is not sent: bytes that are
    // not what the type says, a type that is not in the list, more bytes than max_bytes.
    for kind in ["lie", "other", "large"] {
        let a = card(kind);
        assert!(
            a.status == 500 && a.body.contains("\"error\":\"internal\"") && !a.body.contains("alert") && !a.body.contains("xxx"),
            "{kind}: {} {}",
            a.status,
            a.body
        );
        assert!(header(&a, "content-disposition").is_empty(), "{kind}: {}", a.head);
    }
    drop(s);
    // With KUMI_ETAG=1 a file the body built on a GET is tagged like any script's answer.
    let s = serve(&dir, "file-answers-etag", &[("KUMI_ETAG", "1")]);
    let first = s.request("GET", "/notes.csv", &[ADA], "");
    let tag = first.header("etag").unwrap_or("").to_string();
    assert!(first.status == 200 && !tag.is_empty() && first.header("cache-control") == Some("private, no-cache"), "{}", first.head);
    let again = s.request("GET", "/notes.csv", &[ADA, ("if-none-match", &tag)], "");
    assert!(again.status == 304 && again.bytes.is_empty(), "{}", again.head);
    drop(s);
}
