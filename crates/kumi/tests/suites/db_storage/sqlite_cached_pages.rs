//! Pages kept with `cache = true` over a SQLite database that other programs open too: what
//! the server looks at to notice their writes costs none of its own.
//!
//!   cargo test -p kumi --test sqlite_cached_pages
use crate::pgkit;
use pgkit::{JSON, Server, build_plain, request, tmp, tmpkit, write};
use std::path::{Path, PathBuf};
use std::time::Duration;

fn app(name: &str) -> PathBuf {
    let dir = tmpkit::own(tmp(name));
    let _ = std::fs::remove_dir_all(&dir);
    write(&dir, "kumi.toml", "name = \"kept\"\n");
    write(
        &dir,
        "schema.sql",
        "CREATE TABLE notes (id INTEGER PRIMARY KEY, body TEXT NOT NULL);\nCREATE TABLE visits (id INTEGER PRIMARY KEY, body TEXT NOT NULL);\n",
    );
    write(
        &dir,
        "scripts/notes/count/spec.toml",
        "kind = \"page\"\nroute = \"GET /notes\"\nactor = \"public\"\ncache = true\n[output]\nn = \"int\"\n[effects]\nread = [\"notes\"]\n[query.n]\nsql = \"SELECT COUNT(*) FROM notes\"\nreturns = \"scalar:int\"\nallow_scan = true\n[[example]]\nname = \"none\"\nanonymous = true\nok = { n = 0 }\n",
    );
    write(&dir, "scripts/notes/count/body.rs", "pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> {\n    Ok(Output { n: cx.db.n()? })\n}\n");
    write(&dir, "scripts/notes/count/view.html", "<p>{{ n }}</p>\n");
    for (shard, table) in [("notes", "notes"), ("visits", "visits")] {
        write(
            &dir,
            &format!("scripts/{shard}/add/spec.toml"),
            &format!(
                "kind = \"action\"\nroute = \"POST /{table}\"\nactor = \"public\"\n[input]\nbody = {{ type = \"text\", min = 1, max = 100 }}\n[output]\nid = \"int\"\n[effects]\nwrite = [\"{table}\"]\n[query.add]\nsql = \"INSERT INTO {table} (body) VALUES (:body)\"\nargs = {{ body = \"text\" }}\nreturns = \"id\"\n[[example]]\nname = \"adds\"\nanonymous = true\ninput = {{ body = \"x\" }}\nok = {{ id = 1 }}\n"
            ),
        );
        write(
            &dir,
            &format!("scripts/{shard}/add/body.rs"),
            "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    Ok(Output { id: cx.db.add(&input.body)? })\n}\n",
        );
    }
    dir
}

fn add(s: &Server, table: &str) {
    let (status, _, body) = request(&s.addr, "POST", &format!("/{table}"), &[JSON, ("accept", "application/json")], "{\"body\":\"a\"}");
    assert_eq!(status, 200, "{body}");
}

fn shown(s: &Server) -> String {
    let (status, _, body) = request(&s.addr, "GET", "/notes", &[("accept", "application/json")], "");
    assert_eq!(status, 200, "{body}");
    body
}

/// Another program, as the server sees it: this test's own process.
fn elsewhere(db: &Path) -> rusqlite::Connection {
    let c = rusqlite::Connection::open(db).unwrap();
    c.busy_timeout(Duration::from_secs(5)).unwrap();
    c
}

fn count(c: &rusqlite::Connection) -> i64 {
    c.query_row("SELECT COUNT(*) FROM notes", [], |r| r.get(0)).unwrap()
}

/// Whether the process `pid` holds a lock on `file`, as Linux lists them; `None` elsewhere.
fn has_a_lock_on(pid: u32, file: &Path) -> Option<bool> {
    use std::os::unix::fs::MetadataExt;
    let locks = std::fs::read_to_string("/proc/locks").ok()?;
    let inode = format!(":{}", std::fs::metadata(file).unwrap().ino());
    Some(locks.lines().any(|l| {
        let words: Vec<&str> = l.split_whitespace().collect();
        words.contains(&pid.to_string().as_str()) && words.iter().any(|w| w.ends_with(&inode))
    }))
}

/// SQLite's locks belong to the process, not to a descriptor: a server that opened and closed
/// its database file to look at it lost them. The next program that closed the database (one
/// with an SQLite before 3.51, which does not look for lost locks) then removed the log the
/// server was writing to, and a crash took every write since.
#[test]
fn a_program_that_opens_and_closes_the_database_costs_no_later_write() {
    let dir = app("kept-locks");
    let binary = build_plain(&dir);
    let db = dir.join("app.db");
    let mut s = Server::start(&binary, db.to_str().unwrap(), "kept-locks", &[]).unwrap();
    add(&s, "notes");
    assert_eq!(shown(&s), "{\"n\":1}");
    // Past the time between two looks at the files, so that the page's next caller looks.
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(shown(&s), "{\"n\":1}");
    assert_ne!(has_a_lock_on(s.child.id(), &db), Some(false), "the server no longer holds SQLite's lock on its database");
    let other = elsewhere(&db);
    assert_eq!(count(&other), 1);
    other.close().unwrap();
    assert!(dir.join("app.db-wal").exists(), "the log was removed while the server has the database open");
    for _ in 0..5 {
        add(&s, "notes");
    }
    assert_eq!(shown(&s), "{\"n\":6}");
    s.kill();
    assert_eq!(count(&elsewhere(&db)), 6, "writes the server had answered are not in the database after a crash");
}

/// The files change with the server's own commits too. One of those right after another
/// program's write used to pass both off as its own, and the page stayed as it was.
#[test]
fn another_programs_write_is_noticed_between_two_of_the_servers_own() {
    let dir = app("kept-between");
    let binary = build_plain(&dir);
    let db = dir.join("app.db");
    let s = Server::start(&binary, db.to_str().unwrap(), "kept-between", &[]).unwrap();
    let other = elsewhere(&db);
    add(&s, "notes");
    add(&s, "visits");
    for n in 1..4 {
        assert_eq!(shown(&s), format!("{{\"n\":{n}}}"));
        assert_eq!(shown(&s), format!("{{\"n\":{n}}}"));
        other.execute("INSERT INTO notes (body) VALUES ('from elsewhere')", []).unwrap();
        // To a table the page does not read: this alone changes nothing about it, and must not
        // hide the external commit once the 250 ms external-write check interval elapses.
        add(&s, "visits");
        std::thread::sleep(Duration::from_millis(300));
    }
    assert_eq!(shown(&s), "{\"n\":4}");
}
