//! What a first user ran into, kept from coming back: a page from the template that is
//! outside the app's layout, a schema error that printed the rest of the file, a second
//! server that only said the address was in use, a development database that was made again
//! without a word, and a server that does not say it has to be started again after a change.
//!
//!   cargo test -p kumi --test first_user -- --nocapture
use crate::pgkit;
use pgkit::*;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const SCHEMA: &str = "CREATE TABLE notes (\n  id INTEGER PRIMARY KEY,\n  owner_id INTEGER NOT NULL,\n  body TEXT NOT NULL\n);\nCREATE INDEX notes_owner ON notes (owner_id, id);\n\n-- Tags, further down the file.\nCREATE TABLE tags (id INTEGER PRIMARY KEY, name TEXT NOT NULL);\n";

fn app(name: &str) -> PathBuf {
    let dir = tmp(name);
    write(&dir, "kumi.toml", "name = \"first\"\n");
    write(&dir, "schema.sql", SCHEMA);
    script(
        &dir,
        "notes/count",
        "kind = \"action\"\nroute = \"POST /count\"\nactor = \"public\"\n\n[input]\n\n[output]\nn = \"int\"\n\n[effects]\nread = [\"notes\"]\n\n[query.count]\nsql = \"SELECT COUNT(*) FROM notes\"\nreturns = \"scalar:int\"\nallow_scan = true\n\n[[example]]\nname = \"counts\"\ninput = {}\nok = { n = 0 }\n",
        "pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> {\n    Ok(Output { n: cx.db.count()? })\n}\n",
    );
    dir
}

/// `kumi serve` until it listens (or stops), with both streams in one file.
struct Served {
    child: Child,
    out: PathBuf,
    addr: Option<String>,
}

impl Served {
    fn start(dir: &Path, tag: &str, addr: &str) -> Served {
        let out = tmp(&format!("{tag}.out"));
        let file = std::fs::File::create(&out).unwrap();
        let child = Command::new(kumi_bin())
            .args(["serve", "--dir"])
            .arg(dir)
            .env("KUMI_ADDR", addr)
            .stdin(Stdio::null())
            .stdout(file.try_clone().unwrap())
            .stderr(file)
            .spawn()
            .expect("start kumi serve");
        let mut served = Served { child, out, addr: None };
        let until = Instant::now() + Duration::from_secs(180);
        loop {
            let said = served.said();
            if let Some(line) = said.lines().find(|l| l.contains("listening on http://")) {
                served.addr = Some(line.rsplit("http://").next().unwrap().trim().to_string());
                return served;
            }
            if served.child.try_wait().unwrap().is_some() {
                return served;
            }
            assert!(Instant::now() < until, "kumi serve neither listened nor stopped:\n{said}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    fn said(&self) -> String {
        std::fs::read_to_string(&self.out).unwrap_or_default()
    }
}

impl Drop for Served {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn a_page_from_the_template_is_inside_the_apps_layout() {
    let dir = app("first-user-new");
    // No layout: the template names none, and the page passes the check as it is.
    let (ok, out) = kumi(&dir, &["new", "notes/plain", "--kind", "page"]);
    assert!(ok, "{out}");
    assert!(!std::fs::read_to_string(dir.join("scripts/notes/plain/spec.toml")).unwrap().contains("layout"));
    // With `layouts/main.html`, a new page starts inside it, as the app's other pages are.
    write(&dir, "layouts/main.html", "<!doctype html><title>{{ title }}</title><header>first</header><main>{{ content }}</main>\n");
    let (ok, out) = kumi(&dir, &["new", "notes/list", "--kind", "page"]);
    assert!(ok, "{out}");
    let spec = std::fs::read_to_string(dir.join("scripts/notes/list/spec.toml")).unwrap();
    assert!(spec.contains("title = \"list\"\nlayout = \"main\"\ndoc = "), "{spec}");
    // An action and a job have no layout.
    let (ok, out) = kumi(&dir, &["new", "notes/add"]);
    assert!(ok && !std::fs::read_to_string(dir.join("scripts/notes/add/spec.toml")).unwrap().contains("layout"), "{out}");
    let (ok, out) = kumi(&dir, &["check"]);
    assert!(ok, "the templates do not pass the check:\n{out}");
}

#[test]
fn a_schema_that_does_not_load_names_the_one_statement() {
    let dir = app("first-user-schema");
    let (ok, out) = kumi(&dir, &["migrate", "new", "init"]);
    assert!(ok, "{out}");
    // A column goes, and the index on it stays: the classic half-made change.
    write(&dir, "schema.sql", &SCHEMA.replace("  owner_id INTEGER NOT NULL,\n", ""));
    let (ok, out) = kumi(&dir, &["check"]);
    assert!(
        !ok && out
            .contains("error[E108] schema.sql: does not load: no such column: owner_id in the statement `CREATE INDEX notes_owner ON notes (owner_id, id)`"),
        "{out}"
    );
    assert!(!out.contains("CREATE TABLE tags") && !out.contains("further down"), "the rest of the file is printed too:\n{out}");
    // `kumi migrate new` says which statement as well, where it said `at offset 40`.
    let (ok, out) = kumi(&dir, &["migrate", "new", "drop_owner"]);
    assert!(
        !ok && out.contains("schema.sql: does not load: statement 2, `CREATE INDEX notes_owner ON notes (owner_id, id)`: no such column: owner_id"),
        "{out}"
    );
    assert!(out.contains("fix: correct that statement in schema.sql first"), "{out}");
}

#[test]
fn serve_says_what_a_first_user_has_to_know() {
    let dir = app("first-user-serve");
    let first = Served::start(&dir, "first-user-serve-a", "127.0.0.1:0");
    let addr = first.addr.clone().unwrap_or_else(|| panic!("kumi serve stopped:\n{}", first.said()));
    let said = first.said();
    // The server does not watch the scripts, and says so; a first start loses nothing.
    assert!(said.contains("kumi serve: this serves the app as it is now: after a change, stop it (Ctrl-C) and run `kumi serve` again"), "{said}");
    assert!(!said.contains("made again from the seed"), "{said}");
    // A second server on the same address: what is in the way, and what to do.
    let second = Served::start(&dir, "first-user-serve-b", &addr);
    let said = second.said();
    assert!(second.addr.is_none(), "two servers listen on one address:\n{said}");
    assert!(said.contains(&format!("kumi: {addr}: another server already listens on this address")) && said.contains("\n  fix: stop that server"), "{said}");
    assert!(said.contains("or give this one another address: KUMI_ADDR="), "{said}");
    drop(second);
    drop(first);
    // Started again with nothing changed: the database is the one it was, and nothing is said.
    let again = Served::start(&dir, "first-user-serve-c", "127.0.0.1:0");
    assert!(again.addr.is_some() && !again.said().contains("made again from the seed"), "{}", again.said());
    drop(again);
    // An additive schema change (a new table) is applied in place on SQLite, keeping all rows.
    let db = dir.join(".kumi/dev.db");
    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.execute("INSERT INTO notes (owner_id, body) VALUES (1, 'kept across additive change')", []).unwrap();
    drop(conn);
    let with_visits = format!("{SCHEMA}CREATE TABLE visits (id INTEGER PRIMARY KEY);\n");
    write(&dir, "schema.sql", &with_visits);
    let additive = Served::start(&dir, "first-user-serve-d", "127.0.0.1:0");
    let said = additive.said();
    assert!(additive.addr.is_some(), "{said}");
    assert!(said.contains("applied 1 additive change to the development database in place, keeping its rows"), "{said}");
    let (_, _, body) = request(additive.addr.as_deref().unwrap(), "POST", "/count", &[JSON, ("accept", "application/json")], "{}");
    assert!(body.contains(r#""n":1"#), "row was lost on additive schema change: {body}");
    drop(additive);
    // A destructive schema change (dropping a table) falls back to rebuilding from the seed and says so.
    write(&dir, "schema.sql", &with_visits.replace("CREATE TABLE tags (id INTEGER PRIMARY KEY, name TEXT NOT NULL);\n", ""));
    let changed = Served::start(&dir, "first-user-serve-e", "127.0.0.1:0");
    let said = changed.said();
    assert!(changed.addr.is_some(), "{said}");
    assert!(said.contains("kumi serve: schema.sql changed: the development database is made again from the seed, and the rows it held are gone"), "{said}");
    drop(changed);
    let fresh = Served::start(&dir, "first-user-serve-f", "127.0.0.1:0");
    assert!(!fresh.said().contains("made again from the seed"), "{}", fresh.said());
}

#[cfg(unix)]
#[test]
fn serve_watch_rebuilds_and_restarts_on_file_change() {
    let dir = app("first-user-watch");
    let port = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let addr = format!("127.0.0.1:{port}");
    let out = tmp("first-user-watch.out");
    let file = std::fs::File::create(&out).unwrap();
    let mut child = Command::new(kumi_bin())
        .args(["serve", "--watch", "--dir"])
        .arg(&dir)
        .env("KUMI_ADDR", &addr)
        .stdin(Stdio::null())
        .stdout(file.try_clone().unwrap())
        .stderr(file)
        .spawn()
        .expect("start kumi serve --watch");
    let until = Instant::now() + Duration::from_secs(120);
    loop {
        let said = std::fs::read_to_string(&out).unwrap_or_default();
        if said.contains("listening on http://") {
            break;
        }
        assert!(Instant::now() < until, "watch did not start:\n{said}");
        std::thread::sleep(Duration::from_millis(30));
    }
    let (st, _, body) = request(&addr, "POST", "/count", &[JSON, ("accept", "application/json")], "{}");
    assert!(st == 200 && body.contains(r#""n":0"#), "{st} {body}");
    // Edit the script body to return count + 7 and wait for `--watch` to rebuild and restart.
    std::thread::sleep(Duration::from_millis(50));
    write(
        &dir,
        "scripts/notes/count/body.rs",
        "pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> {\n    Ok(Output { n: cx.db.count()? + 7 })\n}\n",
    );
    let until = Instant::now() + Duration::from_secs(60);
    loop {
        if let Ok(mut sock) = std::net::TcpStream::connect(&addr) {
            let _ = sock.set_read_timeout(Some(Duration::from_secs(2)));
            let req = b"POST /count HTTP/1.1\r\nhost: localhost\r\naccept: application/json\r\ncontent-type: application/json\r\ncontent-length: 2\r\nconnection: close\r\n\r\n{}";
            if std::io::Write::write_all(&mut sock, req).is_ok() {
                let mut buf = String::new();
                let _ = std::io::Read::read_to_string(&mut sock, &mut buf);
                if buf.contains(r#""n":7"#) {
                    break;
                }
            }
        }
        assert!(Instant::now() < until, "watch did not reload:\n{}", std::fs::read_to_string(&out).unwrap_or_default());
        std::thread::sleep(Duration::from_millis(100));
    }
    let pid = child.id().to_string();
    let _ = Command::new("kill").args(["-TERM", &pid]).status();
    let _ = child.wait();
}

/// What `kumi init --with` has done itself is not asked of the reader again: the list at
/// the end holds what is left, and the sign-in address and the layout's links are not in it.
#[test]
fn init_with_asks_for_nothing_it_did_itself() {
    let parent = tmp("first-user-init");
    std::fs::create_dir_all(&parent).unwrap();
    let out = std::process::Command::new(kumi_bin()).current_dir(&parent).args(["init", "shop", "--with", "accounts,teams"]).output().unwrap();
    let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(out.status.success(), "{said}");
    let left = said.split_once("kumi init: ok · `shop` starts with accounts, teams\n\nwhat is left to do:\n").unwrap_or_else(|| panic!("{said}")).1;
    let left = left.split_once("\nnext:\n").unwrap_or_else(|| panic!("{said}")).0;
    assert!(left.contains("set SITE (your app's address)"), "{left}");
    for done in ["login = \"/login\"", "Link to /account", "Link to /teams", "sign-out form"] {
        assert!(!left.contains(done), "init did this itself and still asks for it ({done}):\n{left}");
    }
    // And it did them.
    let dir = parent.join("shop");
    let layout = std::fs::read_to_string(dir.join("layouts/main.html")).unwrap();
    assert!(layout.contains("<a href=\"/teams\">") && layout.contains("<a href=\"/account\">") && layout.contains("action=\"/logout\""), "{layout}");
    assert!(std::fs::read_to_string(dir.join("kumi.toml")).unwrap().contains("login = \"/login\"\n"));
    let (ok, out) = kumi(&dir, &["check"]);
    assert!(ok, "{out}");
}

/// Two answers that said what was wrong and not what to do: a command that does not exist
/// (the line was printed above a hundred lines of help), and a command outside an app.
#[test]
fn a_command_that_cannot_run_says_what_to_do() {
    let nowhere = tmp("first-user-nowhere");
    std::fs::create_dir_all(&nowhere).unwrap();
    let run = |args: &[&str]| {
        let out = std::process::Command::new(kumi_bin()).current_dir(&nowhere).args(args).output().unwrap();
        (out.status.code(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
    };
    let (code, said) = run(&["dev"]);
    assert_eq!(code, Some(2), "{said}");
    assert!(
        said.trim_end().ends_with("kumi: unknown command `dev`\n  fix: did you mean `kumi serve`? the commands are listed above (`kumi --help`)"),
        "{said}"
    );
    let (_, said) = run(&["frobnicate"]);
    assert!(said.trim_end().ends_with("kumi: unknown command `frobnicate`\n  fix: the commands are listed above (`kumi --help`)"), "{said}");
    let (code, said) = run(&["test"]);
    assert!(
        code != Some(0)
            && said.contains("no kumi.toml in")
            && said.contains("\n  fix: run this in an app's folder (or name it: --dir <path>); `kumi init <name>` makes a new app"),
        "{said}"
    );
}
