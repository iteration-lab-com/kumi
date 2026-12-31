//! Live pages pushed by the thread of the connection that changed them, against a running
//! server: writers at once on one page and on many, a watcher whose socket is full, and a
//! group that grows past the size a connection pushes itself and shrinks again.
//!
//! The app is written here by hand and served by this test binary (`serve_boards`). Its
//! pages count their renders by the kind of thread they ran on, which is how a test tells
//! who pushed: a connection's thread or the streamer.
use crate::tmpkit;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

mod boards {
    use kumi_rt::db::Val;
    use kumi_rt::http::{Req, Resp};
    use kumi_rt::run::{Actor, Env};
    use kumi_rt::server::{App, Handled, Route, Seg};
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// Renders of a live page for a stream, by the thread they ran on.
    static BY_CONNECTION: AtomicUsize = AtomicUsize::new(0);
    static BY_STREAMER: AtomicUsize = AtomicUsize::new(0);

    fn done(status: u16, body: String, code: Option<&'static str>) -> Handled {
        let resp = if body.starts_with('<') { Resp::html(status, body) } else { Resp::json(status, body) };
        Handled { resp, session: None, cookies: Vec::new(), queued: false, code }
    }

    fn board_of(req: &Req) -> i64 {
        req.params.iter().find(|(k, _)| *k == "board").and_then(|(_, v)| v.parse().ok()).unwrap_or(0)
    }

    fn count(env: &mut Env, board: i64) -> Option<i64> {
        let read = (|| {
            env.conn.begin(false)?;
            let rows = env.conn.query("SELECT COUNT(*) FROM cards WHERE board = ?1", &[Val::Int(board)])?;
            env.conn.commit()?;
            Ok::<_, kumi_rt::db::DbError>(rows)
        })();
        match read.as_deref() {
            Ok([row]) => match row[0] {
                Val::Int(n) => Some(n),
                _ => None,
            },
            _ => {
                let _ = env.conn.rollback();
                None
            }
        }
    }

    fn counted(req: &Req) {
        // A render for a stream, not a page load.
        if req.header("accept").is_some_and(|a| a.contains("text/event-stream")) {
            let streamer = std::thread::current().name().is_some_and(|n| n == "kumi-live");
            if streamer { &BY_STREAMER } else { &BY_CONNECTION }.fetch_add(1, Ordering::SeqCst);
        }
    }

    /// A board: how many cards it has, and enough around it for a change to be a patch.
    fn show(env: &mut Env, req: &Req, _actor: Option<Actor>) -> Handled {
        let board = board_of(req);
        counted(req);
        match count(env, board) {
            Some(n) => {
                let rows: String = (0..20).map(|i| format!("<li>row {i}</li>\n")).collect();
                done(200, format!("<main data-live>\n<h1>board {board}</h1>\n<p>Cards({n})</p>\n<ul>\n{rows}</ul>\n</main>\n"), None)
            }
            None => done(500, "{\"error\":\"internal\"}".into(), Some("internal")),
        }
    }

    /// The same board as half a megabyte that is different after every card: every push is
    /// the whole page, and a client that does not read fills its socket in a few of them.
    fn large(env: &mut Env, req: &Req, _actor: Option<Actor>) -> Handled {
        let board = board_of(req);
        counted(req);
        match count(env, board) {
            Some(n) => {
                let fill = char::from(b'a' + (n % 26) as u8).to_string().repeat(63);
                let lines: String = (0..8192).map(|_| format!("{fill}\n")).collect();
                done(200, format!("<main data-live>\n<p>Cards({n})</p>\n{lines}<p>End({n})</p>\n</main>\n"), None)
            }
            None => done(500, "{\"error\":\"internal\"}".into(), Some("internal")),
        }
    }

    /// A board whose page takes three seconds while the board has exactly three cards.
    fn slow(env: &mut Env, req: &Req, _actor: Option<Actor>) -> Handled {
        let board = board_of(req);
        counted(req);
        match count(env, board) {
            Some(n) => {
                if n == 3 {
                    std::thread::sleep(std::time::Duration::from_secs(3));
                }
                done(200, format!("<main data-live>\n<p>Cards({n})</p>\n</main>\n"), None)
            }
            None => done(500, "{\"error\":\"internal\"}".into(), Some("internal")),
        }
    }

    fn add(env: &mut Env, req: &Req, _actor: Option<Actor>) -> Handled {
        let stored = (|| {
            env.conn.begin(true)?;
            env.conn.exec("INSERT INTO cards (board) VALUES (?1)", &[Val::Int(board_of(req))])?;
            env.conn.commit()
        })();
        match stored {
            Ok(()) => done(200, "{\"added\":true}".into(), None),
            Err(_) => {
                let _ = env.conn.rollback();
                done(500, "{\"error\":\"internal\"}".into(), Some("internal"))
            }
        }
    }

    fn renders(_env: &mut Env, _req: &Req, _actor: Option<Actor>) -> Handled {
        done(200, format!("{{\"connection\":{},\"streamer\":{}}}", BY_CONNECTION.load(Ordering::SeqCst), BY_STREAMER.load(Ordering::SeqCst)), None)
    }

    fn watched(req: &Req, _actor: Option<&Actor>) -> Vec<String> {
        vec![format!("cards.board={}", board_of(req))]
    }

    const BOARD: &[Seg] = &[Seg::Lit("boards"), Seg::Param("board")];

    pub static APP: App = App {
        name: "boards",
        database: "sqlite",
        schema: "CREATE TABLE cards (id INTEGER PRIMARY KEY, board INTEGER NOT NULL);",
        migrations: &[],
        routes: &[
            Route { method: "GET", path: BOARD, script: "boards/show", actor: "public", doc: "", handle: show, live: Some(watched), shared: true },
            Route {
                method: "GET",
                path: &[Seg::Lit("large"), Seg::Param("board")],
                script: "boards/large",
                actor: "public",
                doc: "",
                handle: large,
                live: Some(watched),
                shared: true,
            },
            Route {
                method: "GET",
                path: &[Seg::Lit("slow"), Seg::Param("board")],
                script: "boards/slow",
                actor: "public",
                doc: "",
                handle: slow,
                live: Some(watched),
                shared: true,
            },
            Route {
                method: "POST",
                path: &[Seg::Lit("boards"), Seg::Param("board"), Seg::Lit("cards")],
                script: "boards/add",
                actor: "public",
                doc: "",
                handle: add,
                live: None,
                shared: false,
            },
            Route {
                method: "GET",
                path: &[Seg::Lit("renders")],
                script: "boards/renders",
                actor: "public",
                doc: "",
                handle: renders,
                live: None,
                shared: false,
            },
        ],
        jobs: &[],
        watch: &[("cards", &["board"])],
        statics: &[],
        error_page: None,
    };
}

/// Not a test of its own: the tests start this test binary again with `KUMI_BOARDS_SERVE`
/// set, and then this function is the server.
#[test]
#[ignore = "the server side of the boards app"]
fn serve_boards() {
    if std::env::var("KUMI_BOARDS_SERVE").is_ok()
        && let Err(e) = kumi_rt::server::serve(&boards::APP)
    {
        eprintln!("serve: {e}");
        std::process::exit(1);
    }
}

struct Server {
    child: Child,
    addr: String,
    db: PathBuf,
    log: PathBuf,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        for ext in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{ext}", self.db.display()));
        }
        let _ = std::fs::remove_file(&self.log);
    }
}

/// Start the boards app on a port the system picks and wait until it listens.
fn start(name: &str) -> Server {
    let db = tmpkit::own(std::env::temp_dir().join(format!("kumi-direct-{}-{name}.db", std::process::id())));
    let log = tmpkit::own(std::env::temp_dir().join(format!("kumi-direct-{}-{name}.log", std::process::id())));
    for ext in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{ext}", db.display()));
    }
    let mut cmd = Command::new(std::env::current_exe().unwrap());
    cmd.args(["--exact", "direct_push::serve_boards", "--ignored", "--nocapture"]).env("KUMI_BOARDS_SERVE", "1").env_remove("KUMI_SEED");
    cmd.env("KUMI_DEV", "1").env("KUMI_ADDR", "127.0.0.1:0").env("KUMI_DB", &db).env("KUMI_MAX_LIVE_PER_CALLER", "off");
    let mut child = cmd.stdout(Stdio::piped()).stderr(std::fs::File::create(&log).unwrap()).spawn().expect("start the app");
    let out = BufReader::new(child.stdout.take().unwrap());
    let (tx, lines) = std::sync::mpsc::channel();
    // Keeps reading so the app can keep writing to its stdout.
    std::thread::spawn(move || {
        for line in out.lines().map_while(Result::ok) {
            let _ = tx.send(line);
        }
    });
    let until = Instant::now() + Duration::from_secs(30);
    loop {
        match lines.recv_timeout(until.saturating_duration_since(Instant::now())) {
            Ok(line) if line.contains("listening on http://") => {
                let addr = line.trim().rsplit("http://").next().unwrap().to_string();
                return Server { child, addr, db, log };
            }
            Ok(_) => {}
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                panic!("the server did not start: {}", std::fs::read_to_string(&log).unwrap_or_default());
            }
        }
    }
}

impl Server {
    fn connect(&self) -> TcpStream {
        let c = TcpStream::connect(&self.addr).unwrap();
        c.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        c
    }
    /// One request on its own connection: the whole response.
    fn request(&self, method: &str, target: &str) -> String {
        let mut c = self.connect();
        c.write_all(format!("{method} {target} HTTP/1.1\r\nhost: localhost\r\nconnection: close\r\ncontent-length: 0\r\n\r\n").as_bytes()).unwrap();
        let mut all = String::new();
        let _ = c.read_to_string(&mut all);
        all
    }
    fn page(&self, target: &str) -> String {
        let all = self.request("GET", target);
        assert!(all.starts_with("HTTP/1.1 200"), "{target}: {all}");
        all.split_once("\r\n\r\n").unwrap().1.to_string()
    }
    fn add(&self, board: usize) {
        let all = self.request("POST", &format!("/boards/{board}/cards"));
        assert!(all.starts_with("HTTP/1.1 200"), "{all}");
    }
    /// Open a live page as a stream; the line that says it is open is read here.
    fn open(&self, target: &str) -> Watcher {
        let mut c = self.connect();
        c.write_all(format!("GET {target} HTTP/1.1\r\nhost: localhost\r\naccept: text/event-stream\r\n\r\n").as_bytes()).unwrap();
        let mut w = Watcher { sock: c, buf: Vec::new(), page: String::new(), events: 0 };
        let head = w.until(b": open\n\n", Duration::from_secs(20)).expect("the stream opens");
        assert!(head.starts_with("HTTP/1.1 200 OK") && head.contains("text/event-stream"), "{target}: {head}");
        w
    }
    /// Renders for streams so far: (on a connection's thread, on the streamer's threads).
    fn renders(&self) -> (i64, i64) {
        let all = self.request("GET", "/renders");
        let num = |key: &str| -> i64 {
            let rest = all.split(&format!("\"{key}\":")).nth(1).unwrap_or_else(|| panic!("{all}"));
            rest.split(|c: char| !c.is_ascii_digit()).next().unwrap().parse().unwrap()
        };
        (num("connection"), num("streamer"))
    }
    /// Wait until the streamer has taken over every stream opened so far and they are in
    /// their groups: a stream that is still on its way in is the streamer's to push to.
    fn settled(&self) {
        std::thread::sleep(Duration::from_millis(300));
    }
}

/// One open stream and the page it holds, kept as the bundled client keeps it.
struct Watcher {
    sock: TcpStream,
    buf: Vec<u8>,
    page: String,
    events: usize,
}

impl Watcher {
    /// Everything up to and including `needle`, or `None` when it has not come within `wait`.
    fn until(&mut self, needle: &[u8], wait: Duration) -> Option<String> {
        let until = Instant::now() + wait;
        let mut chunk = vec![0u8; 256 * 1024];
        loop {
            if let Some(at) = self.buf.windows(needle.len()).position(|w| w == needle) {
                let taken: Vec<u8> = self.buf.drain(..at + needle.len()).collect();
                return Some(String::from_utf8(taken).expect("a stream is text"));
            }
            let left = until.checked_duration_since(Instant::now()).filter(|d| !d.is_zero())?;
            self.sock.set_read_timeout(Some(left)).unwrap();
            match self.sock.read(&mut chunk) {
                Ok(0) | Err(_) => return None,
                Ok(n) => self.buf.extend_from_slice(&chunk[..n]),
            }
        }
    }

    /// The next push, applied to the page this stream holds. `None` when nothing came.
    fn next(&mut self, wait: Duration) -> Option<()> {
        let event = self.until(b"\n\n", wait)?;
        if event.starts_with(": ping") {
            return self.next(wait);
        }
        let (kind, body) = event.split_once('\n').unwrap();
        let data: Vec<&str> =
            body.trim_end_matches('\n').split('\n').map(|l| l.strip_prefix("data: ").unwrap_or_else(|| panic!("{l:?} in {event:?}"))).collect();
        let data = data.join("\n");
        match kind {
            "event: html" => self.page = data,
            "event: patch" => {
                assert!(self.events > 0, "a patch before any page: {event:?}");
                self.page = apply_patch(&self.page, &data);
            }
            other => panic!("{other:?} in {event:?}"),
        }
        self.events += 1;
        Some(())
    }

    fn cards(&self) -> i64 {
        number(&self.page, "Cards(")
    }

    /// Read pushes until the page shows `total` cards. The count never goes down on the way.
    fn follow_to(&mut self, total: i64, who: &str) {
        let mut seen = if self.events == 0 { 0 } else { self.cards() };
        while seen < total {
            assert!(self.next(Duration::from_secs(10)).is_some(), "{who} was left at {seen} of {total} cards after {} pushes", self.events);
            let now = self.cards();
            assert!(now >= seen && now <= total, "{who} went from {seen} cards to {now}");
            seen = now;
        }
    }

    fn quiet(&mut self) -> bool {
        self.buf.is_empty() && self.until(b"\n\n", Duration::from_millis(30)).is_none()
    }
}

fn number(page: &str, after: &str) -> i64 {
    page.split(after)
        .nth(1)
        .and_then(|rest| rest.split(')').next())
        .and_then(|n| n.parse().ok())
        .unwrap_or_else(|| panic!("no {after} in {:?}", &page[..page.len().min(200)]))
}

/// What the client script does with the data of a `patch` event.
fn apply_patch(page: &str, data: &str) -> String {
    let (old, d): (Vec<u16>, Vec<u16>) = (page.encode_utf16().collect(), data.encode_utf16().collect());
    let (mut out, mut kept, mut x) = (Vec::new(), 0, 0);
    while x < d.len() {
        let y = x + d[x..].iter().position(|c| *c == 10).unwrap();
        let n: Vec<usize> = String::from_utf16(&d[x..y]).unwrap().split(' ').map(|n| n.parse().unwrap()).collect();
        out.extend_from_slice(&old[kept..n[0]]);
        out.extend_from_slice(&d[y + 1..y + 1 + n[2]]);
        kept = n[0] + n[1];
        x = y + n[2] + 2;
    }
    out.extend_from_slice(&old[kept..]);
    String::from_utf16(&out).unwrap()
}

/// `writers` connections, each adding `each` cards as fast as it is answered, to the boards
/// `board(writer, nth)` names. Returns the longest any request took.
fn write_at_once(s: &Server, writers: usize, each: usize, board: fn(usize, usize) -> usize) -> Duration {
    let threads: Vec<_> = (0..writers)
        .map(|w| {
            let mut c = s.connect();
            std::thread::spawn(move || {
                let mut longest = Duration::ZERO;
                let mut got = Vec::new();
                let mut chunk = [0u8; 4096];
                for nth in 0..each {
                    let t = Instant::now();
                    c.write_all(format!("POST /boards/{}/cards HTTP/1.1\r\nhost: localhost\r\ncontent-length: 0\r\n\r\n", board(w, nth)).as_bytes()).unwrap();
                    got.clear();
                    while !got.ends_with(b"{\"added\":true}") {
                        let n = c.read(&mut chunk).unwrap();
                        assert!(n > 0, "the server closed a writer's connection");
                        got.extend_from_slice(&chunk[..n]);
                    }
                    assert!(got.starts_with(b"HTTP/1.1 200"));
                    longest = longest.max(t.elapsed());
                }
                longest
            })
        })
        .collect();
    threads.into_iter().map(|t| t.join().unwrap()).max().unwrap()
}

#[test]
fn writers_at_once_on_one_board_push_it_themselves_and_no_watcher_goes_back() {
    let s = start("one");
    let mut watchers: Vec<Watcher> = (0..6).map(|_| s.open("/boards/1")).collect();
    let mut elsewhere = s.open("/boards/2");
    s.settled();
    let (by_connection, by_streamer) = s.renders();
    assert_eq!((by_connection, by_streamer), (7, 0), "each stream ran its page once to be let in");
    const WRITERS: usize = 8;
    const EACH: usize = 40;
    write_at_once(&s, WRITERS, EACH, |_, _| 1);
    let total = (WRITERS * EACH) as i64;
    let loaded = s.page("/boards/1");
    assert_eq!(number(&loaded, "Cards("), total);
    for (i, w) in watchers.iter_mut().enumerate() {
        // The first push is a page, every later one a patch against what the stream holds
        // (`Watcher::next` applies it), the count never goes down, and the last state is
        // what a page load returns.
        w.follow_to(total, &format!("watcher {i}"));
        assert!(w.events as i64 <= total, "at most one push per write");
        assert_eq!(w.page, loaded, "watcher {i}");
        assert!(w.quiet(), "nothing after the last state");
    }
    // Every write rendered the board at most once, and it was the writers' own threads
    // that did it: the streamer renders a board of six watchers only when it happens to
    // look in the moment between a commit and its push.
    let (after_connection, after_streamer) = s.renders();
    let (connection, streamer) = (after_connection - by_connection, after_streamer - by_streamer);
    assert!(connection + streamer <= total && connection >= 1, "{connection} + {streamer} renders for {total} writes");
    assert!(connection > streamer * 4, "the writers push a small group themselves: {connection} renders on their threads, {streamer} on the streamer's");
    // A board nobody wrote to was not pushed.
    assert!(elsewhere.quiet() && elsewhere.events == 0);
}

#[test]
fn writers_at_once_on_many_boards_reach_the_watchers_of_each() {
    let s = start("many");
    const BOARDS: usize = 12;
    const WRITERS: usize = 8;
    const EACH: usize = 60;
    // Three watchers a board, opened in turn so that the groups form interleaved.
    let mut watchers: Vec<(usize, Watcher)> = (0..3 * BOARDS).map(|i| (1 + i % BOARDS, s.open(&format!("/boards/{}", 1 + i % BOARDS)))).collect();
    s.settled();
    let (by_connection, by_streamer) = s.renders();
    // Every writer goes round the boards from a place of its own: writers meet on a board
    // all the time, and every board gets the same number of cards.
    write_at_once(&s, WRITERS, EACH, |writer, nth| 1 + (writer * 5 + nth) % BOARDS);
    let total = (WRITERS * EACH / BOARDS) as i64;
    for (board, w) in &mut watchers {
        w.follow_to(total, &format!("a watcher of board {board}"));
        assert_eq!(w.page, s.page(&format!("/boards/{board}")), "board {board}");
        assert!(w.events as i64 <= total, "a board is pushed for its own cards only: {} pushes for {total} cards", w.events);
        assert!(w.quiet(), "nothing after the last state");
    }
    let (after_connection, after_streamer) = s.renders();
    let (connection, streamer) = (after_connection - by_connection, after_streamer - by_streamer);
    assert!(connection + streamer <= (WRITERS * EACH) as i64, "one render per write at most: {connection} + {streamer}");
    assert!(connection > streamer * 4, "{connection} renders on the writers' threads, {streamer} on the streamer's");
}

#[test]
fn a_watcher_that_does_not_read_holds_no_writer_and_gets_the_latest_page_when_it_does() {
    let s = start("full");
    // Two watchers of a page of half a megabyte that is new after every card. One reads.
    let mut stalled = s.open("/large/1");
    let mut reader = s.open("/large/1");
    s.settled();
    const CARDS: i64 = 48;
    let mut longest = Duration::ZERO;
    let began = Instant::now();
    for n in 1..=CARDS {
        let t = Instant::now();
        s.add(1);
        longest = longest.max(t.elapsed());
        // The one that reads has every state, in order, while the other's socket fills.
        reader.follow_to(n, "the watcher that reads");
    }
    // 24 megabytes were queued for a socket that took a fraction of them. No writer waited
    // for it: a request is answered and its push made in the time the page takes to render.
    assert!(longest < Duration::from_secs(2), "the slowest write took {longest:?}");
    assert!(began.elapsed() < Duration::from_secs(30), "{CARDS} writes took {:?}", began.elapsed());
    // When it reads at last: whole pages, each intact, never an older one after a newer,
    // and the last is the latest. It was not sent every page it missed.
    let mut seen = 0;
    while seen < CARDS {
        assert!(stalled.next(Duration::from_secs(20)).is_some(), "the stalled watcher was left at {seen} of {CARDS} after {} pushes", stalled.events);
        let now = stalled.cards();
        assert_eq!(number(&stalled.page, "End("), now, "a page arrives whole");
        assert!(now > seen, "{seen} then {now}");
        seen = now;
    }
    assert!((stalled.events as i64) < CARDS, "a slow client gets the latest page, not every page it missed: {} pushes", stalled.events);
    assert_eq!(stalled.page, s.page("/large/1"));
    assert_eq!(reader.page, stalled.page);
}

#[test]
fn a_group_that_grows_past_what_a_writer_pushes_goes_to_the_streamer_and_comes_back() {
    let s = start("grows");
    // Thirty watchers: the writer pushes them itself.
    let mut watchers: Vec<Watcher> = (0..30).map(|_| s.open("/boards/1")).collect();
    s.settled();
    let mut total = 0;
    let mut write = |s: &Server, n: i64| -> (i64, i64) {
        let before = s.renders();
        for _ in 0..n {
            s.add(1);
        }
        total += n;
        // The pushes of a write left to the streamer may still be on their way.
        std::thread::sleep(Duration::from_millis(200));
        let after = s.renders();
        (after.0 - before.0, after.1 - before.1)
    };
    // (The streamer renders such a group only when it happens to look in the moment between
    // a commit and its push; it looks about once a second.)
    let by_writers = |(connection, streamer): (i64, i64)| connection + streamer == 5 && streamer <= 1;
    let first = write(&s, 5);
    assert!(by_writers(first), "a group of thirty is pushed by the writer's thread: {first:?}");
    // Five more make thirty-five: the same group, now the streamer's. The streams that
    // were there go on with patches against what they hold; the new ones get a page first.
    watchers.extend((0..5).map(|_| s.open("/boards/1")));
    s.settled();
    let opened = s.renders();
    assert_eq!(write(&s, 5), (0, 5), "a group of thirty-five is pushed by the streamer");
    for (i, w) in watchers.iter_mut().enumerate() {
        w.follow_to(10, &format!("watcher {i}"));
        assert_eq!(w.events, if i < 30 { 10 } else { 5 }, "watcher {i}: one push per write, a page first and patches after");
    }
    assert_eq!(s.renders(), (opened.0, opened.1 + 5));
    // Ten leave. The streamer notices within its sweep, and the writers push again.
    watchers.truncate(25);
    std::thread::sleep(Duration::from_millis(2200));
    let again = write(&s, 5);
    assert!(by_writers(again), "a group of twenty-five is pushed by the writer's thread again: {again:?}");
    let loaded = s.page("/boards/1");
    for (i, w) in watchers.iter_mut().enumerate() {
        w.follow_to(15, &format!("watcher {i}"));
        assert_eq!((w.events, &w.page), (15, &loaded), "watcher {i}");
        assert!(w.quiet());
    }
}

/// One card added over a connection that stays open. Returns how long the answer took.
fn add_on(c: &mut TcpStream, board: usize) -> Duration {
    let t = Instant::now();
    c.write_all(format!("POST /boards/{board}/cards HTTP/1.1\r\nhost: localhost\r\ncontent-length: 0\r\n\r\n").as_bytes()).unwrap();
    let (mut got, mut chunk) = (Vec::new(), [0u8; 4096]);
    while !got.ends_with(b"{\"added\":true}") {
        let n = c.read(&mut chunk).unwrap();
        assert!(n > 0, "the server closed a writer's connection");
        got.extend_from_slice(&chunk[..n]);
    }
    assert!(got.starts_with(b"HTTP/1.1 200"));
    t.elapsed()
}

#[test]
fn a_page_that_hangs_holds_the_connection_that_changed_it_and_no_other_writer() {
    let s = start("hang");
    let mut slow: Vec<Watcher> = (0..2).map(|_| s.open("/slow/5")).collect();
    let mut other = s.open("/boards/6");
    s.settled();
    let (mut a, mut b, mut c) = (s.connect(), s.connect(), s.connect());
    add_on(&mut a, 5);
    add_on(&mut a, 5);
    for w in &mut slow {
        w.follow_to(2, "a watcher of the slow page");
    }
    // The third card: the answer comes at once, and then this connection's thread renders
    // the page, which now takes three seconds.
    let began = Instant::now();
    assert!(add_on(&mut a, 5) < Duration::from_millis(500), "the response never waits for the push");
    std::thread::sleep(Duration::from_millis(100));
    // Another connection changes the same page twice. It waits for the page's group for a
    // moment, leaves the push to the streamer, and is answered both times long before the
    // render is back.
    let first = add_on(&mut b, 5);
    let second = add_on(&mut b, 5);
    assert!(first < Duration::from_millis(500) && second < Duration::from_millis(1000), "the other writer's requests took {first:?} and {second:?}");
    // And a page that has nothing to do with it is pushed by whoever changes it, as always.
    add_on(&mut c, 6);
    assert!(other.next(Duration::from_millis(1000)).is_some() && other.cards() == 1, "another board's push waited for the page that hangs");
    assert!(began.elapsed() < Duration::from_millis(2500), "all of that happened while the render slept: {:?}", began.elapsed());
    // When the render is back, its page goes out, then the page with everything since:
    // in order, and nothing lost.
    for w in &mut slow {
        w.follow_to(5, "a watcher of the slow page");
        assert_eq!(w.page, s.page("/slow/5"));
        assert!(w.quiet());
    }
    // The connection that was held answers again.
    assert!(add_on(&mut a, 5) < Duration::from_millis(1000));
    for w in &mut slow {
        w.follow_to(6, "a watcher of the slow page");
    }
}
