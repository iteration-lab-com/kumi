//! The connection layer: accept sockets, read HTTP/1.1 requests, write responses, push
//! server-sent events and WebSocket frames. What a request means is decided in `server::respond`.
//!
//! - Non-blocking `mio` worker threads own accepted HTTP/1.1 keep-alive connections and run
//!   requests behind the concurrency gate (`KUMI_CONCURRENCY`), so thousands of idle sockets
//!   do not require thousands of threads or database connections.
//! - One reaper thread enforces every deadline by shutting the socket of a connection that is
//!   over time, and makes room near the connection limit by closing the longest-idle ones.
//! - The reaper also bounds how long a script may run. It cannot stop a thread, so at the
//!   deadline it abandons the call: the client is answered, the slot is given to the next in
//!   line, and the call's database connection refuses everything from then on.
//! - Live pages (SSE/WebSocket) are handled off the request worker pool by the live streamer
//!   thread holds every stream, renders a page again when its topics change, and writes
//!   without blocking. Streams have a budget of their own, a limit per caller and a lifetime.
use crate::db::Dialect;
use crate::gate::Gate;
use crate::http::{self, Chunked, Framing, Req, Resp};
use crate::server::{
    self, Answer, BatchAnswer, CAP_ALL, CAP_FILES, CAP_LIVE, CAP_RATELIMIT, CAP_WORKER, FastWriteTicket, LIVE_WAKE, LiveRun, Overdue, SCRIPT_STACK, Shared,
    Watch,
};
use mio::Interest;
use std::collections::{HashMap, VecDeque};
use std::io::{self, ErrorKind, IoSlice, Read, Write};
use std::net::{IpAddr, Shutdown, TcpListener, TcpStream};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// The request line and headers share this budget.
const HEAD_LIMIT: usize = 64 * 1024;
/// A request head must be complete this long after its first byte.
const HEAD_TIME: Duration = Duration::from_secs(10);
/// A response must be written, and a stalled live stream must move, within this.
const WRITE_TIME: Duration = Duration::from_secs(30);
/// The longest a request waits in line for a free slot before it is answered 503.
const QUEUE_TIME: Duration = Duration::from_secs(10);
/// How much later than the last moment a write can still be running its client is answered
/// 504: a script past its time is looked for only every quarter of a second.
const WRITE_ANSWER_AFTER: Duration = Duration::from_secs(1);
const RAN_TOO_LONG: &str = "This took too long and was stopped. Nothing was saved.";
/// A connection that has been idle this long may be closed to make room for another. Not
/// sooner: one that connected a moment ago, or is between two requests, is about to send.
const SPARE_AFTER: Duration = Duration::from_secs(1);
/// A live stream with nothing to say gets a comment line this often, so proxies keep it open.
/// That is also the moment its socket is looked at: a client that left without anything
/// being written to it is found then, so within this long plus one `SWEEP_EVERY`.
const PING_EVERY: Duration = Duration::from_secs(20);
/// How often the streamer looks which streams are due: for a ping, for their end, and, when
/// someone was refused for want of room, every one of them for clients that went away.
const SWEEP_EVERY: Duration = Duration::from_secs(1);
/// For this long after something was written to a stream, the sweeps look at its socket: a
/// client that leaves a page that is being pushed is dropped within a sweep, where a silent
/// one waits for its ping. A group's size is what decides who pushes it (`DIRECT_MOST`), so
/// a group that shrank is known to have shrunk while it is still in use. Two sweeps, so that
/// one comes after the client left whenever it left within a second of the write. It costs a
/// read per stream and sweep on pages that change, which is at most what their pushes cost.
const LOOK_AFTER_WRITE: Duration = Duration::from_secs(2);
/// How often the keys that live streams were opened with are asked about again.
const KEY_CHECK_EVERY: Duration = Duration::from_secs(3);
/// The longest pause between two rounds of pushes. After a round that took longer than
/// `FREE_ROUND` the streamer pauses for as long as it took beyond that, up to this: what
/// changes meanwhile goes out as one push, and an expensive round leaves the cores to the
/// requests for about as long as it used them. A cheap round is followed at once by the next.
const PUSH_GAP: Duration = Duration::from_millis(5);
const FREE_ROUND: Duration = Duration::from_millis(1);
/// From this many pages to render, or frames to write, in one round, the streamer's helper
/// threads share the work. Below it, starting them costs more than they save: a render is
/// about a tenth of a millisecond and a write to a socket about a hundredth.
const SHARE_RENDERS: usize = 4;
/// A connection's thread pushes the pages its own write changed itself when each is watched
/// by at most this many streams (`Net::push_own`): a write to a socket was measured at about
/// 16 microseconds, so this many are half a millisecond of the writer's time. Larger groups
/// are the streamer's, which has helpers for them.
const DIRECT_MOST: usize = 32;
const SHARE_WRITES: usize = 64;
/// How many streams a thread takes at a time when several write.
const WRITE_PART: usize = 32;
/// Bodies up to this size are sent in the same write as the head.
const INLINE_BODY: usize = 16 * 1024;
/// The longest the streamer renders without looking at anything else. One change can make
/// thousands of different pages due; they are rendered in slices of this, and between slices
/// frames are written, clients that left are noticed, and newer changes are taken in.
const RENDER_SLICE: Duration = Duration::from_millis(20);
/// With few descriptors, ordinary connections keep at least this many before live pages get any.
const CONNECTION_FLOOR: usize = 32;

const CONTINUE: &[u8] = b"HTTP/1.1 100 Continue\r\n\r\n";
/// The head of a live stream and its first line, a comment. Some HTTP clients report a
/// response only when its first body byte arrives: with the comment they learn at once that
/// the stream is open (and subscribed), not when the first change or the first ping comes.
const LIVE_HEAD: &[u8] = b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncache-control: no-cache\r\nx-accel-buffering: no\r\nx-content-type-options: nosniff\r\n\r\n: open\n\n";

/// What the connection layer allows, from the environment.
pub struct Limits {
    /// `KUMI_MAX_CONNECTIONS`: connections that may send requests, each on a thread.
    pub max_connections: usize,
    /// `KUMI_MAX_LIVE`: open live-page streams.
    pub max_live: usize,
    /// `KUMI_CONCURRENCY`: requests running at once.
    pub concurrency: usize,
    /// `KUMI_IDLE_TIMEOUT` (seconds): how long a connection may sit between requests.
    pub idle: Duration,
    /// `KUMI_REQUEST_TIMEOUT` (seconds): how long a whole request, body included, may take to arrive.
    pub request: Duration,
    /// `KUMI_RUN_TIMEOUT` (seconds): how long a script may run before its call is abandoned.
    pub run: Duration,
    /// `KUMI_LIVE_LIFETIME` (seconds): how long a live stream stays open before the server
    /// closes it and the client opens it again.
    pub live_lifetime: Duration,
    /// `KUMI_MAX_LIVE_PER_CALLER`: open live streams per signed-in actor, and per client
    /// address for callers who are not signed in. `None` (`off`): no such limit.
    pub live_per_caller: Option<usize>,
    /// `KUMI_LIVE_THREADS`: threads that render and write live pages when a round is too
    /// much for one.
    pub live_threads: usize,
    /// `KUMI_LIVE_MEMORY` (megabytes): how much rendered page text the streamer keeps so
    /// that the next push can be a patch. Beyond it, pushes are whole pages.
    pub live_memory: usize,
    /// `KUMI_SHUTDOWN_TIMEOUT` (seconds): how long a server waits for in-flight requests to
    /// finish after `SIGTERM` or `SIGINT` before exiting.
    pub shutdown_timeout: Duration,
}

impl Limits {
    pub fn from_env() -> Limits {
        Self::from_env_for("postgres")
    }
    pub fn from_env_for(database: &str) -> Limits {
        // A function and not a closure, which would be here once for each of the settings below.
        #[inline(never)]
        fn num(name: &str, default: usize) -> usize {
            std::env::var(name).ok().and_then(|v| v.parse().ok()).filter(|n| *n > 0).unwrap_or(default)
        }
        let cpus = crate::cpus::usable();
        // SQLite reads run in-process with no network I/O wait: matching concurrency to CPUs avoids
        // oversubscribing cores, duplicating SQLite page caches, or adding a second gate per query.
        // Postgres waits on network I/O, so more slots keep cores fed while queries are in flight.
        let default_concurrency = if database == "sqlite" { cpus.clamp(4, 32) } else { (cpus * 4).clamp(8, 64) };
        Limits {
            max_connections: num("KUMI_MAX_CONNECTIONS", 2048),
            // An open stream costs a descriptor, about 1 kB here and about 2 kB of socket
            // memory in the kernel (measured with 20,000 open): this many are about 300 MB.
            // The open-file limit usually bounds the number long before (`split`).
            max_live: num("KUMI_MAX_LIVE", 100_000),
            concurrency: num("KUMI_CONCURRENCY", default_concurrency),
            idle: Duration::from_secs(num("KUMI_IDLE_TIMEOUT", 75) as u64),
            request: Duration::from_secs(num("KUMI_REQUEST_TIMEOUT", 30) as u64),
            run: Duration::from_secs(num("KUMI_RUN_TIMEOUT", 30) as u64),
            live_lifetime: Duration::from_secs(num("KUMI_LIVE_LIFETIME", 600) as u64),
            live_per_caller: match std::env::var("KUMI_MAX_LIVE_PER_CALLER").as_deref() {
                Ok("off" | "0") => None,
                _ => Some(num("KUMI_MAX_LIVE_PER_CALLER", 64)),
            },
            live_threads: num("KUMI_LIVE_THREADS", cpus.min(4)),
            live_memory: num("KUMI_LIVE_MEMORY", 64) << 20,
            shutdown_timeout: Duration::from_secs(num("KUMI_SHUTDOWN_TIMEOUT", 15) as u64),
        }
    }
}

/// Divide the client sockets the process may hold between connections and live streams, so
/// that neither can take the other's. With room for both, both get what they ask for. With
/// less, live streams get a quarter and connections the rest, but connections are not pushed
/// below `CONNECTION_FLOOR` to make room for streams.
fn split(budget: usize, connections: usize, live: usize) -> (usize, usize) {
    if connections.saturating_add(live) <= budget {
        return (connections, live);
    }
    let floor = connections.min(budget).min(CONNECTION_FLOOR);
    let connections = connections.min(budget - live.min(budget / 4)).max(floor);
    (connections, live.min(budget - connections))
}

/// The soft limit on open files. `None`: unknown or unlimited.
fn open_file_limit() -> Option<usize> {
    // Linux says in a file.
    if let Ok(text) = std::fs::read_to_string("/proc/self/limits") {
        return text.lines().find(|l| l.starts_with("Max open files"))?.split_whitespace().nth(3)?.parse().ok();
    }
    open_file_limit_without_proc()
}

/// A Linux without `/proc` does not say: the limit a process there is started with.
#[cfg(target_os = "linux")]
fn open_file_limit_without_proc() -> Option<usize> {
    Some(1024)
}

/// Elsewhere (macOS, the BSDs) the limit is only to be had from a system call, which the
/// standard library does not offer. A child inherits it, so a shell can print it, once,
/// at start. On macOS this matters most: a process there gets 256 files unless told otherwise.
#[cfg(not(target_os = "linux"))]
fn open_file_limit_without_proc() -> Option<usize> {
    let out =
        std::process::Command::new("sh").arg("-c").arg("ulimit -n").stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null()).output().ok()?;
    parse_ulimit(&String::from_utf8_lossy(&out.stdout))
}

/// What `ulimit -n` printed: a number, or `unlimited`.
#[cfg(any(not(target_os = "linux"), test))]
fn parse_ulimit(text: &str) -> Option<usize> {
    text.trim().parse().ok()
}

/// Connections idle since this moment or earlier (milliseconds since start) have been idle
/// long enough to be closed for a new one. `None`: the server is too young to have any.
fn spare_before(now_ms: u64) -> Option<u64> {
    now_ms.checked_sub(SPARE_AFTER.as_millis() as u64)
}

// A connection's state is one word, phase and the time the phase began, so the reaper can
// decide and act in a single compare-and-swap without racing the connection's own thread.
const IDLE: u64 = 0;
const HEAD: u64 = 1;
const BODY: u64 = 2;
const RUN: u64 = 3;
const WRITE: u64 = 4;
/// Told to close: its socket was shut and it no longer counts against the limit.
const EVICTED: u64 = 5;
/// The request took too long to arrive: the thread answers 408 and closes.
const TIMED_OUT: u64 = 6;

fn pack(phase: u64, since_ms: u64) -> u64 {
    since_ms << 3 | phase
}
fn phase(word: u64) -> u64 {
    word & 7
}
fn since(word: u64) -> u64 {
    word >> 3
}

struct Entry {
    sock: TcpStream,
    state: AtomicU64,
    /// True while this entry holds a slot on `Net::gate` that `abandoned()` must release.
    held_gate: AtomicBool,
    /// The script call this connection's thread is running, for the run deadline.
    watch: Watch,
    /// The render of a live page this connection's thread is running after its own write
    /// (`Net::push_own`), or a WebSocket subscription query (`ws::serve_admitted`), for the same
    /// deadline. Checked against `mono_ms()`; an abandoned call is logged and its DB
    /// connection is stopped without writing raw HTTP onto the socket.
    push_watch: Watch,
}

impl Entry {
    /// Move to a new phase from the state this thread last saw. False when the reaper changed
    /// the state in between; `word` then holds what it is now.
    fn to(&self, word: &mut u64, phase: u64, since_ms: u64) -> bool {
        let new = pack(phase, since_ms);
        match self.state.compare_exchange(*word, new, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => {
                *word = new;
                true
            }
            Err(now) => {
                *word = now;
                false
            }
        }
    }
}

const WAKE_TOKEN: mio::Token = mio::Token(0);

struct Incoming {
    sock: TcpStream,
    peer: Option<IpAddr>,
}

struct WriteJob {
    worker: Arc<WorkerHandle>,
    tok_id: usize,
    conn_gen: u64,
    req: Box<Req>,
    head: http::HeadMeta,
    head_only: bool,
    peer: Option<IpAddr>,
    ticket: FastWriteTicket,
    now_ms: i64,
    fast_now: u64,
}

impl WriteJob {
    /// The job with its answer, for the worker that owns the connection.
    fn done(self, resp: Resp) -> (Arc<WorkerHandle>, WriteDone) {
        let WriteJob { worker, tok_id, conn_gen, req, head, head_only, now_ms, .. } = self;
        (worker, WriteDone { tok_id, conn_gen, req, head, head_only, now_ms, resp })
    }
    /// What the client of a write is told whose script ran past its time. Nobody else tells
    /// it: the writer is no thread of the connection's.
    fn stopped(&self, s: &Shared) -> Resp {
        self.failure(s, 504, "run_timeout", RAN_TOO_LONG)
    }
    /// The page or JSON of a failure that is the server's, not the script's.
    fn failure(&self, s: &Shared, status: u16, code: &str, msg: &str) -> Resp {
        Resp::fail_page(status, code, msg, None, self.ticket.html, self.req.header("referer"), s.app.error_page)
    }
}

/// A write that ran in the open batch: its answer counts once the batch is committed.
struct Ran {
    job: WriteJob,
    /// None for the one that broke the batch: it has no answer yet.
    resp: Option<Resp>,
    queued: bool,
    call: Option<Box<crate::calls::Call>>,
}

struct WriteDone {
    tok_id: usize,
    conn_gen: u64,
    req: Box<Req>,
    head: http::HeadMeta,
    head_only: bool,
    now_ms: i64,
    resp: Resp,
}

#[derive(Default)]
struct WriterQueue {
    running: bool,
    jobs: VecDeque<WriteJob>,
}

struct LivePermit {
    net: Arc<Net>,
    caller: Caller,
    /// Where the socket's request came from.
    addr: Option<IpAddr>,
}

fn release_caller(callers: &mut HashMap<Caller, usize>, caller: &Caller) {
    if let Some(n) = callers.get_mut(caller) {
        *n -= 1;
        if *n == 0 {
            callers.remove(caller);
        }
    }
}

impl LivePermit {
    fn reserve(net: &Arc<Net>, actor: Option<&crate::run::Actor>, peer: Option<IpAddr>, req: &Req) -> Result<Self, Resp> {
        let addr = peer.map(|ip| request_addr(ip, req));
        let caller = Caller::of(actor.map(|a| a.id), addr);
        net.reserve(&caller)?;
        Ok(Self { net: net.clone(), caller, addr })
    }

    /// Transfer the existing slot atomically. The socket already owns a global
    /// slot, and keeps its old caller until a transfer succeeds or it closes.
    fn reassign(&mut self, actor: Option<i64>) -> bool {
        let Some(limit) = self.net.lim.live_per_caller else { return true };
        let next = Caller::of(actor, self.addr);
        if next == self.caller {
            return true;
        }
        let mut callers = self.net.callers.lock().unwrap();
        if callers.get(&next).copied().unwrap_or(0) >= limit {
            return false;
        }
        *callers.entry(next.clone()).or_default() += 1;
        release_caller(&mut callers, &self.caller);
        self.caller = next;
        true
    }

    fn serve<const CAPS: u32>(mut self, sock: TcpStream, watch: &Watch, upgrade: server::WsUpgrade, id: u64) {
        // What is asked for over the socket carries no headers: the address is worked out
        // here, once, or every caller behind a proxy would share the proxy's.
        if needs_peer::<CAPS>() {
            let _ = watch.peer.set(self.addr);
        }
        crate::ws::serve_admitted::<CAPS>(
            self.net.shared.clone(),
            self.net.ws_active.clone(),
            self.net.shutting_down.clone(),
            sock,
            watch,
            upgrade,
            id,
            &mut |actor| self.reassign(actor),
        );
    }
}

impl Drop for LivePermit {
    fn drop(&mut self) {
        self.net.release(&self.caller);
    }
}

struct WorkerHandle {
    inbox: Mutex<Vec<Incoming>>,
    inbox_pending: AtomicBool,
    done_writes: Mutex<Vec<WriteDone>>,
    done_writes_pending: AtomicBool,
    waker: mio::Waker,
    watch: Watch,
    push_watch: Watch,
    running_sock: Mutex<Option<Arc<mio::net::TcpStream>>>,
    held_gate: AtomicBool,
    evict_asked: AtomicBool,
    idle_hint_ms: AtomicU64,
    active: AtomicUsize,
    abandoned: AtomicBool,
}

struct Net {
    shared: Arc<Shared>,
    lim: Limits,
    /// Sockets that connections may hold, from the open-file limit less what live streams may hold.
    fd_budget: usize,
    /// From this many connections up, responses close their connection and long-idle ones are closed.
    soft: usize,
    /// Maximum synchronous `mio` reactor worker threads (bounded by `concurrency` and `max_connections`).
    max_workers: usize,
    /// Cached `server::mono_ms()` timestamp, kept fresh by the reaper thread and connection
    /// admission so the hot request path reads a single atomic word instead of calling
    /// `Instant::now()` on every phase transition.
    coarse_now: AtomicU64,
    gate: Gate,
    /// Offloaded blocking upload threads currently active; while 0 (and no script is stuck),
    /// reactor workers are already bounded by `max_workers <= lim.concurrency` and skip `gate`.
    offloaded: AtomicUsize,
    /// Per-route mask of declared SQLite fast-write routes (indexed by `App::routes` position).
    fast_writes: Vec<bool>,
    writer_watch: Watch,
    writer_queue: Mutex<WriterQueue>,
    writer_wake: Condvar,
    workers: Mutex<Vec<Option<Arc<WorkerHandle>>>>,
    worker_rr: AtomicUsize,
    evict_lock: Mutex<()>,
    evict_done: Condvar,
    conns: Mutex<HashMap<u64, Arc<Entry>>>,
    conns_changed: Condvar,
    next_id: AtomicU64,
    /// Connections that count against the limit: registered and not told to close.
    counted: AtomicUsize,
    /// Sockets held by connections, including ones told to close whose thread has not ended.
    sockets: AtomicUsize,
    /// Open live streams per caller. The total is `Shared::live_open`.
    callers: Mutex<HashMap<Caller, usize>>,
    stream_inbox: Mutex<Vec<Stream>>,
    streamer_started: AtomicBool,
    /// A stream was refused because the server or its caller holds as many as it may: at
    /// its next sweep the streamer looks at every stream for clients that left, so that
    /// room that is there is found within a second and not when the next ping is due.
    look_at_all: AtomicBool,
    /// The renders the streamer and its helpers are running, for the run deadline.
    stream_watch: Vec<Watch>,
    /// The groups of live streams by each topic they watch: how a connection's thread finds
    /// the pages its commit changed (`push_own`). Kept by the streamer; held only to copy
    /// entries out, never together with a group's lock.
    live_topics: Mutex<HashMap<String, Vec<Arc<Cell>>>>,
    /// A connection's thread left the streamer something to finish: a frame a socket did
    /// not take, or a stream that ended.
    live_tend: AtomicBool,
    /// How many sign-outs (`Shared::sign_outs`) the streamer has acted on.
    sign_outs_done: AtomicU64,
    /// Bytes of rendered pages kept for patches.
    kept: Arc<AtomicUsize>,
    reject_room: usize,
    rejects: std::sync::OnceLock<Rejects>,
    /// Set on `SIGTERM`/`SIGINT`: stop accepting new connections, close idle sockets and drain in-flight work.
    shutting_down: Arc<AtomicBool>,
    /// Number of active multiplexed WebSocket connections (`/_kumi/ws`).
    ws_active: Arc<AtomicUsize>,
}

/// Take the server's address. Done before the database is looked at, and nothing is accepted
/// until `listen`: a client that connects while the server is still starting waits in the
/// kernel's queue for its answer instead of being refused, and a second server on the same
/// address fails here, before it has touched the database.
pub fn bind(addr: &str) -> Result<TcpListener, String> {
    let dev = std::env::var("KUMI_DEV").is_ok_and(|v| v == "1" || v == "true");
    let attempts = if dev { 20 } else { 1 };
    let mut last_err = None;
    for i in 0..attempts {
        match TcpListener::bind(addr) {
            Ok(l) => return Ok(l),
            Err(e) if e.kind() == std::io::ErrorKind::AddrInUse && i + 1 < attempts => {
                last_err = Some(e);
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(e) => {
                last_err = Some(e);
                break;
            }
        }
    }
    let e = last_err.expect("bind failed");
    Err(match e.kind() {
        // The usual reason is this app's own server, still running in another terminal.
        std::io::ErrorKind::AddrInUse => format!(
            "{addr}: another server already listens on this address ({e})\n  fix: stop that server (this app's own, perhaps, still running elsewhere), or give this one another address: KUMI_ADDR=127.0.0.1:8081"
        ),
        _ => format!("{addr}: {e}"),
    })
}

/// Accept connections until the process is stopped.
pub fn listen(shared: Arc<Shared>, listener: TcpListener) -> Result<(), String> {
    listen_caps::<CAP_ALL>(shared, listener)
}

/// Accept connections with a compile-time capability bitmask (`CAP_*`) so release LTO
/// dead-strips unused subsystems (live SSE, file uploads, rate limits).
pub fn listen_caps<const CAPS: u32>(shared: Arc<Shared>, listener: TcpListener) -> Result<(), String> {
    // Asked before the address is announced: it can take a few milliseconds, and whoever
    // waits for that line should find the server accepting.
    let files = open_file_limit();
    let bound = listener.local_addr().map_err(|e| e.to_string())?;
    // Whether callers' input is written down is emitted via the structured logger so log
    // collectors get an explicit `level: "info"` rather than matching `"KUMI_RECORD=errors"`.
    crate::log::info("server", &format!("{} {}", shared.app.name, crate::calls::start_line()));
    let mut lim = Limits::from_env_for(shared.app.database);
    // Leave descriptors for the database connections, reactor pollers, the log and connections being turned away.
    let spare = files.map_or(256, |n| (lim.concurrency * 4 + 64).min(n / 2));
    let budget = files.map_or(usize::MAX, |n| n - spare);
    // Connections and live streams each get their own share, so neither can use up the other's.
    let has_live = CAPS & CAP_LIVE != 0 && shared.app.routes.iter().any(|r| r.live.is_some());
    let (connections, live) = split(budget, lim.max_connections, if has_live { lim.max_live } else { 0 });
    let raise = "raise it (ulimit -n, or LimitNOFILE in a systemd unit) for more";
    if connections < lim.max_connections {
        crate::log::warn("server", &format!("the open-file limit allows {connections} connections, not {}; {raise}", lim.max_connections));
        lim.max_connections = connections.max(1);
    }
    if has_live && live < lim.max_live {
        crate::log::warn("server", &format!("the open-file limit allows {live} open live pages, not {}; {raise}", lim.max_live));
    }
    lim.max_live = live;
    let fd_budget = budget.saturating_sub(live).max(1);
    let max_workers = lim.concurrency.min(lim.max_connections).min(spare / 8).max(1);
    let lim_live_threads = if has_live { lim.live_threads.max(1) } else { 0 };
    let fast_writes = if shared.backend.dialect() == Dialect::Sqlite { server::fast_write_mask(shared.app.routes) } else { Vec::new() };
    let boot_now = crate::server::mono_ms();
    let net = Arc::new(Net {
        soft: (lim.max_connections - lim.max_connections / 8).max(1),
        max_workers,
        gate: Gate::new(lim.concurrency),
        offloaded: AtomicUsize::new(0),
        fast_writes,
        writer_watch: Watch::default(),
        writer_queue: Mutex::new(WriterQueue::default()),
        writer_wake: Condvar::new(),
        lim,
        fd_budget,
        shared,
        coarse_now: AtomicU64::new(boot_now),
        workers: Mutex::new(vec![None; max_workers]),
        worker_rr: AtomicUsize::new(0),
        evict_lock: Mutex::new(()),
        evict_done: Condvar::new(),
        conns: Mutex::new(HashMap::new()),
        conns_changed: Condvar::new(),
        next_id: AtomicU64::new(0),
        counted: AtomicUsize::new(0),
        sockets: AtomicUsize::new(0),
        callers: Mutex::new(HashMap::new()),
        stream_inbox: Mutex::new(Vec::new()),
        streamer_started: AtomicBool::new(false),
        look_at_all: AtomicBool::new(false),
        stream_watch: (0..lim_live_threads).map(|_| Watch::default()).collect(),
        live_topics: Mutex::new(HashMap::new()),
        live_tend: AtomicBool::new(false),
        sign_outs_done: AtomicU64::new(0),
        kept: Arc::default(),
        reject_room: (spare / 4).clamp(1, 64),
        rejects: std::sync::OnceLock::new(),
        shutting_down: Arc::new(AtomicBool::new(false)),
        ws_active: Arc::new(AtomicUsize::new(0)),
    });
    let n = net.clone();
    std::thread::Builder::new().name("kumi-reaper".into()).stack_size(256 * 1024).spawn(move || n.reap()).map_err(|e| e.to_string())?;
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;
    let mut accept_poll = mio::Poll::new().map_err(|e| e.to_string())?;
    const LISTEN_TOKEN: mio::Token = mio::Token(1);
    const ACCEPT_WAKE: mio::Token = mio::Token(2);
    #[cfg(unix)]
    const STOP: mio::Token = mio::Token(3);
    let mut mio_listener = mio::net::TcpListener::from_std(listener);
    accept_poll.registry().register(&mut mio_listener, LISTEN_TOKEN, Interest::READABLE).map_err(|e| e.to_string())?;
    // Asked to stop: the signal itself wakes the loop below.
    #[cfg(unix)]
    let mut stop = crate::signals::Stop::new().ok();
    #[cfg(unix)]
    if let Some(stop) = &mut stop {
        accept_poll.registry().register(&mut stop.sock, STOP, Interest::READABLE).map_err(|e| e.to_string())?;
    }
    let desktop = crate::run::env_kumi("KUMI_DESKTOP_STDIN_WATCH").is_some_and(|v| v == "1");
    // What stops the server from another thread, made only where there is such a thread. It is
    // held here for as long as the loop below runs: a waker that is dropped as soon as it was
    // used takes its event with it, and the loop would go on sleeping.
    let stopper = if desktop || !cfg!(unix) {
        let waker = mio::Waker::new(accept_poll.registry(), ACCEPT_WAKE).map_err(|e| e.to_string())?;
        let net = net.clone();
        Some(Arc::new(move || {
            net.shutting_down.store(true, Ordering::Release);
            let _ = waker.wake();
        }))
    } else {
        None
    };
    #[cfg(not(unix))]
    if let Some(stop) = stopper.clone() {
        let _ = crate::signals::on_stop(move || stop());
    }
    if desktop && let Some(stop) = stopper.clone() {
        let _ = std::thread::Builder::new().name("kumi-stdin-watch".into()).stack_size(64 * 1024).spawn(move || {
            let mut stdin = std::io::stdin().lock();
            let mut buf = [0u8; 64];
            loop {
                match stdin.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {}
                }
            }
            stop();
        });
    }
    let mut accept_events = mio::Events::with_capacity(16);
    // A supervisor can send a stop signal as soon as it sees the address.
    // Finish registering the listener and setting up shutdown before announcing it.
    // One write, and not println!: who read the first line and closed the pipe must not take the
    // server down with the second.
    {
        let name = net.shared.app.name;
        let says = if net.shared.cfg.desktop_token.is_some() || net.shared.cfg.addr.ends_with(":0") {
            format!("{name} listening on http://{bound}\nKUMI_READY http://{bound}\n")
        } else {
            format!("{name} listening on http://{bound}\n")
        };
        let mut out = std::io::stdout().lock();
        let _ = out.write_all(says.as_bytes()).and_then(|()| out.flush());
    }
    'accept: loop {
        if net.shutting_down.load(Ordering::Acquire) {
            break;
        }
        if let Err(e) = accept_poll.poll(&mut accept_events, None) {
            if e.kind() == ErrorKind::Interrupted {
                continue;
            }
            break;
        }
        #[cfg(unix)]
        if accept_events.iter().any(|e| e.token() == STOP) {
            break;
        }
        if net.shutting_down.load(Ordering::Acquire) {
            break;
        }
        loop {
            match mio_listener.accept() {
                Ok((stream, _)) => {
                    if net.shutting_down.load(Ordering::Acquire) {
                        drop(stream);
                        break 'accept;
                    }
                    let std_sock: TcpStream = stream.into();
                    net.admit_caps::<CAPS>(std_sock);
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(e) if matches!(e.kind(), ErrorKind::ConnectionAborted | ErrorKind::ConnectionReset | ErrorKind::Interrupted) => {}
                // Out of descriptors or memory. The connection stays in the backlog, so make room
                // and give it a moment instead of spinning on the same error — do NOT break back
                // to edge-triggered epoll while unaccepted connections remain in the backlog.
                Err(_) => {
                    net.evict_longest_idle();
                    std::thread::sleep(Duration::from_millis(20));
                    if net.shutting_down.load(Ordering::Acquire) {
                        break 'accept;
                    }
                }
            }
        }
    }
    // Graceful shutdown: stop accepting new connections immediately, close idle sockets & live streams,
    // and drain in-flight HTTP requests + queued fast writes up to KUMI_SHUTDOWN_TIMEOUT.
    drop(mio_listener);
    net.shutting_down.store(true, Ordering::Release);
    net.wake_all_for_shutdown();
    let deadline = Instant::now() + net.lim.shutdown_timeout;
    let mut guard = net.conns.lock().unwrap();
    loop {
        if net.counted.load(Ordering::Acquire) == 0
            && net.offloaded.load(Ordering::Acquire) == 0
            && net.shared.live_open.load(Ordering::Acquire) == 0
            && guard.is_empty()
        {
            break;
        }
        let Some(left) = deadline.checked_duration_since(Instant::now()).filter(|d| !d.is_zero()) else {
            break;
        };
        let (ng, _) = net.conns_changed.wait_timeout(guard, left.min(Duration::from_millis(25))).unwrap();
        guard = ng;
    }
    drop(guard);
    if let Some(log) = crate::calls::recorder()
        && let Ok(mut conn) = net.shared.take()
    {
        let _ = log.flush(&mut *conn);
        net.shared.put(conn);
    }
    Ok(())
}

/// Start one of the server's threads. All of them get the stack a script may need.
fn spawn(name: &str, f: impl FnOnce() + Send + 'static) -> io::Result<()> {
    std::thread::Builder::new().name(name.into()).stack_size(SCRIPT_STACK).spawn(f).map(|_| ())
}

impl Net {
    fn now(&self) -> u64 {
        crate::server::mono_ms()
    }
    fn fast_now(&self) -> u64 {
        self.coarse_now.load(Ordering::Relaxed)
    }

    /// Give a new connection to a synchronous `mio` reactor worker, or turn it away with a 503.
    fn admit_caps<const CAPS: u32>(self: &Arc<Net>, sock: TcpStream) {
        let full = self.counted.load(Ordering::Relaxed) >= self.lim.max_connections || self.sockets.load(Ordering::Relaxed) >= self.fd_budget;
        if full && !self.evict_longest_idle() {
            return self.reject(sock);
        }
        let peer = if needs_peer::<CAPS>() { sock.peer_addr().ok().map(|a| a.ip()) } else { None };
        if sock.set_nodelay(true).is_err() || sock.set_nonblocking(true).is_err() {
            return;
        }
        let now = self.now();
        self.coarse_now.store(now, Ordering::Relaxed);
        // A worker can end between being picked and being given the connection. It says so under
        // the lock of its inbox, so a connection is never left with one that is gone.
        for _ in 0..=self.max_workers {
            let Some(worker) = self.pick_worker::<CAPS>() else { break };
            let mut inbox = worker.inbox.lock().unwrap();
            if worker.abandoned.load(Ordering::Acquire) {
                continue;
            }
            self.counted.fetch_add(1, Ordering::Relaxed);
            self.sockets.fetch_add(1, Ordering::Relaxed);
            worker.active.fetch_add(1, Ordering::Relaxed);
            inbox.push(Incoming { sock, peer });
            drop(inbox);
            worker.inbox_pending.store(true, Ordering::Release);
            let _ = worker.waker.wake();
            self.conns_changed.notify_one();
            return;
        }
        let _ = (&sock).write(&unavailable());
    }

    fn pick_worker<const CAPS: u32>(self: &Arc<Net>) -> Option<Arc<WorkerHandle>> {
        let mut workers = self.workers.lock().unwrap();
        let spawned = workers.iter().filter(|w| w.as_ref().is_some_and(|w| !w.abandoned.load(Ordering::Acquire))).count();
        let want_spawn = spawned < self.max_workers && (spawned == 0 || self.counted.load(Ordering::Relaxed) >= spawned);
        if want_spawn
            && let Some((slot_idx, slot)) = workers.iter_mut().enumerate().find(|(_, w)| w.as_ref().is_none_or(|w| w.abandoned.load(Ordering::Acquire)))
        {
            let Ok(poll) = mio::Poll::new() else { return workers.iter().flatten().find(|w| !w.abandoned.load(Ordering::Acquire)).cloned() };
            let Ok(waker) = mio::Waker::new(poll.registry(), WAKE_TOKEN) else {
                return workers.iter().flatten().find(|w| !w.abandoned.load(Ordering::Acquire)).cloned();
            };
            let handle = Arc::new(WorkerHandle {
                inbox: Mutex::new(Vec::new()),
                inbox_pending: AtomicBool::new(false),
                done_writes: Mutex::new(Vec::new()),
                done_writes_pending: AtomicBool::new(false),
                waker,
                watch: Watch::default(),
                push_watch: Watch::default(),
                running_sock: Mutex::new(None),
                held_gate: AtomicBool::new(false),
                evict_asked: AtomicBool::new(false),
                idle_hint_ms: AtomicU64::new(u64::MAX),
                active: AtomicUsize::new(0),
                abandoned: AtomicBool::new(false),
            });
            let net = self.clone();
            let wh = handle.clone();
            if spawn("kumi-io", move || reactor_worker_caps::<CAPS>(net, slot_idx, wh, poll)).is_ok() {
                *slot = Some(handle.clone());
                return Some(handle);
            }
        }
        let start = self.worker_rr.fetch_add(1, Ordering::Relaxed);
        let len = workers.len();
        let mut best: Option<(usize, Arc<WorkerHandle>)> = None;
        for i in 0..len {
            if let Some(w) = &workers[(start + i) % len]
                && !w.abandoned.load(Ordering::Acquire)
            {
                let load = w.active.load(Ordering::Relaxed);
                if best.as_ref().is_none_or(|(b, _)| load < *b) {
                    best = Some((load, w.clone()));
                    if load == 0 {
                        break;
                    }
                }
            }
        }
        best.map(|(_, w)| w)
    }

    fn reject(&self, sock: TcpStream) {
        let rejects = self.rejects.get_or_init(|| {
            let queue = Arc::new(RejectQueue::default());
            let (rejected, room) = (queue.clone(), self.reject_room);
            let turning = std::thread::Builder::new().name("kumi-reject".into()).stack_size(128 * 1024).spawn(move || turn_away(&rejected, room));
            queue.waiting.lock().unwrap().1 = turning.is_err();
            Rejects(queue)
        });
        // When even the queue of connections being turned away is full, or nobody takes from it,
        // the socket is just closed.
        let mut waiting = rejects.0.waiting.lock().unwrap();
        if !waiting.1 && waiting.0.len() < 256 {
            waiting.0.push_back(sock);
            rejects.0.more.notify_one();
        }
    }

    /// Tell a connection to close. Only succeeds if it is still in the state `word`.
    fn evict(&self, e: &Entry, word: u64, how: Shutdown) -> bool {
        if e.state.compare_exchange(word, pack(EVICTED, 0), Ordering::AcqRel, Ordering::Acquire).is_err() {
            return false;
        }
        self.counted.fetch_sub(1, Ordering::Relaxed);
        let _ = e.sock.shutdown(how);
        true
    }

    /// Close the connection that has been idle the longest, if one has been idle long enough
    /// to spare. False when there is none.
    fn evict_longest_idle(&self) -> bool {
        // In the server's first second nothing has been idle that long. (Counting from zero
        // there would take every connection that arrived in the first millisecond for one.)
        let Some(before) = spare_before(self.now()) else { return false };
        let candidate = {
            let workers = self.workers.lock().unwrap();
            workers
                .iter()
                .flatten()
                .filter(|w| !w.abandoned.load(Ordering::Acquire))
                .map(|w| (w.idle_hint_ms.load(Ordering::Acquire), w.clone()))
                .filter(|(t, _)| *t <= before)
                .min_by_key(|(t, _)| *t)
                .map(|(_, w)| w)
        };
        if let Some(w) = candidate {
            let before_cnt = self.counted.load(Ordering::Acquire);
            w.evict_asked.store(true, Ordering::Release);
            let _ = w.waker.wake();
            let mut g = self.evict_lock.lock().unwrap();
            let deadline = Instant::now() + Duration::from_millis(50);
            while self.counted.load(Ordering::Acquire) >= before_cnt {
                let Some(rem) = deadline.checked_duration_since(Instant::now()) else { break };
                let (ng, res) = self.evict_done.wait_timeout(g, rem).unwrap();
                g = ng;
                if res.timed_out() {
                    break;
                }
            }
            if self.counted.load(Ordering::Acquire) < self.lim.max_connections && self.sockets.load(Ordering::Acquire) < self.fd_budget {
                return true;
            }
        }
        let conns = self.conns.lock().unwrap();
        loop {
            let idle = conns.values().map(|e| (e, e.state.load(Ordering::Acquire))).filter(|(_, w)| phase(*w) == IDLE && since(*w) <= before);
            match idle.min_by_key(|(_, w)| since(*w)) {
                None => return false,
                Some((e, w)) if self.evict(e, w, Shutdown::Read) => return true,
                Some(_) => {}
            }
        }
    }

    /// A script has run for longer than `KUMI_RUN_TIMEOUT`. Its thread cannot be stopped,
    /// so the call is abandoned (`Watch::abandon_if_over` has just done that): whoever waits
    /// for it is answered, its slot goes to the next request in line, and it is counted as
    /// stuck until the script returns. `e` is the connection it was called on; a render for
    /// live pages has none.
    #[cold]
    #[inline(never)]
    fn abandoned(&self, over: Overdue, e: Option<&Entry>) {
        let s = &*self.shared;
        let script = s.app.routes[over.route].script;
        s.stuck.add(script);
        if e.is_some_and(|entry| entry.held_gate.swap(false, Ordering::AcqRel)) {
            self.gate.leave();
        }
        crate::log::script_error(
            "script",
            script,
            &format!(
                "still running after {} s (KUMI_RUN_TIMEOUT). The call was abandoned: its client was answered 504, nothing it did is committed, and its \
                 thread and database connection stay taken until the script returns. {} such calls to this script have not returned; from \
                 KUMI_MAX_ABANDONED on, new calls to it are refused.",
                over.ran.as_secs(),
                s.stuck.count(script)
            ),
        );
        let (at_ms, micros) = (crate::run::now_ms(), over.ran.as_micros() as i64);
        crate::calls::record(
            s,
            crate::calls::Call { script, kind: "http", actor_id: None, status: 504, error: Some("run_timeout"), micros, at_ms, seed: None, input: None },
        );
        let Some(e) = e else { return };
        if phase(e.state.swap(pack(EVICTED, 0), Ordering::AcqRel)) != EVICTED {
            self.counted.fetch_sub(1, Ordering::Relaxed);
        }
        // The connection's thread will not touch the socket again, so this thread answers.
        let resp = Resp::fail_page(504, "run_timeout", RAN_TOO_LONG, None, over.html, None, s.app.error_page);
        let mut out = Vec::new();
        encode_head(&mut out, &resp, true, Clock::default().date());
        out.extend_from_slice(&resp.body);
        let _ = e.sock.set_nonblocking(true);
        let _ = (&e.sock).write(&out);
        let _ = e.sock.shutdown(Shutdown::Both);
    }

    #[cold]
    #[inline(never)]
    /// `in_gate`: a render for live pages holds a slot, the SQLite writer never does.
    fn abandoned_worker(&self, over: Overdue, w: Option<&WorkerHandle>, in_gate: bool) {
        let s = &*self.shared;
        let script = s.app.routes[over.route].script;
        s.stuck.add(script);
        if in_gate && w.is_none_or(|wh| wh.held_gate.swap(false, Ordering::AcqRel)) {
            self.gate.leave();
        }
        crate::log::script_error(
            "script",
            script,
            &format!(
                "still running after {} s (KUMI_RUN_TIMEOUT). The call was abandoned: its client was answered 504, nothing it did is committed, and its \
                 thread and database connection stay taken until the script returns. {} such calls to this script have not returned; from \
                 KUMI_MAX_ABANDONED on, new calls to it are refused.",
                over.ran.as_secs(),
                s.stuck.count(script)
            ),
        );
        let (at_ms, micros) = (crate::run::now_ms(), over.ran.as_micros() as i64);
        crate::calls::record(
            s,
            crate::calls::Call { script, kind: "http", actor_id: None, status: 504, error: Some("run_timeout"), micros, at_ms, seed: None, input: None },
        );
        let Some(w) = w else { return };
        self.counted.fetch_sub(1, Ordering::Relaxed);
        if let Some(sock) = w.running_sock.lock().unwrap().take() {
            let resp = Resp::fail_page(504, "run_timeout", RAN_TOO_LONG, None, over.html, None, s.app.error_page);
            let mut out = Vec::new();
            encode_head(&mut out, &resp, true, Clock::default().date());
            out.extend_from_slice(&resp.body);
            let _ = (&*sock).write(&out);
            let _ = sock.shutdown(Shutdown::Both);
        }
    }

    /// Wake reactor workers, writer actor, reaper and live streamer so idle sockets close and
    /// in-flight requests drain cleanly.
    fn wake_all_for_shutdown(&self) {
        let workers: Vec<Arc<WorkerHandle>> = self.workers.lock().unwrap().iter().flatten().cloned().collect();
        for w in workers {
            let _ = w.waker.wake();
        }
        self.writer_wake.notify_all();
        self.conns_changed.notify_all();
        self.shared.hub.publish(&[LIVE_WAKE.to_string(), crate::ws::WS_SHUTDOWN_TOPIC.to_string()]);
        let conns = self.conns.lock().unwrap();
        for e in conns.values() {
            let w = e.state.load(Ordering::Acquire);
            if phase(w) == IDLE {
                self.evict(e, w, Shutdown::Read);
            }
        }
    }

    /// Enforce the deadlines, once a second while there are connections or live streams.
    fn reap(&self) {
        loop {
            {
                let mut conns = self.conns.lock().unwrap();
                while !self.shutting_down.load(Ordering::Acquire)
                    && conns.is_empty()
                    && self.counted.load(Ordering::Acquire) == 0
                    && self.shared.live_open.load(Ordering::Acquire) == 0
                {
                    conns = self.conns_changed.wait(conns).unwrap();
                }
                if self.shutting_down.load(Ordering::Acquire)
                    && conns.is_empty()
                    && self.counted.load(Ordering::Acquire) == 0
                    && self.shared.live_open.load(Ordering::Acquire) == 0
                {
                    return;
                }
            }
            std::thread::sleep(Duration::from_millis(250));
            let now = self.now();
            self.coarse_now.store(now, Ordering::Relaxed);
            let ms = |d: Duration| d.as_millis() as u64;
            for watch in &self.stream_watch {
                if let Some(over) = watch.abandon_if_over_at(self.lim.run, now) {
                    self.abandoned(over, None);
                }
            }
            if let Some(over) = self.writer_watch.abandon_if_over_at(self.lim.run, now) {
                self.abandoned_worker(over, None, false);
            }
            let active_workers: Vec<Arc<WorkerHandle>> = {
                let workers = self.workers.lock().unwrap();
                workers.iter().flatten().cloned().collect()
            };
            for w in &active_workers {
                if let Some(over) = w.push_watch.abandon_if_over_at(self.lim.run, now) {
                    self.abandoned_worker(over, None, true);
                }
                if let Some(over) = w.watch.abandon_if_over_at(self.lim.run, now) {
                    w.abandoned.store(true, Ordering::Release);
                    let mut workers = self.workers.lock().unwrap();
                    for slot in workers.iter_mut() {
                        if slot.as_ref().is_some_and(|cur| Arc::ptr_eq(cur, w)) {
                            *slot = None;
                        }
                    }
                    drop(workers);
                    self.abandoned_worker(over, Some(w), true);
                }
            }
            let conns = self.conns.lock().unwrap();
            let mut idle = Vec::new();
            for e in conns.values() {
                if let Some(over) = e.push_watch.abandon_if_over_at(self.lim.run, now) {
                    self.abandoned(over, None);
                }
                if let Some(over) = e.watch.abandon_if_over_at(self.lim.run, now) {
                    self.abandoned(over, Some(e));
                    continue;
                }
                let w = e.state.load(Ordering::Acquire);
                let age = now.saturating_sub(since(w));
                match phase(w) {
                    IDLE if age >= ms(self.lim.idle) => {
                        self.evict(e, w, Shutdown::Read);
                    }
                    IDLE if age >= ms(SPARE_AFTER) => idle.push((w, e)),
                    HEAD if age >= ms(HEAD_TIME.min(self.lim.request)) => time_out(e, w),
                    BODY if age >= ms(self.lim.request) => time_out(e, w),
                    WRITE if age >= ms(WRITE_TIME) => {
                        self.evict(e, w, Shutdown::Both);
                    }
                    _ => {}
                }
            }
            // Near the limit, connections that only sit there make room for ones that work.
            if self.counted.load(Ordering::Relaxed) >= self.soft {
                let mut oldest: Vec<(u64, usize)> = idle.iter().enumerate().map(|(i, (w, _))| (since(*w), i)).collect();
                crate::order::pairs(&mut oldest);
                for (_, i) in oldest {
                    let (w, e) = idle[i];
                    if self.counted.load(Ordering::Relaxed) <= self.lim.max_connections * 3 / 4 {
                        break;
                    }
                    self.evict(e, w, Shutdown::Read);
                }
            }
        }
    }
}

/// A request did not arrive in time: wake its thread, which answers 408.
fn time_out(e: &Entry, word: u64) {
    if e.state.compare_exchange(word, pack(TIMED_OUT, 0), Ordering::AcqRel, Ordering::Acquire).is_ok() {
        let _ = e.sock.shutdown(Shutdown::Read);
    }
}

/// Removes a connection from the books when its thread ends, however it ends.
struct Done<'a> {
    net: &'a Arc<Net>,
    id: u64,
    entry: &'a Arc<Entry>,
}

impl Drop for Done<'_> {
    fn drop(&mut self) {
        self.net.conns.lock().unwrap().remove(&self.id);
        // Whoever told the connection to close has already stopped counting it.
        if phase(self.entry.state.swap(pack(EVICTED, 0), Ordering::AcqRel)) != EVICTED {
            self.net.counted.fetch_sub(1, Ordering::Relaxed);
        }
        self.net.sockets.fetch_sub(1, Ordering::Relaxed);
    }
}

/// Bytes read from a connection and not yet used.
struct Buf {
    data: Vec<u8>,
    pos: usize,
    end: usize,
}

impl Buf {
    // Per socket, including idle keep-alives. Larger heads grow on demand
    // and keep that space for later requests up to the limit in consume.
    const INITIAL: usize = 1024;

    fn new() -> Buf {
        Buf { data: vec![0; Self::INITIAL], pos: 0, end: 0 }
    }
    fn unread(&self) -> &[u8] {
        &self.data[self.pos..self.end]
    }
    fn consume(&mut self, n: usize) {
        self.pos += n;
        if self.pos == self.end {
            self.pos = 0;
            self.end = 0;
            // One large request does not keep its buffer for the life of the connection.
            if self.data.len() > 16 * 1024 {
                self.data = vec![0; Self::INITIAL];
            }
        }
    }
    /// Read once from any reader. `Ok(0)` is the end of the stream.
    fn fill_from(&mut self, sock: &mut impl Read) -> io::Result<usize> {
        if self.end == self.data.len() {
            if self.pos > 0 {
                self.data.copy_within(self.pos..self.end, 0);
                self.end -= self.pos;
                self.pos = 0;
            } else {
                self.data.resize(self.data.len() * 2, 0);
            }
        }
        loop {
            match sock.read(&mut self.data[self.end..]) {
                Ok(n) => {
                    self.end += n;
                    return Ok(n);
                }
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
    }
}

/// The `Date` header value, formatted once a second.
#[derive(Default)]
struct Clock {
    secs: u64,
    text: String,
}

impl Clock {
    fn date(&mut self) -> &str {
        let secs = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
        self.date_secs(secs)
    }
    fn date_at(&mut self, now_ms: i64) -> &str {
        self.date_secs((now_ms.max(0) as u64) / 1000)
    }
    fn date_secs(&mut self, secs: u64) -> &str {
        if secs != self.secs || self.text.is_empty() {
            self.secs = secs;
            self.text = http::http_date(secs);
        }
        &self.text
    }
}

pub fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        201 => "Created",
        202 => "Accepted",
        204 => "No Content",
        301 => "Moved Permanently",
        302 => "Found",
        303 => "See Other",
        304 => "Not Modified",
        307 => "Temporary Redirect",
        308 => "Permanent Redirect",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        408 => "Request Timeout",
        409 => "Conflict",
        411 => "Length Required",
        413 => "Payload Too Large",
        414 => "URI Too Long",
        417 => "Expectation Failed",
        422 => "Unprocessable Content",
        429 => "Too Many Requests",
        431 => "Request Header Fields Too Large",
        500 => "Internal Server Error",
        501 => "Not Implemented",
        503 => "Service Unavailable",
        507 => "Insufficient Storage",
        504 => "Gateway Timeout",
        505 => "HTTP Version Not Supported",
        _ => "Status",
    }
}

/// The machine-readable error code for a status the connection layer itself answers with.
fn code(status: u16) -> &'static str {
    match status {
        408 => "request_timeout",
        414 => "uri_too_long",
        417 => "expectation_failed",
        501 => "not_implemented",
        503 => "unavailable",
        507 => "insufficient_storage",
        505 => "http_version_not_supported",
        s => server::code(s),
    }
}

/// A header name or value as it may go on the wire: a line break would start a header the
/// script never meant to send.
fn push_clean(out: &mut Vec<u8>, text: &str) {
    out.extend(text.bytes().filter(|b| !matches!(b, b'\r' | b'\n' | 0)));
}

/// The head of a script's own stream of events: `cors` whole, and of `extra` the cookies.
fn stream_head(date: &str, cors: &[(String, String)], extra: &[(String, String)]) -> Vec<u8> {
    let mut head = b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncache-control: no-cache\r\nx-accel-buffering: no\r\nx-content-type-options: nosniff\r\ntransfer-encoding: chunked\r\nconnection: close\r\ndate: ".to_vec();
    push_clean(&mut head, date);
    head.extend_from_slice(b"\r\n");
    for (k, v) in cors.iter().chain(extra.iter().filter(|(k, _)| k.eq_ignore_ascii_case("set-cookie"))) {
        push_clean(&mut head, k);
        head.extend_from_slice(b": ");
        push_clean(&mut head, v);
        head.extend_from_slice(b"\r\n");
    }
    head.extend_from_slice(b"\r\n");
    head
}

/// Append a number in decimal.
fn push_num(out: &mut Vec<u8>, n: usize) {
    let mut digits = [0u8; 20];
    let mut at = digits.len();
    let mut left = n;
    loop {
        at -= 1;
        digits[at] = b'0' + (left % 10) as u8;
        left /= 10;
        if left == 0 {
            break;
        }
    }
    out.extend_from_slice(&digits[at..]);
}

/// Default HTML `Content-Security-Policy` when `[security]` in `kumi.toml` extends it.
static DEFAULT_CSP: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();

/// App-wide response headers from `[headers]` in `kumi.toml`, applied to every HTTP response
/// (including built-in 401/403/404/429/500 answers) unless overridden by a per-script header.
static APP_HEADERS: std::sync::OnceLock<&'static [(&'static str, &'static str)]> = std::sync::OnceLock::new();

/// Set the process-wide default HTML `Content-Security-Policy` generated from `[security]` in `kumi.toml`.
pub fn set_default_csp(policy: &'static str) {
    let _ = DEFAULT_CSP.set(policy);
}

/// Expand `${ENV_VAR}` placeholders in a compiled `Content-Security-Policy` template using
/// the provided environment lookup, rejecting unset variables, CSP-injection characters
/// (whitespace, `;`, `,`, control characters), and unsafe `script-src` values.
pub fn resolve_csp_env_with<F>(policy: &str, mut lookup: F) -> Result<String, String>
where
    F: FnMut(&str) -> Option<String>,
{
    if !policy.contains("${") {
        return Ok(policy.to_string());
    }
    let mut directives = Vec::new();
    for raw_dir in policy.split(';') {
        let dir = raw_dir.trim();
        if dir.is_empty() {
            continue;
        }
        let mut parts = dir.split_ascii_whitespace();
        let Some(name) = parts.next() else { continue };
        let is_script_src = name.eq_ignore_ascii_case("script-src");
        let mut out_parts = vec![name.to_string()];
        for token in parts {
            if !token.contains("${") {
                out_parts.push(token.to_string());
                continue;
            }
            let mut expanded = String::with_capacity(token.len());
            let mut rest = token;
            while let Some(open) = rest.find("${") {
                expanded.push_str(&rest[..open]);
                let after = &rest[open + 2..];
                let Some(close) = after.find('}') else {
                    return Err(format!("[security] Content-Security-Policy has an unclosed placeholder in `{token}`"));
                };
                let var = &after[..close];
                let val =
                    lookup(var).filter(|v| !v.is_empty()).ok_or_else(|| format!("set {var}: [security] Content-Security-Policy references ${{{var}}}"))?;
                if val.contains(['\r', '\n', '\0', ';', ',']) || val.chars().any(|c| c.is_ascii_whitespace() || c.is_control()) {
                    return Err(format!("{var} contains invalid Content-Security-Policy characters (no spaces, commas, semicolons, or control characters)"));
                }
                expanded.push_str(&val);
                rest = &after[close + 1..];
            }
            expanded.push_str(rest);
            if is_script_src {
                let low = expanded.to_ascii_lowercase();
                if matches!(low.as_str(), "'unsafe-inline'" | "'unsafe-eval'" | "'unsafe-hashes'" | "*" | "data:" | "javascript:")
                    || low.starts_with("data:")
                    || low.starts_with("javascript:")
                {
                    return Err(format!(
                        "[security] script_src expanded to `{expanded}`, which is refused because it disables Kumi's script-injection protection"
                    ));
                }
            }
            out_parts.push(expanded);
        }
        directives.push(out_parts.join(" "));
    }
    Ok(directives.join("; "))
}

/// Expand `${ENV_VAR}` placeholders in a CSP template from process environment variables.
pub fn resolve_csp_env(policy: &str) -> Result<String, String> {
    resolve_csp_env_with(policy, |name| std::env::var(name).ok())
}

/// Resolve `${ENV_VAR}` placeholders in `[security]` CSP at server startup and store the result.
pub fn set_default_csp_template(policy: &'static str) -> Result<(), String> {
    if !policy.contains("${") {
        set_default_csp(policy);
        return Ok(());
    }
    let resolved = resolve_csp_env(policy)?;
    let leaked: &'static str = Box::leak(resolved.into_boxed_str());
    set_default_csp(leaked);
    Ok(())
}

/// Set app-wide HTTP response headers from `[headers]` in `kumi.toml`.
pub fn set_app_headers(headers: &'static [(&'static str, &'static str)]) {
    let _ = APP_HEADERS.set(headers);
}

const BUILTIN_HTML_CSP: &str = "default-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; base-uri 'none'; form-action 'self'";

fn html_csp() -> &'static str {
    DEFAULT_CSP.get().copied().unwrap_or(BUILTIN_HTML_CSP)
}

/// The status line and headers of a response, ending with the empty line.
fn encode_head(out: &mut Vec<u8>, resp: &Resp, close: bool, date: &str) {
    encode_head_of(out, resp, resp.body.len(), close, date);
}

/// `encode_head` for a body of `len` bytes that is not in `resp`.
fn encode_head_of(out: &mut Vec<u8>, resp: &Resp, len: usize, close: bool, date: &str) {
    if resp.status == 200 && resp.ctype == "application/json" {
        out.extend_from_slice(b"HTTP/1.1 200 OK\r\ncontent-type: application/json");
    } else {
        if resp.status == 200 {
            out.extend_from_slice(b"HTTP/1.1 200 OK\r\ncontent-type: ");
        } else {
            out.extend_from_slice(b"HTTP/1.1 ");
            push_num(out, resp.status as usize);
            out.push(b' ');
            out.extend_from_slice(reason(resp.status).as_bytes());
            out.extend_from_slice(b"\r\ncontent-type: ");
        }
        out.extend_from_slice(resp.ctype.as_bytes());
    }
    // 204 and 304 never have a body, and say so by having no length either.
    if !matches!(resp.status, 204 | 304) {
        out.extend_from_slice(b"\r\ncontent-length: ");
        push_num(out, len);
    }
    out.extend_from_slice(b"\r\ndate: ");
    out.extend_from_slice(date.as_bytes());
    let app_hdrs = APP_HEADERS.get().copied().unwrap_or(&[]);
    if resp.headers.is_empty() && app_hdrs.is_empty() {
        out.extend_from_slice(b"\r\nx-content-type-options: nosniff\r\nreferrer-policy: same-origin\r\n");
        if resp.ctype.starts_with("text/html") {
            out.extend_from_slice(b"x-frame-options: DENY\r\ncontent-security-policy: ");
            out.extend_from_slice(html_csp().as_bytes());
            out.extend_from_slice(b"\r\n");
        }
    } else {
        let has_hdr = |name: &str| resp.headers.iter().any(|(k, _)| k.eq_ignore_ascii_case(name)) || app_hdrs.iter().any(|(k, _)| k.eq_ignore_ascii_case(name));
        out.extend_from_slice(b"\r\n");
        if !has_hdr("x-content-type-options") {
            out.extend_from_slice(b"x-content-type-options: nosniff\r\n");
        }
        if !has_hdr("referrer-policy") {
            out.extend_from_slice(b"referrer-policy: same-origin\r\n");
        }
        if resp.ctype.starts_with("text/html") {
            if !has_hdr("x-frame-options") {
                out.extend_from_slice(b"x-frame-options: DENY\r\n");
            }
            if !has_hdr("content-security-policy") {
                out.extend_from_slice(b"content-security-policy: ");
                out.extend_from_slice(html_csp().as_bytes());
                out.extend_from_slice(b"\r\n");
            }
        }
    }
    for &(k, v) in app_hdrs {
        if v.is_empty()
            || resp.headers.iter().any(|(rk, _)| rk.eq_ignore_ascii_case(k))
            || (k.eq_ignore_ascii_case("cache-control") && resp.status >= 400)
            || (k.eq_ignore_ascii_case("www-authenticate") && resp.status != 401)
        {
            continue;
        }
        push_clean(out, k);
        out.extend_from_slice(b": ");
        push_clean(out, v);
        out.extend_from_slice(b"\r\n");
    }
    for (k, v) in &resp.headers {
        // An empty value suppresses a default security header (e.g. X-Frame-Options on an embeddable page)
        // without emitting a blank header line on the wire.
        if v.is_empty() {
            continue;
        }
        push_clean(out, k);
        out.extend_from_slice(b": ");
        push_clean(out, v);
        out.extend_from_slice(b"\r\n");
    }
    if close {
        out.extend_from_slice(b"connection: close\r\n");
    }
    out.extend_from_slice(b"\r\n");
}

/// Write a response with as few system calls as it takes: one for a small body, and head
/// and body together without copying for a large one.
fn write_resp(mut sock: &TcpStream, out: &mut Vec<u8>, resp: &Resp, head_only: bool, close: bool, date: &str) -> io::Result<()> {
    out.clear();
    encode_head(out, resp, close, date);
    let body: &[u8] = if head_only || matches!(resp.status, 204 | 304) { &[] } else { &resp.body };
    if body.len() <= INLINE_BODY {
        out.extend_from_slice(body);
        return sock.write_all(out);
    }
    let (mut head, mut body) = (&out[..], body);
    while !head.is_empty() || !body.is_empty() {
        match sock.write_vectored(&[IoSlice::new(head), IoSlice::new(body)]) {
            Ok(0) => return Err(ErrorKind::WriteZero.into()),
            Ok(n) => {
                let h = n.min(head.len());
                head = &head[h..];
                body = &body[n - h..];
            }
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// The whole 503 a connection gets when the server has no room for it.
#[cold]
#[inline(never)]
fn unavailable() -> Vec<u8> {
    let mut resp = Resp::fail_page(503, "too_many_connections", "The server has no room for another connection right now.", None, false, None, None);
    resp.headers.push(("retry-after".into(), "1".into()));
    let mut out = Vec::new();
    encode_head(&mut out, &resp, true, Clock::default().date());
    out.extend_from_slice(&resp.body);
    out
}

/// Read and drop whatever the client already sent, without waiting for more.
fn drain(mut sock: &TcpStream) {
    let mut scratch = [0u8; 4096];
    for _ in 0..16 {
        match sock.read(&mut scratch) {
            Ok(n) if n > 0 => {}
            _ => return,
        }
    }
}

/// The connections that `turn_away` has yet to answer, and whether an end of the queue is gone. (The
/// standard library's channel would do, and is 25 KB of every program: it is three channels in
/// one, and any use of it is a use of all three.)
#[derive(Default)]
struct RejectQueue {
    waiting: Mutex<(VecDeque<TcpStream>, bool)>,
    more: Condvar,
}

/// The server's end of a `RejectQueue`: the thread at the other end stops when this is dropped.
struct Rejects(Arc<RejectQueue>);

impl Drop for Rejects {
    fn drop(&mut self) {
        self.0.waiting.lock().unwrap_or_else(|e| e.into_inner()).1 = true;
        self.0.more.notify_one();
    }
}

/// Connections over the limit: each gets a 503 and is closed. Closing a socket that still has
/// unread bytes resets it, and a reset can reach the client before the 503 does, so each
/// socket is held briefly and what the client sent is read off first, at most `room` of them
/// at a time. Nothing here blocks.
#[cold]
#[inline(never)]
fn turn_away(rejected: &RejectQueue, room: usize) {
    const HOLD: Duration = Duration::from_millis(300);
    let answer = unavailable();
    let mut held: VecDeque<(Instant, TcpStream)> = VecDeque::new();
    loop {
        // The next one, or none when the first of those held has been held long enough.
        let next = {
            let mut waiting = rejected.waiting.lock().unwrap();
            loop {
                if let Some(sock) = waiting.0.pop_front() {
                    break Some(sock);
                }
                if waiting.1 {
                    return;
                }
                waiting = match held.front() {
                    None => rejected.more.wait(waiting).unwrap(),
                    Some((at, _)) => match (*at + HOLD).checked_duration_since(Instant::now()) {
                        Some(left) => rejected.more.wait_timeout(waiting, left).unwrap().0,
                        None => break None,
                    },
                };
            }
        };
        if let Some(sock) = next {
            let _ = sock.set_nonblocking(true);
            let _ = (&sock).write(&answer);
            let _ = sock.shutdown(Shutdown::Write);
            drain(&sock);
            if held.len() < room {
                held.push_back((Instant::now(), sock));
            }
        }
        while held.front().is_some_and(|(at, _)| at.elapsed() >= HOLD) {
            if let Some((_, sock)) = held.pop_front() {
                drain(&sock);
            }
        }
    }
}

/// Answer a request the server will not read to its end, and close. The client may still be
/// sending, so its bytes are read off for a moment: see `turn_away`.
#[cold]
#[inline(never)]
fn refuse(net: &Net, e: &Entry, out: &mut Vec<u8>, clock: &mut Clock, status: u16) -> io::Result<()> {
    refuse_with(net, e, out, clock, &Resp::error(status, code(status), false))
}

/// Answer with `resp` without having read the request's body (or all of it), and close.
#[cold]
#[inline(never)]
fn refuse_with(net: &Net, e: &Entry, out: &mut Vec<u8>, clock: &mut Clock, resp: &Resp) -> io::Result<()> {
    let w = e.state.load(Ordering::Acquire);
    if phase(w) != EVICTED {
        let _ = e.state.compare_exchange(w, pack(WRITE, net.now()), Ordering::AcqRel, Ordering::Acquire);
    }
    let sock = &e.sock;
    write_resp(sock, out, resp, false, true, clock.date())?;
    sock.shutdown(Shutdown::Write)?;
    sock.set_read_timeout(Some(Duration::from_millis(250)))?;
    let (started, mut scratch, mut dropped) = (Instant::now(), [0u8; 4096], 0);
    while started.elapsed() < Duration::from_secs(1) && dropped < 256 * 1024 {
        match (&*sock).read(&mut scratch) {
            Ok(n) if n > 0 => dropped += n,
            _ => break,
        }
    }
    Ok(())
}

/// What to do when the client's side of the stream ended while a request was being read.
fn ended(net: &Net, e: &Entry, out: &mut Vec<u8>, clock: &mut Clock) -> io::Result<()> {
    match phase(e.state.load(Ordering::Acquire)) {
        TIMED_OUT => refuse(net, e, out, clock, 408),
        // The client went away, or the connection was closed for being idle.
        _ => Ok(()),
    }
}

/// Serve one offloaded blocking connection (multipart upload or kept-file download) and close.
fn finish_offload_multipart<const CAPS: u32>(
    net: &Arc<Net>,
    e: &Arc<Entry>,
    mut req: Req,
    head: http::HeadMeta,
    boundary: String,
    n: usize,
    mut buf: Buf,
) -> io::Result<()> {
    let s = &*net.shared;
    let sock = &e.sock;
    sock.set_nonblocking(false)?;
    sock.set_nodelay(true)?;
    sock.set_write_timeout(Some(WRITE_TIME))?;
    sock.set_read_timeout(Some(net.lim.idle + net.lim.request + WRITE_TIME))?;
    let mut out: Vec<u8> = Vec::with_capacity(512);
    let mut clock = Clock::default();
    let mut word = e.state.load(Ordering::Acquire);
    let upload = match server::upload_gate(s, &req, n as u64) {
        Ok(upload) => upload,
        Err(no) => {
            return refuse_with(net, e, &mut out, &mut clock, &no.to.map_or_else(|| Resp::error(no.status, code(no.status), false), Resp::redirect));
        }
    };
    let room = upload.files.iter().fold(s.cfg.max_body as u64, |sum, (_, bytes, most)| sum.saturating_add(bytes.saturating_mul(*most as u64)));
    if n as u64 > room {
        return refuse(net, e, &mut out, &mut clock, 413);
    }
    let limits = crate::multipart::Limits { fields: s.cfg.max_body, files: upload.files };
    let mut parser = crate::multipart::Parser::new(&boundary, limits, &crate::files::temp_dir()).anonymous(upload.anonymous);
    let have = buf.unread().len().min(n);
    let fed = parser.feed(&buf.unread()[..have]);
    buf.consume(have);
    if let Err(why) = fed {
        drop(parser);
        return refuse(net, e, &mut out, &mut clock, why.0);
    }
    let mut left = n - have;
    if left > 0 {
        if head.expect_continue {
            (&*sock).write_all(CONTINUE)?;
        }
        let first_byte = since(word);
        if !e.to(&mut word, BODY, first_byte) {
            return ended(net, e, &mut out, &mut clock);
        }
        let mut piece = vec![0u8; 64 * 1024];
        while left > 0 {
            let most = left.min(piece.len());
            let got = match (&*sock).read(&mut piece[..most]) {
                Ok(got) if got > 0 => got,
                gone => {
                    drop(parser);
                    gone?;
                    return ended(net, e, &mut out, &mut clock);
                }
            };
            if let Err(why) = parser.feed(&piece[..got]) {
                drop(parser);
                return refuse(net, e, &mut out, &mut clock, why.0);
            }
            left -= got;
        }
    }
    match parser.finish() {
        Ok(form) => req.take_form(form),
        Err(why) => return refuse(net, e, &mut out, &mut clock, why.0),
    }
    let last_now = net.fast_now();
    if !e.to(&mut word, RUN, last_now) {
        return ended(net, e, &mut out, &mut clock);
    }
    let now_ms = crate::run::now_ms();
    let slot = net.gate.hold(QUEUE_TIME);
    if slot.is_some() {
        e.held_gate.store(true, Ordering::Release);
    }
    let answer = match &slot {
        Some(_) => respond_or_500::<CAPS>(s, &mut req, &e.watch, now_ms, last_now),
        None => {
            let mut busy = Resp::fail_page(
                503,
                "overloaded",
                "The server is too busy to answer right now.",
                None,
                req.wants_html(),
                req.header("referer"),
                s.app.error_page,
            );
            busy.headers.push(("retry-after".into(), "1".into()));
            Answer::Resp(busy)
        }
    };
    let (resp, file) = match answer {
        Answer::Resp(resp) => (resp, None),
        Answer::File(resp, file) => (resp, Some(file)),
        Answer::Stream(stream_run) => {
            if e.held_gate.swap(false, Ordering::AcqRel) {
                drop(slot);
            } else {
                std::mem::forget(slot);
            }
            return SEND_STREAM.get().map_or(Ok(()), |send| send(net, e, &mut word, &mut out, &mut clock, *stream_run));
        }
        Answer::Ws(ws_up) => {
            if e.held_gate.swap(false, Ordering::AcqRel) {
                drop(slot);
            } else {
                std::mem::forget(slot);
            }
            if CAPS & CAP_LIVE != 0 {
                let peer = e.watch.peer.get().copied().flatten().or_else(|| e.sock.peer_addr().ok().map(|a| a.ip()));
                match LivePermit::reserve(net, ws_up.actor.as_ref(), peer, &req) {
                    Ok(permit) => {
                        if let Ok(sock) = e.sock.try_clone() {
                            let id = net.next_id.fetch_add(1, Ordering::Relaxed);
                            permit.serve::<CAPS>(sock, &e.push_watch, *ws_up, id);
                        }
                    }
                    Err(resp) => {
                        let _ = write_resp(sock, &mut out, &resp, false, true, clock.date_at(now_ms));
                    }
                }
            }
            return Ok(());
        }
        Answer::Abandoned => {
            std::mem::forget(slot);
            return Ok(());
        }
        Answer::Live(_) => {
            if e.held_gate.swap(false, Ordering::AcqRel) {
                drop(slot);
            } else {
                std::mem::forget(slot);
            }
            return Ok(());
        }
    };
    if e.held_gate.swap(false, Ordering::AcqRel) {
        drop(slot);
    } else {
        std::mem::forget(slot);
    }
    e.to(&mut word, WRITE, net.fast_now());
    match file {
        None => {
            let wrote = write_resp(sock, &mut out, &resp, false, true, clock.date_at(now_ms));
            if CAPS & CAP_LIVE != 0 {
                net.push_left();
            }
            wrote
        }
        Some(file) if CAPS & CAP_FILES != 0 => send_open_file(net, e, &mut word, &mut out, &mut clock, &resp, file, false, true),
        Some(_) => Ok(()),
    }
}

#[allow(clippy::too_many_arguments)]
fn send_open_file(
    net: &Net,
    e: &Entry,
    word: &mut u64,
    out: &mut Vec<u8>,
    clock: &mut Clock,
    resp: &Resp,
    mut file: crate::files::Download,
    head_only: bool,
    close: bool,
) -> io::Result<()> {
    let sock = &e.sock;
    sock.set_nonblocking(false)?;
    sock.set_nodelay(true)?;
    sock.set_write_timeout(Some(WRITE_TIME))?;
    out.clear();
    encode_head_of(out, resp, file.len as usize, close, clock.date());
    (&*sock).write_all(out)?;
    let mut left = if head_only { 0 } else { file.len };
    let mut piece = vec![0u8; 64 * 1024];
    while left > 0 {
        let most = (left as usize).min(piece.len());
        let got = file.bytes.read(&mut piece[..most])?;
        if got == 0 {
            return Err(ErrorKind::UnexpectedEof.into());
        }
        (&*sock).write_all(&piece[..got])?;
        left -= got as u64;
        if !e.to(word, WRITE, net.now()) {
            return Ok(());
        }
    }
    Ok(())
}

type SendStream = fn(&Net, &Entry, &mut u64, &mut Vec<u8>, &mut Clock, server::StreamRun) -> io::Result<()>;
/// `send_stream_action`, once the app has said that it has such actions.
static SEND_STREAM: std::sync::OnceLock<SendStream> = std::sync::OnceLock::new();

/// The app has streaming actions (`server::declare_sse_routes`).
pub(crate) fn send_streams_for<const CAPS: u32>() {
    let _ = SEND_STREAM.set(send_stream_action::<CAPS>);
}

/// Run a `format = "sse"` streaming action on a blocking socket thread, emitting HTTP/1.1
/// chunked `text/event-stream` frames lazily on the first `cx.stream.*` call (or returning a
/// standard HTTP JSON error response if auth/validation/business logic fails before streaming).
fn send_stream_action<const CAPS: u32>(
    net: &Net,
    e: &Entry,
    word: &mut u64,
    out: &mut Vec<u8>,
    clock: &mut Clock,
    stream_run: server::StreamRun,
) -> io::Result<()> {
    let sock = &e.sock;
    sock.set_nonblocking(false)?;
    sock.set_nodelay(true)?;
    sock.set_write_timeout(Some(WRITE_TIME))?;
    let script = net.shared.app.routes[stream_run.route].script;
    let cors_headers = server::cors_headers_for(script, &stream_run.req);
    let now_ms = stream_run.now_ms;
    let date = clock.date_at(now_ms).to_string();

    struct Wire {
        sock: TcpStream,
        sent_head: bool,
        closed: bool,
        cors_headers: Vec<(String, String)>,
        date: String,
    }
    impl Wire {
        fn write_head(&mut self, extra_headers: &[(String, String)]) -> bool {
            if self.sent_head {
                return !self.closed;
            }
            let head = stream_head(&self.date, &self.cors_headers, extra_headers);
            if self.sock.write_all(&head).is_err() || self.sock.flush().is_err() {
                self.closed = true;
                return false;
            }
            self.sent_head = true;
            true
        }
        fn write_chunk(&mut self, bytes: &[u8]) -> bool {
            if self.closed {
                return false;
            }
            if !self.sent_head && !self.write_head(&[]) {
                return false;
            }
            if bytes.is_empty() {
                return true;
            }
            let prefix = format!("{:x}\r\n", bytes.len());
            if self.sock.write_all(prefix.as_bytes()).is_err()
                || self.sock.write_all(bytes).is_err()
                || self.sock.write_all(b"\r\n").is_err()
                || self.sock.flush().is_err()
            {
                self.closed = true;
                return false;
            }
            true
        }
        fn finish(&mut self) {
            if self.sent_head && !self.closed {
                let _ = self.sock.write_all(b"0\r\n\r\n");
                let _ = self.sock.flush();
            }
        }
    }

    let wire = std::rc::Rc::new(std::cell::RefCell::new(Wire { sock: sock.try_clone()?, sent_head: false, closed: false, cors_headers, date }));
    let wire_sink = wire.clone();
    let resp = server::run_stream_caps::<CAPS, _>(&net.shared, stream_run, &e.watch, move |chunk| wire_sink.borrow_mut().write_chunk(chunk));
    let _ = e.to(word, WRITE, net.now());
    let Some(resp) = resp else {
        wire.borrow_mut().finish();
        return Ok(());
    };
    let mut w = wire.borrow_mut();
    if !w.sent_head && resp.status >= 400 {
        drop(w);
        return write_resp(sock, out, &resp, false, true, clock.date_at(now_ms));
    }
    if !w.sent_head {
        let _ = w.write_head(&resp.headers);
    }
    let body_text = String::from_utf8_lossy(&resp.body);
    let final_event = if (200..300).contains(&resp.status) { "done" } else { "error" };
    let frame = crate::stream::format_sse_frame(Some(final_event), &body_text);
    let _ = w.write_chunk(frame.as_bytes());
    w.finish();
    Ok(())
}

enum ConnState {
    ReadHead { idle: bool, since_ms: u64, searched: usize },
    ReadBodyLen { req: Box<Req>, head: http::HeadMeta, body: Vec<u8>, need: usize, since_ms: u64 },
    ReadBodyChunked { req: Box<Req>, head: http::HeadMeta, chunks: Chunked, multipart: Option<String>, since_ms: u64 },
    WaitingWrite { since_ms: u64, limit_ms: u64 },
    WritePending { data: Vec<u8>, pos: usize, close: bool, drain_after: bool, since_ms: u64 },
    DrainClose { since_ms: u64, dropped: usize },
}

struct ReactorConn {
    sock: Arc<mio::net::TcpStream>,
    peer: Option<IpAddr>,
    conn_gen: u64,
    buf: Buf,
    state: ConnState,
    evicted: bool,
    /// Everything in `buf` had arrived before the first request of this round of the loop ran,
    /// and there is more than one to run (`server::set_joins_round`).
    ahead: bool,
}

impl ReactorConn {
    /// Take in what has arrived for the next request, without running anything yet. What goes
    /// wrong here is met again, and dealt with, when the connection is driven.
    fn receive_ahead(&mut self, now: u64) {
        self.ahead = true;
        if let ConnState::ReadHead { idle, since_ms, .. } = &mut self.state
            && self.buf.unread().is_empty()
        {
            let mut sock = &*self.sock;
            let _ = self.buf.fill_from(&mut sock);
            while self.buf.unread().starts_with(b"\r\n") {
                self.buf.consume(2);
            }
            if *idle && !self.buf.unread().is_empty() {
                *idle = false;
                *since_ms = now;
            }
        }
    }
}

enum ConnAction {
    Wait,
    Close,
    Abandoned,
    Live(Box<PendingStream>),
    OffloadFile { resp: Resp, file: crate::files::Download, head_only: bool },
    OffloadStream(Box<server::StreamRun>),
    OffloadWs(Box<server::WsUpgrade>, LivePermit),
    OffloadMultipart { req: Box<Req>, head: http::HeadMeta, boundary: String, need: usize, since_ms: u64 },
}

struct PendingStream {
    live: server::Live,
    req: Req,
    topics: Vec<String>,
    input: String,
    caller: Caller,
    seen: u64,
}

/// Write a response non-blocking. Returns `Ok(None)` when every byte went out in one shot,
/// or `Ok(Some((remaining_bytes, offset)))` when the kernel buffer filled (`WouldBlock`).
fn write_resp_nb(sock: &mio::net::TcpStream, out: &mut Vec<u8>, resp: &Resp, head_only: bool, close: bool, date: &str) -> io::Result<Option<(Vec<u8>, usize)>> {
    out.clear();
    encode_head(out, resp, close, date);
    let body: &[u8] = if head_only || matches!(resp.status, 204 | 304) { &[] } else { &resp.body };
    if body.len() <= INLINE_BODY {
        out.extend_from_slice(body);
        let mut pos = 0;
        while pos < out.len() {
            match (&*sock).write(&out[pos..]) {
                Ok(0) => return Err(ErrorKind::WriteZero.into()),
                Ok(n) => pos += n,
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) if e.kind() == ErrorKind::WouldBlock => return Ok(Some((out[pos..].to_vec(), 0))),
                Err(e) => return Err(e),
            }
        }
        return Ok(None);
    }
    let (mut head, mut rem_body) = (&out[..], body);
    while !head.is_empty() || !rem_body.is_empty() {
        match (&*sock).write_vectored(&[IoSlice::new(head), IoSlice::new(rem_body)]) {
            Ok(0) => return Err(ErrorKind::WriteZero.into()),
            Ok(n) => {
                let h = n.min(head.len());
                head = &head[h..];
                rem_body = &rem_body[n - h..];
            }
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) if e.kind() == ErrorKind::WouldBlock => {
                let mut rest = Vec::with_capacity(head.len() + rem_body.len());
                rest.extend_from_slice(head);
                rest.extend_from_slice(rem_body);
                return Ok(Some((rest, 0)));
            }
            Err(e) => return Err(e),
        }
    }
    Ok(None)
}

fn start_refuse_nb(
    conn: &mut ReactorConn,
    token: mio::Token,
    registry: &mio::Registry,
    out: &mut Vec<u8>,
    clock: &mut Clock,
    resp: &Resp,
    now: u64,
) -> ConnAction {
    match write_resp_nb(&conn.sock, out, resp, false, true, clock.date()) {
        Ok(None) => {
            let _ = conn.sock.shutdown(Shutdown::Write);
            conn.state = ConnState::DrainClose { since_ms: now, dropped: 0 };
            let _ = Arc::get_mut(&mut conn.sock).map(|s| registry.reregister(s, token, Interest::READABLE));
            drain_conn_nb(conn, now)
        }
        Ok(Some((data, pos))) => {
            conn.state = ConnState::WritePending { data, pos, close: true, drain_after: true, since_ms: now };
            if Arc::get_mut(&mut conn.sock).and_then(|s| registry.reregister(s, token, Interest::WRITABLE).ok()).is_none() {
                return ConnAction::Close;
            }
            ConnAction::Wait
        }
        Err(_) => ConnAction::Close,
    }
}

fn drain_conn_nb(conn: &mut ReactorConn, now: u64) -> ConnAction {
    let ConnState::DrainClose { since_ms, dropped } = &mut conn.state else { return ConnAction::Close };
    let mut scratch = [0u8; 4096];
    loop {
        if *dropped >= 256 * 1024 || now.saturating_sub(*since_ms) >= 1000 {
            return ConnAction::Close;
        }
        match (&*conn.sock).read(&mut scratch) {
            Ok(0) => return ConnAction::Close,
            Ok(n) => *dropped += n,
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) if e.kind() == ErrorKind::WouldBlock => return ConnAction::Wait,
            Err(_) => return ConnAction::Close,
        }
    }
}

fn write_continue_nb(sock: &mio::net::TcpStream) -> io::Result<()> {
    let mut pos = 0;
    while pos < CONTINUE.len() {
        match (&*sock).write(&CONTINUE[pos..]) {
            Ok(0) => return Err(ErrorKind::WriteZero.into()),
            Ok(n) => pos += n,
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) if e.kind() == ErrorKind::WouldBlock => break,
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// Run a part of the server's own code for one request. `None` when it panicked: a script's
/// panic is caught where the script runs, so this is a fault in the server, and it costs the
/// one request and not the thread, which holds the connections of many others.
fn held_to_its_request<T>(f: impl FnOnce() -> T) -> Option<T> {
    let ran = catch_unwind(AssertUnwindSafe(f)).ok();
    if ran.is_none() {
        crate::log::error("net", "the server's own code panicked while it answered a request; that request was answered 500");
    }
    ran
}

/// What a request is answered with, whatever happens on the way.
fn respond_or_500<const CAPS: u32>(s: &Shared, req: &mut Req, watch: &Watch, now_ms: i64, fast_now: u64) -> Answer {
    held_to_its_request(|| server::respond_caps::<CAPS>(s, req, watch, now_ms, fast_now))
        .unwrap_or_else(|| Answer::Resp(server::panicked(s.app, req.header("referer"), req.wants_html())))
}

#[allow(clippy::too_many_arguments, clippy::vec_box)]
fn execute_req_caps<const CAPS: u32>(
    net: &Arc<Net>,
    handle: &Arc<WorkerHandle>,
    conn: &mut ReactorConn,
    token: mio::Token,
    registry: &mio::Registry,
    req: &mut Req,
    req_pool: &mut Vec<Box<Req>>,
    head: http::HeadMeta,
    out: &mut Vec<u8>,
    clock: &mut Clock,
) -> ConnAction {
    let s = &*net.shared;
    let head_only = req.method == "HEAD";
    if head_only {
        req.method.clear();
        req.method.push_str("GET");
    }
    if needs_peer::<CAPS>() {
        server::set_current_peer(conn.peer);
    }
    let last_now = net.fast_now();
    let now_ms = crate::run::now_ms();
    // One request of a connection at most: what was sent right behind a write, without waiting
    // for its answer, has to see that write.
    server::set_joins_round(std::mem::take(&mut conn.ahead), now_ms);
    // Fast-path SQLite write actor: coalesce concurrent writes on a single core inside one
    // WAL transaction without cross-core lock bouncing or blocking reactor workers.
    if !net.fast_writes.is_empty()
        && req.method != "GET"
        && !head_only
        && !req.path.starts_with("/_kumi")
        && req.uploads.is_empty()
        && let Some(ticket) = held_to_its_request(|| server::check_fast_write::<CAPS>(s, req, &net.fast_writes, now_ms)).flatten()
    {
        let mut boxed = req_pool.pop().unwrap_or_else(|| Box::new(Req::default()));
        std::mem::swap(&mut *boxed, req);
        // Refused by the writer when it waited longer than this, stopped when it runs longer
        // than that: past both, "nothing was saved" is true.
        let run = server::route_timeout_secs(s.app.routes[ticket.route].script).map_or(net.lim.run, Duration::from_secs);
        let limit_ms = run.saturating_add(QUEUE_TIME).saturating_add(WRITE_ANSWER_AFTER).as_millis() as u64;
        conn.state = ConnState::WaitingWrite { since_ms: last_now, limit_ms };
        net.submit_write::<CAPS>(WriteJob {
            worker: handle.clone(),
            tok_id: token.0,
            conn_gen: conn.conn_gen,
            req: boxed,
            head,
            head_only,
            peer: conn.peer,
            ticket,
            now_ms,
            fast_now: last_now,
        });
        return ConnAction::Wait;
    }
    let took_files = CAPS & CAP_FILES != 0 && !req.uploads.is_empty();
    let need_gate = net.offloaded.load(Ordering::Relaxed) > 0 || s.stuck.any();
    let slot = if need_gate {
        let g = net.gate.hold(QUEUE_TIME);
        if g.is_some() {
            handle.held_gate.store(true, Ordering::Release);
        }
        g
    } else {
        None
    };
    *handle.running_sock.lock().unwrap() = Some(Arc::clone(&conn.sock));
    let answer = if !need_gate || slot.is_some() {
        match respond_or_500::<CAPS>(s, req, &handle.watch, now_ms, last_now) {
            Answer::Live(live) if CAPS & CAP_LIVE != 0 => {
                let live_peer = conn.peer.or_else(|| conn.sock.peer_addr().ok().map(|a| a.ip()));
                match open_stream_reactor(net, live_peer, &handle.watch, live, req, head_only) {
                    OpenedReactor::Stream(pending) => {
                        *handle.running_sock.lock().unwrap() = None;
                        if slot.is_some() {
                            handle.held_gate.store(false, Ordering::Release);
                            drop(slot);
                        }
                        return ConnAction::Live(pending);
                    }
                    OpenedReactor::Answer(answer) => answer,
                }
            }
            answer => answer,
        }
    } else {
        let mut busy =
            Resp::fail_page(503, "overloaded", "The server is too busy to answer right now.", None, req.wants_html(), req.header("referer"), s.app.error_page);
        busy.headers.push(("retry-after".into(), "1".into()));
        Answer::Resp(busy)
    };
    *handle.running_sock.lock().unwrap() = None;
    let (resp, file) = match answer {
        Answer::Resp(resp) => (resp, None),
        Answer::File(resp, file) => (resp, Some(file)),
        Answer::Stream(stream_run) => {
            if slot.is_some() {
                handle.held_gate.store(false, Ordering::Release);
                drop(slot);
            }
            return ConnAction::OffloadStream(stream_run);
        }
        Answer::Ws(ws_up) => {
            let ws_peer = conn.peer.or_else(|| conn.sock.peer_addr().ok().map(|a| a.ip()));
            match LivePermit::reserve(net, ws_up.actor.as_ref(), ws_peer, req) {
                Ok(permit) => {
                    if slot.is_some() {
                        handle.held_gate.store(false, Ordering::Release);
                        drop(slot);
                    }
                    return ConnAction::OffloadWs(ws_up, permit);
                }
                Err(resp) => (resp, None),
            }
        }
        Answer::Abandoned => {
            if let Some(slot) = slot {
                std::mem::forget(slot);
            }
            return ConnAction::Abandoned;
        }
        Answer::Live(_) => {
            if slot.is_some() {
                handle.held_gate.store(false, Ordering::Release);
                drop(slot);
            }
            return ConnAction::Close;
        }
    };
    if slot.is_some() {
        handle.held_gate.store(false, Ordering::Release);
        drop(slot);
    }
    if let Some(file) = file {
        if CAPS & CAP_FILES != 0 {
            if CAPS & CAP_LIVE != 0 {
                net.push_left();
            }
            return ConnAction::OffloadFile { resp, file, head_only };
        }
        return ConnAction::Close;
    }
    let keep = head.keep_alive && !conn.evicted && !net.shutting_down.load(Ordering::Relaxed) && net.counted.load(Ordering::Relaxed) < net.soft;
    match write_resp_nb(&conn.sock, out, &resp, head_only, !keep, clock.date_at(now_ms)) {
        Ok(None) => {
            if CAPS & CAP_LIVE != 0 {
                if took_files { net.push_left() } else { net.push_own(&handle.push_watch) }
            }
            if !keep {
                return ConnAction::Close;
            }
            conn.state = ConnState::ReadHead { idle: true, since_ms: net.fast_now(), searched: 0 };
            ConnAction::Wait
        }
        Ok(Some((data, pos))) => {
            if CAPS & CAP_LIVE != 0 {
                net.push_left();
            }
            conn.state = ConnState::WritePending { data, pos, close: !keep, drain_after: false, since_ms: net.fast_now() };
            if Arc::get_mut(&mut conn.sock).and_then(|s| registry.reregister(s, token, Interest::WRITABLE).ok()).is_none() {
                return ConnAction::Close;
            }
            ConnAction::Wait
        }
        Err(_) => {
            if CAPS & CAP_LIVE != 0 {
                net.push_left();
            }
            ConnAction::Close
        }
    }
}

#[allow(clippy::too_many_arguments, clippy::vec_box)]
fn drive_conn_caps<const CAPS: u32>(
    net: &Arc<Net>,
    handle: &Arc<WorkerHandle>,
    conn: &mut ReactorConn,
    token: mio::Token,
    registry: &mio::Registry,
    scratch_req: &mut Req,
    req_pool: &mut Vec<Box<Req>>,
    header_pool: &mut Vec<(String, String)>,
    out: &mut Vec<u8>,
    clock: &mut Clock,
) -> ConnAction {
    let s = &*net.shared;
    loop {
        match &mut conn.state {
            ConnState::WaitingWrite { .. } => return ConnAction::Wait,
            ConnState::DrainClose { .. } => return drain_conn_nb(conn, net.fast_now()),
            ConnState::WritePending { data, pos, close, drain_after, .. } => {
                while *pos < data.len() {
                    match (&*conn.sock).write(&data[*pos..]) {
                        Ok(0) => return ConnAction::Close,
                        Ok(n) => *pos += n,
                        Err(e) if e.kind() == ErrorKind::Interrupted => {}
                        Err(e) if e.kind() == ErrorKind::WouldBlock => return ConnAction::Wait,
                        Err(_) => return ConnAction::Close,
                    }
                }
                let (close, drain_after) = (*close, *drain_after);
                if close {
                    if drain_after {
                        let _ = conn.sock.shutdown(Shutdown::Write);
                        conn.state = ConnState::DrainClose { since_ms: net.fast_now(), dropped: 0 };
                        if Arc::get_mut(&mut conn.sock).and_then(|s| registry.reregister(s, token, Interest::READABLE).ok()).is_none() {
                            return ConnAction::Close;
                        }
                        return drain_conn_nb(conn, net.fast_now());
                    }
                    return ConnAction::Close;
                }
                conn.state = ConnState::ReadHead { idle: true, since_ms: net.fast_now(), searched: 0 };
                if Arc::get_mut(&mut conn.sock).and_then(|s| registry.reregister(s, token, Interest::READABLE).ok()).is_none() {
                    return ConnAction::Close;
                }
                if conn.buf.unread().is_empty() {
                    return ConnAction::Wait;
                }
            }
            ConnState::ReadHead { idle, since_ms, searched } => {
                while conn.buf.unread().starts_with(b"\r\n") {
                    conn.buf.consume(2);
                    *searched = 0;
                }
                let head_len = loop {
                    if let Some(n) = http::head_end(conn.buf.unread(), *searched) {
                        break n;
                    }
                    *searched = conn.buf.unread().len();
                    if *searched > HEAD_LIMIT {
                        return start_refuse_nb(conn, token, registry, out, clock, &Resp::error(431, code(431), false), net.fast_now());
                    }
                    let mut sock_ref = &*conn.sock;
                    conn.ahead = false;
                    match conn.buf.fill_from(&mut sock_ref) {
                        Ok(0) => return ConnAction::Close,
                        Ok(_) => {
                            while conn.buf.unread().starts_with(b"\r\n") {
                                conn.buf.consume(2);
                                *searched = 0;
                            }
                            if *idle && !conn.buf.unread().is_empty() {
                                *idle = false;
                                *since_ms = net.fast_now();
                            }
                        }
                        Err(e) if e.kind() == ErrorKind::WouldBlock => return ConnAction::Wait,
                        Err(_) => return ConnAction::Close,
                    }
                };
                if head_len > HEAD_LIMIT {
                    return start_refuse_nb(conn, token, registry, out, clock, &Resp::error(431, code(431), false), net.fast_now());
                }
                let head_since = *since_ms;
                let head = match http::parse_head_into(&conn.buf.unread()[..head_len], scratch_req, header_pool) {
                    Ok(h) => h,
                    Err(status) => return start_refuse_nb(conn, token, registry, out, clock, &Resp::error(status, code(status), false), net.fast_now()),
                };
                conn.buf.consume(head_len);
                let multipart = if CAPS & CAP_FILES != 0 && crate::files::in_use() {
                    scratch_req.header("content-type").and_then(crate::multipart::boundary_of)
                } else {
                    None
                };
                match head.framing {
                    Framing::Length(0) => {
                        let act = execute_req_caps::<CAPS>(net, handle, conn, token, registry, scratch_req, req_pool, head, out, clock);
                        if out.capacity() > INLINE_BODY {
                            *out = Vec::with_capacity(512);
                        }
                        if scratch_req.body.capacity() > 4096 {
                            scratch_req.body = Vec::new();
                        }
                        if !matches!(act, ConnAction::Wait) || !matches!(conn.state, ConnState::ReadHead { .. }) || conn.buf.unread().is_empty() {
                            return act;
                        }
                    }
                    Framing::Length(n) if CAPS & CAP_FILES != 0 && multipart.is_some() => {
                        let boundary = multipart.unwrap();
                        if conn.buf.unread().len() >= n {
                            let upload = match server::upload_gate(s, scratch_req, n as u64) {
                                Ok(upload) => upload,
                                Err(no) => {
                                    let resp = no.to.map_or_else(|| Resp::error(no.status, code(no.status), false), Resp::redirect);
                                    return start_refuse_nb(conn, token, registry, out, clock, &resp, net.fast_now());
                                }
                            };
                            let room =
                                upload.files.iter().fold(s.cfg.max_body as u64, |sum, (_, bytes, most)| sum.saturating_add(bytes.saturating_mul(*most as u64)));
                            if n as u64 > room {
                                return start_refuse_nb(conn, token, registry, out, clock, &Resp::error(413, code(413), false), net.fast_now());
                            }
                            let limits = crate::multipart::Limits { fields: s.cfg.max_body, files: upload.files };
                            let mut parser = crate::multipart::Parser::new(&boundary, limits, &crate::files::temp_dir()).anonymous(upload.anonymous);
                            let res = parser.feed(&conn.buf.unread()[..n]).and_then(|()| parser.finish());
                            conn.buf.consume(n);
                            match res {
                                Ok(form) => scratch_req.take_form(form),
                                Err(why) => return start_refuse_nb(conn, token, registry, out, clock, &Resp::error(why.0, code(why.0), false), net.fast_now()),
                            }
                            let act = execute_req_caps::<CAPS>(net, handle, conn, token, registry, scratch_req, req_pool, head, out, clock);
                            if !matches!(act, ConnAction::Wait) || !matches!(conn.state, ConnState::ReadHead { .. }) || conn.buf.unread().is_empty() {
                                return act;
                            }
                        } else {
                            let req = Box::new(std::mem::take(scratch_req));
                            return ConnAction::OffloadMultipart { req, head, boundary, need: n, since_ms: head_since };
                        }
                    }
                    Framing::Length(n)
                        if n > if CAPS & CAP_FILES != 0 {
                            crate::files::local_upload_limit(scratch_req).unwrap_or(s.cfg.max_body).max(s.cfg.max_body)
                        } else {
                            s.cfg.max_body
                        } =>
                    {
                        let mut resp = Resp::error(413, code(413), false);
                        server::apply_default_cors(&mut resp, scratch_req);
                        return start_refuse_nb(conn, token, registry, out, clock, &resp, net.fast_now());
                    }
                    Framing::Length(n) => {
                        let have = conn.buf.unread().len().min(n);
                        if have == n {
                            scratch_req.body.clear();
                            scratch_req.body.extend_from_slice(&conn.buf.unread()[..n]);
                            conn.buf.consume(n);
                            let act = execute_req_caps::<CAPS>(net, handle, conn, token, registry, scratch_req, req_pool, head, out, clock);
                            if out.capacity() > INLINE_BODY {
                                *out = Vec::with_capacity(512);
                            }
                            if scratch_req.body.capacity() > 4096 {
                                scratch_req.body = Vec::new();
                            }
                            if !matches!(act, ConnAction::Wait) || !matches!(conn.state, ConnState::ReadHead { .. }) || conn.buf.unread().is_empty() {
                                return act;
                            }
                        } else {
                            let body = start_body(n, &conn.buf.unread()[..have]);
                            conn.buf.consume(have);
                            if head.expect_continue && write_continue_nb(&conn.sock).is_err() {
                                return ConnAction::Close;
                            }
                            let req = Box::new(std::mem::take(scratch_req));
                            conn.state = ConnState::ReadBodyLen { req, head, body, need: n, since_ms: head_since };
                        }
                    }
                    Framing::Chunked => {
                        if head.expect_continue && write_continue_nb(&conn.sock).is_err() {
                            return ConnAction::Close;
                        }
                        let body_limit = if CAPS & CAP_FILES != 0 {
                            crate::files::local_upload_limit(scratch_req).unwrap_or(s.cfg.max_body).max(s.cfg.max_body)
                        } else {
                            s.cfg.max_body
                        };
                        let mut chunks = Chunked::new(body_limit);
                        match chunks.feed(conn.buf.unread()) {
                            Ok((used, true)) => {
                                conn.buf.consume(used);
                                scratch_req.body = chunks.body;
                                if CAPS & CAP_FILES != 0
                                    && let Some(boundary) = multipart
                                    && let Some(act) = parse_chunked_multipart(s, conn, token, registry, scratch_req, &boundary, out, clock, net.fast_now())
                                {
                                    return act;
                                }
                                let act = execute_req_caps::<CAPS>(net, handle, conn, token, registry, scratch_req, req_pool, head, out, clock);
                                if !matches!(act, ConnAction::Wait) || !matches!(conn.state, ConnState::ReadHead { .. }) || conn.buf.unread().is_empty() {
                                    return act;
                                }
                            }
                            Ok((used, false)) => {
                                conn.buf.consume(used);
                                let req = Box::new(std::mem::take(scratch_req));
                                conn.state = ConnState::ReadBodyChunked { req, head, chunks, multipart, since_ms: head_since };
                            }
                            Err(status) => {
                                return start_refuse_nb(conn, token, registry, out, clock, &Resp::error(status, code(status), false), net.fast_now());
                            }
                        }
                    }
                }
            }
            ConnState::ReadBodyLen { body, need, .. } => {
                conn.ahead = false;
                while body.len() < *need {
                    let left = *need - body.len();
                    let mut tmp = [0u8; 8192];
                    let ask = left.min(tmp.len());
                    match (&*conn.sock).read(&mut tmp[..ask]) {
                        Ok(0) => return ConnAction::Close,
                        Ok(n) => body.extend_from_slice(&tmp[..n]),
                        Err(e) if e.kind() == ErrorKind::Interrupted => {}
                        Err(e) if e.kind() == ErrorKind::WouldBlock => return ConnAction::Wait,
                        Err(_) => return ConnAction::Close,
                    }
                }
                let ConnState::ReadBodyLen { mut req, head, body, .. } =
                    std::mem::replace(&mut conn.state, ConnState::ReadHead { idle: true, since_ms: net.fast_now(), searched: 0 })
                else {
                    unreachable!()
                };
                req.body = body;
                let act = execute_req_caps::<CAPS>(net, handle, conn, token, registry, &mut req, req_pool, head, out, clock);
                *scratch_req = *req;
                if scratch_req.body.capacity() > 4096 {
                    scratch_req.body = Vec::new();
                }
                if !matches!(act, ConnAction::Wait) || !matches!(conn.state, ConnState::ReadHead { .. }) {
                    return act;
                }
            }
            ConnState::ReadBodyChunked { req, chunks, .. } => {
                conn.ahead = false;
                let done = loop {
                    match chunks.feed(conn.buf.unread()) {
                        Ok((used, true)) => {
                            conn.buf.consume(used);
                            break true;
                        }
                        Ok((used, false)) => {
                            conn.buf.consume(used);
                        }
                        Err(status) => {
                            let mut resp = Resp::error(status, code(status), false);
                            server::apply_default_cors(&mut resp, req);
                            return start_refuse_nb(conn, token, registry, out, clock, &resp, net.fast_now());
                        }
                    }
                    let mut sock_ref = &*conn.sock;
                    match conn.buf.fill_from(&mut sock_ref) {
                        Ok(0) => return ConnAction::Close,
                        Ok(_) => {}
                        Err(e) if e.kind() == ErrorKind::Interrupted => {}
                        Err(e) if e.kind() == ErrorKind::WouldBlock => break false,
                        Err(_) => return ConnAction::Close,
                    }
                };
                if !done {
                    return ConnAction::Wait;
                }
                let ConnState::ReadBodyChunked { mut req, head, chunks, multipart, .. } =
                    std::mem::replace(&mut conn.state, ConnState::ReadHead { idle: true, since_ms: net.fast_now(), searched: 0 })
                else {
                    unreachable!()
                };
                req.body = chunks.body;
                if CAPS & CAP_FILES != 0
                    && let Some(boundary) = multipart
                    && let Some(act) = parse_chunked_multipart(s, conn, token, registry, &mut req, &boundary, out, clock, net.fast_now())
                {
                    return act;
                }
                let act = execute_req_caps::<CAPS>(net, handle, conn, token, registry, &mut req, req_pool, head, out, clock);
                *scratch_req = *req;
                if scratch_req.body.capacity() > 4096 {
                    scratch_req.body = Vec::new();
                }
                if !matches!(act, ConnAction::Wait) || !matches!(conn.state, ConnState::ReadHead { .. }) {
                    return act;
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn parse_chunked_multipart(
    s: &Shared,
    conn: &mut ReactorConn,
    token: mio::Token,
    registry: &mio::Registry,
    req: &mut Req,
    boundary: &str,
    out: &mut Vec<u8>,
    clock: &mut Clock,
    now: u64,
) -> Option<ConnAction> {
    let upload = match server::upload_gate(s, req, req.body.len() as u64) {
        Ok(upload) => upload,
        Err(no) => {
            let resp = no.to.map_or_else(|| Resp::error(no.status, code(no.status), false), Resp::redirect);
            return Some(start_refuse_nb(conn, token, registry, out, clock, &resp, now));
        }
    };
    let limits = crate::multipart::Limits { fields: s.cfg.max_body, files: upload.files };
    let mut parser = crate::multipart::Parser::new(boundary, limits, &crate::files::temp_dir()).anonymous(upload.anonymous);
    match req.body.chunks(64 * 1024).try_for_each(|piece| parser.feed(piece)).and_then(|()| parser.finish()) {
        Ok(form) => {
            req.take_form(form);
            None
        }
        Err(why) => Some(start_refuse_nb(conn, token, registry, out, clock, &Resp::error(why.0, code(why.0), false), now)),
    }
}

/// Settles a worker's accounts when its thread ends, a panic included: without it the worker
/// kept its place, was given one new connection after the other that nobody read, and its
/// connections counted against the limits for good.
struct WorkerEnd<'a> {
    handle: &'a WorkerHandle,
    counted: &'a AtomicUsize,
    sockets: &'a AtomicUsize,
}

impl Drop for WorkerEnd<'_> {
    fn drop(&mut self) {
        let mut inbox = self.handle.inbox.lock().unwrap_or_else(|e| e.into_inner());
        self.handle.abandoned.store(true, Ordering::Release);
        inbox.clear();
        // Everything the worker was given and has not closed: what lay in its inbox too.
        let held = self.handle.active.swap(0, Ordering::Relaxed);
        self.counted.fetch_sub(held, Ordering::Relaxed);
        self.sockets.fetch_sub(held, Ordering::Relaxed);
        drop(inbox);
        *self.handle.running_sock.lock().unwrap_or_else(|e| e.into_inner()) = None;
        self.handle.held_gate.store(false, Ordering::Release);
        if std::thread::panicking() {
            crate::log::error("net", "a connection thread panicked; its connections were closed and the next one starts another");
        }
    }
}

/// One less when it goes out of scope, also when that is by a panic.
struct OneLess<'a>(&'a AtomicUsize);

impl Drop for OneLess<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

fn reactor_worker_caps<const CAPS: u32>(net: Arc<Net>, slot_idx: usize, handle: Arc<WorkerHandle>, mut poll: mio::Poll) {
    // First, so that it goes last: the sockets are closed by then.
    let _end = WorkerEnd { handle: &handle, counted: &net.counted, sockets: &net.sockets };
    let _local_db = server::LocalReaderGuard::enter();
    let mut events = mio::Events::with_capacity(256);
    let mut conns: Vec<Option<ReactorConn>> = Vec::with_capacity(64);
    let mut free_slots: Vec<usize> = Vec::new();
    let mut alive: usize = 0;
    let mut next_conn_gen: u64 = 0;
    let mut scratch_req = Req::default();
    let mut req_pool: Vec<Box<Req>> = Vec::with_capacity(16);
    let mut header_pool: Vec<(String, String)> = Vec::with_capacity(8);
    let mut out: Vec<u8> = Vec::with_capacity(2048);
    let mut clock = Clock::default();
    let mut last_sweep_ms = net.fast_now();
    let mut empty_since: Option<Instant> = None;
    let mut to_drive: Vec<usize> = Vec::with_capacity(64);

    let finish_action = |net: &Arc<Net>,
                         handle: &Arc<WorkerHandle>,
                         poll: &mio::Poll,
                         conns: &mut Vec<Option<ReactorConn>>,
                         free_slots: &mut Vec<usize>,
                         alive: &mut usize,
                         tok_id: usize,
                         act: ConnAction| {
        let idx = tok_id - 1;
        match act {
            ConnAction::Wait => {}
            ConnAction::Close => {
                if let Some(mut conn) = conns.get_mut(idx).and_then(Option::take) {
                    *alive -= 1;
                    free_slots.push(idx);
                    if let Some(s) = Arc::get_mut(&mut conn.sock) {
                        let _ = poll.registry().deregister(s);
                    }
                    drop(conn);
                    net.counted.fetch_sub(1, Ordering::Relaxed);
                    net.sockets.fetch_sub(1, Ordering::Relaxed);
                    handle.active.fetch_sub(1, Ordering::Relaxed);
                }
            }
            ConnAction::Abandoned => {
                if let Some(mut conn) = conns.get_mut(idx).and_then(Option::take) {
                    *alive -= 1;
                    free_slots.push(idx);
                    if let Some(s) = Arc::get_mut(&mut conn.sock) {
                        let _ = poll.registry().deregister(s);
                    }
                    drop(conn);
                    net.sockets.fetch_sub(1, Ordering::Relaxed);
                    handle.active.fetch_sub(1, Ordering::Relaxed);
                }
            }
            ConnAction::Live(pending) if CAPS & CAP_LIVE != 0 => {
                if let Some(mut conn) = conns.get_mut(idx).and_then(Option::take) {
                    *alive -= 1;
                    free_slots.push(idx);
                    if let Some(s) = Arc::get_mut(&mut conn.sock) {
                        let _ = poll.registry().deregister(s);
                    }
                    net.counted.fetch_sub(1, Ordering::Relaxed);
                    net.sockets.fetch_sub(1, Ordering::Relaxed);
                    handle.active.fetch_sub(1, Ordering::Relaxed);
                    if let Ok(mio_sock) = Arc::try_unwrap(conn.sock) {
                        let sock: TcpStream = mio_sock.into();
                        let _ = start_stream_sock(net, sock, *pending);
                    } else {
                        net.shared.hub.unsubscribe(&pending.topics);
                        net.release(&pending.caller);
                    }
                }
            }
            ConnAction::Live(_) => {}
            ConnAction::OffloadFile { resp, file, head_only } if CAPS & CAP_FILES != 0 => {
                if let Some(mut conn) = conns.get_mut(idx).and_then(Option::take) {
                    *alive -= 1;
                    free_slots.push(idx);
                    if let Some(s) = Arc::get_mut(&mut conn.sock) {
                        let _ = poll.registry().deregister(s);
                    }
                    handle.active.fetch_sub(1, Ordering::Relaxed);
                    if let Ok(mio_sock) = Arc::try_unwrap(conn.sock) {
                        let sock: TcpStream = mio_sock.into();
                        let id = net.next_id.fetch_add(1, Ordering::Relaxed);
                        let now = net.now();
                        let entry = Arc::new(Entry {
                            sock,
                            state: AtomicU64::new(pack(WRITE, now)),
                            held_gate: AtomicBool::new(false),
                            watch: Watch::default(),
                            push_watch: Watch::default(),
                        });
                        net.conns.lock().unwrap().insert(id, entry.clone());
                        let n = net.clone();
                        if spawn("kumi-file", move || {
                            let done = Done { net: &n, id, entry: &entry };
                            let mut word = done.entry.state.load(Ordering::Acquire);
                            let mut out = Vec::with_capacity(512);
                            let mut clock = Clock::default();
                            let _ = send_open_file(done.net, done.entry, &mut word, &mut out, &mut clock, &resp, file, head_only, true);
                        })
                        .is_err()
                        {
                            net.conns.lock().unwrap().remove(&id);
                            net.counted.fetch_sub(1, Ordering::Relaxed);
                            net.sockets.fetch_sub(1, Ordering::Relaxed);
                        }
                    } else {
                        net.counted.fetch_sub(1, Ordering::Relaxed);
                        net.sockets.fetch_sub(1, Ordering::Relaxed);
                    }
                }
            }
            ConnAction::OffloadFile { .. } => {}
            ConnAction::OffloadStream(stream_run) => {
                if let Some(mut conn) = conns.get_mut(idx).and_then(Option::take) {
                    *alive -= 1;
                    free_slots.push(idx);
                    if let Some(s) = Arc::get_mut(&mut conn.sock) {
                        let _ = poll.registry().deregister(s);
                    }
                    handle.active.fetch_sub(1, Ordering::Relaxed);
                    if let Ok(mio_sock) = Arc::try_unwrap(conn.sock) {
                        let sock: TcpStream = mio_sock.into();
                        let id = net.next_id.fetch_add(1, Ordering::Relaxed);
                        let now = net.now();
                        let watch = Watch::default();
                        if needs_peer::<CAPS>() {
                            let _ = watch.peer.set(conn.peer);
                        }
                        let entry = Arc::new(Entry {
                            sock,
                            state: AtomicU64::new(pack(RUN, now)),
                            held_gate: AtomicBool::new(false),
                            watch,
                            push_watch: Watch::default(),
                        });
                        net.conns.lock().unwrap().insert(id, entry.clone());
                        let n = net.clone();
                        if spawn("kumi-sse", move || {
                            let done = Done { net: &n, id, entry: &entry };
                            let mut word = done.entry.state.load(Ordering::Acquire);
                            let mut out = Vec::with_capacity(512);
                            let mut clock = Clock::default();
                            if let Some(send) = SEND_STREAM.get() {
                                let _ = send(done.net, done.entry, &mut word, &mut out, &mut clock, *stream_run);
                            }
                        })
                        .is_err()
                        {
                            net.conns.lock().unwrap().remove(&id);
                            net.counted.fetch_sub(1, Ordering::Relaxed);
                            net.sockets.fetch_sub(1, Ordering::Relaxed);
                        }
                    } else {
                        net.counted.fetch_sub(1, Ordering::Relaxed);
                        net.sockets.fetch_sub(1, Ordering::Relaxed);
                    }
                }
            }
            ConnAction::OffloadWs(ws_up, permit) => {
                if let Some(mut conn) = conns.get_mut(idx).and_then(Option::take) {
                    *alive -= 1;
                    free_slots.push(idx);
                    if let Some(s) = Arc::get_mut(&mut conn.sock) {
                        let _ = poll.registry().deregister(s);
                    }
                    handle.active.fetch_sub(1, Ordering::Relaxed);
                    if CAPS & CAP_LIVE != 0
                        && let Ok(mio_sock) = Arc::try_unwrap(conn.sock)
                        && let sock = TcpStream::from(mio_sock)
                        && let Ok(entry_sock) = sock.try_clone()
                    {
                        let id = net.next_id.fetch_add(1, Ordering::Relaxed);
                        let now = net.now();
                        let entry = Arc::new(Entry {
                            sock: entry_sock,
                            state: AtomicU64::new(pack(RUN, now)),
                            held_gate: AtomicBool::new(false),
                            watch: Watch::default(),
                            push_watch: Watch::default(),
                        });
                        net.conns.lock().unwrap().insert(id, entry.clone());
                        let n = net.clone();
                        if spawn("kumi-ws", move || {
                            let done = Done { net: &n, id, entry: &entry };
                            permit.serve::<CAPS>(sock, &done.entry.push_watch, *ws_up, id);
                        })
                        .is_err()
                        {
                            net.conns.lock().unwrap().remove(&id);
                            net.counted.fetch_sub(1, Ordering::Relaxed);
                            net.sockets.fetch_sub(1, Ordering::Relaxed);
                        }
                    } else {
                        drop(permit);
                        net.counted.fetch_sub(1, Ordering::Relaxed);
                        net.sockets.fetch_sub(1, Ordering::Relaxed);
                    }
                }
            }
            ConnAction::OffloadMultipart { req, head, boundary, need, since_ms } if CAPS & CAP_FILES != 0 => {
                if let Some(mut conn) = conns.get_mut(idx).and_then(Option::take) {
                    *alive -= 1;
                    free_slots.push(idx);
                    if let Some(s) = Arc::get_mut(&mut conn.sock) {
                        let _ = poll.registry().deregister(s);
                    }
                    handle.active.fetch_sub(1, Ordering::Relaxed);
                    if let Ok(mio_sock) = Arc::try_unwrap(conn.sock) {
                        let sock: TcpStream = mio_sock.into();
                        let id = net.next_id.fetch_add(1, Ordering::Relaxed);
                        let watch = Watch::default();
                        if needs_peer::<CAPS>() {
                            let _ = watch.peer.set(conn.peer);
                        }
                        let entry = Arc::new(Entry {
                            sock,
                            state: AtomicU64::new(pack(HEAD, since_ms)),
                            held_gate: AtomicBool::new(false),
                            watch,
                            push_watch: Watch::default(),
                        });
                        net.conns.lock().unwrap().insert(id, entry.clone());
                        net.offloaded.fetch_add(1, Ordering::Relaxed);
                        let n = net.clone();
                        let buf = conn.buf;
                        if spawn("kumi-upload", move || {
                            let done = Done { net: &n, id, entry: &entry };
                            let _offloaded = OneLess(&done.net.offloaded);
                            let _ = finish_offload_multipart::<CAPS>(done.net, done.entry, *req, head, boundary, need, buf);
                        })
                        .is_err()
                        {
                            net.offloaded.fetch_sub(1, Ordering::Relaxed);
                            net.conns.lock().unwrap().remove(&id);
                            net.counted.fetch_sub(1, Ordering::Relaxed);
                            net.sockets.fetch_sub(1, Ordering::Relaxed);
                        }
                    } else {
                        net.counted.fetch_sub(1, Ordering::Relaxed);
                        net.sockets.fetch_sub(1, Ordering::Relaxed);
                    }
                }
            }
            ConnAction::OffloadMultipart { .. } => {}
        }
    };

    loop {
        let timeout = if alive == 0 { if slot_idx > 0 { Some(Duration::from_secs(1)) } else { None } } else { Some(Duration::from_millis(200)) };
        if let Err(e) = poll.poll(&mut events, timeout) {
            if e.kind() == ErrorKind::Interrupted {
                continue;
            }
            break;
        }
        // Admit newly accepted connections from inbox (lock-free check in steady state).
        if handle.inbox_pending.swap(false, Ordering::Acquire) {
            let mut arrived = {
                let mut inbox = handle.inbox.lock().unwrap();
                if inbox.is_empty() { Vec::new() } else { std::mem::take(&mut *inbox) }
            };
            if !arrived.is_empty() {
                empty_since = None;
                let now = net.fast_now();
                for inc in arrived.drain(..) {
                    let mut mio_sock = mio::net::TcpStream::from_std(inc.sock);
                    let idx = match free_slots.pop() {
                        Some(i) => i,
                        None => {
                            conns.push(None);
                            conns.len() - 1
                        }
                    };
                    let tok_id = idx + 1;
                    if poll.registry().register(&mut mio_sock, mio::Token(tok_id), Interest::READABLE).is_err() {
                        free_slots.push(idx);
                        net.counted.fetch_sub(1, Ordering::Relaxed);
                        net.sockets.fetch_sub(1, Ordering::Relaxed);
                        handle.active.fetch_sub(1, Ordering::Relaxed);
                        continue;
                    }
                    next_conn_gen = next_conn_gen.wrapping_add(1);
                    conns[idx] = Some(ReactorConn {
                        sock: Arc::new(mio_sock),
                        peer: inc.peer,
                        conn_gen: next_conn_gen,
                        buf: Buf::new(),
                        state: ConnState::ReadHead { idle: true, since_ms: now, searched: 0 },
                        evicted: false,
                        ahead: false,
                    });
                    alive += 1;
                    to_drive.push(tok_id);
                }
            }
        }
        // Deliver completed fast-write responses from the SQLite writer actor.
        if handle.done_writes_pending.swap(false, Ordering::Acquire) {
            let mut finished = {
                let mut dw = handle.done_writes.lock().unwrap();
                if dw.is_empty() { Vec::new() } else { std::mem::take(&mut *dw) }
            };
            for mut done in finished.drain(..) {
                header_pool.append(&mut done.req.headers);
                done.req.body.clear();
                if done.req.body.capacity() > 4096 {
                    done.req.body = Vec::new();
                }
                if req_pool.len() < 32 {
                    req_pool.push(done.req);
                }
                let Some(conn) = conns
                    .get_mut(done.tok_id - 1)
                    .and_then(Option::as_mut)
                    .filter(|c| c.conn_gen == done.conn_gen && matches!(c.state, ConnState::WaitingWrite { .. }))
                else {
                    continue;
                };
                let keep =
                    done.head.keep_alive && !conn.evicted && !net.shutting_down.load(Ordering::Relaxed) && net.counted.load(Ordering::Relaxed) < net.soft;
                let act = match write_resp_nb(&conn.sock, &mut out, &done.resp, done.head_only, !keep, clock.date_at(done.now_ms)) {
                    Ok(None) => {
                        if out.capacity() > INLINE_BODY {
                            out = Vec::with_capacity(512);
                        }
                        if !keep {
                            ConnAction::Close
                        } else {
                            conn.state = ConnState::ReadHead { idle: true, since_ms: net.fast_now(), searched: 0 };
                            if !conn.buf.unread().is_empty() {
                                to_drive.push(done.tok_id);
                            }
                            ConnAction::Wait
                        }
                    }
                    Ok(Some((data, pos))) => {
                        conn.state = ConnState::WritePending { data, pos, close: !keep, drain_after: false, since_ms: net.fast_now() };
                        if Arc::get_mut(&mut conn.sock).and_then(|s| poll.registry().reregister(s, mio::Token(done.tok_id), Interest::WRITABLE).ok()).is_none()
                        {
                            ConnAction::Close
                        } else {
                            ConnAction::Wait
                        }
                    }
                    Err(_) => ConnAction::Close,
                };
                finish_action(&net, &handle, &poll, &mut conns, &mut free_slots, &mut alive, done.tok_id, act);
            }
        }
        for ev in &events {
            if ev.token() != WAKE_TOKEN {
                to_drive.push(ev.token().0);
            }
        }
        // With several connections ready, everything that has arrived is taken in before any of
        // it runs: the reads among those requests can then share one snapshot of the database.
        let together = to_drive.len() > 1;
        let now = net.fast_now();
        for tok_id in &to_drive {
            let Some(conn) = conns.get_mut(tok_id - 1).and_then(Option::as_mut) else { continue };
            if together { conn.receive_ahead(now) } else { conn.ahead = false }
        }
        for tok_id in to_drive.drain(..) {
            let Some(conn) = conns.get_mut(tok_id - 1).and_then(Option::as_mut) else { continue };
            let act = drive_conn_caps::<CAPS>(
                &net,
                &handle,
                conn,
                mio::Token(tok_id),
                poll.registry(),
                &mut scratch_req,
                &mut req_pool,
                &mut header_pool,
                &mut out,
                &mut clock,
            );
            finish_action(&net, &handle, &poll, &mut conns, &mut free_slots, &mut alive, tok_id, act);
        }
        if together {
            server::end_round();
        }
        let shutting_down = net.shutting_down.load(Ordering::Acquire);
        let asked_evict = handle.evict_asked.swap(false, Ordering::AcqRel);
        let fast_now = net.fast_now();
        let need_sweep = shutting_down || asked_evict || fast_now.saturating_sub(last_sweep_ms) >= 200 || net.counted.load(Ordering::Relaxed) >= net.soft;
        if need_sweep {
            let now = net.now();
            last_sweep_ms = now;
            net.coarse_now.store(now, Ordering::Relaxed);
            let ms = |d: Duration| d.as_millis() as u64;
            let mut close_ids = Vec::new();
            let mut timeout_ids = Vec::new();
            let mut write_timeout_ids = Vec::new();
            let mut idle_candidates: Vec<(u64, usize)> = Vec::new();
            let mut earliest_idle = u64::MAX;
            for (idx, slot) in conns.iter().enumerate() {
                let Some(conn) = slot else { continue };
                let tok_id = idx + 1;
                match &conn.state {
                    ConnState::ReadHead { idle: true, since_ms, .. } => {
                        let age = now.saturating_sub(*since_ms);
                        if shutting_down || age >= ms(net.lim.idle) {
                            close_ids.push(tok_id);
                        } else {
                            earliest_idle = earliest_idle.min(*since_ms);
                            if age >= ms(SPARE_AFTER) {
                                idle_candidates.push((*since_ms, tok_id));
                            }
                        }
                    }
                    ConnState::ReadHead { idle: false, since_ms, .. } => {
                        if now.saturating_sub(*since_ms) >= ms(HEAD_TIME.min(net.lim.request)) {
                            timeout_ids.push(tok_id);
                        }
                    }
                    ConnState::ReadBodyLen { since_ms, .. } | ConnState::ReadBodyChunked { since_ms, .. } => {
                        if now.saturating_sub(*since_ms) >= ms(net.lim.request) {
                            timeout_ids.push(tok_id);
                        }
                    }
                    ConnState::WritePending { since_ms, .. } => {
                        if now.saturating_sub(*since_ms) >= ms(WRITE_TIME) {
                            close_ids.push(tok_id);
                        }
                    }
                    ConnState::WaitingWrite { since_ms, limit_ms } => {
                        if now.saturating_sub(*since_ms) >= *limit_ms {
                            write_timeout_ids.push(tok_id);
                        }
                    }
                    ConnState::DrainClose { since_ms, .. } => {
                        if now.saturating_sub(*since_ms) >= 1000 {
                            close_ids.push(tok_id);
                        }
                    }
                }
            }
            for tok_id in close_ids {
                finish_action(&net, &handle, &poll, &mut conns, &mut free_slots, &mut alive, tok_id, ConnAction::Close);
            }
            for tok_id in timeout_ids {
                if let Some(conn) = conns.get_mut(tok_id - 1).and_then(Option::as_mut) {
                    let act = start_refuse_nb(conn, mio::Token(tok_id), poll.registry(), &mut out, &mut clock, &Resp::error(408, code(408), false), now);
                    finish_action(&net, &handle, &poll, &mut conns, &mut free_slots, &mut alive, tok_id, act);
                }
            }
            for tok_id in write_timeout_ids {
                if let Some(conn) = conns.get_mut(tok_id - 1).and_then(Option::as_mut) {
                    let resp = Resp::fail_page(504, "run_timeout", RAN_TOO_LONG, None, false, None, net.shared.app.error_page);
                    let act = start_refuse_nb(conn, mio::Token(tok_id), poll.registry(), &mut out, &mut clock, &resp, now);
                    finish_action(&net, &handle, &poll, &mut conns, &mut free_slots, &mut alive, tok_id, act);
                }
            }
            if asked_evict || net.counted.load(Ordering::Relaxed) >= net.soft {
                crate::order::pairs(&mut idle_candidates);
                let target =
                    if asked_evict { net.lim.max_connections.saturating_sub(1).min(net.fd_budget.saturating_sub(1)) } else { net.lim.max_connections * 3 / 4 };
                for (_, tok_id) in idle_candidates {
                    if !asked_evict && net.counted.load(Ordering::Relaxed) <= target {
                        break;
                    }
                    if conns.get(tok_id - 1).is_some_and(Option::is_some) {
                        finish_action(&net, &handle, &poll, &mut conns, &mut free_slots, &mut alive, tok_id, ConnAction::Close);
                        if asked_evict && net.counted.load(Ordering::Relaxed) <= target {
                            break;
                        }
                    }
                }
                if asked_evict {
                    let _g = net.evict_lock.lock().unwrap();
                    net.evict_done.notify_all();
                }
            }
            let mut next_earliest = u64::MAX;
            for conn in conns.iter().flatten() {
                if let ConnState::ReadHead { idle: true, since_ms, .. } = conn.state {
                    next_earliest = next_earliest.min(since_ms);
                }
            }
            handle.idle_hint_ms.store(next_earliest, Ordering::Release);
        }
        if alive == 0 {
            if shutting_down || handle.abandoned.load(Ordering::Acquire) {
                net.conns_changed.notify_all();
                break;
            }
            if slot_idx > 0 {
                let since = *empty_since.get_or_insert_with(Instant::now);
                if since.elapsed() >= Duration::from_secs(1) {
                    let mut workers = net.workers.lock().unwrap();
                    if handle.inbox.lock().unwrap().is_empty() {
                        if workers.get(slot_idx).and_then(|s| s.as_ref()).is_some_and(|cur| Arc::ptr_eq(cur, &handle)) {
                            workers[slot_idx] = None;
                        }
                        break;
                    }
                    empty_since = None;
                }
            }
        } else {
            empty_since = None;
        }
    }
}

/// Maximum concurrent SQLite fast-write requests coalesced into one outer WAL transaction
/// on the dedicated writer thread.
const WRITER_BATCH_MAX: usize = 32;

impl Net {
    fn submit_write<const CAPS: u32>(self: &Arc<Net>, job: WriteJob) {
        let mut q = self.writer_queue.lock().unwrap_or_else(|e| e.into_inner());
        if !q.running {
            let n = self.clone();
            if let Err(err) = spawn("kumi-writer", move || writer_loop_caps::<CAPS>(n)) {
                drop(q);
                crate::log::error("net", &format!("failed to start sqlite writer thread: {err}"));
                fail_write_jobs(&self.shared, [job], 503, "overloaded", "The server is too busy to answer right now.");
                return;
            }
            q.running = true;
        }
        let was_empty = q.jobs.is_empty();
        q.jobs.push_back(job);
        drop(q);
        if was_empty {
            self.writer_wake.notify_one();
        }
    }
}

fn deliver_writes(items: &mut Vec<(Arc<WorkerHandle>, WriteDone)>) {
    // Group by owning worker so each worker's queue is locked and woken at most once per batch.
    while let Some((first_worker, first_done)) = items.pop() {
        let mut dw = first_worker.done_writes.lock().unwrap();
        dw.push(first_done);
        let mut i = 0;
        while i < items.len() {
            if Arc::ptr_eq(&items[i].0, &first_worker) {
                let (_, d) = items.swap_remove(i);
                dw.push(d);
            } else {
                i += 1;
            }
        }
        let already_pending = first_worker.done_writes_pending.swap(true, Ordering::Release);
        drop(dw);
        if !already_pending {
            let _ = first_worker.waker.wake();
        }
    }
}

fn fail_write_jobs(s: &Shared, jobs: impl IntoIterator<Item = WriteJob>, status: u16, code: &str, msg: &str) {
    let mut items: Vec<_> = jobs
        .into_iter()
        .map(|job| {
            let resp = job.failure(s, status, code, msg);
            job.done(resp)
        })
        .collect();
    if !items.is_empty() {
        deliver_writes(&mut items);
    }
}

/// Run the front write in a transaction of its own and hand its answer over.
/// Keeping the job at the front of `batch` until the handler returns ensures `WriterGuard::drop`
/// still wakes its client with 500 if the handler unwinds.
fn write_alone<const CAPS: u32>(net: &Net, batch: &mut VecDeque<WriteJob>, out: &mut Vec<(Arc<WorkerHandle>, WriteDone)>) {
    let resp = {
        let job = batch.front().expect("nonempty write batch");
        if needs_peer::<CAPS>() {
            server::set_current_peer(job.peer);
        }
        match server::run_fast_write_direct::<CAPS>(&net.shared, job.ticket.clone(), &job.req, &net.writer_watch, job.now_ms, net.fast_now()) {
            Answer::Resp(resp) | Answer::File(resp, _) => resp,
            // A write is never one of the last three (`codegen`'s list of fast writes).
            Answer::Abandoned | Answer::Live(_) | Answer::Stream(_) | Answer::Ws(_) => job.stopped(&net.shared),
        }
    };
    let job = batch.pop_front().expect("nonempty write batch");
    out.push(job.done(resp));
    deliver_writes(out);
}

fn writer_loop_caps<const CAPS: u32>(net: Arc<Net>) {
    struct WriterGuard {
        net: Arc<Net>,
        batch: VecDeque<WriteJob>,
        ran: VecDeque<Ran>,
        out_items: Vec<(Arc<WorkerHandle>, WriteDone)>,
    }
    impl Drop for WriterGuard {
        fn drop(&mut self) {
            let queued: Vec<WriteJob> = {
                let mut q = self.net.writer_queue.lock().unwrap_or_else(|e| e.into_inner());
                q.running = false;
                q.jobs.drain(..).collect()
            };
            if std::thread::panicking() {
                crate::log::error("net", "sqlite writer thread panicked; it will restart on the next write");
            }
            if !self.out_items.is_empty() {
                deliver_writes(&mut self.out_items);
            }
            let unanswered = self.ran.drain(..).map(|r| r.job).chain(self.batch.drain(..));
            fail_write_jobs(&self.net.shared, unanswered, 500, "internal", "Internal error.");
            fail_write_jobs(&self.net.shared, queued, 503, "overloaded", "The server is too busy to answer right now.");
        }
    }
    let _local_db = server::LocalReaderGuard::enter();
    let mut guard = WriterGuard {
        net: net.clone(),
        batch: VecDeque::with_capacity(WRITER_BATCH_MAX),
        ran: VecDeque::with_capacity(WRITER_BATCH_MAX),
        out_items: Vec::with_capacity(WRITER_BATCH_MAX),
    };
    let s = &*net.shared;
    loop {
        let live_now = CAPS & CAP_LIVE != 0 && s.live_open.load(Ordering::Relaxed) > 0;
        let batch_cap = if live_now { 8 } else { WRITER_BATCH_MAX };
        {
            let mut q = net.writer_queue.lock().unwrap_or_else(|e| e.into_inner());
            while q.jobs.is_empty() {
                if net.shutting_down.load(Ordering::Acquire) {
                    return;
                }
                q = net.writer_wake.wait(q).unwrap_or_else(|e| e.into_inner());
            }
            while guard.batch.len() < batch_cap {
                match q.jobs.pop_front() {
                    Some(job) => guard.batch.push_back(job),
                    None => break,
                }
            }
        }
        // What waited too long behind a script that did not return is not run any more: its
        // client has been told that nothing was saved, or is about to be.
        let now = net.fast_now();
        let waited_too_long = |job: &WriteJob| now.saturating_sub(job.fast_now) > QUEUE_TIME.as_millis() as u64;
        if guard.batch.iter().any(waited_too_long) {
            let (late, in_time): (Vec<_>, Vec<_>) = guard.batch.drain(..).partition(waited_too_long);
            guard.batch.extend(in_time);
            fail_write_jobs(s, late, 503, "overloaded", "The server is too busy to answer right now.");
            if guard.batch.is_empty() {
                continue;
            }
        }
        if guard.batch.len() == 1 {
            write_alone::<CAPS>(&net, &mut guard.batch, &mut guard.out_items);
            continue;
        }
        let Ok(mut conn) = s.take() else {
            fail_write_jobs(s, guard.batch.drain(..), 500, "internal", "Internal error.");
            continue;
        };
        if conn.begin(true).is_err() {
            s.put(conn);
            fail_write_jobs(s, guard.batch.drain(..), 503, "database_busy", "The database is busy right now.");
            continue;
        }
        let batch_started = Instant::now();
        let batch_budget = if live_now { Duration::from_millis(2) } else { Duration::from_millis(4) };
        // Whether the outer transaction is still what the batch's writes stand in.
        let mut whole = true;
        let mut abandoned = false;
        while !guard.batch.is_empty() {
            if !guard.ran.is_empty() && batch_started.elapsed() >= batch_budget {
                break;
            }
            let ran = {
                let job = guard.batch.front().expect("nonempty write batch");
                if needs_peer::<CAPS>() {
                    server::set_current_peer(job.peer);
                }
                server::run_fast_write_in_batch::<CAPS>(s, job.ticket.clone(), &job.req, &mut *conn, &net.writer_watch, job.now_ms, net.fast_now())
            };
            let job = guard.batch.pop_front().expect("nonempty write batch");
            let (resp, queued, call) = match ran {
                BatchAnswer::Resp { resp, queued, call } => (Some(resp), queued, call),
                BatchAnswer::Abandoned => {
                    abandoned = true;
                    (Some(job.stopped(s)), false, None)
                }
                BatchAnswer::Broken => {
                    whole = false;
                    (None, false, None)
                }
            };
            guard.ran.push_back(Ran { job, resp, queued, call });
            if abandoned || !whole {
                break;
            }
        }
        if abandoned {
            let _ = conn.rollback();
            s.put(conn);
            // What ran before it was rolled back with the outer transaction: never a 2xx for
            // a write that is not in the database.
            while let Some(Ran { job, resp, mut call, .. }) = guard.ran.pop_front() {
                let resp = resp.unwrap_or_else(|| job.stopped(s));
                let undone = resp.status < 400;
                let resp = if undone { job.failure(s, 503, "overloaded", "The request was rolled back.") } else { resp };
                if let Some(call) = &mut call
                    && undone
                {
                    (call.status, call.error) = (503, Some("overloaded"));
                }
                if let Some(call) = call {
                    crate::calls::record(s, *call);
                }
                guard.out_items.push(job.done(resp));
            }
            deliver_writes(&mut guard.out_items);
            fail_write_jobs(s, guard.batch.drain(..), 503, "overloaded", "The server is too busy to answer right now.");
            continue;
        }
        // One of the requests may only fail here (a foreign key that is checked at the commit).
        if !whole || conn.commit().is_err() {
            let _ = conn.rollback();
            s.put(conn);
            // Nothing of the batch is in the database, and which request is to blame shows
            // when each has a transaction of its own. The others are none the worse for it.
            while let Some(Ran { job, .. }) = guard.ran.pop_back() {
                guard.batch.push_front(job);
            }
            while !guard.batch.is_empty() {
                write_alone::<CAPS>(&net, &mut guard.batch, &mut guard.out_items);
            }
            continue;
        }
        let topics = conn.take_topics();
        s.put(conn);
        if !topics.is_empty() {
            s.changed(&topics);
        }
        if !guard.batch.is_empty() {
            let mut q = net.writer_queue.lock().unwrap_or_else(|e| e.into_inner());
            while let Some(job) = guard.batch.pop_back() {
                q.jobs.push_front(job);
            }
        }
        let mut any_queued = false;
        // ETag and gzip outside the SQLite write lock, so CPU work never extends commit latency.
        while let Some(Ran { job, resp, queued, call }) = guard.ran.pop_front() {
            any_queued |= queued;
            if let Some(call) = call {
                crate::calls::record(s, *call);
            }
            let resp = resp.unwrap_or_else(|| job.stopped(s));
            let resp = crate::gzip::encode(&job.req, crate::etag::conditional(&job.req, resp));
            guard.out_items.push(job.done(resp));
        }
        if CAPS & CAP_WORKER != 0 && any_queued {
            s.wake_worker();
        }
        deliver_writes(&mut guard.out_items);
    }
}

/// Whose live stream it is, for the limit per caller.
#[derive(Clone, PartialEq, Eq, Hash)]
enum Caller {
    /// A signed-in actor, by id.
    Actor(i64),
    /// Someone who is not signed in, by the address they come from.
    Addr(IpAddr),
    /// Not signed in, and the socket would not say where from.
    Unknown,
}

impl Caller {
    fn of(actor: Option<i64>, addr: Option<IpAddr>) -> Caller {
        match (actor, addr) {
            (Some(id), _) => Caller::Actor(id),
            (None, Some(addr)) => Caller::Addr(counted_as(addr)),
            (None, None) => Caller::Unknown,
        }
    }
}

/// The address a caller is counted under. An IPv4 address is itself, however it is written.
/// Of an IPv6 address it is the first 64 bits: that is the least a network is given, and
/// whoever has it can take a new address out of it for every request.
pub(crate) fn counted_as(addr: IpAddr) -> IpAddr {
    match addr.to_canonical() {
        IpAddr::V6(a) => IpAddr::V6((u128::from(a) & !u128::from(u64::MAX)).into()),
        v4 => v4,
    }
}

/// True for an address a proxy of ours would have: this machine or a private network.
fn near(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(a) => a.is_loopback() || a.is_private() || a.is_link_local(),
        IpAddr::V6(a) => a.is_loopback() || a.is_unique_local() || a.is_unicast_link_local() || a.to_ipv4_mapped().is_some_and(|m| near(IpAddr::V4(m))),
    }
}

/// The address a request comes from. Behind a proxy every connection comes from the proxy,
/// so when the peer is on this machine or a private network, the last address in
/// `X-Forwarded-For` (the one that proxy added) is believed. A peer anywhere else speaks for
/// itself: it could write anything into that header.
fn client_addr(peer: IpAddr, forwarded: Option<&str>) -> IpAddr {
    if !near(peer) {
        return peer;
    }
    forwarded.and_then(|f| f.rsplit(',').next()).and_then(|a| a.trim().parse().ok()).unwrap_or(peer)
}

/// `client_addr` for a request: the peer, or what its last `X-Forwarded-For` header says
/// when the peer is a proxy nearby. The one rule for everything that counts callers by address.
#[inline]
fn needs_peer<const CAPS: u32>() -> bool {
    (CAPS & CAP_RATELIMIT != 0 && crate::ratelimit::by_address()) || server::any_request_meta()
}

pub(crate) fn request_addr(peer: IpAddr, req: &Req) -> IpAddr {
    client_addr(peer, req.headers.iter().rev().find(|(k, _)| k.eq_ignore_ascii_case("x-forwarded-for")).map(|(_, v)| v.as_str()))
}

/// One open live page.
struct Stream {
    sock: TcpStream,
    live: server::Live,
    /// What is needed to render the page again, and nothing else of the request: the path
    /// and query string, the path parameters, and no body.
    req: Req,
    /// Until the streamer has taken the stream over: what it watches, and the input the page
    /// read on its first run. Afterwards both are its group's (`Showing`).
    topics: Vec<String>,
    input: String,
    caller: Caller,
    opened: Instant,
    /// When the server closes the stream and the client opens a new one.
    closes: Instant,
    /// The hub version at which this stream was subscribed.
    seen: u64,
    /// Which render of its group the client holds once everything queued here is written.
    /// `None`: none yet, so the next push is a whole page.
    has: Option<u64>,
    /// The frame being written and how much of it is out.
    sending: Option<(Arc<Vec<u8>>, usize)>,
    /// The newest frame waiting behind it. A newer render replaces it, as a whole page: a
    /// slow client gets the latest page, not every page it missed.
    next: Option<Arc<Vec<u8>>>,
    last_write: Instant,
    stalled: Option<Instant>,
    gone: bool,
}

enum OpenedReactor {
    Stream(Box<PendingStream>),
    Answer(Answer),
}

fn open_stream_reactor(net: &Arc<Net>, peer: Option<IpAddr>, watch: &Watch, live: server::Live, req: &mut Req, head_only: bool) -> OpenedReactor {
    let s = &*net.shared;
    let answer = |resp: Resp| OpenedReactor::Answer(Answer::Resp(resp));
    if !req.body.is_empty() {
        return answer(Resp::error(400, "bad_request", false));
    }
    if head_only {
        return match server::run_live(s, &live, req, watch, false, true) {
            LiveRun::Page { .. } => answer(Resp { status: 200, ctype: "text/event-stream", body: Vec::new(), headers: Vec::new() }),
            LiveRun::Refused(resp) => answer(resp),
            LiveRun::Abandoned => OpenedReactor::Answer(Answer::Abandoned),
        };
    }
    let caller = Caller::of(live.actor.as_ref().map(|a| a.id), peer.map(|peer| request_addr(peer, req)));
    if let Err(resp) = net.reserve(&caller) {
        return answer(resp);
    }
    let topics = s.app.routes[live.route].live.map_or_else(Vec::new, |topics_of| topics_of(req, live.actor.as_ref()));
    let seen = s.hub.subscribe(&topics);
    let give_up = |topics: &[String]| {
        s.hub.unsubscribe(topics);
        net.release(&caller);
    };
    let input = match server::run_live(s, &live, req, watch, true, true) {
        LiveRun::Page { input, .. } => input,
        LiveRun::Refused(resp) => {
            give_up(&topics);
            return answer(resp);
        }
        LiveRun::Abandoned => {
            give_up(&topics);
            return OpenedReactor::Answer(Answer::Abandoned);
        }
    };
    let (mut path, mut query) = (std::mem::take(&mut req.path), std::mem::take(&mut req.query));
    path.shrink_to_fit();
    query.shrink_to_fit();
    let input = input.unwrap_or_else(|| format!("?{path}?{query}"));
    OpenedReactor::Stream(Box::new(PendingStream {
        live,
        req: Req {
            method: "GET".into(),
            path,
            query,
            headers: vec![("accept".into(), "text/event-stream".into())],
            body: Vec::new(),
            params: std::mem::take(&mut req.params),
            param_pool: Vec::new(),
            uploads: Vec::new(),
            flags: 0,
        },
        topics,
        input,
        caller,
        seen,
    }))
}

fn start_stream_sock(net: &Arc<Net>, sock: TcpStream, pending: PendingStream) -> io::Result<()> {
    let _ = sock.set_nonblocking(false);
    let _ = sock.set_write_timeout(Some(WRITE_TIME));
    if let Err(err) = (&sock).write_all(LIVE_HEAD).and_then(|()| sock.set_nonblocking(true)) {
        net.shared.hub.unsubscribe(&pending.topics);
        net.release(&pending.caller);
        return Err(err);
    }
    let now = Instant::now();
    let life = net.lim.live_lifetime.mul_f64(0.9 + (crate::server::call_seed() % 1000) as f64 / 10_000.0);
    let stream = Stream {
        sock,
        live: pending.live,
        req: pending.req,
        topics: pending.topics,
        input: pending.input,
        caller: pending.caller,
        opened: now,
        closes: now + life,
        seen: pending.seen,
        has: None,
        sending: None,
        next: None,
        last_write: now,
        stalled: None,
        gone: false,
    };
    net.stream_inbox.lock().unwrap().push(stream);
    if !net.streamer_started.swap(true, Ordering::AcqRel) {
        let n = net.clone();
        if spawn("kumi-live", move || n.stream()).is_err() {
            net.streamer_started.store(false, Ordering::Release);
        }
    }
    net.conns_changed.notify_one();
    net.shared.hub.publish(&[LIVE_WAKE.to_string()]);
    Ok(())
}

impl Net {
    /// Make room for one more live stream of `caller`. `Err` is the refusal to send.
    fn reserve(&self, caller: &Caller) -> Result<(), Resp> {
        let refuse = |status: u16, code: &str| {
            // Some of the streams that are in the way may be of clients that have left.
            self.look_at_all.store(true, Ordering::Release);
            let mut resp = Resp::error(status, code, false);
            resp.headers.push(("retry-after".into(), "5".into()));
            resp
        };
        let live = &self.shared.live_open;
        if live.fetch_add(1, Ordering::AcqRel) >= self.lim.max_live {
            live.fetch_sub(1, Ordering::AcqRel);
            return Err(refuse(503, "too_many_live_pages"));
        }
        if let Some(most) = self.lim.live_per_caller {
            let mut callers = self.callers.lock().unwrap();
            let n = callers.entry(caller.clone()).or_insert(0);
            if *n >= most {
                if *n == 0 {
                    callers.remove(caller);
                }
                drop(callers);
                live.fetch_sub(1, Ordering::AcqRel);
                return Err(refuse(429, "too_many_live_pages_per_caller"));
            }
            *n += 1;
        }
        Ok(())
    }

    /// Give back what `reserve` took.
    fn release(&self, caller: &Caller) {
        self.shared.live_open.fetch_sub(1, Ordering::AcqRel);
        if self.lim.live_per_caller.is_some() {
            let mut callers = self.callers.lock().unwrap();
            release_caller(&mut callers, caller);
        }
    }
}

impl Stream {
    /// Write as much as the socket takes right now.
    fn flush(&mut self) {
        self.flush_at(Instant::now());
    }

    fn flush_at(&mut self, now: Instant) {
        loop {
            if self.sending.is_none() {
                self.sending = self.next.take().map(|f| (f, 0));
            }
            let Some((frame, sent)) = &mut self.sending else { return };
            match (&self.sock).write(&frame[*sent..]) {
                Ok(0) => self.gone = true,
                Ok(n) => {
                    *sent += n;
                    self.last_write = now;
                    self.stalled = None;
                    if *sent == frame.len() {
                        self.sending = None;
                    }
                    continue;
                }
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                // The client is not reading. Give it time, but not forever.
                Err(e) if e.kind() == ErrorKind::WouldBlock => self.gone = now.saturating_duration_since(*self.stalled.get_or_insert(now)) > WRITE_TIME,
                Err(_) => self.gone = true,
            }
            return;
        }
    }

    /// A live client never sends after its request, so the end of its stream means it left.
    fn check(&mut self) {
        let mut scratch = [0u8; 512];
        match (&self.sock).read(&mut scratch) {
            Ok(0) => self.gone = true,
            Ok(_) => {}
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => {}
            Err(_) => self.gone = true,
        }
    }

    /// True when the stream was opened as an actor who has signed out since, or whose
    /// sessions were ended since (`Shared::recent_sign_outs`).
    fn signed_out(&self, recent: &[(i64, Instant)]) -> bool {
        self.live.actor.as_ref().is_some_and(|a| recent.iter().any(|(id, at)| *id == a.id && self.opened <= *at))
    }
    /// End the stream from this side. The client opens a new one, which is checked like the
    /// first: that is the point. Between two frames it is also told not to wait long.
    fn close(&mut self) {
        if self.sending.is_none() {
            let _ = (&self.sock).write(b"retry: 1000\n\n");
        }
        self.gone = true;
    }
}

/// What a group of streams shows. Streams with the same route, caller, input and topics show
/// the same page: they share one render and, when they hold the same earlier render, one patch.
#[derive(PartialEq, Eq, Hash)]
struct Showing {
    route: usize,
    /// The actor's id, or `None` for everyone at once: nobody is signed in, or the page is
    /// one that never reads who is calling (`Route::shared`).
    actor: Option<i64>,
    /// The actor's role. Callers with different roles never share: the role is what the
    /// page's `actor` rule decides by.
    role: Option<String>,
    /// What the page may read of the API key that opened it: `cx.actor.key_id`, and the id
    /// and scope of `cx.api_key`. `None` without a key, and where `actor` is.
    key: Option<(Option<String>, i64, String)>,
    /// The input as the generated parser read it, not as the request spelled it.
    input: String,
    topics: Vec<String>,
}

/// A rendered page that is kept for the next patch, counted against `KUMI_LIVE_MEMORY`.
struct Page {
    text: String,
    kept: Arc<AtomicUsize>,
}

impl Page {
    fn new(text: String, kept: &Arc<AtomicUsize>) -> Page {
        kept.fetch_add(text.len(), Ordering::Relaxed);
        Page { text, kept: kept.clone() }
    }
}

impl Drop for Page {
    fn drop(&mut self) {
        self.kept.fetch_sub(self.text.len(), Ordering::Relaxed);
    }
}

/// The streams that show the same page, and what they were last sent. Whoever pushes to them
/// holds `state` while it renders the page and queues the frames: the streamer, one of its
/// helpers, or the thread of the connection whose write changed the page (`Net::push_own`).
/// Renders of one group are therefore one after another, each reads the database after it
/// has the lock, and the frames of one stream are queued in the order of the renders: a
/// stream is never sent an older page after a newer one, whoever pushed them.
///
/// Only the streamer adds a stream to a group, removes one, or drops the group.
struct Cell {
    showing: Arc<Showing>,
    /// `Group::seen`, for a look without the lock. Written under it; it only grows.
    seen: AtomicU64,
    /// How many streams the group has, for a look without the lock. Written under it.
    size: AtomicUsize,
    /// The streamer found a change (or a stream that joined needs the page) and the group
    /// has not been rendered since. Written under the lock.
    due: AtomicBool,
    /// A connection's thread waited for this group and did not get it in time: whoever
    /// holds it is in a render that hangs or is very slow. Until a render of the group has
    /// come back, connections leave it to the streamer and do not wait again.
    held_up: AtomicBool,
    /// True while a thread holds the group (`Held`); `freed` is signalled when it lets go.
    /// A lock a thread can stop waiting for, which a plain mutex is not.
    busy: Mutex<bool>,
    freed: Condvar,
    /// Locked only by the thread that holds the group, so never waited for.
    state: Mutex<Group>,
}

/// A group, held by one thread until this is dropped.
struct Held<'a> {
    cell: &'a Cell,
    group: MutexGuard<'a, Group>,
}

impl std::ops::Deref for Held<'_> {
    type Target = Group;
    fn deref(&self) -> &Group {
        &self.group
    }
}

impl std::ops::DerefMut for Held<'_> {
    fn deref_mut(&mut self) -> &mut Group {
        &mut self.group
    }
}

impl Drop for Held<'_> {
    fn drop(&mut self) {
        *self.cell.busy.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = false;
        self.cell.freed.notify_one();
    }
}

struct Group {
    streams: Vec<Stream>,
    /// The hub version this group has rendered up to: read before the render began.
    seen: u64,
    /// How many times the group was rendered to a page its streams did not hold yet, and
    /// that page, kept for the next patch.
    renders: u64,
    page: Option<Arc<Page>>,
    /// The length and checksum of that page when it could not be kept (`KUMI_LIVE_MEMORY`):
    /// enough to see that the next render is the same page.
    sum: Option<(usize, [u8; 32])>,
}

impl Cell {
    /// Hold the group, however long whoever has it takes. For the streamer and its helpers:
    /// a render that hangs on another thread holds them up as one of their own would.
    fn lock(&self) -> Held<'_> {
        self.hold(None).expect("a wait without an end gets the group")
    }

    /// Hold the group, or `None` when it was not free within `within`.
    ///
    /// A thread that panicked while it pushed leaves the group usable: a stream that missed
    /// a frame no longer holds the render before the next one and is sent a whole page.
    fn hold(&self, within: Option<Duration>) -> Option<Held<'_>> {
        let until = within.map(|w| Instant::now() + w);
        let mut busy = self.busy.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        while *busy {
            busy = match until {
                None => self.freed.wait(busy).unwrap_or_else(|poisoned| poisoned.into_inner()),
                Some(until) => {
                    let left = until.checked_duration_since(Instant::now()).filter(|left| !left.is_zero())?;
                    self.freed.wait_timeout(busy, left).unwrap_or_else(|poisoned| poisoned.into_inner()).0
                }
            };
        }
        *busy = true;
        drop(busy);
        Some(Held { cell: self, group: self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) })
    }
}

impl Net {
    /// The streamer: it holds every live stream, takes new ones in, ends them, and pushes
    /// every page that a connection's thread does not push itself (`push_own`), with helpers
    /// when one round is too much for one thread (`render`, `write`).
    fn stream(&self) {
        let hub = &self.shared.hub;
        let ping = Arc::new(b": ping\n\n".to_vec());
        let mut seen = hub.subscribe(&[LIVE_WAKE.to_string()]);
        let mut cells: Vec<Arc<Cell>> = Vec::new();
        let mut by_showing: HashMap<Arc<Showing>, Arc<Cell>> = HashMap::new();
        let mut next_sweep = Instant::now() + SWEEP_EVERY;
        // When the last round of pushes ended and how long it took: the next one waits as long.
        let (mut last_push, mut gap) = (Instant::now(), Duration::ZERO);
        // Where the next round of renders starts, so that no page is always last.
        let mut turn = 0;
        // Recent sign-outs: a stream handed over a moment later is still ended by one.
        let mut signed_out: Vec<(i64, Instant)> = Vec::new();
        let mut next_key_check = Instant::now() + KEY_CHECK_EVERY;
        // After the last round a socket had not taken its frame, or a page was still due.
        let mut unsent = false;
        loop {
            if self.shutting_down.load(Ordering::Acquire) {
                self.take_new_streams(&mut cells, &mut by_showing, &signed_out);
                for cell in cells.drain(..) {
                    for mut st in cell.lock().streams.drain(..) {
                        st.close();
                        self.shared.hub.unsubscribe(&st.topics);
                        self.release(&st.caller);
                    }
                }
                self.conns_changed.notify_all();
                return;
            }
            self.take_new_streams(&mut cells, &mut by_showing, &signed_out);
            // A connection's thread left a frame a socket did not take, or a stream that ended.
            unsent |= self.live_tend.swap(false, Ordering::AcqRel);
            let wait = match () {
                () if cells.is_empty() => Duration::from_secs(3600),
                () if unsent => PUSH_GAP,
                () => next_sweep.saturating_duration_since(Instant::now()).max(Duration::from_millis(1)),
            };
            let (mut pushing, mut looked) = (unsent, false);
            if let Some(v) = hub.wait_any(seen, wait) {
                seen = v;
                // Under steady writes, what lands while the streamer pauses is one push.
                // A connection that waits for this push is held back already: no pause for it.
                let pause = if hub.awaited() { Duration::ZERO } else { gap.saturating_sub(last_push.elapsed()) };
                std::thread::sleep(pause);
                self.take_new_streams(&mut cells, &mut by_showing, &signed_out);
                let look = hub.look();
                let changed: Vec<(&Arc<Cell>, u64)> =
                    cells.iter().filter_map(|c| look.changed(&c.showing.topics, c.seen.load(Ordering::Acquire)).map(|v| (c, v))).collect();
                // Everything published up to here has been looked at.
                seen = seen.max(look.version());
                // No group's lock is taken while the hub is held: a thread that pushes holds
                // its group and asks the hub.
                drop(look);
                for (cell, v) in changed {
                    let mut g = cell.lock();
                    // A connection's thread may have pushed it since the look.
                    if v > g.seen {
                        g.seen = v;
                        cell.seen.store(v, Ordering::Release);
                        cell.due.store(true, Ordering::Release);
                        pushing = true;
                    }
                }
                looked = true;
            }
            let round = Instant::now();
            // Read before the list is taken: every sign-out counted by then is on it or was.
            let sign_outs = self.shared.sign_outs();
            signed_out = self.shared.recent_sign_outs();
            if !signed_out.is_empty() {
                // Whoever signed out no longer gets the pages that were opened as them.
                for cell in &cells {
                    for st in cell.lock().streams.iter_mut().filter(|st| st.signed_out(&signed_out)) {
                        st.close();
                    }
                }
            }
            // A stream opened with an API key lives as long as the key is what it was: the
            // app's query is asked again, once per key, and a key it no longer knows (revoked)
            // or gives another owner, role or scope ends its streams. No group is held while
            // the database is asked.
            if Instant::now() >= next_key_check {
                next_key_check = Instant::now() + KEY_CHECK_EVERY;
                let mut keys: Vec<String> = Vec::new();
                for cell in &cells {
                    keys.extend(cell.lock().streams.iter().filter(|st| !st.gone).filter_map(|st| st.live.key.clone()));
                }
                keys.sort_unstable();
                keys.dedup();
                if !keys.is_empty()
                    && let Ok(mut c) = self.shared.take()
                {
                    let holders: HashMap<String, _> = (keys.into_iter())
                        .map(|k| {
                            let holder = crate::apikey::holder(&mut *c, &k);
                            (k, holder)
                        })
                        .collect();
                    self.shared.put(c);
                    for cell in &cells {
                        for st in cell.lock().streams.iter_mut().filter(|st| !st.gone) {
                            // A stream whose key was not asked about came after the look.
                            let Some(holder) = st.live.key.as_ref().and_then(|k| holders.get(k)) else { continue };
                            if holder.as_ref().is_none_or(|(actor, key)| st.live.actor.as_ref() != Some(actor) || st.live.api_key.as_ref() != Some(key)) {
                                st.close();
                            }
                        }
                    }
                }
            }
            // From here on connections push their own changes again (`push_own`).
            self.sign_outs_done.store(sign_outs, Ordering::SeqCst);
            let due = self.render(&cells, &mut turn);
            let sweep = Instant::now() >= next_sweep;
            let look_at_all = sweep && self.look_at_all.swap(false, Ordering::AcqRel);
            let left = self.write(&cells, sweep, look_at_all, &ping);
            if sweep {
                next_sweep = Instant::now() + SWEEP_EVERY;
            }
            if looked {
                // Connections that wait for a push they left to the streamer go on (`push_own`).
                hub.pushed(seen);
            }
            self.drop_gone(&mut cells, &mut by_showing);
            unsent = due || left;
            if pushing {
                last_push = Instant::now();
                gap = round.elapsed().saturating_sub(FREE_ROUND).min(PUSH_GAP);
            }
        }
    }

    /// Take over the streams handed in since the last look, each into the group that shows
    /// what it shows. A change that landed between a stream's subscription and this moment
    /// is not lost: it is checked for here.
    ///
    /// `signed_out` are the recent sign-outs the streamer has acted on. A stream that was
    /// opened before one of them, as that actor, and arrives only now ends here, before it
    /// is in a group where a connection's thread could push to it.
    fn take_new_streams(&self, cells: &mut Vec<Arc<Cell>>, by_showing: &mut HashMap<Arc<Showing>, Arc<Cell>>, signed_out: &[(i64, Instant)]) {
        let new = std::mem::take(&mut *self.stream_inbox.lock().unwrap());
        for mut st in new {
            if st.signed_out(signed_out) {
                st.close();
            }
            let route = st.live.route;
            let actor = st.live.actor.as_ref();
            let showing = Showing {
                route,
                actor: actor.map(|a| a.id).filter(|_| !self.shared.app.routes[route].shared),
                role: actor.map(|a| a.role.clone()),
                key: (st.live.api_key.as_ref())
                    .filter(|_| !self.shared.app.routes[route].shared)
                    .map(|k| (actor.and_then(|a| a.key_id.clone()), k.id, k.scope.clone())),
                input: std::mem::take(&mut st.input),
                topics: std::mem::take(&mut st.topics),
            };
            let cell = match by_showing.get(&showing) {
                Some(cell) => cell.clone(),
                // The first stream that shows this.
                None => {
                    let showing = Arc::new(showing);
                    let group = Group { streams: Vec::new(), seen: st.seen, renders: 0, page: None, sum: None };
                    let cell = Arc::new(Cell {
                        showing: showing.clone(),
                        seen: AtomicU64::new(st.seen),
                        size: AtomicUsize::new(0),
                        due: AtomicBool::new(false),
                        held_up: AtomicBool::new(false),
                        busy: Mutex::new(false),
                        freed: Condvar::new(),
                        state: Mutex::new(group),
                    });
                    by_showing.insert(showing, cell.clone());
                    cells.push(cell.clone());
                    let mut by_topic = self.live_topics.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                    for t in &cell.showing.topics {
                        by_topic.entry(t.clone()).or_default().push(cell.clone());
                    }
                    cell
                }
            };
            let mut g = cell.lock();
            let hub = &self.shared.hub;
            if let Some(v) = hub.changed(&cell.showing.topics, g.seen) {
                g.seen = v;
                cell.seen.store(v, Ordering::Release);
                cell.due.store(true, Ordering::Release);
            }
            if hub.changed(&cell.showing.topics, st.seen).is_some() {
                // Something changed since this stream was subscribed. The group may have
                // pushed it to the others already: then this stream gets that page.
                match &g.page {
                    Some(page) if !cell.due.load(Ordering::Acquire) => {
                        st.next = Some(Arc::new(crate::live::page_frame(&page.text)));
                        st.has = Some(g.renders);
                    }
                    _ => cell.due.store(true, Ordering::Release),
                }
            }
            g.streams.push(st);
            cell.size.store(g.streams.len(), Ordering::Release);
        }
    }

    /// Render a group if something it watches changed since its last render, and queue the
    /// result on its streams; with `flush`, write it too, as far as each socket takes it now.
    /// A render that gives the page the streams hold already queues nothing for them: a
    /// stream is sent a push only when its page changed.
    /// The caller holds the group's lock and a slot at the gate. True when the render ran
    /// past the run deadline and was abandoned: the reaper has given the slot away.
    ///
    /// The page runs once, as one of the group's members and as an ordinary call for that
    /// member: authorization, the input rules and the script's own checks apply, and when it
    /// refuses, the group's streams end. One member can stand for the group because every
    /// member would get the same answer: same route, same input, same role, and either the
    /// same actor or a page that never reads the actor.
    fn push_group(&self, cell: &Cell, g: &mut Group, watch: &Watch, flush: bool) -> bool {
        // The version is read before the render: the render shows everything published up to it.
        match self.shared.hub.changed(&cell.showing.topics, g.seen) {
            Some(v) => {
                g.seen = v;
                cell.seen.store(v, Ordering::Release);
            }
            // Whoever had the lock before rendered after this change was published.
            None if !cell.due.load(Ordering::Acquire) => return false,
            None => {}
        }
        cell.due.store(false, Ordering::Release);
        // Nobody is left to render it for.
        let Some(member) = g.streams.iter().find(|st| !st.gone) else { return false };
        let (text, abandoned) = match server::run_live(&self.shared, &member.live, &member.req, watch, false, false) {
            LiveRun::Page { html, .. } => (Some(crate::live::wire_text(html)), false),
            // The page no longer renders for this caller (signed out, role gone, row gone): the streams end.
            LiveRun::Refused(_) => (None, false),
            LiveRun::Abandoned => (None, true),
        };
        // A render of the group has come back: connections may push it themselves again.
        cell.held_up.store(false, Ordering::Release);
        let Some(text) = text else {
            g.streams.iter_mut().filter(|st| !st.gone).for_each(Stream::close);
            return abandoned;
        };
        // Whoever signed out, or had their sessions ended, while this render was under way is
        // sent nothing of it: the render began before anyone could have ended their streams,
        // so they end here, before a frame is queued, and not a round later.
        let out = self.shared.recent_sign_outs();
        if !out.is_empty() {
            g.streams.iter_mut().filter(|st| !st.gone && st.signed_out(&out)).for_each(Stream::close);
        }
        // The page as the group's streams hold it already: something it watches changed and
        // nothing it shows did, or the write that woke this render was on the page of the
        // render before (it was committed while that one was on its way). Nothing is sent to
        // a stream that holds the page; one that joined since gets it whole.
        let same = match (&g.page, &g.sum) {
            (Some(old), _) => old.text == text,
            (None, Some((len, sum))) => *len == text.len() && *sum == crate::checksum::sha256(text.as_bytes()),
            (None, None) => false,
        };
        if same {
            let renders = g.renders;
            let mut whole: Option<Arc<Vec<u8>>> = None;
            for st in g.streams.iter_mut().filter(|st| !st.gone && st.has != Some(renders)) {
                st.next = Some(whole.get_or_insert_with(|| Arc::new(crate::live::page_frame(&text))).clone());
                st.has = Some(renders);
                if flush {
                    st.flush();
                }
            }
            return false;
        }
        let before = g.page.take();
        // The change from the render before, for the streams that hold it.
        let patch = before.and_then(|old| crate::live::patch_frame(&old.text, &text)).map(Arc::new);
        let page = Arc::new(Page::new(text, &self.kept));
        g.renders += 1;
        // Kept for the next patch while there is room. Without it the next push is a whole
        // page, and what is kept is its checksum.
        if self.kept.load(Ordering::Relaxed) <= self.lim.live_memory {
            (g.page, g.sum) = (Some(page.clone()), None);
        } else {
            g.sum = Some((page.text.len(), crate::checksum::sha256(page.text.as_bytes())));
        }
        // The whole page, made when the first stream needs it.
        let mut whole: Option<Arc<Vec<u8>>> = None;
        let renders = g.renders;
        for st in g.streams.iter_mut().filter(|st| !st.gone) {
            // A patch is for a stream that holds the render before this one and has
            // nothing waiting that this push would replace.
            let frame = match &patch {
                Some(patch) if st.next.is_none() && st.has == Some(renders - 1) => patch.clone(),
                _ => whole.get_or_insert_with(|| Arc::new(crate::live::page_frame(&page.text))).clone(),
            };
            st.next = Some(frame);
            st.has = Some(renders);
            if flush {
                st.flush();
            }
        }
        false
    }

    /// Render the groups that are due, each once (`push_group`). True when some are still
    /// due afterwards.
    ///
    /// A round renders for at most `RENDER_SLICE` and leaves the rest marked: the caller
    /// writes frames, takes in newer changes and comes back. A page that is due is rendered
    /// once when its turn comes, with whatever was written until then, not once per write.
    /// `turn` rotates where a round starts. Many pages are rendered by several threads.
    fn render(&self, cells: &[Arc<Cell>], turn: &mut usize) -> bool {
        let mut due: Vec<&Arc<Cell>> = cells.iter().filter(|c| c.due.load(Ordering::Acquire)).collect();
        if due.is_empty() {
            return false;
        }
        let first = *turn % due.len();
        due.rotate_left(first);
        let started = Instant::now();
        let taken = AtomicUsize::new(0);
        let work = |watch: &Watch| {
            let mut done = 0;
            loop {
                if started.elapsed() >= RENDER_SLICE {
                    break;
                }
                // No free slot within the wait: leave the rest for the next round.
                let Some(slot) = self.gate.hold(QUEUE_TIME) else { break };
                let Some(cell) = due.get(taken.fetch_add(1, Ordering::AcqRel)) else { break };
                let mut g = cell.lock();
                // The frames of a small group are written by the thread that rendered it;
                // those of a large one by `write`, by several threads.
                let flush = g.streams.len() < SHARE_WRITES;
                if self.push_group(cell, &mut g, watch, flush) {
                    // The reaper gave the slot away when it abandoned the render.
                    std::mem::forget(slot);
                }
                done += 1;
            }
            done
        };
        let helpers = if due.len() >= SHARE_RENDERS { self.stream_watch.len().min(due.len() / 2) - 1 } else { 0 };
        let mut rendered = 0;
        std::thread::scope(|scope| {
            let work = &work;
            let threads: Vec<_> = self.stream_watch[1..=helpers]
                .iter()
                .filter_map(|watch| std::thread::Builder::new().name("kumi-live".into()).stack_size(SCRIPT_STACK).spawn_scoped(scope, move || work(watch)).ok())
                .collect();
            rendered = work(&self.stream_watch[0]);
            for t in threads {
                rendered += t.join().unwrap_or_default();
            }
        });
        *turn = turn.wrapping_add(rendered);
        due.iter().any(|c| c.due.load(Ordering::Acquire))
    }

    /// Write what is queued, to every stream that takes it now, and on a sweep end the
    /// streams whose time is up and tend the ones that have been silent for `PING_EVERY`.
    /// The frames of a large group are written by several threads: each write is a system
    /// call. True when a socket did not take everything queued for it.
    ///
    /// A stream with nothing to say costs no system call between its pings. Looking at a
    /// socket to learn whether its client left is one (a read that finds nothing), and with
    /// ten thousand pages open and nothing changing, one per stream and second was most of
    /// what the server did. A silent stream is looked at when its ping is due, and the ping
    /// goes only to a client that is still there; one that was written to is looked at on
    /// the sweeps of the next `LOOK_AFTER_WRITE`. A client that left is therefore dropped
    /// within a sweep while its page is being pushed, within `PING_EVERY` and a sweep of its
    /// last frame otherwise, or within a sweep when a stream was refused for want of room
    /// (`look_at_all`).
    ///
    /// "Its last frame" is whoever's: a frame a connection's thread wrote (`push_own`) moves
    /// the stream's `last_write` as one of the streamer's does. So a page that writers keep
    /// pushing is not pinged, its streams are looked at by the sweeps like any that the
    /// streamer wrote to, and a write that finds a client gone, whichever thread makes it,
    /// has the streamer drop the stream (`live_tend`).
    fn write(&self, cells: &[Arc<Cell>], sweep: bool, look_at_all: bool, ping: &Arc<Vec<u8>>) -> bool {
        let (now, now_ms) = (Instant::now(), crate::run::now_ms());
        let waiting = |st: &Stream| st.sending.is_some() || st.next.is_some();
        let tend = |part: &mut [Stream]| {
            let mut left = false;
            for st in part {
                if sweep && !st.gone {
                    let silent = st.sending.is_none() && st.next.is_none() && now.saturating_duration_since(st.last_write) >= PING_EVERY;
                    // The stream's time is up, or the session it was opened with has run out.
                    if now >= st.closes || st.live.until_ms.is_some_and(|until| until < now_ms) {
                        st.close();
                    } else if silent || look_at_all || now.saturating_duration_since(st.last_write) < LOOK_AFTER_WRITE {
                        st.check();
                        if silent && !st.gone {
                            st.next = Some(ping.clone());
                        }
                    }
                }
                if !st.gone {
                    st.flush_at(now);
                    left |= !st.gone && waiting(st);
                }
            }
            left
        };
        let threads = self.stream_watch.len();
        let mut left = false;
        for cell in cells {
            let mut g = cell.lock();
            let streams = &mut g.streams[..];
            if threads < 2 || streams.len() < SHARE_WRITES || streams.iter().filter(|st| waiting(st)).take(SHARE_WRITES).count() < SHARE_WRITES {
                left |= tend(streams);
                continue;
            }
            // Split the group into one disjoint slice per worker thread: zero per-chunk mutexes
            // and zero atomic work-queue contention across 10,000+ sockets.
            let chunk = streams.len().div_ceil(threads).max(WRITE_PART);
            let some_left = AtomicBool::new(false);
            let mut iter = streams.chunks_mut(chunk);
            let first = iter.next();
            std::thread::scope(|scope| {
                for slice in iter {
                    let _ = std::thread::Builder::new().name("kumi-live".into()).stack_size(256 * 1024).spawn_scoped(scope, || {
                        if tend(slice) {
                            some_left.store(true, Ordering::Release);
                        }
                    });
                }
                if let Some(slice) = first
                    && tend(slice)
                {
                    some_left.store(true, Ordering::Release);
                }
            });
            left |= some_left.load(Ordering::Acquire);
        }
        left
    }

    /// Forget the streams that ended, and the groups whose last stream did.
    fn drop_gone(&self, cells: &mut Vec<Arc<Cell>>, by_showing: &mut HashMap<Arc<Showing>, Arc<Cell>>) {
        cells.retain(|cell| {
            let mut g = cell.lock();
            if g.streams.iter().any(|st| st.gone) {
                g.streams.retain(|st| {
                    if st.gone {
                        self.shared.hub.unsubscribe(&cell.showing.topics);
                        self.release(&st.caller);
                    }
                    !st.gone
                });
                cell.size.store(g.streams.len(), Ordering::Release);
            }
            if !g.streams.is_empty() {
                return true;
            }
            // The last stream takes the group and its kept page with it.
            (g.page, g.sum) = (None, None);
            cell.due.store(false, Ordering::Release);
            drop(g);
            by_showing.remove(&cell.showing);
            let mut by_topic = self.live_topics.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            for t in &cell.showing.topics {
                if let Some(list) = by_topic.get_mut(t) {
                    list.retain(|c| !Arc::ptr_eq(c, cell));
                    if list.is_empty() {
                        by_topic.remove(t);
                    }
                }
            }
            false
        });
    }

    /// What this thread's call changed is left to the streamer, which is woken for it and
    /// not waited for: after a request that brought files, and before a file is sent as the
    /// answer. Neither thread pushes a page itself (`push_own`): the first still holds what
    /// its upload holds, the second is about to send for as long as its reader takes.
    fn push_left(&self) {
        if server::take_woke().is_some() {
            if self.ws_active.load(Ordering::Relaxed) > 0 {
                self.shared.hub.notify();
            }
            self.shared.hub.publish(&[LIVE_WAKE.to_string()]);
        }
    }

    /// Called by a connection's thread when its response is out and before it reads the
    /// connection's next request: push the live pages its commit changed.
    ///
    /// When they are few and their groups small (fewer than `SHARE_RENDERS` groups of at
    /// most `DIRECT_MOST` streams each), this thread renders and writes them itself, under
    /// each group's lock: the push does not wait for the streamer's round under way and then
    /// for its own. Sockets are written without blocking; a frame a socket does not take
    /// stays queued and the streamer goes on with it, so a client that reads slowly or not
    /// at all costs this thread nothing. A group another thread is pushing is waited for,
    /// `PUSH_WAIT` at most: one whose render hangs is left to the streamer from then on.
    /// Everything else is left to the streamer too, which is woken and waited for,
    /// `PUSH_WAIT` at most and not at all while it is behind.
    ///
    /// The render runs on this thread, so a page that hangs holds this connection until it
    /// returns, as a request that hangs would (the reaper abandons it at the run deadline
    /// and closes a connection that has been in this state for the write timeout).
    ///
    /// Either way a connection does not outrun the pushes of its own writes: without that,
    /// connections that write as fast as they are answered take every core and the pages
    /// they change fall a whole round of pushes behind. The response itself never waits.
    fn push_own(&self, push_watch: &Watch) {
        let Some((version, topics)) = server::take_woke() else { return };
        let hub = &self.shared.hub;
        if self.ws_active.load(Ordering::Relaxed) > 0 {
            hub.notify();
        }
        let mut cells: Vec<Arc<Cell>> = Vec::new();
        {
            let by_topic = self.live_topics.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            for cell in topics.iter().filter_map(|t| by_topic.get(t)).flatten() {
                if cells.len() < SHARE_RENDERS && !cells.iter().any(|have| Arc::ptr_eq(have, cell)) {
                    cells.push(cell.clone());
                }
            }
        }
        // The streamer's: a stream it has not taken over yet (no group watches the topic),
        // many pages at once, a large group, and a sign-out it has not acted on, which ends
        // streams before anything more is pushed to them.
        let direct = !cells.is_empty()
            && cells.len() < SHARE_RENDERS
            && cells.iter().all(|c| c.size.load(Ordering::Acquire) <= DIRECT_MOST && !c.held_up.load(Ordering::Acquire))
            && self.shared.sign_outs() == self.sign_outs_done.load(Ordering::SeqCst);
        // `left`: something is the streamer's to push. `tend`: something is its to finish.
        let (mut left, mut tend) = (!direct, false);
        if direct {
            // The render runs in a slot, as every call does. The slot is taken before a
            // group's lock, never while one is held.
            let mut slot = self.gate.hold(server::PUSH_WAIT);
            left = slot.is_none();
            for cell in &cells {
                // No slot: every page is the streamer's.
                if slot.is_none() {
                    break;
                }
                // Another thread that pushes this page is waited for, but not for long: a
                // render that hangs holds its group, and must not hold every writer of the page.
                let Some(mut g) = cell.hold(Some(server::PUSH_WAIT)) else {
                    cell.held_up.store(true, Ordering::Release);
                    left = true;
                    continue;
                };
                // It grew since the look.
                if g.streams.len() > DIRECT_MOST {
                    left = true;
                    continue;
                }
                let abandoned = self.push_group(cell, &mut g, push_watch, true);
                tend |= g.streams.iter().any(|st| st.gone || st.sending.is_some() || st.next.is_some());
                if abandoned {
                    // The reaper gave the slot away. The other pages are the streamer's.
                    std::mem::forget(slot.take());
                    left = true;
                }
            }
        }
        if left {
            hub.publish(&[LIVE_WAKE.to_string()]);
            hub.wait_pushed(version, server::PUSH_WAIT);
        } else if tend {
            self.live_tend.store(true, Ordering::Release);
            hub.publish(&[LIVE_WAKE.to_string()]);
        }
    }
}

/// The most a request body's buffer holds before the bytes it is for have arrived.
const BODY_FIRST: usize = 64 * 1024;

/// The buffer for a body of `announced` bytes, with the bytes of it that came with the head.
/// What a caller announces is not set aside: the buffer starts small and grows as bytes
/// arrive, so a connection that says "a megabyte follows" and sends nothing costs no megabyte.
fn start_body(announced: usize, first: &[u8]) -> Vec<u8> {
    let mut body = Vec::with_capacity(announced.min(BODY_FIRST).max(first.len()));
    body.extend_from_slice(first);
    body
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_is_counted_as_whoever_holds_it() {
        let of = |a: &str| counted_as(a.parse().unwrap()).to_string();
        // One IPv4 caller, however the socket writes it.
        assert_eq!((of("203.0.113.9"), of("::ffff:203.0.113.9")), ("203.0.113.9".into(), "203.0.113.9".into()));
        // One IPv6 line has 2^64 addresses to call from, and the next line has its own.
        assert_eq!(of("2001:db8:1:2:3:4:5:6"), of("2001:db8:1:2:ffff::1"));
        assert_ne!(of("2001:db8:1:2::1"), of("2001:db8:1:3::1"));
    }

    #[test]
    fn a_body_that_is_announced_and_not_sent_takes_no_memory_of_its_size() {
        // A megabyte announced, nothing sent yet: the buffer is no megabyte.
        assert!(start_body(1 << 20, b"").capacity() <= BODY_FIRST);
        assert!(start_body(usize::MAX / 2, b"abc").capacity() <= BODY_FIRST);
        // A small body gets what it needs at once, and the bytes that came with the head are in it.
        let body = start_body(10, b"abcd");
        assert_eq!((body.as_slice(), body.capacity() >= 10), (&b"abcd"[..], true));
        // What came with the head is never cut, also when it is more than the first allowance.
        let first = vec![7u8; BODY_FIRST + 5];
        assert_eq!(start_body(1 << 20, &first).len(), BODY_FIRST + 5);
        // And a whole body still arrives whole: it grows as it is read.
        let sent = vec![9u8; 300_000];
        let mut body = start_body(sent.len(), &sent[..100]);
        std::io::Read::take(&sent[100..], (sent.len() - 100) as u64).read_to_end(&mut body).unwrap();
        assert_eq!(body, sent);
    }

    #[test]
    fn nothing_counts_as_long_idle_in_the_first_second() {
        // A connection that arrived in the server's first millisecond is idle "since 0".
        assert_eq!(spare_before(0), None);
        assert_eq!(spare_before(999), None);
        assert_eq!(spare_before(1000), Some(0));
        assert_eq!(spare_before(5300), Some(4300));
    }

    #[test]
    fn the_open_file_limit_is_read_on_this_system() {
        assert_eq!(parse_ulimit("256\n"), Some(256));
        assert_eq!(parse_ulimit("unlimited\n"), None);
        assert_eq!(parse_ulimit(""), None);
        // Whatever this system is, a shell under a lowered limit is told that limit.
        let out = std::process::Command::new("sh").arg("-c").arg("ulimit -n 61 && ulimit -n").output().unwrap();
        assert_eq!(parse_ulimit(&String::from_utf8_lossy(&out.stdout)), Some(61));
    }

    #[test]
    fn a_response_head_cannot_be_split_by_a_header_value() {
        let mut resp = Resp::redirect("/next\r\nset-cookie: stolen=1");
        resp.headers.push(("x-note\r\nx-evil".into(), "a\nb\0c".into()));
        let mut out = Vec::new();
        encode_head(&mut out, &resp, true, "Thu, 03 Dec 2026 10:39:29 GMT");
        let text = String::from_utf8(out).unwrap();
        assert!(text.starts_with("HTTP/1.1 303 See Other\r\n"), "{text}");
        assert!(text.contains("location: /nextset-cookie: stolen=1\r\n"), "{text}");
        assert!(text.contains("x-notex-evil: abc\r\n"), "{text}");
        assert!(text.ends_with("connection: close\r\n\r\n"), "{text}");
        // Every line is one the server meant to write.
        assert_eq!(text.matches("\r\n").count(), text.matches('\n').count());
        assert!(!text.contains("\r\nset-cookie"), "{text}");
    }

    #[test]
    fn a_response_head_is_these_bytes() {
        let mut out = Vec::new();
        encode_head(&mut out, &Resp::json(200, "{\"ok\":true}".into()), false, "Thu, 03 Dec 2026 10:39:29 GMT");
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: 11\r\ndate: Thu, 03 Dec 2026 10:39:29 GMT\r\nx-content-type-options: nosniff\r\nreferrer-policy: same-origin\r\n\r\n"
        );
        let mut out = Vec::new();
        encode_head(&mut out, &Resp::html(404, "x".repeat(12_345)), true, "now");
        let text = String::from_utf8(out).unwrap();
        assert!(text.starts_with("HTTP/1.1 404 Not Found\r\ncontent-type: text/html; charset=utf-8\r\ncontent-length: 12345\r\ndate: now\r\n"), "{text}");
        assert!(text.contains("\r\nx-frame-options: DENY\r\ncontent-security-policy: default-src 'self';"), "{text}");
        assert!(text.ends_with("form-action 'self'\r\nconnection: close\r\n\r\n"), "{text}");
        let mut out = Vec::new();
        push_num(&mut out, 0);
        push_num(&mut out, usize::MAX);
        assert_eq!(String::from_utf8(out).unwrap(), format!("0{}", usize::MAX));
    }

    #[test]
    fn no_length_on_responses_that_cannot_have_a_body() {
        let mut out = Vec::new();
        encode_head(&mut out, &Resp { status: 204, ctype: "text/plain", body: Vec::new(), headers: Vec::new() }, false, "now");
        let text = String::from_utf8(out).unwrap();
        assert!(!text.contains("content-length") && !text.contains("connection: close"), "{text}");
    }

    #[test]
    fn connections_and_live_streams_each_get_their_share_of_the_descriptors() {
        // Room for both: both get what they ask for.
        assert_eq!(split(usize::MAX, 2048, 10_000), (2048, 10_000));
        assert_eq!(split(65_000, 2048, 10_000), (2048, 10_000));
        // The usual limit of 1,024 files: a quarter of what is left for streams.
        assert_eq!(split(816, 2048, 10_000), (612, 204));
        assert_eq!(split(816, 4, 10_000), (4, 812));
        // An app without live pages keeps everything for connections.
        assert_eq!(split(816, 2048, 0), (816, 0));
        // Very few: connections come first.
        assert_eq!(split(32, 2048, 10_000), (32, 0));
        assert_eq!(split(40, 2048, 10_000), (32, 8));
        assert_eq!(split(1, 2048, 10_000), (1, 0));
        for budget in [1, 2, 31, 33, 100, 5000] {
            let (c, l) = split(budget, 2048, 10_000);
            assert!(c >= 1 && c + l <= budget, "{budget}: {c} + {l}");
        }
    }

    #[test]
    fn a_forwarded_address_is_believed_only_from_a_proxy_nearby() {
        let ip = |s: &str| s.parse::<IpAddr>().unwrap();
        for peer in ["127.0.0.1", "10.1.2.3", "192.168.0.9", "172.16.5.5", "::1", "fd00::1", "::ffff:127.0.0.1"] {
            assert_eq!(client_addr(ip(peer), Some("203.0.113.9, 198.51.100.7")), ip("198.51.100.7"), "{peer}");
            assert_eq!(client_addr(ip(peer), Some("2001:db8::5")), ip("2001:db8::5"), "{peer}");
            assert_eq!(client_addr(ip(peer), Some("not an address")), ip(peer));
            assert_eq!(client_addr(ip(peer), None), ip(peer));
        }
        // A client that connects from anywhere else cannot name its own address.
        for peer in ["203.0.113.9", "8.8.8.8", "2001:db8::1"] {
            assert_eq!(client_addr(ip(peer), Some("198.51.100.7")), ip(peer), "{peer}");
        }
    }

    #[test]
    fn the_state_word_keeps_phase_and_time_apart() {
        let w = pack(WRITE, 123_456_789);
        assert_eq!((phase(w), since(w)), (WRITE, 123_456_789));
    }

    #[test]
    fn csp_env_placeholders_expand_and_reject_injection() {
        let tpl = "default-src 'self'; connect-src 'self' https://${VOICE_HOST} wss://${VOICE_HOST}; script-src 'self' ${CDN_ORIGIN}; base-uri 'none'";
        let got = resolve_csp_env_with(tpl, |k| match k {
            "VOICE_HOST" => Some("voice.example.com".into()),
            "CDN_ORIGIN" => Some("https://cdn.example.com".into()),
            _ => None,
        })
        .unwrap();
        assert_eq!(
            got,
            "default-src 'self'; connect-src 'self' https://voice.example.com wss://voice.example.com; script-src 'self' https://cdn.example.com; base-uri 'none'"
        );
        // Unset variable fails fast naming the variable.
        let err = resolve_csp_env_with(tpl, |_| None).unwrap_err();
        assert!(err.contains("set VOICE_HOST"), "{err}");
        // Semicolon or whitespace injection is refused.
        for bad in ["voice.example.com; script-src 'unsafe-inline'", "voice.example.com evil.example.com", "a,b"] {
            let err = resolve_csp_env_with("connect-src 'self' https://${VOICE_HOST}", |_| Some(bad.into())).unwrap_err();
            assert!(err.contains("invalid Content-Security-Policy"), "{bad}: {err}");
        }
        // Unsafe script-src expansions are refused.
        for bad in ["'unsafe-inline'", "'unsafe-eval'", "*", "data:", "javascript:alert(1)"] {
            let err = resolve_csp_env_with("script-src 'self' ${CDN_ORIGIN}", |_| Some(bad.into())).unwrap_err();
            assert!(err.contains("script-injection protection"), "{bad}: {err}");
        }
    }

    fn a_worker() -> (mio::Poll, WorkerHandle) {
        let poll = mio::Poll::new().unwrap();
        let handle = WorkerHandle {
            inbox: Mutex::new(Vec::new()),
            inbox_pending: AtomicBool::new(false),
            done_writes: Mutex::new(Vec::new()),
            done_writes_pending: AtomicBool::new(false),
            waker: mio::Waker::new(poll.registry(), WAKE_TOKEN).unwrap(),
            watch: Watch::default(),
            push_watch: Watch::default(),
            running_sock: Mutex::new(None),
            held_gate: AtomicBool::new(true),
            evict_asked: AtomicBool::new(false),
            idle_hint_ms: AtomicU64::new(u64::MAX),
            active: AtomicUsize::new(3),
            abandoned: AtomicBool::new(false),
        };
        (poll, handle)
    }

    /// A worker that panicked kept its place and its count: new connections went to it and
    /// were never read, and the limits filled up with connections that were gone.
    #[test]
    fn a_worker_that_panics_gives_up_its_place_and_its_connections() {
        let (_poll, handle) = a_worker();
        let (counted, sockets) = (AtomicUsize::new(5), AtomicUsize::new(7));
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        handle.inbox.lock().unwrap().push(Incoming { sock: listener.accept().unwrap().0, peer: None });
        let ended = std::thread::scope(|s| {
            s.spawn(|| {
                let _end = WorkerEnd { handle: &handle, counted: &counted, sockets: &sockets };
                panic!("a fault in the server");
            })
            .join()
        });
        assert!(ended.is_err());
        assert!(handle.abandoned.load(Ordering::Acquire));
        assert_eq!((counted.load(Ordering::Relaxed), sockets.load(Ordering::Relaxed)), (2, 4));
        assert_eq!((handle.active.load(Ordering::Relaxed), handle.held_gate.load(Ordering::Relaxed)), (0, false));
        // The connection that lay in its inbox is closed, not left to wait.
        client.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        assert_eq!(client.read(&mut [0u8; 1]).unwrap(), 0);
    }

    #[test]
    fn a_panic_while_answering_costs_that_request_and_nothing_else() {
        assert_eq!(held_to_its_request(|| 7), Some(7));
        assert_eq!(held_to_its_request(|| -> i32 { panic!("a fault in the server") }), None);
        let uploads = AtomicUsize::new(1);
        let ran = catch_unwind(AssertUnwindSafe(|| {
            let _one = OneLess(&uploads);
            panic!("a fault in the server");
        }));
        assert!(ran.is_err());
        assert_eq!(uploads.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn the_head_of_a_stream_cannot_be_split_and_says_nosniff() {
        let own = |k: &str, v: &str| (k.to_string(), v.to_string());
        let head = stream_head(
            "Thu, 03 Dec 2026 10:39:29 GMT",
            &[own("access-control-allow-origin", "https://a.example\r\nx-evil: 1")],
            &[own("Set-Cookie", "a=1\r\n\r\ndata: made up"), own("x-other", "left out")],
        );
        let head = String::from_utf8(head).unwrap();
        assert!(head.contains("\r\naccess-control-allow-origin: https://a.examplex-evil: 1\r\n"), "{head}");
        assert!(head.contains("\r\nSet-Cookie: a=1data: made up\r\n"), "{head}");
        assert!(!head.contains("x-other"), "{head}");
        assert_eq!((head.matches("\r\n\r\n").count(), head.ends_with("\r\n\r\n")), (1, true), "{head}");
        assert!(head.contains("\r\nx-content-type-options: nosniff\r\n"), "{head}");
        let live = std::str::from_utf8(LIVE_HEAD).unwrap();
        assert!(live.contains("\r\nx-content-type-options: nosniff\r\n") && live.ends_with("\r\n\r\n: open\n\n"), "{live}");
    }
}
