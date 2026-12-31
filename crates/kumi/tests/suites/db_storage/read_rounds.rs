//! A server's thread takes in every request that has arrived before it runs the first of them,
//! and on SQLite the reads among them share one snapshot of the database. Nobody can tell:
//! whatever a caller was told before it sent a request, that request sees.
//!
//!   cargo test -p kumi --test read_rounds
use crate::pgkit;
use pgkit::{Server, build_plain, tmp, tmpkit, write};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering::SeqCst};
use std::time::{Duration, Instant};

/// Counters that are read (as JSON and as a page kept by the response cache) and raised by one.
fn app() -> &'static (PathBuf, PathBuf) {
    static APP: OnceLock<(PathBuf, PathBuf)> = OnceLock::new();
    APP.get_or_init(|| {
        let dir = tmpkit::own(tmp("read-rounds"));
        let _ = std::fs::remove_dir_all(&dir);
        write(&dir, "kumi.toml", "name = \"rounds\"\n");
        write(&dir, "schema.sql", "CREATE TABLE counters (id INTEGER PRIMARY KEY, n INTEGER NOT NULL);\n");
        let read = |script: &str, route: &str, more: &str| {
            write(
                &dir,
                &format!("scripts/web/{script}/spec.toml"),
                &format!(
                    "kind = \"page\"\nroute = \"GET {route}/:id\"\nactor = \"public\"\n{more}[input]\nid = {{ type = \"int\", min = 1, max = 1000 }}\n[output]\nn = \"int\"\n[effects]\nread = [\"counters\"]\n[query.value]\nsql = \"SELECT n FROM counters WHERE id = :id\"\nargs = {{ id = \"int\" }}\nreturns = \"scalar:int\"\n[[example]]\nname = \"reads\"\nanonymous = true\nseed = \"INSERT INTO counters (id, n) VALUES (1, 7)\"\ninput = {{ id = 1 }}\nok = {{ n = 7 }}\n"
                ),
            );
            write(&dir, &format!("scripts/web/{script}/body.rs"), "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    Ok(Output { n: cx.db.value(input.id)? })\n}\n");
            write(&dir, &format!("scripts/web/{script}/view.html"), "<p>{{ n }}</p>\n");
        };
        read("show", "/show", "");
        read("kept", "/kept", "cache = true\n");
        write(
            &dir,
            "scripts/web/raise/spec.toml",
            "kind = \"action\"\nroute = \"POST /raise\"\nactor = \"public\"\n[input]\nid = { type = \"int\", min = 1, max = 1000 }\n[output]\nn = \"int\"\n[effects]\nwrite = [\"counters\"]\n[query.up]\nsql = \"UPDATE counters SET n = n + 1 WHERE id = :id RETURNING n\"\nargs = { id = \"int\" }\nreturns = \"scalar:int\"\n[[example]]\nname = \"raises\"\nanonymous = true\nseed = \"INSERT INTO counters (id, n) VALUES (1, 7)\"\ninput = { id = 1 }\nok = { n = 8 }\n",
        );
        write(&dir, "scripts/web/raise/body.rs", "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    Ok(Output { n: cx.db.up(input.id)? })\n}\n");
        // Reads, and then keeps its thread busy for as long as it is told.
        write(
            &dir,
            "scripts/web/slow/spec.toml",
            "kind = \"page\"\nroute = \"GET /slow/:id\"\nactor = \"public\"\n[input]\nid = { type = \"int\", min = 1, max = 1000 }\nturns = { type = \"int\", min = 0, max = 1000000000 }\n[output]\nn = \"int\"\n[effects]\nread = [\"counters\"]\n[query.value]\nsql = \"SELECT n FROM counters WHERE id = :id\"\nargs = { id = \"int\" }\nreturns = \"scalar:int\"\n[[example]]\nname = \"reads\"\nanonymous = true\nseed = \"INSERT INTO counters (id, n) VALUES (1, 7)\"\ninput = { id = 1, turns = 1 }\nok = { n = 7 }\n",
        );
        write(
            &dir,
            "scripts/web/slow/body.rs",
            "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    let n = cx.db.value(input.id)?;\n    let mut x: i64 = 1;\n    for i in 0..input.turns {\n        x = (x ^ (x << 13)).wrapping_add(i);\n        x ^= x >> 7;\n    }\n    Ok(Output { n: if x == 0 { -1 } else { n } })\n}\n",
        );
        write(&dir, "scripts/web/slow/view.html", "<p>{{ n }}</p>\n");
        let binary = build_plain(&dir);
        (dir, binary)
    })
}

/// The app on a database of its own with the counters 1 to `counters` at zero.
fn start(name: &str, counters: i64, env: &[(&str, &str)]) -> (Server, rusqlite::Connection) {
    let (dir, binary) = app();
    let db = dir.join(format!("{name}.db"));
    let s = Server::start(binary, db.to_str().unwrap(), &format!("rounds-{name}"), env).unwrap();
    let c = rusqlite::Connection::open(&db).unwrap();
    c.busy_timeout(Duration::from_secs(10)).unwrap();
    for id in 1..=counters {
        c.execute("INSERT INTO counters (id, n) VALUES (?1, 0)", [id]).unwrap();
    }
    (s, c)
}

/// One connection that is kept, with what has arrived on it and was not read yet.
struct Caller {
    c: TcpStream,
    came: Vec<u8>,
}

fn get(path: &str, id: i64) -> String {
    format!("GET {path}/{id} HTTP/1.1\r\nhost: localhost\r\naccept: application/json\r\n\r\n")
}

fn raise(id: i64) -> String {
    let body = format!("{{\"id\":{id}}}");
    format!(
        "POST /raise HTTP/1.1\r\nhost: localhost\r\naccept: application/json\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{body}",
        body.len()
    )
}

impl Caller {
    fn new(s: &Server) -> Caller {
        let c = TcpStream::connect(&s.addr).unwrap();
        c.set_nodelay(true).unwrap();
        c.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
        Caller { c, came: Vec::new() }
    }
    fn send(&mut self, requests: &str) {
        self.c.write_all(requests.as_bytes()).unwrap();
    }
    /// The number in the next answer.
    fn n(&mut self) -> i64 {
        loop {
            let text = String::from_utf8_lossy(&self.came).into_owned();
            if let Some((head, rest)) = text.split_once("\r\n\r\n") {
                let length =
                    head.to_ascii_lowercase().lines().find_map(|l| l.strip_prefix("content-length: ").map(|n| n.trim().parse::<usize>().unwrap())).unwrap();
                if rest.len() >= length {
                    assert!(head.starts_with("HTTP/1.1 200"), "{text}");
                    let n = rest[..length].trim_start_matches("{\"n\":").trim_end_matches('}').parse().unwrap_or_else(|_| panic!("{text}"));
                    self.came.drain(..head.len() + 4 + length);
                    return n;
                }
            }
            let mut b = [0u8; 4096];
            let got = self.c.read(&mut b).unwrap();
            assert!(got > 0, "the server closed the connection after {text:?}");
            self.came.extend_from_slice(&b[..got]);
        }
    }
    fn ask(&mut self, request: &str) -> i64 {
        self.send(request);
        self.n()
    }
}

/// Every caller raises its own counter and reads it, on the same connection and on another, so
/// that the read arrives while other callers' reads hold their threads' snapshots.
#[test]
fn a_caller_reads_what_it_was_told_was_written() {
    const CALLERS: i64 = 32;
    let (s, _c) = start("own", CALLERS, &[]);
    std::thread::scope(|t| {
        for id in 1..=CALLERS {
            let s = &s;
            t.spawn(move || {
                let (mut writes, mut reads) = (Caller::new(s), Caller::new(s));
                for n in 1..=20 {
                    assert_eq!(writes.ask(&raise(id)), n);
                    assert_eq!(writes.ask(&get("/show", id)), n, "caller {id} read an older state than the one it was told of on this connection");
                    assert_eq!(reads.ask(&get("/show", id)), n, "caller {id} read an older state than the one it was told of");
                    assert_eq!(reads.ask(&get("/kept", id)), n, "caller {id} was given a kept page of an older state");
                }
            });
        }
    });
}

/// Sent in one piece, without waiting for the answers: they are still answered in order, and
/// each sees what the one before it did.
#[test]
fn a_read_sent_right_behind_a_write_sees_the_write() {
    const CALLERS: i64 = 32;
    let (s, _c) = start("behind", CALLERS, &[]);
    std::thread::scope(|t| {
        for id in 1..=CALLERS {
            let s = &s;
            t.spawn(move || {
                let mut c = Caller::new(s);
                for n in 0..20 {
                    c.send(&[get("/show", id), raise(id), get("/show", id), get("/kept", id)].concat());
                    let answers = [c.n(), c.n(), c.n(), c.n()];
                    assert_eq!(answers, [n, n + 1, n + 1, n + 1], "caller {id}");
                }
            });
        }
    });
}

/// Another program commits, and a request sent after that sees it, however busy the server's
/// threads are with other reads. The log it writes to does not grow without end either: no
/// thread stays in an old snapshot.
#[test]
fn another_programs_commit_is_seen_by_the_next_request_under_load() {
    let (s, c) = start("elsewhere", 2, &[]);
    let (stop, seen) = (AtomicBool::new(false), AtomicI64::new(0));
    std::thread::scope(|t| {
        for _ in 0..32 {
            t.spawn(|| {
                let mut reader = Caller::new(&s);
                while !stop.load(SeqCst) {
                    let least = seen.load(SeqCst);
                    let n = reader.ask(&get("/show", 1));
                    assert!(n >= least, "read {n} after {least} was committed");
                }
            });
        }
        let checked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut caller = Caller::new(&s);
            for n in 1..=100 {
                c.execute("UPDATE counters SET n = ?1 WHERE id = 1", [n]).unwrap();
                seen.store(n, SeqCst);
                assert_eq!(caller.ask(&get("/show", 1)), n);
            }
        }));
        stop.store(true, SeqCst);
        checked.unwrap();
    });
    // With the readers gone nothing of the log is in use: all of it can be moved and cut.
    let mut busy = 1;
    for _ in 0..200 {
        busy = c.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| r.get::<_, i64>(0)).unwrap();
        if busy == 0 {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(busy, 0, "a thread of the server still holds a snapshot after its last answer");
}

/// The first half of a request arrives before a round, the rest while the round runs. Its caller
/// may have learned of a commit in between that the round's snapshot does not have.
#[test]
fn a_request_completed_while_a_round_runs_is_not_part_of_it() {
    // One thread, so that everything sent while it is busy is one round, in the order it was sent.
    let (s, c) = start("completed", 1, &[("KUMI_CONCURRENCY", "1")]);
    c.execute_batch("PRAGMA synchronous = OFF").unwrap();
    let slow = |turns: i64| format!("GET /slow/1?turns={turns} HTTP/1.1\r\nhost: localhost\r\naccept: application/json\r\n\r\n");
    let (mut busy, mut first, mut long, mut halved) = (Caller::new(&s), Caller::new(&s), Caller::new(&s), Caller::new(&s));
    // How many turns are three milliseconds here: less than a round may last.
    let mut turns = 1000;
    loop {
        let t = Instant::now();
        busy.ask(&slow(turns));
        if t.elapsed() >= Duration::from_millis(3) || turns >= 100_000_000 {
            break;
        }
        turns += turns / 4;
    }
    for n in 1..=100 {
        busy.send(&slow(turns));
        first.send(&get("/show", 1));
        long.send(&slow(turns));
        let request = get("/show", 1);
        let (head, rest) = request.split_at(20);
        halved.send(head);
        // The first answer says that the round has its snapshot, and the long call runs now.
        assert_eq!(first.n(), n - 1);
        c.execute("UPDATE counters SET n = ?1 WHERE id = 1", [n]).unwrap();
        halved.send(rest);
        assert_eq!(halved.n(), n, "the request was completed after the commit");
        busy.n();
        long.n();
    }
}
