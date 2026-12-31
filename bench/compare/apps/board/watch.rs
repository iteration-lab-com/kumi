//! The load client of the live board (SPEC.md, "The load client"). Standard library only; the
//! harness builds it with `rustc -O` and drives it over standard input, one command per line,
//! one JSON object per answer on standard output.
//!
//!     board-watch run <plan file>      watchers as the plan describes them, then commands
//!     board-watch serve <port> <n>     the reference fan-out server (no framework, no database)
//!
//! A watcher is one connection: a server-sent-events stream or a WebSocket. It never parses what
//! it receives. It looks for tokens, `tok-<scenario>-<sequence>`, 15 bytes that neither HTML nor
//! JSON escapes, and records the monotonic clock of the read in which a token arrived.
//!
//! Its own limits are measured, not assumed: every reader thread reports its CPU time, and the
//! reference server shows what this client and the kernel can do with no framework in the way.

use std::collections::HashMap;
use std::io::{self, BufRead, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::os::fd::AsRawFd;
use std::sync::atomic::Ordering::{AcqRel, Acquire, Relaxed, Release};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

// ---------------------------------------------------------------- the few system calls std lacks

#[cfg_attr(target_arch = "x86_64", repr(C, packed))]
#[cfg_attr(not(target_arch = "x86_64"), repr(C))]
#[derive(Clone, Copy)]
struct EpollEvent {
    events: u32,
    data: u64,
}

#[repr(C)]
struct Timespec {
    sec: i64,
    nsec: i64,
}

unsafe extern "C" {
    fn epoll_create1(flags: i32) -> i32;
    fn epoll_ctl(epfd: i32, op: i32, fd: i32, event: *mut EpollEvent) -> i32;
    fn epoll_wait(epfd: i32, events: *mut EpollEvent, maxevents: i32, timeout: i32) -> i32;
    fn clock_gettime(clock: i32, ts: *mut Timespec) -> i32;
}

const EPOLLIN: u32 = 1;
const EPOLL_CTL_ADD: i32 = 1;
const CLOCK_MONOTONIC: i32 = 1;
const CLOCK_THREAD_CPUTIME: i32 = 3;

fn clock(which: i32) -> u64 {
    let mut ts = Timespec { sec: 0, nsec: 0 };
    // SAFETY: `ts` is a valid timespec for the call to fill.
    unsafe { clock_gettime(which, &mut ts) };
    ts.sec as u64 * 1_000_000_000 + ts.nsec as u64
}

/// The monotonic clock in nanoseconds: the same clock in every thread.
fn now() -> u64 {
    clock(CLOCK_MONOTONIC)
}

// ---------------------------------------------------------------- the plan

const TOKEN_LEN: usize = 15; // tok-0a-00000042
const CARRY: usize = TOKEN_LEN - 1;
const MAX_SEQ: usize = 1 << 21;

/// Watchers that open the same connection, one after the other signed in as the next user.
struct Group {
    board: u32,
    count: usize,
    /// The first watcher's user id; `{actor}` in the request stands for it. 0: the request is sent as written.
    first_actor: u64,
    /// Whether these watchers must receive the board's changes (a signed-out watcher must not).
    expect: bool,
    request: Vec<u8>,
    /// WebSocket only: text frames to send after the handshake.
    frames: Vec<Vec<u8>>,
}

struct Plan {
    port: u16,
    websocket: bool,
    scenario: [u8; 2],
    threads: usize,
    rate: f64,
    tasks_per_board: usize,
    groups: Vec<Group>,
}

fn unhex(text: &str) -> Vec<u8> {
    (0..text.len() / 2).map(|i| u8::from_str_radix(&text[2 * i..2 * i + 2], 16).expect("hex")).collect()
}

fn read_plan(path: &str) -> Plan {
    let mut plan = Plan { port: 0, websocket: false, scenario: *b"00", threads: 4, rate: 500.0, tasks_per_board: 60, groups: Vec::new() };
    for line in std::fs::read_to_string(path).expect("the plan file").lines() {
        let words: Vec<&str> = line.split_whitespace().collect();
        match words.as_slice() {
            ["port", v] => plan.port = v.parse().expect("port"),
            ["transport", v] => plan.websocket = *v == "websocket",
            ["scenario", v] => plan.scenario = [v.as_bytes()[0], v.as_bytes()[1]],
            ["threads", v] => plan.threads = v.parse().expect("threads"),
            ["rate", v] => plan.rate = v.parse().expect("rate"),
            ["tasks_per_board", v] => plan.tasks_per_board = v.parse().expect("tasks_per_board"),
            ["group", board, count, actor, expect, request, frames @ ..] => plan.groups.push(Group {
                board: board.parse().expect("board"),
                count: count.parse().expect("count"),
                first_actor: actor.parse().expect("actor"),
                expect: *expect == "expect",
                request: unhex(request),
                frames: frames.iter().map(|f| unhex(f)).collect(),
            }),
            [] => {}
            other => panic!("plan: cannot read {other:?}"),
        }
    }
    plan
}

// ---------------------------------------------------------------- what all threads share

struct Shared {
    plan: Plan,
    addr: SocketAddr,
    /// Per sequence number: (board << 8 | task slot + 1), 0 while nobody has written it.
    seq_where: Vec<AtomicU32>,
    /// Per sequence number: the clock just before its request was handed to the socket.
    seq_sent: Vec<AtomicU64>,
    /// Per sequence number: how many watchers that must receive it have it.
    seq_got: Vec<AtomicU32>,
    next_seq: AtomicU32,
    bytes: AtomicU64,
    foreign: AtomicU64,
    unknown: AtomicU64,
    other_scenario: AtomicU64,
    open: AtomicUsize,
    refused: AtomicUsize,
    lost: AtomicUsize,
    last_delivery: AtomicU64,
    attach: AtomicBool,
    logs: Vec<Mutex<Vec<(u32, u64)>>>,
    cpu: Vec<AtomicU64>,
}

impl Shared {
    fn register(&self, seq: u32, board: u32, slot: usize) {
        self.seq_where[seq as usize].store(board << 8 | (slot as u32 + 1), Release);
    }

    fn token(&self, seq: u32) -> String {
        format!("tok-{}{}-{seq:08}", self.plan.scenario[0] as char, self.plan.scenario[1] as char)
    }

    fn take_logs(&self) -> Vec<(u32, u64)> {
        let mut all = Vec::new();
        for log in &self.logs {
            all.append(&mut log.lock().unwrap());
        }
        all
    }

    /// Watchers of `board` that must receive its changes.
    fn audience(&self, board: u32) -> u32 {
        self.plan.groups.iter().filter(|g| g.board == board && g.expect).map(|g| g.count as u32).sum()
    }
}

// ---------------------------------------------------------------- one watcher

const CONNECTING: u8 = 0;
const OPEN: u8 = 1;
const REFUSED: u8 = 2;
const LOST: u8 = 3;

struct Watcher {
    sock: Option<TcpStream>,
    /// Its place in the plan: watchers are numbered group after group.
    index: usize,
    group: usize,
    actor: u64,
    board: u32,
    expect: bool,
    state: u8,
    status: u16,
    head: Vec<u8>,
    carry: [u8; CARRY],
    carry_len: usize,
    /// The highest sequence number received per task slot of the board.
    seen: Box<[u32]>,
    bytes: u64,
    /// WebSocket framing, followed only to answer pings: payload bytes still to come, the
    /// header bytes read so far, and the payload of a ping being read.
    ws_need: u64,
    ws_head: [u8; 14],
    ws_head_len: usize,
    ws_ping: Option<Vec<u8>>,
}

struct Reader {
    id: usize,
    shared: Arc<Shared>,
    watchers: Vec<Watcher>,
    epoll: i32,
    log: Vec<(u32, u64)>,
    bytes: u64,
}

/// Call `found` with the position of every `tok-` in `hay` (Horspool: most bytes are never looked at).
fn find_tokens(hay: &[u8], mut found: impl FnMut(usize)) {
    let mut i = 3;
    while i < hay.len() {
        match hay[i] {
            b'-' => {
                if &hay[i - 3..i] == b"tok" {
                    found(i - 3);
                }
                i += 4;
            }
            b'k' => i += 1,
            b'o' => i += 2,
            b't' => i += 3,
            _ => i += 4,
        }
    }
}

impl Reader {
    fn token_at(&mut self, w: usize, hay: &[u8], at: usize, t: u64) {
        let s = &*self.shared;
        let tok = &hay[at..at + TOKEN_LEN];
        if tok[6] != b'-' || !tok[7..].iter().all(u8::is_ascii_digit) {
            return;
        }
        if tok[4..6] != s.plan.scenario {
            s.other_scenario.fetch_add(1, Relaxed);
            return;
        }
        let seq = tok[7..].iter().fold(0u32, |n, d| n * 10 + (d - b'0') as u32);
        let place = if (seq as usize) < MAX_SEQ { s.seq_where[seq as usize].load(Acquire) } else { 0 };
        if place == 0 {
            s.unknown.fetch_add(1, Relaxed);
            return;
        }
        let watcher = &mut self.watchers[w];
        if place >> 8 != watcher.board {
            s.foreign.fetch_add(1, Relaxed);
            return;
        }
        let slot = (place & 0xff) as usize - 1;
        if seq > watcher.seen[slot] {
            watcher.seen[slot] = seq;
            if watcher.expect {
                self.log.push((seq, t));
                s.seq_got[seq as usize].fetch_add(1, AcqRel);
            }
        }
    }

    /// Bytes of an open stream: look for tokens, across the boundary of two reads too.
    fn stream(&mut self, w: usize, data: &[u8], t: u64) {
        if self.shared.plan.websocket {
            self.frames(w, data);
        }
        let carried = self.watchers[w].carry_len;
        if carried > 0 {
            let mut joined = [0u8; 2 * CARRY];
            let take = data.len().min(CARRY);
            joined[..carried].copy_from_slice(&self.watchers[w].carry[..carried]);
            joined[carried..carried + take].copy_from_slice(&data[..take]);
            let joined = &joined[..carried + take];
            let mut at = Vec::new();
            find_tokens(joined, |i| at.push(i));
            for i in at {
                if i < carried && i + TOKEN_LEN <= joined.len() {
                    self.token_at(w, joined, i, t);
                }
            }
        }
        let mut at = Vec::new();
        find_tokens(data, |i| at.push(i));
        for i in at {
            if i + TOKEN_LEN <= data.len() {
                self.token_at(w, data, i, t);
            }
        }
        let watcher = &mut self.watchers[w];
        if data.len() >= CARRY {
            watcher.carry.copy_from_slice(&data[data.len() - CARRY..]);
            watcher.carry_len = CARRY;
        } else {
            let keep = (CARRY - data.len()).min(carried);
            watcher.carry.copy_within(carried - keep..carried, 0);
            watcher.carry[keep..keep + data.len()].copy_from_slice(data);
            watcher.carry_len = keep + data.len();
        }
    }

    /// Follow WebSocket frames far enough to answer a ping with a pong (RFC 6455, 5.5.2 and 5.5.3).
    fn frames(&mut self, w: usize, mut data: &[u8]) {
        let watcher = &mut self.watchers[w];
        while !data.is_empty() {
            if watcher.ws_need > 0 {
                let take = (watcher.ws_need.min(data.len() as u64)) as usize;
                if let Some(ping) = &mut watcher.ws_ping {
                    ping.extend_from_slice(&data[..take]);
                }
                watcher.ws_need -= take as u64;
                data = &data[take..];
            } else {
                watcher.ws_head[watcher.ws_head_len] = data[0];
                watcher.ws_head_len += 1;
                data = &data[1..];
                let h = &watcher.ws_head[..watcher.ws_head_len];
                if h.len() < 2 {
                    continue;
                }
                let short = (h[1] & 0x7f) as usize;
                let masked = if h[1] & 0x80 != 0 { 4 } else { 0 };
                let long = match short {
                    126 => 2,
                    127 => 8,
                    _ => 0,
                };
                if h.len() < 2 + long + masked {
                    continue;
                }
                watcher.ws_need = match long {
                    0 => short as u64,
                    n => h[2..2 + n].iter().fold(0u64, |v, b| v << 8 | *b as u64),
                };
                watcher.ws_ping = (h[0] & 0x0f == 0x9).then(Vec::new);
                watcher.ws_head_len = 0;
            }
            if watcher.ws_need == 0 {
                if let Some(ping) = watcher.ws_ping.take() {
                    if let Some(sock) = &watcher.sock {
                        let _ = (&*sock).write_all(&frame(0xA, &ping));
                    }
                }
            }
        }
    }

    fn gone(&mut self, w: usize, state: u8) {
        let s = &*self.shared;
        let watcher = &mut self.watchers[w];
        if watcher.state == OPEN {
            s.open.fetch_sub(1, AcqRel);
        }
        watcher.state = state;
        watcher.sock = None; // closes it, which also takes it out of the epoll set
        if state == REFUSED { &s.refused } else { &s.lost }.fetch_add(1, AcqRel);
    }

    /// The answer to the request that opens the push connection.
    fn head(&mut self, w: usize, data: &[u8], t: u64) {
        self.watchers[w].head.extend_from_slice(data);
        let head = &self.watchers[w].head;
        let Some(end) = head.windows(4).position(|x| x == b"\r\n\r\n") else {
            if head.len() > 65536 {
                self.gone(w, LOST);
            }
            return;
        };
        let text = String::from_utf8_lossy(&head[..end]).to_ascii_lowercase();
        let status: u16 = text.split_whitespace().nth(1).and_then(|v| v.parse().ok()).unwrap_or(0);
        let rest = head[end + 4..].to_vec();
        let websocket = self.shared.plan.websocket;
        let accepted = if websocket { status == 101 } else { status == 200 && text.contains("text/event-stream") };
        self.watchers[w].status = status;
        self.watchers[w].head = Vec::new();
        if !accepted {
            return self.gone(w, REFUSED);
        }
        self.watchers[w].state = OPEN;
        self.shared.open.fetch_add(1, AcqRel);
        if websocket {
            let group = &self.shared.plan.groups[self.watchers[w].group];
            let out: Vec<u8> = group.frames.iter().flat_map(|f| frame(0x1, f)).collect();
            let sent = self.watchers[w].sock.as_ref().is_some_and(|sock| (&*sock).write_all(&out).is_ok());
            if !sent {
                return self.gone(w, LOST);
            }
        }
        if !rest.is_empty() {
            self.stream(w, &rest, t);
        }
    }

    fn readable(&mut self, w: usize, buf: &mut [u8]) {
        for _ in 0..8 {
            let Some(sock) = &self.watchers[w].sock else { return };
            match (&*sock).read(buf) {
                Ok(0) => return self.gone(w, LOST),
                Ok(n) => {
                    let t = now();
                    self.bytes += n as u64;
                    self.watchers[w].bytes += n as u64;
                    match self.watchers[w].state {
                        CONNECTING => self.head(w, &buf[..n], t),
                        OPEN => self.stream(w, &buf[..n], t),
                        _ => {}
                    }
                    if n < buf.len() {
                        return;
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => return,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => return self.gone(w, LOST),
            }
        }
    }

    fn open(&mut self, w: usize) {
        let s = self.shared.clone();
        let group = &s.plan.groups[self.watchers[w].group];
        let request = replace(&group.request, b"{actor}", self.watchers[w].actor.to_string().as_bytes());
        let opened = TcpStream::connect_timeout(&s.addr, Duration::from_secs(10)).and_then(|sock| {
            sock.set_nodelay(true)?;
            (&sock).write_all(&request)?;
            sock.set_nonblocking(true)?;
            let mut ev = EpollEvent { events: EPOLLIN, data: w as u64 };
            // SAFETY: `ev` is a valid event, and the descriptor is open for as long as the watcher keeps the socket.
            if unsafe { epoll_ctl(self.epoll, EPOLL_CTL_ADD, sock.as_raw_fd(), &mut ev) } != 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(sock)
        });
        match opened {
            Ok(sock) => self.watchers[w].sock = Some(sock),
            Err(_) => self.gone(w, LOST),
        }
    }

    fn run(mut self, commands: Receiver<Ask>) {
        let s = self.shared.clone();
        let mut events = vec![EpollEvent { events: 0, data: 0 }; 1024];
        let mut buf = vec![0u8; 256 * 1024];
        let (mut opened, mut began, mut cpu_at) = (0usize, 0u64, 0u64);
        loop {
            match commands.try_recv() {
                Ok(Ask::Missed(last, answer)) => {
                    let _ = answer.send(self.missed(&last));
                }
                Ok(Ask::State(answer)) => {
                    let _ = answer.send(self.watchers.iter().map(|w| (w.index, w.board, w.state, w.status, w.bytes, w.expect, w.seen.iter().copied().filter(|v| *v > 0).collect())).collect());
                }
                Ok(Ask::Quit) | Err(mpsc::TryRecvError::Disconnected) => return,
                Err(mpsc::TryRecvError::Empty) => {}
            }
            let opening = opened < self.watchers.len() && s.attach.load(Acquire);
            if opening {
                if began == 0 {
                    began = now();
                }
                let due = (((now() - began) as f64 / 1e9 * s.plan.rate) as usize + 1).min(self.watchers.len());
                while opened < due {
                    self.open(opened);
                    opened += 1;
                }
            }
            // SAFETY: `events` has room for the number of events asked for.
            let n = unsafe { epoll_wait(self.epoll, events.as_mut_ptr(), events.len() as i32, if opening { 1 } else { 20 }) };
            for ev in events.iter().take(n.max(0) as usize) {
                self.readable(ev.data as usize, &mut buf);
            }
            if !self.log.is_empty() {
                s.last_delivery.fetch_max(self.log.last().map_or(0, |d| d.1), AcqRel);
                s.logs[self.id].lock().unwrap().append(&mut self.log);
            }
            if self.bytes > 0 {
                s.bytes.fetch_add(self.bytes, Relaxed);
                self.bytes = 0;
            }
            let t = now();
            if t - cpu_at > 5_000_000 {
                cpu_at = t;
                s.cpu[self.id].store(clock(CLOCK_THREAD_CPUTIME), Release);
            }
        }
    }

    /// Per watcher that must follow its board: does it have the last change of every task that was changed?
    fn missed(&self, last: &HashMap<u32, Vec<u32>>) -> Missed {
        let mut m = Missed::default();
        for w in self.watchers.iter().filter(|w| w.expect) {
            let Some(want) = last.get(&w.board) else { continue };
            let behind = want.iter().zip(w.seen.iter()).filter(|(want, seen)| **want > 0 && seen < want).count();
            if w.state != OPEN {
                m.not_open += 1;
            } else if behind > 0 {
                m.watchers += 1;
                m.updates += behind;
            }
        }
        m
    }
}

#[derive(Default)]
struct Missed {
    watchers: usize,
    updates: usize,
    not_open: usize,
}

type WatcherState = (usize, u32, u8, u16, u64, bool, Vec<u32>);

enum Ask {
    Missed(Arc<HashMap<u32, Vec<u32>>>, Sender<Missed>),
    State(Sender<Vec<WatcherState>>),
    Quit,
}

fn replace(text: &[u8], from: &[u8], to: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len() + to.len());
    let mut i = 0;
    while i < text.len() {
        if text[i..].starts_with(from) {
            out.extend_from_slice(to);
            i += from.len();
        } else {
            out.push(text[i]);
            i += 1;
        }
    }
    out
}

/// A WebSocket frame from a client: final, masked as the RFC requires.
fn frame(opcode: u8, payload: &[u8]) -> Vec<u8> {
    let mask = (now() as u32 | 1).to_be_bytes();
    let mut out = vec![0x80 | opcode];
    match payload.len() {
        n if n < 126 => out.push(0x80 | n as u8),
        n if n < 65536 => {
            out.push(0x80 | 126);
            out.extend_from_slice(&(n as u16).to_be_bytes());
        }
        n => {
            out.push(0x80 | 127);
            out.extend_from_slice(&(n as u64).to_be_bytes());
        }
    }
    out.extend_from_slice(&mask);
    out.extend(payload.iter().enumerate().map(|(i, b)| b ^ mask[i % 4]));
    out
}

// ---------------------------------------------------------------- the writer

/// One keep-alive connection that changes tasks (endpoint 3), signed in as user 1.
struct Writer {
    sock: TcpStream,
    port: u16,
    buf: Vec<u8>,
    /// When the last answer was read: a server closes a connection that has been idle for a while.
    used: u64,
}

impl Writer {
    fn connect(addr: &SocketAddr) -> io::Result<Writer> {
        let sock = TcpStream::connect_timeout(addr, Duration::from_secs(10))?;
        sock.set_nodelay(true)?;
        sock.set_read_timeout(Some(Duration::from_secs(30)))?;
        Ok(Writer { sock, port: addr.port(), buf: Vec::new(), used: now() })
    }

    /// Set the title of a task. Returns the clock just before the request was handed to the
    /// socket, the status and the body.
    fn retitle(&mut self, board: u32, task: u32, title: &str, sent: &AtomicU64) -> io::Result<(u64, u16, Vec<u8>)> {
        let body = format!("{{\"title\":\"{title}\"}}");
        let request = format!(
            "POST /boards/{board}/tasks/{task} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nContent-Type: application/json\r\nAccept: application/json\r\nx-kumi-actor: 1:user\r\nContent-Length: {}\r\n\r\n{body}",
            self.port,
            body.len()
        );
        let t0 = now();
        sent.store(t0, Release);
        self.sock.write_all(request.as_bytes())?;
        let (status, body) = self.response()?;
        self.used = now();
        Ok((t0, status, body))
    }

    fn fill(&mut self) -> io::Result<()> {
        let mut chunk = [0u8; 16384];
        match self.sock.read(&mut chunk)? {
            0 => Err(io::Error::new(io::ErrorKind::UnexpectedEof, "the server closed the connection")),
            n => Ok(self.buf.extend_from_slice(&chunk[..n])),
        }
    }

    fn response(&mut self) -> io::Result<(u16, Vec<u8>)> {
        let end = loop {
            if let Some(end) = self.buf.windows(4).position(|x| x == b"\r\n\r\n") {
                break end;
            }
            self.fill()?;
        };
        let head = String::from_utf8_lossy(&self.buf[..end]).to_ascii_lowercase();
        let status = head.split_whitespace().nth(1).and_then(|v| v.parse().ok()).unwrap_or(0);
        self.buf.drain(..end + 4);
        let header = |name: &str| head.lines().find_map(|l| l.strip_prefix(name)).map(|v| v.trim().to_string());
        let mut body = Vec::new();
        if header("transfer-encoding:").is_some_and(|v| v.contains("chunked")) {
            loop {
                let line = loop {
                    if let Some(end) = self.buf.windows(2).position(|x| x == b"\r\n") {
                        break end;
                    }
                    self.fill()?;
                };
                let size = usize::from_str_radix(String::from_utf8_lossy(&self.buf[..line]).split(';').next().unwrap_or("").trim(), 16).unwrap_or(0);
                while self.buf.len() < line + 2 + size + 2 {
                    self.fill()?;
                }
                body.extend_from_slice(&self.buf[line + 2..line + 2 + size]);
                self.buf.drain(..line + 2 + size + 2);
                if size == 0 {
                    break;
                }
            }
        } else {
            let length: usize = header("content-length:").and_then(|v| v.parse().ok()).unwrap_or(0);
            while self.buf.len() < length {
                self.fill()?;
            }
            body = self.buf.drain(..length).collect();
        }
        Ok((status, body))
    }
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|x| x == needle)
}

// ---------------------------------------------------------------- the coordinator

struct Coordinator {
    shared: Arc<Shared>,
    asks: Vec<Sender<Ask>>,
    writer: Option<Writer>,
    /// The last sequence number written to each task slot of each board.
    last: HashMap<u32, Vec<u32>>,
    started: u64,
}

fn percentile(sorted: &[u64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    sorted[(((sorted.len() - 1) as f64) * p).round() as usize] as f64 / 1e6
}

fn task_id(board: u32, slot: usize, per_board: usize) -> u32 {
    (board - 1) * per_board as u32 + 1 + slot as u32
}

impl Coordinator {
    fn boards(&self) -> Vec<u32> {
        let mut boards: Vec<u32> = self.shared.plan.groups.iter().filter(|g| g.expect).map(|g| g.board).collect();
        boards.sort_unstable();
        boards.dedup();
        boards
    }

    fn total(&self) -> usize {
        self.shared.plan.groups.iter().map(|g| g.count).sum()
    }

    fn cpu(&self) -> Vec<u64> {
        self.shared.cpu.iter().map(|c| c.load(Acquire)).collect()
    }

    fn attach(&mut self, timeout: f64) -> String {
        let s = &self.shared;
        let t0 = now();
        s.attach.store(true, Release);
        let settled = || s.open.load(Acquire) + s.refused.load(Acquire) + s.lost.load(Acquire);
        while settled() < self.total() && ((now() - t0) as f64) < timeout * 1e9 {
            std::thread::sleep(Duration::from_millis(2));
        }
        format!(
            "{{\"watchers\":{},\"open\":{},\"refused\":{},\"lost\":{},\"seconds\":{:.3}}}",
            self.total(),
            s.open.load(Acquire),
            s.refused.load(Acquire),
            s.lost.load(Acquire),
            (now() - t0) as f64 / 1e9
        )
    }

    /// One change of one task, written on the coordinator's connection. Returns its sequence number and when it was sent.
    fn change(&mut self, board: u32, slot: usize) -> Result<(u32, u64, u64), String> {
        let s = self.shared.clone();
        let seq = s.next_seq.fetch_add(1, AcqRel);
        if seq as usize >= MAX_SEQ {
            return Err("out of sequence numbers".into());
        }
        s.register(seq, board, slot);
        // Servers close a keep-alive connection that is idle for some seconds (Node after 5, Bun after 10).
        // The connection is opened again before that can happen; opening it is not part of what is timed.
        if self.writer.as_ref().is_none_or(|w| now() - w.used > 1_000_000_000) {
            self.writer = Some(Writer::connect(&s.addr).map_err(|e| format!("the writer could not connect: {e}"))?);
        }
        let token = s.token(seq);
        let writer = self.writer.as_mut().unwrap();
        let (t0, status, body) = writer
            .retitle(board, task_id(board, slot, s.plan.tasks_per_board), &format!("Move {token}"), &s.seq_sent[seq as usize])
            .map_err(|e| format!("the change of board {board} failed: {e}"))?;
        let answered = now();
        if status != 200 || !contains(&body, token.as_bytes()) {
            return Err(format!("the change of board {board} was answered {status} {}", String::from_utf8_lossy(&body[..body.len().min(200)])));
        }
        self.last.entry(board).or_insert_with(|| vec![0; s.plan.tasks_per_board])[slot] = seq;
        Ok((seq, t0, answered))
    }

    fn wait_for(&self, seq: u32, audience: u32, timeout: f64) -> bool {
        let deadline = now() + (timeout * 1e9) as u64;
        while self.shared.seq_got[seq as usize].load(Acquire) < audience {
            if now() > deadline {
                return false;
            }
            std::thread::sleep(Duration::from_micros(50));
        }
        true
    }

    /// One change on every watched board; a watcher counts as attached when it has received it.
    fn probe(&mut self, timeout: f64) -> String {
        let t0 = now();
        let mut pending = Vec::new();
        for board in self.boards() {
            match self.change(board, 0) {
                Ok((seq, _, _)) => pending.push((seq, self.shared.audience(board))),
                Err(e) => return format!("{{\"ok\":false,\"error\":{}}}", quote(&e)),
            }
        }
        let missing: u32 = pending.iter().map(|(seq, audience)| if self.wait_for(*seq, *audience, (timeout - (now() - t0) as f64 / 1e9).max(0.0)) { 0 } else { audience - self.shared.seq_got[*seq as usize].load(Acquire) }).sum();
        self.shared.take_logs();
        format!("{{\"ok\":{},\"missing\":{missing},\"seconds\":{:.3}}}", missing == 0, (now() - t0) as f64 / 1e9)
    }

    /// `count` changes of one task of `board`, one at a time, each sent `gap_ms` to `gap_ms + spread_ms` after
    /// the previous one reached every watcher. The pauses are a fixed pseudo-random sequence, the same in every
    /// run: with equal pauses the changes would fall into step with a framework that polls (each sent just
    /// after a poll, so each waiting a whole interval), and its figure would be its worst case, not its usual one.
    fn fanout(&mut self, board: u32, count: usize, gap_ms: u64, timeout: f64, spread_ms: u64) -> String {
        let mut dice: u64 = 1;
        let s = self.shared.clone();
        let audience = s.audience(board);
        let (cpu0, wall0) = (self.cpu(), now());
        let mut changes = Vec::new();
        let mut failed = 0;
        let mut error = String::new();
        for _ in 0..count {
            let bytes0 = s.bytes.load(Relaxed);
            let (seq, t0, answered) = match self.change(board, 0) {
                Ok(v) => v,
                Err(e) => {
                    error = e;
                    break;
                }
            };
            let complete = self.wait_for(seq, audience, timeout);
            let mut times: Vec<u64> = s.take_logs().into_iter().filter(|d| d.0 == seq).map(|d| d.1.saturating_sub(t0)).collect();
            times.sort_unstable();
            let ms = |ns: u64| ns as f64 / 1e6;
            let half = times.get(((audience as usize + 1) / 2).saturating_sub(1)).copied();
            changes.push(format!(
                "{{\"sequence\":{seq},\"answered_ms\":{:.3},\"half_ms\":{},\"all_ms\":{},\"reached\":{},\"bytes\":{}}}",
                ms(answered - t0),
                half.map_or("null".into(), |v| format!("{:.3}", ms(v))),
                if complete { format!("{:.3}", ms(*times.last().unwrap_or(&0))) } else { "null".into() },
                times.len(),
                s.bytes.load(Relaxed) - bytes0
            ));
            if !complete {
                failed += 1;
                if failed >= 2 {
                    error = format!("two changes did not reach all {audience} watchers within {timeout} s");
                    break;
                }
            }
            dice = (dice * 1_103_515_245 + 12_345) % (1 << 31);
            std::thread::sleep(Duration::from_millis(gap_ms + if spread_ms > 0 { (dice >> 8) % (spread_ms + 1) } else { 0 }));
        }
        let wall = (now() - wall0) as f64;
        let cpu: Vec<String> = self.cpu().iter().zip(&cpu0).map(|(a, b)| format!("{:.3}", (a - b) as f64 / wall)).collect();
        format!("{{\"audience\":{audience},\"changes\":[{}],\"reader_cpu\":[{}],\"error\":{}}}", changes.join(","), cpu.join(","), if error.is_empty() { "null".into() } else { quote(&error) })
    }

    /// Wait until no change has arrived for `quiet` seconds (at most `longest`), then ask every
    /// watcher whether it has the last change of every task of its board.
    fn settle(&mut self, quiet: f64, longest: f64) -> String {
        let s = self.shared.clone();
        let t0 = now();
        loop {
            let t = now();
            let idle = t.saturating_sub(s.last_delivery.load(Acquire).max(t0));
            if idle as f64 >= quiet * 1e9 || (t - t0) as f64 >= longest * 1e9 {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let last = Arc::new(self.last.clone());
        let mut total = Missed::default();
        for ask in &self.asks {
            let (tx, rx) = mpsc::channel();
            let _ = ask.send(Ask::Missed(last.clone(), tx));
            if let Ok(m) = rx.recv_timeout(Duration::from_secs(10)) {
                total.watchers += m.watchers;
                total.updates += m.updates;
                total.not_open += m.not_open;
            }
        }
        format!(
            "{{\"watchers_behind\":{},\"updates_missing\":{},\"watchers_not_open\":{},\"foreign_tokens\":{},\"unknown_tokens\":{},\"tokens_of_another_scenario\":{},\"seconds_waited\":{:.3}}}",
            total.watchers,
            total.updates,
            total.not_open,
            s.foreign.load(Relaxed),
            s.unknown.load(Relaxed),
            s.other_scenario.load(Relaxed),
            (now() - t0) as f64 / 1e9
        )
    }

    /// `writers` connections change titles as fast as they are answered, board after board, task after task.
    fn sustain(&mut self, writers: usize, warm: f64, seconds: f64, quiet: f64, longest: f64) -> String {
        let s = self.shared.clone();
        let boards = Arc::new(self.boards());
        let per_board = s.plan.tasks_per_board;
        let turn = Arc::new(AtomicU64::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        s.take_logs();
        let (cpu0, bytes0) = (self.cpu(), s.bytes.load(Relaxed));
        let begin = now() + (warm * 1e9) as u64;
        let end = begin + (seconds * 1e9) as u64;
        let handles: Vec<_> = (0..writers)
            .map(|_| {
                let (s, boards, turn, stop) = (s.clone(), boards.clone(), turn.clone(), stop.clone());
                std::thread::spawn(move || {
                    // (sequence, sent, answered) of every answered change, the first error, CPU seconds used
                    let mut done: Vec<(u32, u64, u64)> = Vec::new();
                    let mut error = None;
                    let mut writer = match Writer::connect(&s.addr) {
                        Ok(w) => w,
                        Err(e) => return (done, Some(format!("a writer could not connect: {e}")), 0),
                    };
                    while !stop.load(Acquire) {
                        let n = turn.fetch_add(1, AcqRel) as usize;
                        let (board, slot) = (boards[n % boards.len()], (n / boards.len()) % per_board);
                        let seq = s.next_seq.fetch_add(1, AcqRel);
                        if seq as usize >= MAX_SEQ {
                            error = Some("out of sequence numbers".to_string());
                            break;
                        }
                        s.register(seq, board, slot);
                        let token = s.token(seq);
                        match writer.retitle(board, task_id(board, slot, per_board), &format!("Move {token}"), &s.seq_sent[seq as usize]) {
                            Ok((t0, 200, body)) if contains(&body, token.as_bytes()) => done.push((seq, t0, now())),
                            Ok((_, status, body)) => {
                                error = Some(format!("a change was answered {status} {}", String::from_utf8_lossy(&body[..body.len().min(200)])));
                                break;
                            }
                            Err(e) => {
                                error = Some(format!("a change failed: {e}"));
                                break;
                            }
                        }
                    }
                    (done, error, clock(CLOCK_THREAD_CPUTIME))
                })
            })
            .collect();
        while now() < end {
            std::thread::sleep(Duration::from_millis(5));
        }
        stop.store(true, Release);
        let reader_wall = (now() - (begin - (warm * 1e9) as u64)) as f64;
        let reader_cpu: Vec<String> = self.cpu().iter().zip(&cpu0).map(|(a, b)| format!("{:.3}", (a - b) as f64 / reader_wall)).collect();
        let mut done = Vec::new();
        let mut errors = Vec::new();
        let mut writer_cpu = Vec::new();
        for h in handles {
            let (d, e, cpu) = h.join().expect("a writer thread");
            done.extend(d);
            errors.extend(e);
            writer_cpu.push(format!("{:.3}", cpu as f64 / reader_wall));
        }
        let bytes = s.bytes.load(Relaxed) - bytes0;
        // What was written last to each task, by sequence number: a writer takes its number just before it writes.
        for (seq, _, _) in &done {
            let place = s.seq_where[*seq as usize].load(Acquire);
            let slot = &mut self.last.entry(place >> 8).or_insert_with(|| vec![0; per_board])[(place & 0xff) as usize - 1];
            *slot = (*slot).max(*seq);
        }
        let settled = self.settle(quiet, longest);
        let measured: Vec<&(u32, u64, u64)> = done.iter().filter(|d| d.1 >= begin && d.2 <= end).collect();
        let mut answer: Vec<u64> = measured.iter().map(|d| d.2 - d.1).collect();
        answer.sort_unstable();
        let window: HashMap<u32, u64> = measured.iter().map(|d| (d.0, d.1)).collect();
        let mut delivery: Vec<u64> = s.take_logs().into_iter().filter_map(|(seq, t)| window.get(&seq).map(|t0| t.saturating_sub(*t0))).collect();
        delivery.sort_unstable();
        let audience: u64 = measured.iter().map(|d| s.audience(s.seq_where[d.0 as usize].load(Acquire) >> 8) as u64).sum();
        format!(
            "{{\"writes\":{},\"seconds\":{seconds},\"writes_per_second\":{:.1},\"answer_ms\":{{\"p50\":{:.3},\"p99\":{:.3}}},\"deliveries\":{},\"deliveries_if_none_were_merged\":{audience},\"delivery_ms\":{{\"p50\":{:.3},\"p90\":{:.3},\"p99\":{:.3},\"max\":{:.3}}},\"bytes_received\":{bytes},\"reader_cpu\":[{}],\"writer_cpu\":[{}],\"errors\":[{}],\"settled\":{settled}}}",
            measured.len(),
            measured.len() as f64 / seconds,
            percentile(&answer, 0.5),
            percentile(&answer, 0.99),
            delivery.len(),
            percentile(&delivery, 0.5),
            percentile(&delivery, 0.9),
            percentile(&delivery, 0.99),
            percentile(&delivery, 1.0),
            reader_cpu.join(","),
            writer_cpu.join(","),
            errors.iter().map(|e| quote(e)).collect::<Vec<_>>().join(",")
        )
    }

    fn state(&self) -> String {
        let s = &self.shared;
        // Every watcher by itself, in the order of the plan, when there are few: for the harness's check of the answers.
        let mut each: Vec<WatcherState> = Vec::new();
        if self.total() <= 64 {
            for ask in &self.asks {
                let (tx, rx) = mpsc::channel();
                let _ = ask.send(Ask::State(tx));
                each.extend(rx.recv_timeout(Duration::from_secs(10)).unwrap_or_default());
            }
        }
        each.sort();
        let mut watchers = Vec::new();
        for (_, board, state, status, bytes, expect, seen) in each {
            let state = ["connecting", "open", "refused", "lost"][state as usize];
            let seen: Vec<String> = seen.iter().map(u32::to_string).collect();
            watchers.push(format!("{{\"board\":{board},\"state\":\"{state}\",\"status\":{status},\"bytes\":{bytes},\"signed_in\":{expect},\"sequences\":[{}]}}", seen.join(",")));
        }
        let cpu: Vec<String> = self.cpu().iter().map(|c| format!("{:.3}", *c as f64 / 1e9)).collect();
        format!(
            "{{\"open\":{},\"refused\":{},\"lost\":{},\"bytes\":{},\"foreign_tokens\":{},\"unknown_tokens\":{},\"reader_cpu_seconds\":[{}],\"seconds\":{:.3},\"watchers\":[{}]}}",
            s.open.load(Acquire),
            s.refused.load(Acquire),
            s.lost.load(Acquire),
            s.bytes.load(Relaxed),
            s.foreign.load(Relaxed),
            s.unknown.load(Relaxed),
            cpu.join(","),
            (now() - self.started) as f64 / 1e9,
            watchers.join(",")
        )
    }
}

fn quote(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if (c as u32) < 0x20 => out.push(' '),
            c => out.push(c),
        }
    }
    out + "\""
}

fn run(plan: Plan) {
    let threads = plan.threads.max(1);
    let shared = Arc::new(Shared {
        addr: SocketAddr::from(([127, 0, 0, 1], plan.port)),
        seq_where: (0..MAX_SEQ).map(|_| AtomicU32::new(0)).collect(),
        seq_sent: (0..MAX_SEQ).map(|_| AtomicU64::new(0)).collect(),
        seq_got: (0..MAX_SEQ).map(|_| AtomicU32::new(0)).collect(),
        next_seq: AtomicU32::new(1),
        bytes: AtomicU64::new(0),
        foreign: AtomicU64::new(0),
        unknown: AtomicU64::new(0),
        other_scenario: AtomicU64::new(0),
        open: AtomicUsize::new(0),
        refused: AtomicUsize::new(0),
        lost: AtomicUsize::new(0),
        last_delivery: AtomicU64::new(0),
        attach: AtomicBool::new(false),
        logs: (0..threads).map(|_| Mutex::new(Vec::new())).collect(),
        cpu: (0..threads).map(|_| AtomicU64::new(0)).collect(),
        plan,
    });
    // Watchers of one board are spread over all reader threads.
    let mut per_thread: Vec<Vec<Watcher>> = (0..threads).map(|_| Vec::new()).collect();
    let mut n = 0;
    for (g, group) in shared.plan.groups.iter().enumerate() {
        for i in 0..group.count {
            per_thread[n % threads].push(Watcher {
                sock: None,
                index: n,
                group: g,
                actor: group.first_actor + i as u64,
                board: group.board,
                expect: group.expect,
                state: CONNECTING,
                status: 0,
                head: Vec::new(),
                carry: [0; CARRY],
                carry_len: 0,
                seen: vec![0; shared.plan.tasks_per_board].into_boxed_slice(),
                bytes: 0,
                ws_need: 0,
                ws_head: [0; 14],
                ws_head_len: 0,
                ws_ping: None,
            });
            n += 1;
        }
    }
    let mut asks = Vec::new();
    for (id, watchers) in per_thread.into_iter().enumerate() {
        let (tx, rx) = mpsc::channel();
        asks.push(tx);
        // SAFETY: no arguments to get wrong; the result is checked.
        let epoll = unsafe { epoll_create1(0) };
        assert!(epoll >= 0, "epoll_create1 failed");
        let reader = Reader { id, shared: shared.clone(), watchers, epoll, log: Vec::new(), bytes: 0 };
        std::thread::Builder::new().name(format!("reader-{id}")).spawn(move || reader.run(rx)).expect("a reader thread");
    }
    let mut c = Coordinator { shared, asks, writer: None, last: HashMap::new(), started: now() };
    let out = io::stdout();
    for line in io::stdin().lock().lines() {
        let line = line.unwrap_or_default();
        let words: Vec<&str> = line.split_whitespace().collect();
        let num = |i: usize| words.get(i).and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0);
        let answer = match words.first().copied() {
            Some("attach") => c.attach(num(1)),
            Some("probe") => c.probe(num(1)),
            Some("fanout") => c.fanout(num(1) as u32, num(2) as usize, num(3) as u64, num(4), num(5) as u64),
            Some("sustain") => c.sustain(num(1) as usize, num(2), num(3), num(4), num(5)),
            Some("settle") => c.settle(num(1), num(2)),
            // A change the harness makes itself (to check answers) and wants watched: `register <sequence> <board> <task slot>`.
            Some("register") => {
                c.shared.register(num(1) as u32, num(2) as u32, num(3) as usize);
                c.last.entry(num(2) as u32).or_insert_with(|| vec![0; c.shared.plan.tasks_per_board])[num(3) as usize] = num(1) as u32;
                "{\"ok\":true}".to_string()
            }
            Some("state") => c.state(),
            Some("quit") | None => break,
            Some(other) => format!("{{\"error\":{}}}", quote(&format!("unknown command {other}"))),
        };
        let mut out = out.lock();
        let _ = writeln!(out, "{answer}");
        let _ = out.flush();
    }
    for ask in &c.asks {
        let _ = ask.send(Ask::Quit);
    }
}

// ---------------------------------------------------------------- the reference server

/// A fan-out server with nothing in it: no framework, no database, no HTML. It speaks just
/// enough of the app (ping, the event stream of a board, the change of a title) for this client
/// to measure it, and writes one small event per watcher from `threads` threads. What the
/// client reports against it is what the client, the kernel and the loopback device can do on
/// this machine: a figure of a real implementation that is close to it says nothing about the
/// implementation.
fn serve(port: u16, threads: usize) {
    let listener = TcpListener::bind(("127.0.0.1", port)).expect("bind");
    type Streams = Arc<Mutex<HashMap<u32, Vec<TcpStream>>>>;
    let mut senders: Vec<Sender<(u32, Arc<Vec<u8>>)>> = Vec::new();
    let mut tables: Vec<Streams> = Vec::new();
    for _ in 0..threads.max(1) {
        let (tx, rx) = mpsc::channel::<(u32, Arc<Vec<u8>>)>();
        let table: Streams = Arc::default();
        senders.push(tx);
        tables.push(table.clone());
        std::thread::spawn(move || {
            for (board, event) in rx {
                if let Some(streams) = table.lock().unwrap().get_mut(&board) {
                    streams.retain(|mut s| s.write_all(&event).is_ok());
                }
            }
        });
    }
    let senders = Arc::new(senders);
    let version = Arc::new(AtomicU64::new(0));
    let mut next = 0;
    for sock in listener.incoming() {
        let Ok(mut sock) = sock else { continue };
        let _ = sock.set_nodelay(true);
        let mut head = Vec::new();
        let mut chunk = [0u8; 4096];
        while !contains(&head, b"\r\n\r\n") {
            match sock.read(&mut chunk) {
                Ok(n) if n > 0 => head.extend_from_slice(&chunk[..n]),
                _ => break,
            }
        }
        let text = String::from_utf8_lossy(&head).to_ascii_lowercase();
        if text.starts_with("get /boards/") && text.contains("text/event-stream") {
            let board: u32 = text["get /boards/".len()..].split(|c: char| !c.is_ascii_digit()).next().and_then(|v| v.parse().ok()).unwrap_or(0);
            if sock.write_all(b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncache-control: no-cache\r\n\r\n").is_ok() {
                tables[next % tables.len()].lock().unwrap().entry(board).or_default().push(sock);
                next += 1;
            }
            continue;
        }
        // Anything else is a connection that sends requests: it gets a thread.
        let (senders, version) = (senders.clone(), version.clone());
        std::thread::spawn(move || {
            let mut buf = head;
            loop {
                let end = loop {
                    if let Some(end) = buf.windows(4).position(|x| x == b"\r\n\r\n") {
                        break end;
                    }
                    match sock.read(&mut chunk) {
                        Ok(n) if n > 0 => buf.extend_from_slice(&chunk[..n]),
                        _ => return,
                    }
                };
                let head = String::from_utf8_lossy(&buf[..end]).to_string();
                let length: usize = head.lines().find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse().unwrap_or(0))).unwrap_or(0);
                while buf.len() < end + 4 + length {
                    match sock.read(&mut chunk) {
                        Ok(n) if n > 0 => buf.extend_from_slice(&chunk[..n]),
                        _ => return,
                    }
                }
                let body = String::from_utf8_lossy(&buf[end + 4..end + 4 + length]).to_string();
                buf.drain(..end + 4 + length);
                let path = head.split_whitespace().nth(1).unwrap_or("").to_string();
                let answer = if head.starts_with("POST /boards/") {
                    let ids: Vec<u32> = path.split('/').filter_map(|p| p.parse().ok()).collect();
                    let title = body.split("\"title\":\"").nth(1).and_then(|t| t.split('"').next()).unwrap_or("");
                    let change = format!("{{\"id\":{},\"status\":\"todo\",\"title\":\"{title}\",\"version\":{}}}", ids.get(1).unwrap_or(&0), version.fetch_add(1, AcqRel) + 1);
                    let event = Arc::new(format!("data: {change}\n\n").into_bytes());
                    for tx in senders.iter() {
                        let _ = tx.send((*ids.first().unwrap_or(&0), event.clone()));
                    }
                    change
                } else {
                    "{\"ok\":true}".to_string()
                };
                let last = head.to_ascii_lowercase().contains("connection: close");
                if sock.write_all(format!("HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{answer}", answer.len()).as_bytes()).is_err() || last {
                    return;
                }
            }
        });
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        [_, "run", plan] => run(read_plan(plan)),
        [_, "serve", port, threads] => serve(port.parse().expect("port"), threads.parse().expect("threads")),
        _ => {
            eprintln!("usage: board-watch run <plan file> | board-watch serve <port> <threads>");
            std::process::exit(2);
        }
    }
}
