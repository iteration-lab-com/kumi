//! Pure-Rust RFC 6455 WebSocket transport for multiplexed real-time JSON subscriptions (`/_kumi/ws`).
//!
//! One WebSocket per browser tab or mobile app carries any number of live query subscriptions
//! without HTTP/1.1's 6-connection limit and pushes JSON payloads directly on database commits
//! (zero extra HTTP refetch round-trips).
//!
//! Protocol (JSON text frames):
//! - Client -> Server:
//!   - `{"op":"auth","token":"<jwt or api key>"}` — optional bearer authentication after connect
//!     (keeps tokens out of URLs/logs for browsers whose `WebSocket` API cannot set `Authorization`).
//!   - `{"op":"sub","id":"q1","path":"/invoices","query":"status=open"}` — subscribe to a GET route.
//!   - `{"op":"unsub","id":"q1"}` — unsubscribe and release its `Hub` topics.
//!   - `{"op":"ping"}` — application heartbeat (`{"op":"pong"}`).
//! - Server -> Client:
//!   - `{"op":"auth_ok","authenticated":true|false}`
//!   - `{"op":"data","id":"q1","value":<json>}`
//!   - `{"op":"err","id":"q1","status":<u16>,"body":<json>}`
//!   - `{"op":"pong"}`
use crate::http::Req;
use crate::json::{self, Json};
use crate::run::Actor;
use crate::server::{self, Counted, Shared, Watch, WsUpgrade};
use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{self, IoSlice, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const WS_GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
const MAX_CLIENT_FRAME: usize = 64 * 1024;
const MAX_SUBS_PER_CONN: usize = 64;
const MAX_INBOX_MSGS: usize = 64;
const MAX_INBOX_BYTES: usize = 256 * 1024;
const HEARTBEAT_SECS: u64 = 25;
const API_KEY_CHECK_EVERY: Duration = Duration::from_secs(3);
pub(crate) const WS_SHUTDOWN_TOPIC: &str = "\u{0}ws_shutdown";

pub const OP_TEXT: u8 = 0x1;
pub const OP_CLOSE: u8 = 0x8;
pub const OP_PING: u8 = 0x9;
pub const OP_PONG: u8 = 0xA;

/// True when `req` is a valid RFC 6455 WebSocket upgrade request on `/_kumi/ws`.
pub fn is_upgrade(req: &Req) -> bool {
    if req.method != "GET" || req.path != "/_kumi/ws" {
        return false;
    }
    let has_ws = req.header("upgrade").is_some_and(|v| v.eq_ignore_ascii_case("websocket"));
    let has_key = req.header("sec-websocket-key").map(str::trim).is_some_and(|k| !k.is_empty() && k.len() <= 64);
    has_ws && has_key
}

/// Compute RFC 6455 `Sec-WebSocket-Accept` from the client's `Sec-WebSocket-Key`.
pub fn accept_key(client_key: &str) -> String {
    let mut input = String::with_capacity(client_key.len() + WS_GUID.len());
    input.push_str(client_key.trim());
    input.push_str(WS_GUID);
    let digest = crate::otp::sha1(input.as_bytes());
    crate::files::base64_encode(&digest)
}

/// Write the `101 Switching Protocols` response head.
pub fn write_handshake(sock: &mut TcpStream, client_key: &str) -> io::Result<()> {
    let accept = accept_key(client_key);
    let head = format!("HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n");
    sock.write_all(head.as_bytes())?;
    sock.flush()
}

/// Decoded WebSocket client frame.
#[derive(Debug, PartialEq, Eq)]
pub enum Frame {
    Text(String),
    Ping(Vec<u8>),
    Pong(Vec<u8>),
    Close,
}

/// Read one masked RFC 6455 frame from a client socket (rejecting unmasked client frames and
/// payloads exceeding `max_bytes`).
pub fn read_frame<R: Read>(r: &mut R, max_bytes: usize) -> io::Result<Frame> {
    let mut hdr = [0u8; 2];
    r.read_exact(&mut hdr)?;
    let fin = hdr[0] & 0x80 != 0;
    let opcode = hdr[0] & 0x0F;
    let masked = hdr[1] & 0x80 != 0;
    let len7 = (hdr[1] & 0x7F) as u64;
    if !fin {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "fragmented ws frames unsupported"));
    }
    // No extension was agreed on, so the reserved bits mean nothing we know.
    if hdr[0] & 0x70 != 0 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "reserved ws bits set"));
    }
    if opcode >= OP_CLOSE && len7 > 125 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "ws control frame too long"));
    }
    if !masked {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "client ws frame must be masked"));
    }
    let len = match len7 {
        0..=125 => len7 as usize,
        126 => {
            let mut b = [0u8; 2];
            r.read_exact(&mut b)?;
            u16::from_be_bytes(b) as usize
        }
        _ => {
            let mut b = [0u8; 8];
            r.read_exact(&mut b)?;
            let n = u64::from_be_bytes(b);
            if n > max_bytes as u64 {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "ws frame too large"));
            }
            n as usize
        }
    };
    if len > max_bytes {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "ws frame too large"));
    }
    let mut mask = [0u8; 4];
    r.read_exact(&mut mask)?;
    let mut payload = vec![0u8; len];
    if len > 0 {
        r.read_exact(&mut payload)?;
        for (i, b) in payload.iter_mut().enumerate() {
            *b ^= mask[i & 3];
        }
    }
    match opcode {
        OP_TEXT => {
            let text = String::from_utf8(payload).map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "ws text frame is not utf-8"))?;
            Ok(Frame::Text(text))
        }
        OP_PING => Ok(Frame::Ping(payload)),
        OP_PONG => Ok(Frame::Pong(payload)),
        OP_CLOSE => Ok(Frame::Close),
        _ => Err(io::Error::new(io::ErrorKind::InvalidData, "unsupported ws opcode")),
    }
}

/// Write one unmasked RFC 6455 server frame using a stack header and vectored write.
pub fn write_frame<W: Write>(w: &mut W, opcode: u8, payload: &[u8]) -> io::Result<()> {
    let mut hdr = [0u8; 10];
    hdr[0] = 0x80 | (opcode & 0x0F);
    let len = payload.len();
    let hdr_len = if len < 126 {
        hdr[1] = len as u8;
        2
    } else if len <= u16::MAX as usize {
        hdr[1] = 126;
        hdr[2..4].copy_from_slice(&(len as u16).to_be_bytes());
        4
    } else {
        hdr[1] = 127;
        hdr[2..10].copy_from_slice(&(len as u64).to_be_bytes());
        10
    };
    let mut h_rem = &hdr[..hdr_len];
    let mut p_rem = payload;
    while !h_rem.is_empty() || !p_rem.is_empty() {
        let wrote = if h_rem.is_empty() { w.write(p_rem) } else { w.write_vectored(&[IoSlice::new(h_rem), IoSlice::new(p_rem)]) };
        let written = match wrote {
            // As `write_all` does: a signal is no reason to end the connection.
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            wrote => wrote?,
        };
        if written == 0 {
            return Err(io::Error::new(io::ErrorKind::WriteZero, "failed to write ws frame"));
        }
        let h_take = written.min(h_rem.len());
        h_rem = &h_rem[h_take..];
        p_rem = &p_rem[written - h_take..];
    }
    w.flush()
}

enum ClientMsg {
    Text(String),
    Ping(Vec<u8>),
}

#[derive(Default)]
struct WsInbox {
    msgs: VecDeque<ClientMsg>,
    bytes: usize,
    closed: bool,
}

impl WsInbox {
    fn push(&mut self, msg: ClientMsg) -> bool {
        let size = match &msg {
            ClientMsg::Text(t) => t.len(),
            ClientMsg::Ping(p) => p.len(),
        };
        if self.msgs.len() >= MAX_INBOX_MSGS || self.bytes.saturating_add(size) > MAX_INBOX_BYTES {
            self.closed = true;
            return false;
        }
        self.bytes += size;
        self.msgs.push_back(msg);
        true
    }

    fn drain_into(&mut self, out: &mut Vec<ClientMsg>) -> bool {
        while let Some(m) = self.msgs.pop_front() {
            out.push(m);
        }
        self.bytes = 0;
        self.closed
    }
}

struct Sub {
    route: usize,
    req: Req,
    topics: Vec<String>,
    version: u64,
    /// The length and checksum of the answer it was last sent, to send only what changed.
    /// Never the answer itself: that is up to 64 pages for each socket of someone who is
    /// nobody, outside every limit on memory.
    last: Option<(usize, [u8; 32])>,
    /// The rate limit refused its last run.
    over_limit: bool,
}

struct WsCleanup<'a> {
    shared: &'a Shared,
    ws_active: &'a AtomicUsize,
    wake_topic: String,
    /// For a socket opened with a session: the topic that says its user signed out.
    out_topic: Option<String>,
    subs: HashMap<String, Sub>,
}

impl Drop for WsCleanup<'_> {
    fn drop(&mut self) {
        for sub in self.subs.values() {
            if !sub.topics.is_empty() {
                self.shared.hub.unsubscribe(&sub.topics);
            }
        }
        self.shared.hub.unsubscribe(&[self.wake_topic.clone(), WS_SHUTDOWN_TOPIC.to_string()]);
        self.shared.hub.unsubscribe(self.out_topic.as_slice());
        self.ws_active.fetch_sub(1, Ordering::Relaxed);
    }
}

fn json_text_frame(op: &str, id: Option<&str>, extra_raw: Option<(&str, &str)>, extra_fields: &[(&str, Json)]) -> String {
    let mut s = String::from("{\"op\":");
    json::str_into(&mut s, op);
    if let Some(id) = id {
        s.push_str(",\"id\":");
        json::str_into(&mut s, id);
    }
    for (k, v) in extra_fields {
        s.push(',');
        json::str_into(&mut s, k);
        s.push(':');
        s.push_str(&v.to_string());
    }
    if let Some((k, raw)) = extra_raw {
        s.push(',');
        json::str_into(&mut s, k);
        s.push(':');
        s.push_str(raw);
    }
    s.push('}');
    s
}

/// Serve one multiplexed WebSocket connection until close or server shutdown.
pub fn serve_ws<const CAPS: u32>(
    shared: Arc<Shared>,
    ws_active: Arc<AtomicUsize>,
    shutting_down: Arc<AtomicBool>,
    sock: TcpStream,
    watch: &Watch,
    upgrade: WsUpgrade,
    conn_id: u64,
) {
    serve_admitted::<CAPS>(shared, ws_active, shutting_down, sock, watch, upgrade, conn_id, &mut |_| true)
}

/// The network layer owns the live slot, including changes of caller after
/// the handshake. Stop before acknowledging or refreshing any subscriptions
/// when the new identity cannot take that slot.
#[allow(clippy::too_many_arguments)]
pub(crate) fn serve_admitted<const CAPS: u32>(
    shared: Arc<Shared>,
    ws_active: Arc<AtomicUsize>,
    shutting_down: Arc<AtomicBool>,
    mut sock: TcpStream,
    watch: &Watch,
    upgrade: WsUpgrade,
    conn_id: u64,
    reassign: &mut dyn FnMut(Option<i64>) -> bool,
) {
    let _ = sock.set_nonblocking(false);
    let _ = sock.set_nodelay(true);
    let _ = sock.set_write_timeout(Some(Duration::from_secs(15)));
    if write_handshake(&mut sock, &upgrade.key).is_err() {
        return;
    }

    ws_active.fetch_add(1, Ordering::Relaxed);
    let wake_topic = format!("\u{0}ws:{conn_id}");
    let init_topics = [wake_topic.clone(), WS_SHUTDOWN_TOPIC.to_string()];
    let mut last_ver = shared.hub.subscribe(&init_topics);
    let mut state = WsCleanup { shared: &shared, ws_active: &ws_active, wake_topic: wake_topic.clone(), out_topic: None, subs: HashMap::new() };
    // Whoever signs out stops receiving what was opened as them. Watched first and looked
    // up second: a sign-out between the handshake and here is on the list.
    if let (Some(a), Some(_)) = (&upgrade.actor, upgrade.began_ms) {
        let topic = server::out_topic(a.id);
        shared.hub.subscribe(std::slice::from_ref(&topic));
        state.out_topic = Some(topic);
        if shared.recent_sign_outs().iter().any(|(id, at)| *id == a.id && *at >= upgrade.asked) {
            let _ = write_frame(&mut sock, OP_CLOSE, &[]);
            return;
        }
    }
    let out_seen = last_ver;

    let inbox: Arc<Mutex<WsInbox>> = Arc::new(Mutex::new(WsInbox::default()));
    let reader_sock = match sock.try_clone() {
        Ok(s) => s,
        Err(_) => return,
    };
    let reader_inbox = inbox.clone();
    let reader_shared = shared.clone();
    let reader_wake = wake_topic.clone();
    if let Err(err) = std::thread::Builder::new().name("kumi-ws-in".into()).spawn(move || {
        let mut rs = reader_sock;
        let _ = rs.set_read_timeout(None);
        loop {
            match read_frame(&mut rs, MAX_CLIENT_FRAME) {
                Ok(Frame::Text(t)) => {
                    let ok = reader_inbox.lock().unwrap_or_else(|e| e.into_inner()).push(ClientMsg::Text(t));
                    reader_shared.hub.publish(std::slice::from_ref(&reader_wake));
                    if !ok {
                        break;
                    }
                }
                Ok(Frame::Ping(p)) => {
                    let ok = reader_inbox.lock().unwrap_or_else(|e| e.into_inner()).push(ClientMsg::Ping(p));
                    reader_shared.hub.publish(std::slice::from_ref(&reader_wake));
                    if !ok {
                        break;
                    }
                }
                Ok(Frame::Pong(_)) => {}
                Ok(Frame::Close) | Err(_) => {
                    reader_inbox.lock().unwrap_or_else(|e| e.into_inner()).closed = true;
                    reader_shared.hub.publish(std::slice::from_ref(&reader_wake));
                    break;
                }
            }
        }
    }) {
        crate::log::error("ws", &format!("failed to start ws reader thread: {err}"));
        let _ = write_frame(&mut sock, OP_CLOSE, &[]);
        let _ = sock.shutdown(Shutdown::Both);
        return;
    }

    let mut actor: Option<Actor> = upgrade.actor;
    let mut session_began_ms: Option<i64> = upgrade.began_ms;
    let mut expires_at_ms: Option<i64> = upgrade.expires_at_ms;
    let mut api_key = upgrade.api_key;
    let mut api_key_hash: Option<String> = upgrade.api_key_hash;
    let mut from_session = session_began_ms.is_some();
    let mut next_key_check = Instant::now() + API_KEY_CHECK_EVERY;
    let mut next_ping = Instant::now() + Duration::from_secs(HEARTBEAT_SECS);

    let send_sub = |sock: &mut TcpStream,
                    sub_id: &str,
                    sub: &mut Sub,
                    actor: &Option<Actor>,
                    api_key: &Option<crate::run::ApiKey>,
                    from_session: bool,
                    counted: Counted|
     -> bool {
        let now_ms = crate::run::now_ms();
        let Some(resp) = server::run_ws_query::<CAPS>(&shared, sub.route, &sub.req, actor.clone(), api_key.clone(), from_session, now_ms, watch, counted)
        else {
            return true;
        };
        sub.over_limit = resp.status == 429 && resp.headers.iter().any(|(k, _)| k == "retry-after");
        if (200..300).contains(&resp.status) {
            // Compared before UTF-8 decode or JSON parsing.
            let now = Some((resp.body.len(), crate::checksum::sha256(&resp.body)));
            if sub.last == now {
                return true;
            }
            let body_str = std::str::from_utf8(&resp.body).ok();
            let is_json = resp.ctype.contains("json") && body_str.is_some_and(|s| json::parse(s).is_ok());
            let frame = if is_json {
                json_text_frame("data", Some(sub_id), Some(("value", body_str.unwrap())), &[])
            } else {
                let lossy = String::from_utf8_lossy(&resp.body);
                json_text_frame("data", Some(sub_id), None, &[("value", Json::str(&lossy))])
            };
            sub.last = now;
            write_frame(sock, OP_TEXT, frame.as_bytes()).is_ok()
        } else {
            sub.last = None;
            let body = String::from_utf8_lossy(&resp.body);
            let is_json = resp.ctype.contains("json") && json::parse(&body).is_ok();
            let frame = if is_json {
                json_text_frame("err", Some(sub_id), Some(("body", &body)), &[("status", Json::int_val(resp.status as i64))])
            } else {
                json_text_frame("err", Some(sub_id), None, &[("status", Json::int_val(resp.status as i64)), ("message", Json::str(&body))])
            };
            write_frame(sock, OP_TEXT, frame.as_bytes()).is_ok()
        }
    };

    let mut all_topics: Vec<String> = vec![wake_topic.clone(), WS_SHUTDOWN_TOPIC.to_string()];
    all_topics.extend(state.out_topic.clone());
    let mut by_topic: HashMap<String, Vec<String>> = HashMap::new();
    let rebuild_topics =
        |subs: &HashMap<String, Sub>, wake: &str, signed_out: &Option<String>, out: &mut Vec<String>, index: &mut HashMap<String, Vec<String>>| {
            index.clear();
            for (id, sub) in subs {
                for t in &sub.topics {
                    index.entry(t.clone()).or_default().push(id.clone());
                }
            }
            out.clear();
            out.reserve(index.len() + 3);
            out.push(wake.to_string());
            out.push(WS_SHUTDOWN_TOPIC.to_string());
            out.extend(signed_out.clone());
            for t in index.keys() {
                out.push(t.clone());
            }
        };

    'outer: loop {
        if shutting_down.load(Ordering::Relaxed) {
            let _ = write_frame(&mut sock, OP_CLOSE, &[]);
            break;
        }
        let now_ms = crate::run::now_ms();
        if expires_at_ms.is_some_and(|exp| now_ms >= exp) {
            let _ = write_frame(&mut sock, OP_CLOSE, &[]);
            break;
        }
        if let (Some(a), Some(began)) = (&actor, session_began_ms)
            && (shared.ends.ended(a.id, began) || shared.hub.changed(state.out_topic.as_slice(), out_seen).is_some())
        {
            let _ = write_frame(&mut sock, OP_CLOSE, &[]);
            break;
        }
        if CAPS & server::CAP_APIKEY != 0
            && let Some(ref hash) = api_key_hash
            && Instant::now() >= next_key_check
        {
            let valid = shared.take().ok().is_some_and(|mut c| {
                // Another owner, role or scope is another caller: the socket ends as for a
                // key that was revoked, and the next one is what the key is now.
                let holder = crate::apikey::holder(&mut *c, hash);
                shared.put(c);
                holder.is_some_and(|(now, key)| actor.as_ref() == Some(&now) && api_key.as_ref() == Some(&key))
            });
            if !valid {
                let _ = write_frame(&mut sock, OP_CLOSE, &[]);
                break;
            }
            next_key_check = Instant::now() + API_KEY_CHECK_EVERY;
        }

        // 1. Process all queued client messages.
        let mut pending_msgs = Vec::new();
        let inbox_closed = inbox.lock().unwrap_or_else(|e| e.into_inner()).drain_into(&mut pending_msgs);
        let mut topics_dirty = false;
        for msg in pending_msgs {
            match msg {
                ClientMsg::Ping(p) => {
                    if write_frame(&mut sock, OP_PONG, &p).is_err() {
                        break 'outer;
                    }
                }
                ClientMsg::Text(text) => {
                    let Ok(j) = json::parse(&text) else { continue };
                    let op = j.get("op").and_then(Json::as_str).unwrap_or("");
                    match op {
                        "ping" => {
                            let f = json_text_frame("pong", None, None, &[]);
                            if write_frame(&mut sock, OP_TEXT, f.as_bytes()).is_err() {
                                break 'outer;
                            }
                        }
                        "auth" => {
                            let token = j.get("token").and_then(Json::as_str).unwrap_or("");
                            let now_ms = crate::run::now_ms();
                            let auth = server::authenticate_ws_token::<CAPS>(&shared, token, now_ms);
                            if !reassign(auth.actor.as_ref().map(|a| a.id)) {
                                let _ = write_frame(&mut sock, OP_CLOSE, &[]);
                                break 'outer;
                            }
                            actor = auth.actor;
                            api_key = auth.api_key;
                            api_key_hash = auth.api_key_hash;
                            expires_at_ms = auth.expires_at_ms;
                            session_began_ms = None;
                            shared.hub.unsubscribe(state.out_topic.take().as_slice());
                            topics_dirty = true;
                            from_session = false;
                            next_key_check = Instant::now() + API_KEY_CHECK_EVERY;
                            let f = json_text_frame("auth_ok", None, None, &[("authenticated", Json::bool(actor.is_some()))]);
                            if write_frame(&mut sock, OP_TEXT, f.as_bytes()).is_err() {
                                break 'outer;
                            }
                            // Re-subscribe topics & re-evaluate all active subs under the new actor.
                            for (sub_id, sub) in &mut state.subs {
                                if !sub.topics.is_empty() {
                                    shared.hub.unsubscribe(&sub.topics);
                                }
                                let new_topics = server::ws_topics_for(&shared, sub.route, &sub.req, actor.as_ref());
                                sub.version = shared.hub.subscribe(&new_topics);
                                sub.topics = new_topics;
                                sub.last = None;
                                topics_dirty = true;
                                if !send_sub(&mut sock, sub_id, sub, &actor, &api_key, from_session, Counted::Call) {
                                    break 'outer;
                                }
                            }
                        }
                        "sub" => {
                            let Some(id) = j.get("id").and_then(Json::as_str).filter(|s| !s.is_empty() && s.len() <= 128) else { continue };
                            let Some(path) = j.get("path").and_then(Json::as_str).filter(|s| s.starts_with('/') && s.len() <= 2048) else { continue };
                            let query = j.get("query").and_then(Json::as_str).unwrap_or("");
                            if query.len() > 4096 {
                                continue;
                            }
                            if !state.subs.contains_key(id) && state.subs.len() >= MAX_SUBS_PER_CONN {
                                let f = json_text_frame(
                                    "err",
                                    Some(id),
                                    None,
                                    &[("status", Json::int_val(429)), ("message", Json::str("too many subscriptions on one socket"))],
                                );
                                if write_frame(&mut sock, OP_TEXT, f.as_bytes()).is_err() {
                                    break 'outer;
                                }
                                continue;
                            }
                            if let Some(old) = state.subs.remove(id)
                                && !old.topics.is_empty()
                            {
                                shared.hub.unsubscribe(&old.topics);
                            }
                            let mut req = Req {
                                method: "GET".to_string(),
                                path: path.to_string(),
                                query: query.to_string(),
                                headers: vec![("accept".to_string(), "application/json".to_string())],
                                ..Req::default()
                            };
                            match server::prepare_ws_sub(&shared, &mut req, actor.as_ref()) {
                                Ok((route, topics)) => {
                                    let version = shared.hub.subscribe(&topics);
                                    let mut sub = Sub { route, req, topics, version, last: None, over_limit: false };
                                    if !send_sub(&mut sock, id, &mut sub, &actor, &api_key, from_session, Counted::Call) {
                                        if !sub.topics.is_empty() {
                                            shared.hub.unsubscribe(&sub.topics);
                                        }
                                        break 'outer;
                                    }
                                    // A call the limit refused is not carried out later
                                    // either, as a push that nobody counts.
                                    if sub.over_limit {
                                        shared.hub.unsubscribe(&sub.topics);
                                    } else {
                                        state.subs.insert(id.to_string(), sub);
                                    }
                                    topics_dirty = true;
                                }
                                Err(status) => {
                                    let f = json_text_frame(
                                        "err",
                                        Some(id),
                                        None,
                                        &[
                                            ("status", Json::int_val(status as i64)),
                                            ("message", Json::str(if status == 400 { "path cannot be read" } else { "route not found" })),
                                        ],
                                    );
                                    if write_frame(&mut sock, OP_TEXT, f.as_bytes()).is_err() {
                                        break 'outer;
                                    }
                                }
                            }
                        }
                        "unsub" => {
                            if let Some(id) = j.get("id").and_then(Json::as_str)
                                && let Some(old) = state.subs.remove(id)
                            {
                                if !old.topics.is_empty() {
                                    shared.hub.unsubscribe(&old.topics);
                                }
                                topics_dirty = true;
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        if inbox_closed {
            let _ = write_frame(&mut sock, OP_CLOSE, &[]);
            break 'outer;
        }
        if topics_dirty {
            rebuild_topics(&state.subs, &wake_topic, &state.out_topic, &mut all_topics, &mut by_topic);
        }

        // 2. Push only subscriptions whose watched topics advanced in Hub (indexed by topic).
        let dirty_ids: Vec<(String, u64)> = if by_topic.is_empty() {
            Vec::new()
        } else {
            let look = shared.hub.look();
            let mut seen_ids: HashSet<&str> = HashSet::new();
            let mut out = Vec::new();
            for (topic, sub_ids) in &by_topic {
                for id in sub_ids {
                    if let Some(sub) = state.subs.get(id)
                        && let Some(v) = look.changed(std::slice::from_ref(topic), sub.version)
                        && seen_ids.insert(id.as_str())
                    {
                        out.push((id.clone(), v));
                    }
                }
            }
            out
        };
        for (id, new_ver) in dirty_ids {
            if let Some(sub) = state.subs.get_mut(&id) {
                sub.version = new_ver;
                if !send_sub(&mut sock, &id, sub, &actor, &api_key, from_session, Counted::No) {
                    break 'outer;
                }
            }
        }

        // 3. Sleep on Hub until a client frame arrives (via wake_topic), a watched topic changes,
        //    or the nearest heartbeat / credential-expiry / API-key-revalidation deadline arrives.
        let now_inst = Instant::now();
        let mut wait = next_ping.saturating_duration_since(now_inst).max(Duration::from_millis(1));
        if let Some(exp) = expires_at_ms {
            let rem_ms = exp.saturating_sub(crate::run::now_ms()).max(1) as u64;
            wait = wait.min(Duration::from_millis(rem_ms));
        }
        if CAPS & server::CAP_APIKEY != 0 && api_key_hash.is_some() {
            wait = wait.min(next_key_check.saturating_duration_since(now_inst).max(Duration::from_millis(1)));
        }
        match shared.hub.wait(&all_topics, last_ver, wait) {
            Some(v) => last_ver = v,
            None => {
                if Instant::now() >= next_ping {
                    if write_frame(&mut sock, OP_PING, b"kumi").is_err() {
                        break 'outer;
                    }
                    next_ping = Instant::now() + Duration::from_secs(HEARTBEAT_SECS);
                }
            }
        }
    }

    let _ = sock.shutdown(Shutdown::Both);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn a_frame_with_reserved_bits_or_a_long_control_frame_is_refused() {
        let frame = |first: u8, len: usize| {
            let mut f = vec![first];
            if len < 126 {
                f.push(0x80 | len as u8);
            } else {
                f.push(0x80 | 126);
                f.extend_from_slice(&(len as u16).to_be_bytes());
            }
            f.extend(std::iter::repeat_n(0u8, 4 + len));
            read_frame(&mut Cursor::new(f), 4096)
        };
        for bit in [0x40, 0x20, 0x10] {
            assert!(frame(0x81 | bit, 3).is_err() && frame(0x89 | bit, 3).is_err(), "{bit:x}");
        }
        for op in [OP_CLOSE, OP_PING, OP_PONG] {
            assert!(frame(0x80 | op, 125).is_ok() && frame(0x80 | op, 126).is_err(), "{op}");
        }
        assert!(matches!(frame(0x81, 126), Ok(Frame::Text(t)) if t.len() == 126));
    }

    #[test]
    fn rfc6455_accept_key_matches_published_vector() {
        // RFC 6455 Section 1.3 example vector.
        assert_eq!(accept_key("dGhlIHNhbXBsZSBub25jZQ=="), "s3pPLMBiTxaQ9kYGzzhZRbK+xOo=");
    }

    #[test]
    fn frame_codec_roundtrips_masked_client_and_unmasked_server_frames() {
        // Encode a masked client text frame and verify read_frame unmasks it cleanly.
        let msg = b"{\"op\":\"ping\"}";
        let mask = [0x37u8, 0xFA, 0x21, 0x3D];
        let mut wire = vec![0x81u8, 0x80 | (msg.len() as u8)];
        wire.extend_from_slice(&mask);
        for (i, &b) in msg.iter().enumerate() {
            wire.push(b ^ mask[i & 3]);
        }
        let frame = read_frame(&mut Cursor::new(&wire), MAX_CLIENT_FRAME).unwrap();
        assert_eq!(frame, Frame::Text("{\"op\":\"ping\"}".into()));

        // Unmasked client frame MUST be rejected.
        let unmasked = vec![0x81u8, 2, b'h', b'i'];
        assert!(read_frame(&mut Cursor::new(&unmasked), MAX_CLIENT_FRAME).is_err());

        // Server write_frame encodes 7-bit and 16-bit lengths cleanly.
        let mut out = Vec::new();
        write_frame(&mut out, OP_TEXT, b"hello").unwrap();
        assert_eq!(&out, &[0x81, 5, b'h', b'e', b'l', b'l', b'o']);

        let big = vec![b'x'; 300];
        let mut out_big = Vec::new();
        write_frame(&mut out_big, OP_TEXT, &big).unwrap();
        assert_eq!(&out_big[..4], &[0x81, 126, 1, 44]);
        assert_eq!(&out_big[4..], big.as_slice());
    }

    #[test]
    fn ws_inbox_enforces_message_and_byte_caps() {
        let mut inbox = WsInbox::default();
        for i in 0..MAX_INBOX_MSGS {
            assert!(inbox.push(ClientMsg::Text(format!("{i}"))), "msg {i} should fit");
        }
        assert!(!inbox.push(ClientMsg::Text("overflow".into())), "exceeding MAX_INBOX_MSGS must fail and close");
        assert!(inbox.closed);

        let mut inbox_bytes = WsInbox::default();
        let chunk = "a".repeat(MAX_CLIENT_FRAME);
        let fits = MAX_INBOX_BYTES / MAX_CLIENT_FRAME;
        for _ in 0..fits {
            assert!(inbox_bytes.push(ClientMsg::Text(chunk.clone())));
        }
        assert!(!inbox_bytes.push(ClientMsg::Text("x".into())), "exceeding MAX_INBOX_BYTES must fail and close");
        assert!(inbox_bytes.closed);

        let mut drained = Vec::new();
        assert!(inbox_bytes.drain_into(&mut drained));
        assert_eq!(drained.len(), fits);
        assert_eq!(inbox_bytes.bytes, 0);
    }
}
