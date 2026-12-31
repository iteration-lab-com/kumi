//! What a release carries is what its app asks for. A small app that asks for none of the
//! runtime's optional parts links none of them, and stays under the size the gate holds it
//! to (`[minimal-binary]` in `tools/gate-budget.toml`).
//!
//! It is checked on the binary itself, stripped as it is shipped: every place in the
//! runtime and in its dependencies that can panic leaves the name of its source file behind,
//! so a part that is linked can be seen, and one that is not leaves nothing. The same app
//! with every part switched on (`[ops]`) is the proof that the names looked for are still
//! the ones to look for.
//!
//! This fails when a feature is wired into the server so that every app pays for it: a
//! setting in the environment that is looked at while the server runs decides nothing about
//! what is linked. Give the feature a line in `server::Cold`, or let its `declare` function
//! hand over the code, and have `codegen::main_rs` name it for the apps that use it.
mod pgkit;
mod tmpkit;
use pgkit::*;
use std::path::{Path, PathBuf};

/// A name that only a binary with the part in it holds, and the part.
const PARTS: &[(&str, &str)] = &[
    ("/rustls-", "the TLS client"),
    ("webpki", "the TLS client's certificate check"),
    ("/ring-", "the TLS client's cryptography"),
    ("kumi-rt/src/tls.rs", "the TLS client"),
    ("kumi-rt/src/errors.rs", "error reporting"),
    ("kumi-rt-cold/dash.rs", "the dashboard"),
    ("kumi-rt-cold/dash/", "the dashboard"),
    ("kumi-rt-cold/replay_run.rs", "replay"),
    ("INSERT INTO kumi_calls", "the call log"),
];

/// Parts that come with what a script does, and none of the scripts here does any of it.
const NEVER: &[(&str, &str)] = &[
    ("INSERT INTO kumi_outbox", "stored mail"),
    ("INSERT INTO kumi_http", "stored requests"),
    ("INSERT INTO kumi_files", "kept files"),
    ("kumi-rt/src/postgres", "the PostgreSQL client"),
    ("kumi-rt/src/jwt.rs", "JSON Web Tokens"),
    ("KUMI_UPLOAD_SPACE", "uploads"),
    ("EHLO", "SMTP"),
];

fn app(name: &str, ops: &str) -> PathBuf {
    let dir = tmp(name);
    write(&dir, "kumi.toml", &format!("name = \"small\"\n{ops}"));
    write(&dir, "schema.sql", "CREATE TABLE notes (id INTEGER PRIMARY KEY, body TEXT NOT NULL);\n");
    script(
        &dir,
        "notes/count",
        "kind = \"page\"\nroute = \"GET /notes\"\nactor = \"public\"\n\n[input]\n\n[output]\nn = \"int\"\n\n[effects]\nread = [\"notes\"]\n\n[query.n]\nsql = \"SELECT COUNT(*) FROM notes\"\nreturns = \"scalar:int\"\nallow_scan = true\n\n[[example]]\nname = \"counts\"\ninput = {}\nok = { n = 0 }\n",
        "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    let _ = input;\n    Ok(Output { n: cx.db.n()? })\n}\n",
    );
    write(&dir, "scripts/notes/count/view.html", "<p>{{ n }}</p>\n");
    script(
        &dir,
        "notes/add",
        "kind = \"action\"\nroute = \"POST /notes\"\nactor = \"public\"\n\n[input]\nbody = { type = \"text\", max = 200 }\n\n[output]\nid = \"int\"\n\n[effects]\nread = []\nwrite = [\"notes\"]\n\n[query.add]\nsql = \"INSERT INTO notes (body) VALUES (:body)\"\nargs = { body = \"text\" }\nreturns = \"id\"\n\n[[example]]\nname = \"adds\"\ninput = { body = \"hello\" }\nok = { id = 1 }\n",
        "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    Ok(Output { id: cx.db.add(&input.body)? })\n}\n",
    );
    dir
}

fn release(dir: &Path) -> PathBuf {
    let (ok, out) = kumi(dir, &["build", "--release"]);
    assert!(ok, "{out}");
    dir.join(".kumi/release/small")
}

fn holds(binary: &[u8], text: &str) -> bool {
    binary.windows(text.len()).any(|w| w == text.as_bytes())
}

/// `name` in the `[minimal-binary]` section of the gate's budgets.
fn budget(name: &str) -> usize {
    let path = repo().join("tools/gate-budget.toml");
    let text = std::fs::read_to_string(&path).unwrap();
    let section = text.split("\n[minimal-binary]\n").nth(1).expect("tools/gate-budget.toml has a [minimal-binary] section");
    let section = section.split("\n[").next().unwrap();
    let line = section.lines().find_map(|l| l.strip_prefix(name)?.trim_start().strip_prefix('=')).unwrap_or_else(|| panic!("no `{name}` in [minimal-binary]"));
    line.split('#').next().unwrap().trim().replace('_', "").parse().unwrap()
}

#[test]
fn a_small_release_links_no_part_it_did_not_ask_for_and_stays_small() {
    let (small, whole) = (app("minimal-small", ""), app("minimal-whole", "\n[ops]\ndashboard = true\nreplay = true\nerrors = true\ncall_log = true\n"));
    let (small_bin, whole_bin) = (release(&small), release(&whole));
    let (bytes, with_all) = (std::fs::read(&small_bin).unwrap(), std::fs::read(&whole_bin).unwrap());
    for (name, part) in PARTS {
        assert!(holds(&with_all, name), "`{name}` is not in a release with {part} in it: this test looks for the wrong name");
        assert!(!holds(&bytes, name), "a release that did not ask for {part} has it linked: `{name}` is in the binary");
    }
    for (name, part) in NEVER {
        assert!(!holds(&bytes, name), "a release none of whose scripts needs {part} has it linked: `{name}` is in the binary");
    }

    // The size, where the budget was measured. The linker writes its name into the binary.
    let linker = if holds(&bytes, "mold ") { "linked_by_mold" } else { "linked_by_lld" };
    if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        let most = budget(linker);
        println!("a small release is {} bytes, of {most} ({linker}); with every part {}", bytes.len(), with_all.len());
        assert!(
            bytes.len() <= most,
            "a small release is {} bytes, and tools/gate-budget.toml allows {most} ({linker}).\n  fix: find what came in (`nm -S --size-sort` on a build without `strip`) and link it only for the apps that use it; raise the budget only together with the change that needs it, and say why in the changelog",
            bytes.len()
        );
        // A budget far above what is there would let the next regression through unseen.
        assert!(
            bytes.len() * 20 >= most * 19,
            "a small release is {} bytes, well under the {most} allowed: tighten `{linker}` in tools/gate-budget.toml",
            bytes.len()
        );
    } else {
        println!("skipped: the size budget is for x86_64 Linux; a small release is {} bytes here", bytes.len());
    }

    what_is_left_out_says_so(&small_bin);
    what_is_asked_for_works(&whole_bin);
    for dir in [small, whole] {
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Whoever switches on a part that is not there is told, and the app serves all the same.
fn what_is_left_out_says_so(binary: &Path) {
    let db = tmp("minimal-small.db");
    let asked = [("KUMI_DASHBOARD", "role:admin"), ("KUMI_ERRORS_DSN", "https://key@errors.example/1"), ("KUMI_CALL_LOG", "1"), ("KUMI_RECORD", "errors")];
    let s = Server::start(binary, db.to_str().unwrap(), "minimal-small", &asked).unwrap();
    assert_eq!(request(&s.addr, "GET", "/_kumi/", &[], "").0, 404);
    assert_eq!(request(&s.addr, "GET", "/notes", &[], "").0, 200);
    let form = [("content-type", "multipart/form-data; boundary=XX"), ("accept", "application/json")];
    let sent = "--XX\r\nContent-Disposition: form-data; name=\"body\"\r\n\r\nfrom a form\r\n--XX--\r\n";
    let (status, _, body) = request(&s.addr, "POST", "/notes", &form, sent);
    assert!(status == 200 && body.contains("\"id\":1"), "a form without files is read as ever: {status} {body}");
    let file = "--XX\r\nContent-Disposition: form-data; name=\"doc\"; filename=\"a.txt\"\r\n\r\nhi\r\n--XX--\r\n";
    assert_eq!(request(&s.addr, "POST", "/notes", &form, file).0, 400, "and one with a file is refused");
    let log = s.log();
    for (setting, _) in asked {
        assert!(log.lines().any(|l| l.contains(setting) && l.contains("[ops]")), "nothing says that {setting} does nothing here:\n{log}");
    }
    drop(s);
    let refused = Server::start(binary, db.to_str().unwrap(), "minimal-replay", &[("KUMI_REPLAY", "1")]).expect_err("there is no replay in it");
    assert!(refused.contains("built without replay") && refused.contains("[ops]"), "{refused}");
}

/// With the parts in, the release does what a development build does.
fn what_is_asked_for_works(binary: &Path) {
    let db = tmp("minimal-whole.db");
    let s = Server::start(binary, db.to_str().unwrap(), "minimal-whole", &[("KUMI_CALL_LOG", "1")]).unwrap();
    let (status, _, page) = request(&s.addr, "GET", "/_kumi/", &[("accept", "text/html")], "");
    assert!(status == 200 && page.contains("small"), "the dashboard of a release in development mode: {status}\n{page}");
    assert_eq!(request(&s.addr, "GET", "/notes", &[], "").0, 200);
    let logged = || {
        kumi_rt::sqlite::Sqlite::open(db.to_str().unwrap())
            .ok()
            .and_then(|mut c| kumi_rt::db::Conn::query(&mut c, "SELECT COUNT(*) FROM kumi_calls WHERE script = 'notes/count'", &[]).ok())
            .is_some_and(|rows| rows[0][0] == kumi_rt::db::Val::Int(1))
    };
    eventually("the call is in the log", 20, logged, || s.log());
    assert!(!s.log().contains("built without"), "{}", s.log());
}
