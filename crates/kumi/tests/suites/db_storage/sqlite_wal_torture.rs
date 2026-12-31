//! Ruthless SQLite WAL, high-concurrency, SIGKILL crash-recovery, and migration torture tests.
//!
//! Proves that Kumi's SQLite storage engine and migration system cannot lose committed writes,
//! leak `SQLITE_BUSY`, deadlock, or corrupt state under hostile real-world load.
use crate::pgkit;
use pgkit::{JSON, Server, build_plain, kumi, request, script, tmp, write};
use std::collections::BTreeSet;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Barrier, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

const ACCOUNTS: i64 = 8;
const INITIAL_BALANCE: i64 = 10_000;
const TOTAL_INVARIANT: i64 = ACCOUNTS * INITIAL_BALANCE;

/// Build the ledger torture app once and share its compiled binary across the concurrency
/// and SIGKILL crash-recovery tests.
fn ledger_app() -> &'static (PathBuf, PathBuf) {
    static APP: OnceLock<(PathBuf, PathBuf)> = OnceLock::new();
    APP.get_or_init(|| {
        let dir = tmp("wal-torture-ledger");
        write(&dir, "kumi.toml", "name = \"ledger\"\nseed = \"seed.sql\"\n");
        write(
            &dir,
            "schema.sql",
            "CREATE TABLE accounts (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL,
    balance INTEGER NOT NULL CHECK (balance >= 0)
);
CREATE TABLE transfers (
    id INTEGER PRIMARY KEY,
    from_id INTEGER NOT NULL REFERENCES accounts (id),
    to_id INTEGER NOT NULL REFERENCES accounts (id),
    amount INTEGER NOT NULL CHECK (amount > 0),
    tag TEXT NOT NULL UNIQUE
);
CREATE INDEX transfers_from ON transfers (from_id);
CREATE INDEX transfers_to ON transfers (to_id);
",
        );
        // Include a schema fragment (`schema/audit.sql`) so the compiled ledger binary also
        // proves combined `schema.sql` + `schema/*.sql` runtime operation under heavy WAL load.
        write(
            &dir,
            "schema/audit.sql",
            "CREATE TABLE ledger_audit (
    id INTEGER PRIMARY KEY,
    transfer_id INTEGER NOT NULL REFERENCES transfers (id),
    note TEXT NOT NULL
);
CREATE INDEX ledger_audit_transfer ON ledger_audit (transfer_id);
",
        );
        let mut seed = String::new();
        for id in 1..=ACCOUNTS {
            seed.push_str(&format!("INSERT INTO accounts (id, name, balance) VALUES ({id}, 'acct-{id}', {INITIAL_BALANCE});\n"));
        }
        write(&dir, "seed.sql", &seed);
        script(
            &dir,
            "ledger/transfer",
            r#"kind = "action"
route = "POST /transfer"
actor = "public"

[input]
from_id = { type = "int", min = 1, max = 8 }
to_id = { type = "int", min = 1, max = 8 }
amount = { type = "int", min = 1, max = 10000000 }
tag = { type = "text", min = 1, max = 80 }

[output]
id = "int"
total = "int"

[errors]
same_account = { status = 400, message = "from and to must differ" }
insufficient_funds = { status = 409, message = "insufficient funds" }

[effects]
write = ["accounts", "transfers", "ledger_audit"]

[query.debit]
sql = "UPDATE accounts SET balance = balance - :amount WHERE id = :id AND balance >= :amount"
args = { id = "int", amount = "int" }
returns = "exec"

[query.credit]
sql = "UPDATE accounts SET balance = balance + :amount WHERE id = :id"
args = { id = "int", amount = "int" }
returns = "exec"

[query.record_transfer]
sql = "INSERT INTO transfers (from_id, to_id, amount, tag) VALUES (:from_id, :to_id, :amount, :tag)"
args = { from_id = "int", to_id = "int", amount = "int", tag = "text" }
returns = "id"

[query.record_audit]
sql = "INSERT INTO ledger_audit (transfer_id, note) VALUES (:transfer_id, :note)"
args = { transfer_id = "int", note = "text" }
returns = "id"

[query.total_balance]
sql = "SELECT COALESCE(SUM(balance), 0) FROM accounts"
returns = "scalar:int"
allow_scan = true

[[example]]
name = "moves funds atomically and preserves total balance"
anonymous = true
seed = """
INSERT INTO accounts (id, name, balance) VALUES (1, 'a', 1000), (2, 'b', 1000);
"""
input = { from_id = 1, to_id = 2, amount = 250, tag = "ex-1" }
ok = { id = 1, total = 2000 }
db = [
  { sql = "SELECT balance FROM accounts WHERE id = 1", is = 750 },
  { sql = "SELECT balance FROM accounts WHERE id = 2", is = 1250 },
  { sql = "SELECT COUNT(*) FROM ledger_audit", is = 1 },
]

[[example]]
name = "rejects transfers to the same account"
anonymous = true
seed = """
INSERT INTO accounts (id, name, balance) VALUES (1, 'a', 100);
"""
input = { from_id = 1, to_id = 1, amount = 10, tag = "ex-same" }
err = "same_account"

[[example]]
name = "rolls back when funds are insufficient"
anonymous = true
seed = """
INSERT INTO accounts (id, name, balance) VALUES (1, 'a', 100), (2, 'b', 100);
"""
input = { from_id = 1, to_id = 2, amount = 500, tag = "ex-over" }
err = "insufficient_funds"
db = [
  { sql = "SELECT balance FROM accounts WHERE id = 1", is = 100 },
  { sql = "SELECT COUNT(*) FROM transfers", is = 0 },
]
"#,
            r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    if input.from_id == input.to_id {
        return Err(Error::SameAccount);
    }
    let changed = cx.db.debit(input.from_id, input.amount)?;
    if changed == 0 {
        return Err(Error::InsufficientFunds);
    }
    cx.db.credit(input.to_id, input.amount)?;
    let id = cx.db.record_transfer(input.from_id, input.to_id, input.amount, &input.tag)?;
    cx.db.record_audit(id, &input.tag)?;
    let total = cx.db.total_balance()?;
    Ok(Output { id, total })
}
"#,
        );
        script(
            &dir,
            "ledger/summary",
            r#"kind = "page"
route = "GET /summary"
actor = "public"
live = true

[output]
total = "int"
count = "int"

[effects]
read = ["accounts", "transfers"]

[query.total_balance]
sql = "SELECT COALESCE(SUM(balance), 0) FROM accounts"
returns = "scalar:int"
allow_scan = true

[query.transfer_count]
sql = "SELECT COUNT(*) FROM transfers"
returns = "scalar:int"
allow_scan = true

[[example]]
name = "reads total balance and transfer count"
anonymous = true
seed = "INSERT INTO accounts (id, name, balance) VALUES (1, 'a', 500), (2, 'b', 700);"
input = {}
ok = { total = 1200, count = 0 }
"#,
            r#"pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> {
    Ok(Output { total: cx.db.total_balance()?, count: cx.db.transfer_count()? })
}
"#,
        );
        write(&dir, "scripts/ledger/summary/view.html", "<main data-live>sum={{ total }} count={{ count }}</main>\n");
        let binary = build_plain(&dir);
        (dir, binary)
    })
}

/// Persistent HTTP/1.1 keep-alive JSON client, returning `Err` on transport break (for SIGKILL).
struct KeepAliveClient {
    addr: String,
    stream: BufReader<TcpStream>,
}

impl KeepAliveClient {
    fn connect(addr: &str) -> std::io::Result<Self> {
        let tcp = TcpStream::connect(addr)?;
        tcp.set_nodelay(true)?;
        tcp.set_read_timeout(Some(Duration::from_secs(15)))?;
        tcp.set_write_timeout(Some(Duration::from_secs(15)))?;
        Ok(Self { addr: addr.to_string(), stream: BufReader::new(tcp) })
    }

    fn send(&mut self, method: &str, path: &str, body: &str) -> std::io::Result<(u16, String)> {
        let req = format!(
            "{method} {path} HTTP/1.1\r\nhost: {}\r\naccept: application/json\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{body}",
            self.addr,
            body.len()
        );
        self.stream.get_mut().write_all(req.as_bytes())?;
        let mut status = 0u16;
        let mut length = 0usize;
        let mut line = String::new();
        loop {
            line.clear();
            let n = self.stream.read_line(&mut line)?;
            if n == 0 {
                return Err(std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "server closed connection"));
            }
            if line.starts_with("HTTP/1.1 ") {
                status = line.split(' ').nth(1).and_then(|x| x.parse().ok()).unwrap_or(0);
            } else if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                length = v.trim().parse().unwrap_or(0);
            } else if line == "\r\n" {
                break;
            }
        }
        let mut buf = vec![0u8; length];
        self.stream.read_exact(&mut buf)?;
        Ok((status, String::from_utf8(buf).unwrap_or_default()))
    }
}

fn json_int(body: &str, key: &str) -> i64 {
    let needle = format!("\"{key}\":");
    let at = body.find(&needle).unwrap_or_else(|| panic!("missing {needle} in {body}")) + needle.len();
    body[at..].chars().take_while(|c| c.is_ascii_digit() || *c == '-').collect::<String>().parse().unwrap()
}

fn open_sqlite(path: &Path) -> rusqlite::Connection {
    let c = rusqlite::Connection::open(path).unwrap();
    c.busy_timeout(Duration::from_secs(5)).unwrap();
    c
}

fn query_i64(c: &rusqlite::Connection, sql: &str) -> i64 {
    c.query_row(sql, [], |r| r.get(0)).unwrap_or_else(|e| panic!("{sql}: {e}"))
}

fn query_strings(c: &rusqlite::Connection, sql: &str) -> Vec<String> {
    let mut st = c.prepare(sql).unwrap_or_else(|e| panic!("{sql}: {e}"));
    let rows = st.query_map([], |r| r.get::<_, String>(0)).unwrap();
    rows.collect::<Result<Vec<_>, _>>().unwrap()
}

fn verify_sqlite_integrity(db: &Path) {
    let c = open_sqlite(db);
    let check: String = c.query_row("PRAGMA integrity_check", [], |r| r.get(0)).unwrap();
    assert_eq!(check, "ok", "PRAGMA integrity_check failed: {check}");
    let fk_rows = query_strings(&c, "SELECT \"table\" || ':' || rowid || '->' || parent FROM pragma_foreign_key_check");
    assert!(fk_rows.is_empty(), "PRAGMA foreign_key_check found broken references: {fk_rows:?}");
}

#[test]
fn high_concurrency_ledger_wal_stress_with_readers_and_live_subscribers() {
    const WRITERS: usize = 16;
    const OPS_PER_WRITER: usize = 25;
    const READERS: usize = 4;
    const SUBSCRIBERS: usize = 2;

    let (app_dir, binary) = ledger_app();
    let work = tmp("wal-stress-run");
    std::fs::create_dir_all(&work).unwrap();
    let db = work.join("ledger.db");
    let seed = app_dir.join("seed.sql");
    let server = Server::start(binary, db.to_str().unwrap(), "wal-stress", &[("KUMI_SEED", seed.to_str().unwrap())]).unwrap();

    // Barrier coordinates all 16 writers + 4 readers + 2 live subscribers (after SSE handshake)
    // so every thread hits the server simultaneously.
    let start_gate = Arc::new(Barrier::new(WRITERS + READERS + SUBSCRIBERS));
    let done = Arc::new(AtomicBool::new(false));
    let live_events = Arc::new(AtomicUsize::new(0));
    let total_reads = Arc::new(AtomicUsize::new(0));
    let total_conflicts = Arc::new(AtomicUsize::new(0));
    let addr = server.addr.clone();

    let started = Instant::now();
    let (acked, rolled_back_tags) = std::thread::scope(|scope| {
        // 2 live SSE subscribers on `GET /summary` receiving real-time updates under write storm.
        let sub_handles: Vec<_> = (0..SUBSCRIBERS)
            .map(|_| {
                let addr = addr.clone();
                let gate = Arc::clone(&start_gate);
                let done = Arc::clone(&done);
                let live_events = Arc::clone(&live_events);
                scope.spawn(move || {
                    let tcp = TcpStream::connect(&addr).unwrap();
                    tcp.set_read_timeout(Some(Duration::from_millis(150))).unwrap();
                    let mut reader = BufReader::new(tcp);
                    let req = format!("GET /summary HTTP/1.1\r\nhost: {addr}\r\naccept: text/event-stream\r\n\r\n");
                    reader.get_mut().write_all(req.as_bytes()).unwrap();
                    // Read response headers + `: open` marker before releasing the barrier.
                    let mut head = String::new();
                    let mut line = String::new();
                    loop {
                        line.clear();
                        let n = reader.read_line(&mut line).unwrap();
                        assert!(n > 0, "SSE closed during handshake");
                        head.push_str(&line);
                        if line == "\r\n" {
                            break;
                        }
                    }
                    assert!(head.starts_with("HTTP/1.1 200 OK") && head.to_ascii_lowercase().contains("text/event-stream"), "bad SSE head: {head}");
                    line.clear();
                    reader.read_line(&mut line).unwrap();
                    assert!(line.starts_with(": open"), "expected SSE open comment, got {line:?}");
                    gate.wait();
                    let mut saw_events = 0usize;
                    let grace_until = |end: Instant| Instant::now() < end;
                    let mut finish_at: Option<Instant> = None;
                    loop {
                        line.clear();
                        match reader.read_line(&mut line) {
                            Ok(0) => break,
                            Ok(_) => {
                                if let Some(pos) = line.find("sum=") {
                                    let sum: i64 = line[pos + 4..].chars().take_while(|c| c.is_ascii_digit() || *c == '-').collect::<String>().parse().unwrap();
                                    assert_eq!(sum, TOTAL_INVARIANT, "live SSE pushed torn balance: {line:?}");
                                    saw_events += 1;
                                    live_events.fetch_add(1, Ordering::Relaxed);
                                }
                            }
                            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
                            Err(e) => panic!("SSE read error: {e}"),
                        }
                        if done.load(Ordering::Acquire) {
                            let end = *finish_at.get_or_insert_with(|| Instant::now() + Duration::from_millis(500));
                            if saw_events > 0 || !grace_until(end) {
                                break;
                            }
                        }
                    }
                    saw_events
                })
            })
            .collect();

        // 4 concurrent readers asserting exact balance conservation and monotonic transfer count.
        let reader_handles: Vec<_> = (0..READERS)
            .map(|_| {
                let addr = addr.clone();
                let gate = Arc::clone(&start_gate);
                let done = Arc::clone(&done);
                let total_reads = Arc::clone(&total_reads);
                scope.spawn(move || {
                    let mut client = KeepAliveClient::connect(&addr).unwrap();
                    gate.wait();
                    let mut prev_count = 0i64;
                    let mut reads = 0usize;
                    while !done.load(Ordering::Acquire) {
                        let (status, body) = client.send("GET", "/summary", "").unwrap();
                        assert_eq!(status, 200, "reader got non-200: {status} {body}");
                        assert_eq!(json_int(&body, "total"), TOTAL_INVARIANT, "torn read: {body}");
                        let count = json_int(&body, "count");
                        assert!(count >= prev_count, "transfer count went backwards: {prev_count} -> {count}");
                        prev_count = count;
                        reads += 1;
                    }
                    total_reads.fetch_add(reads, Ordering::Relaxed);
                    reads
                })
            })
            .collect();

        // 16 concurrent writers executing transfers + occasional intentional insufficient-funds rollbacks.
        let writer_handles: Vec<_> = (0..WRITERS)
            .map(|w| {
                let addr = addr.clone();
                let gate = Arc::clone(&start_gate);
                let total_conflicts = Arc::clone(&total_conflicts);
                scope.spawn(move || {
                    let mut client = KeepAliveClient::connect(&addr).unwrap();
                    gate.wait();
                    let mut ok_tags = Vec::with_capacity(OPS_PER_WRITER);
                    let mut err_tags = Vec::new();
                    for seq in 0..OPS_PER_WRITER {
                        let from_id = ((w + seq) % ACCOUNTS as usize) as i64 + 1;
                        let to_id = ((w + seq + 1) % ACCOUNTS as usize) as i64 + 1;
                        let overdraw = seq % 8 == 7;
                        let amount = if overdraw { TOTAL_INVARIANT + 1 } else { 10 + (seq as i64 % 25) };
                        let tag = format!("s-w{w}-n{seq}");
                        let payload = format!(r#"{{"from_id":{from_id},"to_id":{to_id},"amount":{amount},"tag":"{tag}"}}"#);
                        let (status, body) = client.send("POST", "/transfer", &payload).unwrap();
                        assert!(status != 500 && status != 503 && status != 504, "writer {w} op {seq} leaked server/busy error: {status} {body}");
                        assert!(!body.contains("database is locked") && !body.contains("SQLITE_BUSY"), "SQLITE_BUSY leaked: {body}");
                        if overdraw {
                            assert_eq!(status, 409, "expected 409 insufficient_funds, got {status} {body}");
                            total_conflicts.fetch_add(1, Ordering::Relaxed);
                            err_tags.push(tag);
                        } else {
                            assert_eq!(status, 200, "writer {w} op {seq} expected 200, got {status} {body}");
                            assert_eq!(json_int(&body, "total"), TOTAL_INVARIANT, "post-commit total mismatch: {body}");
                            ok_tags.push((json_int(&body, "id"), tag));
                        }
                    }
                    (ok_tags, err_tags)
                })
            })
            .collect();

        let mut all_ok = Vec::new();
        let mut all_err = Vec::new();
        for h in writer_handles {
            let (ok, err) = h.join().unwrap();
            all_ok.extend(ok);
            all_err.extend(err);
        }
        done.store(true, Ordering::Release);
        for h in reader_handles {
            assert!(h.join().unwrap() > 0, "reader completed zero requests");
        }
        let mut total_sub_events = 0usize;
        for h in sub_handles {
            total_sub_events += h.join().unwrap();
        }
        assert!(total_sub_events > 0, "live SSE subscribers received zero updates during write storm");
        (all_ok, all_err)
    });

    // Verify zero busy/error logs on the server.
    let log = server.log();
    assert!(
        !log.contains("database is locked") && !log.contains("SQLITE_BUSY") && !log.contains("\"level\":\"error\""),
        "unexpected server errors under load:\n{log}"
    );
    drop(server);

    // On-disk verification: exact durability, conservation invariant, and zero leaked rollbacks.
    verify_sqlite_integrity(&db);
    let c = open_sqlite(&db);
    assert_eq!(query_i64(&c, "SELECT SUM(balance) FROM accounts"), TOTAL_INVARIANT);
    assert_eq!(query_i64(&c, "SELECT COUNT(*) FROM transfers"), acked.len() as i64);
    assert_eq!(query_i64(&c, "SELECT COUNT(*) FROM ledger_audit"), acked.len() as i64);
    let ids: BTreeSet<i64> = acked.iter().map(|(id, _)| *id).collect();
    assert_eq!(ids.len(), acked.len(), "duplicate transfer ids returned");
    let disk_tags: BTreeSet<String> = query_strings(&c, "SELECT tag FROM transfers").into_iter().collect();
    for (_, tag) in &acked {
        assert!(disk_tags.contains(tag), "committed HTTP 200 write {tag} lost on disk!");
    }
    for tag in &rolled_back_tags {
        assert!(!disk_tags.contains(tag), "rolled-back 409 write {tag} leaked to disk!");
    }
    let elapsed = started.elapsed();
    eprintln!(
        "[wal_stress] writers={WRITERS} committed={} conflicts={} reads={} live_events={} elapsed_ms={}",
        acked.len(),
        total_conflicts.load(Ordering::Relaxed),
        total_reads.load(Ordering::Relaxed),
        live_events.load(Ordering::Relaxed),
        elapsed.as_millis(),
    );
    assert!(total_reads.load(Ordering::Relaxed) > 0);
    assert!(total_conflicts.load(Ordering::Relaxed) > 0);
    assert!(live_events.load(Ordering::Relaxed) > 0);
    let _ = std::fs::remove_dir_all(&work);
}

#[test]
fn sigkill_mid_write_load_recovers_wal_with_zero_lost_committed_writes() {
    const WRITERS: usize = 12;
    const TARGET_PER_ROUND: usize = 60;

    let (app_dir, binary) = ledger_app();
    let work = tmp("wal-sigkill-run");
    std::fs::create_dir_all(&work).unwrap();
    let db = work.join("crash.db");
    let seed = app_dir.join("seed.sql");

    let mut cumulative_acked: BTreeSet<String> = BTreeSet::new();
    let mut cumulative_in_flight: BTreeSet<String> = BTreeSet::new();

    // Run 2 back-to-back SIGKILL + immediate restart cycles on the exact same DB + WAL files.
    for round in 1..=2 {
        let env: Vec<(&str, &str)> = if round == 1 { vec![("KUMI_SEED", seed.to_str().unwrap())] } else { vec![] };
        let mut server = Server::start(binary, db.to_str().unwrap(), &format!("sigkill-r{round}"), &env).unwrap();
        let addr = server.addr.clone();

        let state = Arc::new((Mutex::new((Vec::<String>::new(), Vec::<String>::new())), Condvar::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let gate = Arc::new(Barrier::new(WRITERS + 1));

        std::thread::scope(|scope| {
            let handles: Vec<_> = (0..WRITERS)
                .map(|w| {
                    let addr = addr.clone();
                    let state = Arc::clone(&state);
                    let stop = Arc::clone(&stop);
                    let gate = Arc::clone(&gate);
                    scope.spawn(move || {
                        let mut client = KeepAliveClient::connect(&addr).unwrap();
                        gate.wait();
                        let mut seq = 0usize;
                        while !stop.load(Ordering::Acquire) {
                            let from_id = ((w + seq) % ACCOUNTS as usize) as i64 + 1;
                            let to_id = ((w + seq + 1) % ACCOUNTS as usize) as i64 + 1;
                            let tag = format!("k-r{round}-w{w}-n{seq}");
                            let payload = format!(r#"{{"from_id":{from_id},"to_id":{to_id},"amount":5,"tag":"{tag}"}}"#);
                            {
                                let mut g = state.0.lock().unwrap();
                                g.1.push(tag.clone());
                            }
                            match client.send("POST", "/transfer", &payload) {
                                Ok((200, body)) => {
                                    assert_eq!(json_int(&body, "total"), TOTAL_INVARIANT, "pre-crash total invariant broken: {body}");
                                    let mut g = state.0.lock().unwrap();
                                    g.0.push(tag);
                                    if g.0.len() >= TARGET_PER_ROUND {
                                        state.1.notify_one();
                                    }
                                }
                                Ok((status, body)) => {
                                    panic!("unexpected non-200 before SIGKILL: {status} {body}");
                                }
                                Err(_) => {
                                    // Connection broken by SIGKILL: stop cleanly; tag stays in in_flight only.
                                    break;
                                }
                            }
                            seq += 1;
                        }
                    })
                })
                .collect();

            // Release all 12 writers simultaneously.
            gate.wait();

            // Event-driven wait via Condvar until TARGET_PER_ROUND writes are HTTP-200 acked.
            {
                let mut g = state.0.lock().unwrap();
                let deadline = Instant::now() + Duration::from_secs(15);
                while g.0.len() < TARGET_PER_ROUND {
                    let rem = deadline.saturating_duration_since(Instant::now());
                    assert!(!rem.is_zero(), "timed out reaching {TARGET_PER_ROUND} acked writes (got {})", g.0.len());
                    let (guard, _) = state.1.wait_timeout(g, rem).unwrap();
                    g = guard;
                }
            }

            // SIGKILL the server process mid-load while writers are actively committing!
            server.kill();
            stop.store(true, Ordering::Release);

            for h in handles {
                h.join().unwrap();
            }
        });

        // WAL file must exist with frames right after SIGKILL (confirming uncheckpointed WAL activity).
        let wal_path = PathBuf::from(format!("{}-wal", db.display()));
        let wal_len = std::fs::metadata(&wal_path).map(|m| m.len()).unwrap_or(0);
        assert!(wal_len > 0, "round {round}: expected non-empty WAL file at {} after SIGKILL", wal_path.display());

        let (round_acked, round_in_flight) = {
            let g = state.0.lock().unwrap();
            (g.0.clone(), g.1.clone())
        };
        assert!(round_acked.len() >= TARGET_PER_ROUND);
        cumulative_acked.extend(round_acked);
        cumulative_in_flight.extend(round_in_flight);

        // Immediately restart a brand-new server on the exact same DB + WAL + SHM files.
        let recovered = Server::start(binary, db.to_str().unwrap(), &format!("sigkill-recover-r{round}"), &[]).unwrap();
        let (status, _, body) = request(&recovered.addr, "GET", "/summary", &[("accept", "application/json")], "");
        assert_eq!(status, 200, "round {round}: recovered server /summary failed: {body}\n{}", recovered.log());
        assert_eq!(json_int(&body, "total"), TOTAL_INVARIANT, "round {round}: recovered HTTP total mismatch: {body}");
        let http_count = json_int(&body, "count") as usize;
        assert!(http_count >= cumulative_acked.len(), "round {round}: recovered count {http_count} < acked {}", cumulative_acked.len());

        // Issue a post-recovery write through the restarted server to prove WAL stays writable.
        let post_tag = format!("post-recover-r{round}");
        let (status, _, body) = request(
            &recovered.addr,
            "POST",
            "/transfer",
            &[JSON, ("accept", "application/json")],
            &format!(r#"{{"from_id":1,"to_id":2,"amount":7,"tag":"{post_tag}"}}"#),
        );
        assert_eq!(status, 200, "round {round}: post-recovery write failed: {body}\n{}", recovered.log());
        assert_eq!(json_int(&body, "total"), TOTAL_INVARIANT);
        cumulative_acked.insert(post_tag.clone());
        cumulative_in_flight.insert(post_tag);

        let log = recovered.log();
        assert!(!log.contains("\"level\":\"error\""), "round {round}: recovered server logged error:\n{log}");
        drop(recovered);

        // Direct on-disk verification after WAL recovery.
        verify_sqlite_integrity(&db);
        let c = open_sqlite(&db);
        assert_eq!(query_i64(&c, "SELECT SUM(balance) FROM accounts"), TOTAL_INVARIANT);
        let transfer_count = query_i64(&c, "SELECT COUNT(*) FROM transfers");
        let audit_count = query_i64(&c, "SELECT COUNT(*) FROM ledger_audit");
        assert_eq!(transfer_count, audit_count, "round {round}: partial transaction detected (transfers={transfer_count}, audit={audit_count})");

        let disk_tags: BTreeSet<String> = query_strings(&c, "SELECT tag FROM transfers").into_iter().collect();
        for tag in &cumulative_acked {
            assert!(disk_tags.contains(tag), "round {round}: committed HTTP 200 write {tag} LOST after SIGKILL!");
        }
        for tag in &disk_tags {
            assert!(cumulative_in_flight.contains(tag), "round {round}: unknown/corrupt row {tag} found on disk!");
        }
        eprintln!(
            "[sigkill_round_{round}] wal_bytes={wal_len} acked={} recovered_on_disk={} in_flight={}",
            cumulative_acked.len(),
            disk_tags.len(),
            cumulative_in_flight.len(),
        );
    }

    let _ = std::fs::remove_dir_all(&work);
}

#[test]
fn migration_and_schema_fragment_torture() {
    let dir = tmp("wal-migration-torture");
    let db = dir.join("torture.db");
    write(&dir, "kumi.toml", "name = \"migtorture\"\nseed = \"seed.sql\"\n");
    write(
        &dir,
        "schema.sql",
        "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT NOT NULL, created_ms INTEGER NOT NULL);
CREATE TABLE items (id INTEGER PRIMARY KEY, user_id INTEGER NOT NULL REFERENCES users (id), label TEXT NOT NULL);
CREATE INDEX items_user ON items (user_id);
",
    );
    write(
        &dir,
        "schema/events.sql",
        "CREATE TABLE events (id INTEGER PRIMARY KEY, user_id INTEGER NOT NULL REFERENCES users (id), kind TEXT NOT NULL);
CREATE INDEX events_user ON events (user_id);
",
    );
    // Uses `:now` clock macro in seed.sql to also exercise clock expansion during rehearsal.
    // Keep seed labels unique so `seed.sql` stays valid even when a later schema adds a UNIQUE index;
    // duplicate rows are inserted via live HTTP requests in step 1 to trigger mid-migration rollback.
    write(
        &dir,
        "seed.sql",
        "INSERT INTO users (id, name, created_ms) VALUES (1, 'Ada', :now);
INSERT INTO items (id, user_id, label) VALUES (1, 1, 'seed-one');
",
    );
    script(
        &dir,
        "items/add",
        r#"kind = "action"
route = "POST /items"
actor = "public"

[input]
user_id = { type = "int", min = 1 }
label = { type = "text", min = 1, max = 100 }

[output]
id = "int"

[effects]
write = ["items"]

[query.insert]
sql = "INSERT INTO items (user_id, label) VALUES (:user_id, :label)"
args = { user_id = "int", label = "text" }
returns = "id"

[[example]]
name = "adds an item"
anonymous = true
seed = "INSERT INTO users (id, name, created_ms) VALUES (1, 'Ada', 0);"
input = { user_id = 1, label = "ok" }
ok = { id = 1 }
"#,
        "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    Ok(Output { id: cx.db.insert(input.user_id, &input.label)? })\n}\n",
    );

    // 1. Combined `schema.sql` + `schema/*.sql` -> `kumi migrate new init` captures both.
    let (ok, out) = kumi(&dir, &["migrate", "new", "init"]);
    assert!(ok && out.contains("migrations/0001_init.sql"), "{out}");
    let init_sql = std::fs::read_to_string(dir.join("migrations/0001_init.sql")).unwrap();
    assert!(init_sql.contains("CREATE TABLE users") && init_sql.contains("CREATE TABLE events"), "{init_sql}");
    let (ok, out) = kumi(&dir, &["check"]);
    assert!(ok, "initial fragment check failed:\n{out}");

    let seed = dir.join("seed.sql");
    let bin1 = build_plain(&dir);
    let s1 = Server::start(&bin1, db.to_str().unwrap(), "mig-1", &[("KUMI_SEED", seed.to_str().unwrap())]).unwrap();
    // Foreign keys MUST be enforced at runtime after boot.
    let (status, _, _) = request(&s1.addr, "POST", "/items", &[JSON, ("accept", "application/json")], r#"{"user_id":999,"label":"orphan"}"#);
    assert_eq!(status, 500, "expected FK violation 500 on nonexistent user_id");
    let (status, _, _) = request(&s1.addr, "POST", "/items", &[JSON, ("accept", "application/json")], r#"{"user_id":1,"label":"dup"}"#);
    assert_eq!(status, 200);
    let (status, _, _) = request(&s1.addr, "POST", "/items", &[JSON, ("accept", "application/json")], r#"{"user_id":1,"label":"dup"}"#);
    assert_eq!(status, 200);
    drop(s1);
    assert_eq!(query_strings(&open_sqlite(&db), "SELECT name || '|' || how FROM kumi_migrations ORDER BY name"), ["0001_init.sql|created"]);

    // 2. Same-number parallel migrations (`0002_alpha.sql`, `0002_beta.sql`) where beta depends on alpha,
    //    plus a higher-numbered migration `0004_delta.sql`, alongside a `schema/parallel.sql` fragment.
    let alpha_sql = "CREATE TABLE alpha (id INTEGER PRIMARY KEY, code TEXT NOT NULL);\n";
    let beta_sql = "CREATE TABLE beta (id INTEGER PRIMARY KEY, alpha_id INTEGER NOT NULL REFERENCES alpha (id));\n";
    let delta_sql = "CREATE TABLE delta (id INTEGER PRIMARY KEY, note TEXT NOT NULL);\n";
    write(&dir, "schema/parallel.sql", &format!("{alpha_sql}{beta_sql}{delta_sql}"));
    // Write beta before alpha to ensure filesystem order does not matter; number+filename sorting applies alpha first.
    write(&dir, "migrations/0002_beta.sql", beta_sql);
    write(&dir, "migrations/0002_alpha.sql", alpha_sql);
    write(&dir, "migrations/0004_delta.sql", delta_sql);
    let (ok, out) = kumi(&dir, &["check"]);
    assert!(ok, "parallel migrations check failed:\n{out}");

    let bin2 = build_plain(&dir);
    let s2 = Server::start(&bin2, db.to_str().unwrap(), "mig-2", &[]).unwrap();
    let log2 = s2.log();
    let at_alpha = log2.find("applied migration 0002_alpha.sql").unwrap_or_else(|| panic!("missing alpha:\n{log2}"));
    let at_beta = log2.find("applied migration 0002_beta.sql").unwrap_or_else(|| panic!("missing beta:\n{log2}"));
    let at_delta = log2.find("applied migration 0004_delta.sql").unwrap_or_else(|| panic!("missing delta:\n{log2}"));
    assert!(at_alpha < at_beta && at_beta < at_delta, "wrong apply order:\n{log2}");
    // Foreign keys MUST be re-enabled immediately after migrations complete.
    let (status, _, _) = request(&s2.addr, "POST", "/items", &[JSON, ("accept", "application/json")], r#"{"user_id":999,"label":"orphan2"}"#);
    assert_eq!(status, 500, "FK enforcement was not restored after migrations");
    drop(s2);

    // 3. Late-arriving lower-numbered migration (`0003_gamma.sql`) added AFTER `0004_delta.sql` was already applied!
    let gamma_sql = "CREATE TABLE gamma (id INTEGER PRIMARY KEY, val INTEGER NOT NULL);\n";
    write(&dir, "schema/late.sql", gamma_sql);
    write(&dir, "migrations/0003_gamma.sql", gamma_sql);
    let (ok, out) = kumi(&dir, &["check"]);
    assert!(ok, "late lower-numbered migration check failed:\n{out}");
    let bin3 = build_plain(&dir);
    let s3 = Server::start(&bin3, db.to_str().unwrap(), "mig-3", &[]).unwrap();
    assert!(s3.log().contains("applied migration 0003_gamma.sql"), "{}", s3.log());
    assert!(!s3.log().contains("applied migration 0004_delta.sql"), "{}", s3.log());
    drop(s3);

    // 4. Idempotent double-restart: neither restart applies any migration or mutates history.
    for n in 1..=2 {
        let s = Server::start(&bin3, db.to_str().unwrap(), &format!("mig-idem-{n}"), &[]).unwrap();
        assert!(!s.log().contains("applied migration"), "restart {n} re-applied a migration:\n{}", s.log());
        drop(s);
    }
    let expected_history = ["0001_init.sql|created", "0002_alpha.sql|run", "0002_beta.sql|run", "0003_gamma.sql|run", "0004_delta.sql|run"];
    assert_eq!(query_strings(&open_sqlite(&db), "SELECT name || '|' || how FROM kumi_migrations ORDER BY name"), expected_history);

    // 5. CRLF line-ending invariance: rewriting an applied migration with CRLF is NOT a checksum change.
    write(&dir, "migrations/0002_alpha.sql", &alpha_sql.replace('\n', "\r\n"));
    let bin_crlf = build_plain(&dir);
    drop(Server::start(&bin_crlf, db.to_str().unwrap(), "mig-crlf", &[]).unwrap());

    // 6. Modified applied migration checksum refusal: fails safely without corrupting DB.
    write(&dir, "migrations/0002_alpha.sql", &format!("-- tampered comment\n{alpha_sql}"));
    let bin_tampered = build_plain(&dir);
    let err = Server::start(&bin_tampered, db.to_str().unwrap(), "mig-tamper", &[]).unwrap_err();
    assert!(err.contains("migration 0002_alpha.sql was changed after it was applied"), "{err}");
    verify_sqlite_integrity(&db);
    assert_eq!(query_strings(&open_sqlite(&db), "SELECT name || '|' || how FROM kumi_migrations ORDER BY name"), expected_history);
    assert_eq!(query_i64(&open_sqlite(&db), "SELECT COUNT(*) FROM items"), 3);
    // Restore original `0002_alpha.sql`.
    write(&dir, "migrations/0002_alpha.sql", alpha_sql);

    // 7. Failed DDL mid-migration rollback: valid DDL + failing statement rolls back atomically
    //    and does NOT mark the failed migration as applied.
    let partial_fail = "CREATE TABLE should_not_exist (id INTEGER PRIMARY KEY);\nALTER TABLE items ADD COLUMN extra TEXT NOT NULL DEFAULT 'x';\nCREATE UNIQUE INDEX items_label_uniq ON items (label);\n";
    write(
        &dir,
        "schema.sql",
        "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT NOT NULL, created_ms INTEGER NOT NULL);
CREATE TABLE items (id INTEGER PRIMARY KEY, user_id INTEGER NOT NULL REFERENCES users (id), label TEXT NOT NULL, extra TEXT NOT NULL DEFAULT 'x');
CREATE INDEX items_user ON items (user_id);
CREATE UNIQUE INDEX items_label_uniq ON items (label);
CREATE TABLE should_not_exist (id INTEGER PRIMARY KEY);
",
    );
    write(&dir, "migrations/0005_partial_fail.sql", partial_fail);
    let bin_fail = build_plain(&dir);
    let err = Server::start(&bin_fail, db.to_str().unwrap(), "mig-partial-fail", &[]).unwrap_err();
    assert!(err.contains("migration 0005_partial_fail.sql failed") && err.contains("and was rolled back"), "{err}");
    verify_sqlite_integrity(&db);
    let c = open_sqlite(&db);
    assert_eq!(query_i64(&c, "SELECT COUNT(*) FROM sqlite_master WHERE name = 'should_not_exist'"), 0, "failed DDL table leaked");
    assert_eq!(query_i64(&c, "SELECT COUNT(*) FROM pragma_table_info('items') WHERE name = 'extra'"), 0, "failed ALTER TABLE column leaked");
    assert_eq!(query_strings(&c, "SELECT name || '|' || how FROM kumi_migrations ORDER BY name"), expected_history);
    drop(c);

    // 8. Broken foreign key caught BOTH during `kumi check` rehearsal (E208 warning with `:now` seed)
    //    AND rolled back at runtime via `PRAGMA foreign_key_check`.
    std::fs::remove_file(dir.join("migrations/0005_partial_fail.sql")).unwrap();
    write(
        &dir,
        "schema.sql",
        "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT NOT NULL, created_ms INTEGER NOT NULL);
CREATE TABLE items (id INTEGER PRIMARY KEY, user_id INTEGER NOT NULL REFERENCES users (id), label TEXT NOT NULL);
CREATE INDEX items_user ON items (user_id);
",
    );
    write(&dir, "migrations/0005_purge_users.sql", "DELETE FROM users;\n");
    // Remove cached pass so `kumi check` executes rehearsal and prints warnings.
    let _ = std::fs::remove_file(dir.join(".kumi/migrations.ok"));
    let (ok, out) = kumi(&dir, &["check"]);
    assert!(ok, "empty-DB schema matches so check passes with warning:\n{out}");
    assert!(out.contains("warning[E208]") && out.contains("leaves a row in `items` that points at a row of `users`"), "expected FK rehearsal warning:\n{out}");
    let bin_fk = build_plain(&dir);
    let err = Server::start(&bin_fk, db.to_str().unwrap(), "mig-fk-fail", &[]).unwrap_err();
    assert!(err.contains("migration 0005_purge_users.sql failed") && err.contains("pointing at a row that does not exist"), "{err}");
    assert_eq!(query_i64(&open_sqlite(&db), "SELECT COUNT(*) FROM users"), 1, "broken FK migration must roll back DELETE");
    assert_eq!(query_strings(&open_sqlite(&db), "SELECT name || '|' || how FROM kumi_migrations ORDER BY name"), expected_history);

    // 9. SAVEPOINT inside a SQLite migration is rejected by `kumi check` (E202).
    write(&dir, "migrations/0005_purge_users.sql", "SAVEPOINT bad_sp; RELEASE bad_sp;\n");
    let (ok, out) = kumi(&dir, &["check"]);
    assert!(!ok && out.contains("error[E202]") && out.contains("BEGIN, COMMIT and ROLLBACK are not allowed"), "expected E202 for SAVEPOINT:\n{out}");

    // 10. `[db] migrations = "external"` refuses `kumi migrate new` and `kumi migrate baseline` without creating `migrations/`.
    let ext = tmp("wal-migration-external");
    write(&ext, "kumi.toml", "name = \"ext\"\n[db]\nmigrations = \"external\"\n");
    write(&ext, "schema.sql", "CREATE TABLE t (id INTEGER PRIMARY KEY);\n");
    let (ok, out) = kumi(&ext, &["migrate", "new", "init"]);
    assert!(!ok && out.contains("migrations = \"external\""), "{out}");
    assert!(!ext.join("migrations").exists(), "external mode must not create migrations/");
    let (ok, out) = kumi(&ext, &["migrate", "baseline", ext.join("schema.sql").to_str().unwrap()]);
    assert!(!ok && out.contains("migrations = \"external\""), "{out}");
    let (ok, out) = kumi(&ext, &["migrate", "status"]);
    assert!(ok && out.contains("migrations = \"external\""), "{out}");

    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&ext);
}
