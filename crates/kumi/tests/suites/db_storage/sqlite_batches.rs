//! On SQLite a server puts waiting writes, and waiting jobs, into one transaction. One of
//! them that this transaction cannot be kept with takes none of the others down, and none of
//! them waits for another server while it is open.
//!
//!   cargo test -p kumi --test sqlite_batches
use crate::pgkit;
use pgkit::{JSON, Server, build_plain, eventually, request, tmp, tmpkit, write};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// Two tables that refuse a row in a way that only shows at the commit (`links`) or that
/// ends the whole transaction (`notes`, for one text), an action and a job for each, and a
/// job that asks another server first.
fn app(name: &str) -> (PathBuf, PathBuf) {
    let dir = tmpkit::own(tmp(name));
    let _ = std::fs::remove_dir_all(&dir);
    write(&dir, "kumi.toml", "name = \"batch\"\n");
    write(
        &dir,
        "schema.sql",
        "CREATE TABLE parents (id INTEGER PRIMARY KEY, name TEXT NOT NULL);
CREATE TABLE links (id INTEGER PRIMARY KEY, parent_id INTEGER NOT NULL REFERENCES parents(id) DEFERRABLE INITIALLY DEFERRED);
CREATE INDEX links_parent ON links (parent_id);
CREATE TABLE notes (id INTEGER PRIMARY KEY, body TEXT NOT NULL);
CREATE TRIGGER no_shouting BEFORE INSERT ON notes WHEN NEW.body = 'SHOUT' BEGIN SELECT RAISE(ROLLBACK, 'no shouting'); END;
",
    );
    let link = "[query.add]\nsql = \"INSERT INTO links (parent_id) VALUES (:parent_id)\"\nargs = { parent_id = \"int\" }\nreturns = \"id\"\n";
    let note = "[query.add]\nsql = \"INSERT INTO notes (body) VALUES (:body)\"\nargs = { body = \"text\" }\nreturns = \"id\"\n";
    for (table, input, query, given) in [
        ("links", "parent_id = { type = \"int\", min = 1 }", link, "seed = \"INSERT INTO parents (id, name) VALUES (1, 'a')\"\ninput = { parent_id = 1 }"),
        ("notes", "body = { type = \"text\", min = 1, max = 100 }", note, "input = { body = \"a\" }"),
    ] {
        let arg = if table == "links" { "input.parent_id" } else { "&input.body" };
        write(
            &dir,
            &format!("scripts/web/{table}/spec.toml"),
            &format!(
                "kind = \"action\"\nroute = \"POST /{table}\"\nactor = \"public\"\n[input]\n{input}\n[output]\nid = \"int\"\n[effects]\nwrite = [\"{table}\"]\n{query}[[example]]\nname = \"adds\"\nanonymous = true\n{given}\nok = {{ id = 1 }}\n"
            ),
        );
        write(
            &dir,
            &format!("scripts/web/{table}/body.rs"),
            &format!("pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {{\n    Ok(Output {{ id: cx.db.add({arg})? }})\n}}\n"),
        );
        write(
            &dir,
            &format!("scripts/work/{table}/spec.toml"),
            &format!("kind = \"job\"\n[input]\n{input}\n[effects]\nwrite = [\"{table}\"]\n{query}[[example]]\nname = \"adds\"\n{given}\nok = {{}}\n"),
        );
        write(
            &dir,
            &format!("scripts/work/{table}/body.rs"),
            &format!("pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {{\n    cx.db.add({arg})?;\n    Ok(Output {{}})\n}}\n"),
        );
    }
    write(
        &dir,
        "scripts/work/ask/spec.toml",
        &format!(
            "kind = \"job\"\n[effects]\nwrite = [\"notes\"]\nhttp = [\"slow.example.com\"]\n{note}[[example]]\nname = \"asks\"\nok = {{}}\nhttp = [{{ status = 200, body = \"ok\" }}]\n"
        ),
    );
    write(
        &dir,
        "scripts/work/ask/body.rs",
        "pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> {\n    let answer = cx.http.get(\"https://slow.example.com/\");\n    cx.db.add(&answer.body)?;\n    Ok(Output {})\n}\n",
    );
    write(
        &dir,
        "scripts/web/go/spec.toml",
        "kind = \"action\"\nroute = \"POST /go\"\nactor = \"public\"\n[input]\nwhat = { type = \"text\", one_of = [\"links\", \"notes\", \"ask\"] }\n[effects]\njobs = [\"work/links\", \"work/notes\", \"work/ask\"]\n[[example]]\nname = \"queues\"\nanonymous = true\ninput = { what = \"ask\" }\nok = {}\njobs = 3\n",
    );
    write(
        &dir,
        "scripts/web/go/body.rs",
        "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    if input.what == \"ask\" {
        for _ in 0..3 {
            cx.jobs.work_ask(0);
        }
        return Ok(Output {});
    }
    cx.jobs.work_notes(0, \"one\");
    if input.what == \"links\" {
        cx.jobs.work_links(0, 99);
    } else {
        cx.jobs.work_notes(0, \"SHOUT\");
    }
    cx.jobs.work_notes(0, \"two\");
    cx.jobs.work_notes(0, \"three\");
    Ok(Output {})
}
",
    );
    write(
        &dir,
        "scripts/web/spin/spec.toml",
        "kind = \"action\"\nroute = \"POST /spin\"\nactor = \"public\"\n[input]\nturns = { type = \"int\", min = 0, max = 1000000000000 }\n[output]\nx = \"int\"\n[effects]\nwrite = [\"parents\"]\n[query.add]\nsql = \"INSERT INTO parents (name) VALUES ('spun')\"\nreturns = \"id\"\n[[example]]\nname = \"spins\"\nanonymous = true\ninput = { turns = 0 }\nok = { x = 1 }\n",
    );
    write(
        &dir,
        "scripts/web/spin/body.rs",
        "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    let mut x: i64 = 1;\n    for i in 0..input.turns {\n        x = (x ^ (x << 13)).wrapping_add(i);\n        x ^= x >> 7;\n    }\n    cx.db.add()?;\n    Ok(Output { x })\n}\n",
    );
    let binary = build_plain(&dir);
    (dir, binary)
}

fn post(addr: &str, path: &str, body: &str) -> u16 {
    request(addr, "POST", path, &[JSON, ("accept", "application/json")], body).0
}

fn int(db: &str, sql: &str) -> i64 {
    let c = rusqlite::Connection::open(db).unwrap();
    c.busy_timeout(Duration::from_secs(5)).unwrap();
    c.query_row(sql, [], |r| r.get(0)).unwrap()
}

/// It used to be put back with the rest of its batch, uncounted, and the same batch was run
/// again at once: no job of the server ever ran again, one core was busy, nothing was said.
#[test]
fn a_job_that_fails_at_the_commit_or_ends_the_transaction_fails_alone() {
    let (dir, binary) = app("batch-jobs");
    for what in ["links", "notes"] {
        let db = dir.join(format!("{what}.db")).to_str().unwrap().to_string();
        let s = Server::start(&binary, &db, "batch-jobs", &[]).unwrap();
        assert_eq!(post(&s.addr, "/go", &format!("{{\"what\":\"{what}\"}}")), 200);
        eventually("the three good jobs are done", 20, || int(&db, "SELECT COUNT(*) FROM kumi_jobs WHERE done_ms IS NOT NULL") == 3, || s.log());
        eventually("the bad one's attempt is counted", 20, || int(&db, "SELECT attempts FROM kumi_jobs WHERE done_ms IS NULL") >= 1, || s.log());
        assert_eq!(int(&db, "SELECT COUNT(*) FROM notes"), 3, "{what}: each good job ran once\n{}", s.log());
        assert_eq!(int(&db, "SELECT COUNT(*) FROM links"), 0);
    }
}

/// The others in its batch were answered 500, and after `RAISE(ROLLBACK)` some of those were
/// in the database all the same.
#[test]
fn a_request_that_fails_at_the_commit_or_ends_the_transaction_fails_alone() {
    let (dir, binary) = app("batch-writes");
    for (what, bad) in [("links", "{\"parent_id\":99}"), ("notes", "{\"body\":\"SHOUT\"}")] {
        let db = dir.join(format!("{what}.db")).to_str().unwrap().to_string();
        let s = Server::start(&binary, &db, "batch-writes", &[]).unwrap();
        let (refused, good): (Vec<u16>, Vec<u16>) = std::thread::scope(|on| {
            let addr = &s.addr;
            let refused = on.spawn(move || (0..150).map(|_| post(addr, &format!("/{what}"), bad)).collect());
            let good: Vec<_> = (0..15).map(|_| on.spawn(move || (0..100).map(|_| post(addr, "/notes", "{\"body\":\"fine\"}")).collect::<Vec<_>>())).collect();
            (refused.join().unwrap(), good.into_iter().flat_map(|t| t.join().unwrap()).collect())
        });
        assert!(refused.iter().all(|status| *status == 500), "{what}: {refused:?}");
        let failed = good.iter().filter(|status| **status != 200).count();
        assert_eq!((failed, int(&db, "SELECT COUNT(*) FROM notes")), (0, 1500), "{what}: (good requests refused, good rows)\n{}", s.log());
    }
}

/// SQLite has one writer. A job that asks another server opens its transaction after the
/// answer, but one it shared with other jobs was open before it began.
#[test]
fn jobs_that_ask_another_server_keep_nobody_from_writing() {
    let (dir, binary) = app("batch-asks");
    let slow = TcpListener::bind("127.0.0.1:0").unwrap();
    let route = format!("slow.example.com=http://{}", slow.local_addr().unwrap());
    std::thread::spawn(move || {
        for c in slow.incoming() {
            let mut c = c.unwrap();
            let _ = c.read(&mut [0; 4096]);
            std::thread::sleep(Duration::from_millis(1500));
            let _ = c.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\nok");
        }
    });
    let db = dir.join("asks.db").to_str().unwrap().to_string();
    let s = Server::start(&binary, &db, "batch-asks", &[("KUMI_HTTP_ROUTE", &route)]).unwrap();
    assert_eq!(post(&s.addr, "/go", "{\"what\":\"ask\"}"), 200);
    let mut slowest = Duration::ZERO;
    let until = Instant::now() + Duration::from_millis(1200);
    while Instant::now() < until {
        let at = Instant::now();
        assert_eq!(post(&s.addr, "/notes", "{\"body\":\"fine\"}"), 200);
        slowest = slowest.max(at.elapsed());
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(slowest < Duration::from_millis(700), "a write waited {slowest:?}, for a server that a job was asking\n{}", s.log());
    eventually("every job got its answer", 20, || int(&db, "SELECT COUNT(*) FROM notes WHERE body = 'ok'") == 3, || s.log());
}

/// A build whose scripts send no mail is made without the part that sends it. What an earlier
/// build queued was then left where it is without a word.
#[test]
fn mail_that_an_earlier_build_queued_and_this_one_cannot_send_is_named_at_the_start() {
    let (dir, binary) = app("batch-left");
    let db = dir.join("left.db").to_str().unwrap().to_string();
    let first = Server::start(&binary, &db, "batch-left", &[]).unwrap();
    assert!(!first.log().contains("will not be sent"), "{}", first.log());
    drop(first);
    let c = rusqlite::Connection::open(&db).unwrap();
    c.execute("INSERT INTO kumi_outbox (to_addr, subject, body, created_ms) VALUES ('ada@example.com', 'Hello', 'Hi', 1)", []).unwrap();
    drop(c);
    let s = Server::start(&binary, &db, "batch-left", &[]).unwrap();
    let said = "1 message(s) of an earlier build are still queued in kumi_outbox and will not be sent: no script of this build sends mail";
    eventually("the start names the message", 10, || s.log().contains(said), || s.log());
}

/// Behind a script that does not return, the client of a waiting write was told that nothing
/// was saved. The write was still in line, and ran when the script came back.
#[test]
fn a_write_whose_client_was_told_that_nothing_was_saved_never_runs() {
    let (dir, binary) = app("batch-late");
    let db = dir.join("late.db").to_str().unwrap().to_string();
    let s = Server::start(&binary, &db, "batch-late", &[("KUMI_RUN_TIMEOUT", "1")]).unwrap();
    // How fast this machine turns, then a script that is at it for about 15 seconds: past its
    // own second, the ten a write waits and the one until its client is answered. A script
    // that came back sooner after all (the machine is faster now) is given twice as many.
    let (mut first, mut in_time) = (1_000_000u64, 0);
    let mut turns = loop {
        let at = Instant::now();
        in_time += i64::from(post(&s.addr, "/spin", &format!("{{\"turns\":{first}}}")) == 200);
        if at.elapsed() >= Duration::from_millis(50) {
            break (first as f64 * 15.0 / at.elapsed().as_secs_f64()) as u64;
        }
        first *= 2;
    };
    for round in 0.. {
        let told: Vec<u16> = std::thread::scope(|on| {
            let addr = &s.addr;
            let spin = on.spawn(move || post(addr, "/spin", &format!("{{\"turns\":{turns}}}")));
            std::thread::sleep(Duration::from_millis(300));
            let waits: Vec<_> = (0..3).map(|_| on.spawn(move || post(addr, "/notes", &format!("{{\"body\":\"waited {round}\"}}")))).collect();
            assert_eq!(spin.join().unwrap(), 504, "a script that ran past its time was not answered so");
            waits.into_iter().map(|wait| wait.join().unwrap()).collect()
        });
        // The first write to get through says that the script has returned and the line is empty.
        eventually("writes run again", 90, || post(&s.addr, "/notes", "{\"body\":\"after\"}") == 200, || s.log());
        let saved = int(&db, &format!("SELECT COUNT(*) FROM notes WHERE body = 'waited {round}'"));
        let said = told.iter().filter(|status| **status == 200).count() as i64;
        assert_eq!(saved, said, "saved, and said to be: {told:?}\n{}", s.log());
        if told.contains(&504) {
            break;
        }
        assert!(round < 4, "no write ever waited longer than its client did: {told:?}");
        turns *= 2;
    }
    assert_eq!(int(&db, "SELECT COUNT(*) FROM parents"), in_time, "a script that ran past its time saved something\n{}", s.log());
}
