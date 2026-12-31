//! Deterministic adversarial WebSocket (RFC 6455) & SSE (`text/event-stream`) framing,
//! Origin / `Last-Event-ID` injection, and rapid reconnect-storm fuzzer against a live server.
use crate::pgkit;
use kumi_rt::run::Rng;
use pgkit::*;
use std::io::{Read, Write};
use std::net::{Shutdown, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

static LIVE_BIN: OnceLock<PathBuf> = OnceLock::new();

fn live_binary() -> &'static Path {
    LIVE_BIN
        .get_or_init(|| {
            let dir = tmp("fuzz-live-app");
            write(&dir, "kumi.toml", "name = \"livefuzz\"\n");
            write(&dir, "schema.sql", "CREATE TABLE items (id INTEGER PRIMARY KEY AUTOINCREMENT, body TEXT NOT NULL);\n");
            write(&dir, "layouts/main.html", "<!doctype html><html><head><title>{{ title }}</title></head><body>{{ content }}</body></html>\n");
            script(
                &dir,
                "items/feed",
                r#"kind = "page"
route = "GET /feed"
actor = "public"
title = "Feed"
layout = "main"
watch = ["items"]

[output]
items = "rows:all"

[effects]
read = ["items"]

[query.all]
sql = "SELECT id, body FROM items ORDER BY id"
returns = "many"
allow_scan = true

[[example]]
name = "empty feed"
input = {}
ok = { items = 0 }
"#,
                "pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> { Ok(Output { items: cx.db.all()? }) }\n",
            );
            write(&dir, "scripts/items/feed/view.html", "<main data-live>{% for i in items %}<p>{{ i.body }}</p>{% end %}</main>\n");
            script(
                &dir,
                "items/private_feed",
                r#"kind = "page"
route = "GET /private-feed"
actor = "user"
title = "Private"
layout = "main"
watch = ["items"]

[output]
items = "rows:all"

[effects]
read = ["items"]

[query.all]
sql = "SELECT id, body FROM items ORDER BY id"
returns = "many"
allow_scan = true

[[example]]
name = "private"
actor = { id = 1 }
input = {}
ok = { items = 0 }
"#,
                "pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> { Ok(Output { items: cx.db.all()? }) }\n",
            );
            write(&dir, "scripts/items/private_feed/view.html", "<main data-live>{% for i in items %}<p>{{ i.body }}</p>{% end %}</main>\n");
            script(
                &dir,
                "items/add",
                r#"kind = "action"
route = "POST /items"
actor = "public"

[input]
body = { type = "text", min = 1, max = 120 }

[output]
id = "int"

[effects]
write = ["items"]

[query.insert]
sql = "INSERT INTO items (body) VALUES (:body)"
args = { body = "text" }
returns = "id"

[[example]]
name = "adds item"
input = { body = "hello" }
ok = { id = 1 }
"#,
                "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> { Ok(Output { id: cx.db.insert(&input.body)? }) }\n",
            );
            script(
                &dir,
                "auth/signin",
                r#"kind = "action"
route = "POST /signin"
actor = "public"

[output]
ok = "bool"

[effects]
session = true

[[example]]
name = "signs in"
input = {}
ok = { ok = true }
session = "signed_in"
"#,
                "pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> { cx.session.sign_in(1, \"user\"); Ok(Output { ok: true }) }\n",
            );
            build_plain(&dir)
        })
        .as_path()
}

fn ws_handshake(addr: &str, extra_headers: &[(&str, &str)]) -> (TcpStream, String) {
    let mut s = TcpStream::connect(addr).expect("connect ws");
    let _ = s.set_nodelay(true);
    let _ = s.set_read_timeout(Some(Duration::from_millis(800)));
    let mut req = format!(
        "GET /_kumi/ws HTTP/1.1\r\nHost: {addr}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n"
    );
    for (k, v) in extra_headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    req.push_str("\r\n");
    s.write_all(req.as_bytes()).unwrap();
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while head.len() < 4096 {
        match s.read(&mut byte) {
            Ok(0) | Err(_) => break,
            Ok(_) => {
                head.push(byte[0]);
                if head.ends_with(b"\r\n\r\n") {
                    break;
                }
            }
        }
    }
    (s, String::from_utf8_lossy(&head).into_owned())
}

fn masked_frame(first_byte: u8, payload: &[u8], mask: [u8; 4]) -> Vec<u8> {
    let mut out = vec![first_byte];
    let len = payload.len();
    if len < 126 {
        out.push(0x80 | len as u8);
    } else if len <= u16::MAX as usize {
        out.push(0x80 | 126);
        out.extend_from_slice(&(len as u16).to_be_bytes());
    } else {
        out.push(0x80 | 127);
        out.extend_from_slice(&(len as u64).to_be_bytes());
    }
    out.extend_from_slice(&mask);
    for (i, &b) in payload.iter().enumerate() {
        out.push(b ^ mask[i & 3]);
    }
    out
}

fn read_server_ws_frame(s: &mut TcpStream) -> Option<(u8, Vec<u8>)> {
    let mut hdr = [0u8; 2];
    s.read_exact(&mut hdr).ok()?;
    let opcode = hdr[0] & 0x0F;
    let len7 = (hdr[1] & 0x7F) as usize;
    let len = match len7 {
        0..=125 => len7,
        126 => {
            let mut b = [0u8; 2];
            s.read_exact(&mut b).ok()?;
            u16::from_be_bytes(b) as usize
        }
        _ => {
            let mut b = [0u8; 8];
            s.read_exact(&mut b).ok()?;
            u64::from_be_bytes(b) as usize
        }
    };
    let mut payload = vec![0u8; len];
    if len > 0 {
        s.read_exact(&mut payload).ok()?;
    }
    Some((opcode, payload))
}

#[test]
fn fuzz_websocket_framing_origin_and_reconnect_storm() {
    let bin = live_binary();
    let db = tmp("fuzz-ws.db");
    let mut server = Server::start(bin, db.to_str().unwrap(), "fuzz-ws", &[]).unwrap();
    let host = server.addr.clone();
    let started = Instant::now();

    // Acquire a real session cookie for Origin cross-site tests.
    let (st, head, _) = request(&host, "POST", "/signin", &[JSON], "{}");
    assert_eq!(st, 200, "{head}");
    let cookie = head
        .lines()
        .find_map(|l| l.split_once(':').filter(|(k, _)| k.eq_ignore_ascii_case("set-cookie")).map(|(_, v)| v.trim().split(';').next().unwrap().to_string()))
        .expect("session cookie from /signin");

    // 1. Cross-origin / malformed Origin on WebSocket upgrade MUST strip the session cookie!
    for headers in [
        vec![("cookie", cookie.as_str()), ("origin", "https://evil.example")],
        vec![("cookie", cookie.as_str()), ("origin", "javascript://127.0.0.1")],
        vec![("cookie", cookie.as_str()), ("origin", "null")],
        vec![("cookie", cookie.as_str()), ("origin", "http://127.0.0.1"), ("origin", "https://evil.example")],
    ] {
        let (mut ws, resp) = ws_handshake(&host, &headers);
        assert!(resp.starts_with("HTTP/1.1 101"), "unexpected ws handshake: {resp}");
        let sub = br#"{"op":"sub","id":"p1","path":"/private-feed"}"#;
        ws.write_all(&masked_frame(0x81, sub, [1, 2, 3, 4])).unwrap();
        let (op, data) = read_server_ws_frame(&mut ws).expect("expected 401 err frame");
        assert_eq!(op, 0x1);
        let text = String::from_utf8_lossy(&data);
        assert!(text.contains("\"status\":401"), "cross-origin WS must strip session cookie ({headers:?}), got: {text}");
        drop(ws);
    }

    // Malformed Sec-WebSocket-Key / missing key must not upgrade or crash.
    for bad_req in [
        format!("GET /_kumi/ws HTTP/1.1\r\nHost: {host}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: \r\n\r\n"),
        format!("GET /_kumi/ws HTTP/1.1\r\nHost: {host}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {}\r\n\r\n", "A".repeat(80)),
        format!("GET /_kumi/ws HTTP/1.1\r\nHost: {host}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: bad\0key\r\n\r\n"),
    ] {
        let mut s = TcpStream::connect(&host).unwrap();
        let _ = s.set_read_timeout(Some(Duration::from_millis(200)));
        let _ = s.write_all(bad_req.as_bytes());
        let mut buf = [0u8; 512];
        let n = s.read(&mut buf).unwrap_or(0);
        let resp = String::from_utf8_lossy(&buf[..n]);
        assert!(!resp.contains("101 Switching") && !resp.contains("500 "), "bad WS upgrade response: {resp}");
    }

    // 2. Targeted hostile RFC 6455 client frames (each must be rejected cleanly without panicking).
    let oversized_ctrl = {
        let mut f = vec![0x89u8, 0x80 | 126, 0, 126, 1, 2, 3, 4];
        f.extend(std::iter::repeat_n(b'x', 126));
        f
    };
    let oversized_close = {
        let mut f = vec![0x88u8, 0x80 | 126, 0, 126, 1, 2, 3, 4];
        f.extend(std::iter::repeat_n(b'x', 126));
        f
    };
    let oversized_pong = {
        let mut f = vec![0x8Au8, 0x80 | 126, 0, 126, 1, 2, 3, 4];
        f.extend(std::iter::repeat_n(b'x', 126));
        f
    };
    let len64_huge = vec![0x81u8, 0xFF, 0x7F, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 1, 2, 3, 4];
    let len64_max = vec![0x81u8, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 1, 2, 3, 4];
    let bad_frames: Vec<(&str, Vec<u8>)> = vec![
        ("unmasked text", vec![0x81, 2, b'h', b'i']),
        ("unmasked ping", vec![0x89, 2, b'p', b'i']),
        ("fragmented text FIN=0", masked_frame(0x01, b"hello", [1, 2, 3, 4])),
        ("fragmented ping FIN=0", masked_frame(0x09, b"hi", [1, 2, 3, 4])),
        ("fragmented close FIN=0", masked_frame(0x08, &[], [1, 2, 3, 4])),
        ("RSV1 set", masked_frame(0xC1, b"{}", [1, 2, 3, 4])),
        ("RSV2 set", masked_frame(0xA1, b"{}", [1, 2, 3, 4])),
        ("RSV3 set", masked_frame(0x91, b"{}", [1, 2, 3, 4])),
        ("oversized ping 126B", oversized_ctrl),
        ("oversized close 126B", oversized_close),
        ("oversized pong 126B", oversized_pong),
        ("invalid UTF-8 text", masked_frame(0x81, &[0xFF, 0xFE, 0xC0, 0xAF], [5, 6, 7, 8])),
        ("invalid UTF-8 close", masked_frame(0x88, &[0x03, 0xE8, 0xFF, 0xFE], [5, 6, 7, 8])),
        ("1-byte close", masked_frame(0x88, &[0x03], [5, 6, 7, 8])),
        ("binary opcode 0x2", masked_frame(0x82, b"bin", [1, 2, 3, 4])),
        ("continuation opcode 0x0", masked_frame(0x80, b"cont", [1, 2, 3, 4])),
        ("unknown opcode 0x7", masked_frame(0x87, b"x", [1, 2, 3, 4])),
        ("unknown control opcode 0xF", masked_frame(0x8F, b"x", [1, 2, 3, 4])),
        ("64-bit length i64::MAX", len64_huge),
        ("64-bit length u64::MAX", len64_max),
        ("truncated header", vec![0x81]),
        ("truncated mask", vec![0x81, 0x85, 1, 2]),
        ("truncated payload", vec![0x81, 0x85, 1, 2, 3, 4, b'a', b'b']),
    ];

    for (name, frame) in &bad_frames {
        let (mut ws, resp) = ws_handshake(&host, &[]);
        assert!(resp.starts_with("HTTP/1.1 101"), "{name}: handshake failed: {resp}");
        let _ = ws.write_all(frame);
        let _ = ws.set_read_timeout(Some(Duration::from_millis(200)));
        // Server must close the connection cleanly (OP_CLOSE or EOF) rather than crashing or hanging.
        if let Some((op, _)) = read_server_ws_frame(&mut ws) {
            assert_eq!(op, 0x8, "bad frame `{name}` should receive close or EOF, got opcode {op}");
        }
        drop(ws);
    }

    // 3. Application-level WS JSON fuzzing + subscription cap (MAX_SUBS_PER_CONN = 64).
    {
        let (mut ws, resp) = ws_handshake(&host, &[]);
        assert!(resp.starts_with("HTTP/1.1 101"));
        let _ = ws.set_read_timeout(Some(Duration::from_millis(1500)));
        for msg in [
            b"not-json".as_slice(),
            b"[]",
            b"{\"op\":123}",
            b"{\"op\":\"sub\",\"id\":\"\",\"path\":\"/feed\"}",
            b"{\"op\":\"sub\",\"id\":\"badpath\",\"path\":\"http://evil\"}",
            b"{\"op\":\"sub\",\"id\":\"missing\",\"path\":\"/does-not-exist\"}",
            b"{\"op\":\"unsub\",\"id\":\"nope\"}",
            b"{\"op\":\"auth\",\"token\":\"not.a.jwt\"}",
        ] {
            ws.write_all(&masked_frame(0x81, msg, [9, 8, 7, 6])).unwrap();
        }
        // Drain replies from the bad/auth messages (`missing` -> 404 err, `auth` -> auth_ok).
        let _ = read_server_ws_frame(&mut ws);
        let _ = read_server_ws_frame(&mut ws);

        // Subscribe 65 times (draining each reply so we test MAX_SUBS_PER_CONN deterministically
        // without tripping MAX_INBOX_MSGS under CPU load). The 65th must return status 429.
        let mut saw_429 = false;
        for i in 0..65 {
            let sub = format!(r#"{{"op":"sub","id":"s{i}","path":"/feed"}}"#);
            ws.write_all(&masked_frame(0x81, sub.as_bytes(), [1, 3, 5, 7])).unwrap();
            let (op, data) = read_server_ws_frame(&mut ws).unwrap_or_else(|| panic!("no WS reply on sub {i}"));
            assert_eq!(op, 0x1, "unexpected opcode on sub {i}");
            let text = String::from_utf8_lossy(&data);
            if i == 64 {
                assert!(text.contains("\"status\":429"), "expected 429 on 65th sub, got: {text}");
                saw_429 = true;
            }
        }
        assert!(saw_429, "expected 429 frame after exceeding 64 WS subscriptions");
        drop(ws);
    }

    // 3b. Unthrottled inbox burst (> MAX_INBOX_MSGS = 64) must cleanly close/handle without panicking.
    {
        let (mut ws, resp) = ws_handshake(&host, &[]);
        assert!(resp.starts_with("HTTP/1.1 101"));
        for _ in 0..80 {
            if ws.write_all(&masked_frame(0x81, br#"{"op":"ping"}"#, [3, 1, 4, 1])).is_err() {
                break;
            }
        }
        drop(ws);
    }

    // 4. Deterministic seeded WS wire mutation storm (80 random hostile frames).
    let mut rng = Rng::new(0x0007_5F02_2026);
    for _ in 0..80 {
        let (mut ws, resp) = ws_handshake(&host, &[]);
        if !resp.starts_with("HTTP/1.1 101") {
            continue;
        }
        let len = 1 + (rng.next() % 48) as usize;
        let bytes: Vec<u8> = (0..len).map(|_| rng.next() as u8).collect();
        let _ = ws.write_all(&bytes);
        let _ = ws.shutdown(Shutdown::Both);
        drop(ws);
    }

    // 5. Rapid connect / subscribe / publish / abrupt-drop reconnect storm (40 cycles).
    for i in 0..40 {
        let (mut ws, resp) = ws_handshake(&host, &[]);
        assert!(resp.starts_with("HTTP/1.1 101"), "storm cycle {i} handshake failed: {resp}");
        let sub = format!(r#"{{"op":"sub","id":"q{i}","path":"/feed"}}"#);
        let _ = ws.write_all(&masked_frame(0x81, sub.as_bytes(), [2, 4, 6, 8]));
        if i % 8 == 0 {
            let (st, _, _) = request(&host, "POST", "/items", &[JSON], &format!(r#"{{"body":"storm-{i}"}}"#));
            assert_eq!(st, 200);
        }
        let _ = ws.shutdown(Shutdown::Both);
        drop(ws);
    }

    // 6. Verify zero panics and clean recovery on a fresh legitimate live WS subscription!
    assert!(server.child.try_wait().unwrap().is_none(), "server crashed during WS storm:\n{}", server.log());
    assert!(!server.log().contains("panicked"), "server panicked during WS storm:\n{}", server.log());
    {
        let (mut ws, resp) = ws_handshake(&host, &[]);
        assert!(resp.starts_with("HTTP/1.1 101"), "post-storm WS handshake failed: {resp}");
        let sub = br#"{"op":"sub","id":"live-check","path":"/feed"}"#;
        ws.write_all(&masked_frame(0x81, sub, [4, 3, 2, 1])).unwrap();
        let (op, init) = read_server_ws_frame(&mut ws).expect("initial data frame");
        assert_eq!(op, 0x1);
        assert!(String::from_utf8_lossy(&init).contains("\"op\":\"data\""), "unexpected init: {}", String::from_utf8_lossy(&init));

        let (st, _, _) = request(&host, "POST", "/items", &[JSON], r#"{"body":"ws-recovered-live"}"#);
        assert_eq!(st, 200);

        let _ = ws.set_read_timeout(Some(Duration::from_millis(2000)));
        let (op, pushed) = read_server_ws_frame(&mut ws).expect("live push frame after write");
        assert_eq!(op, 0x1);
        let text = String::from_utf8_lossy(&pushed);
        assert!(text.contains("ws-recovered-live"), "expected live push with new item, got: {text}");
    }

    assert!(started.elapsed().as_secs() < 15, "WS storm took {:?}", started.elapsed());
    drop(server);
    let _ = std::fs::remove_file(&db);
}

#[test]
fn fuzz_sse_last_event_id_and_reconnect_storm() {
    let bin = live_binary();
    let db = tmp("fuzz-sse.db");
    let mut server = Server::start(bin, db.to_str().unwrap(), "fuzz-sse", &[]).unwrap();
    let host = server.addr.clone();
    let started = Instant::now();

    // 1. Hostile `Last-Event-ID` injection (CR/LF header splitting, NUL, invalid UTF-8, oversized).
    let huge_id = "9".repeat(16_384);
    let bad_sse_wires: Vec<(&str, Vec<u8>, bool)> = vec![
        (
            "Last-Event-ID CRLF injection",
            format!("GET /feed HTTP/1.1\r\nHost: {host}\r\nAccept: text/event-stream\r\nLast-Event-ID: 1\r\nX-Smuggled: evil\r\n\r\n").into_bytes(),
            false,
        ),
        (
            "Last-Event-ID bare LF",
            format!("GET /feed HTTP/1.1\r\nHost: {host}\r\nAccept: text/event-stream\r\nLast-Event-ID: 1\nX-Injected: 1\r\n\r\n").into_bytes(),
            true,
        ),
        (
            "Last-Event-ID bare CR",
            format!("GET /feed HTTP/1.1\r\nHost: {host}\r\nAccept: text/event-stream\r\nLast-Event-ID: 1\rX-Injected: 1\r\n\r\n").into_bytes(),
            true,
        ),
        (
            "Last-Event-ID NUL byte",
            format!("GET /feed HTTP/1.1\r\nHost: {host}\r\nAccept: text/event-stream\r\nLast-Event-ID: 1\0evil\r\n\r\n").into_bytes(),
            true,
        ),
        (
            "Last-Event-ID invalid UTF-8",
            [format!("GET /feed HTTP/1.1\r\nHost: {host}\r\nAccept: text/event-stream\r\nLast-Event-ID: ").as_bytes(), b"\xff\xfe\r\n\r\n"].concat(),
            true,
        ),
        (
            "Last-Event-ID 16KB",
            format!("GET /feed HTTP/1.1\r\nHost: {host}\r\nAccept: text/event-stream\r\nLast-Event-ID: {huge_id}\r\n\r\n").into_bytes(),
            false,
        ),
    ];

    for (name, wire, must_reject) in &bad_sse_wires {
        let mut s = TcpStream::connect(&host).unwrap();
        let _ = s.set_read_timeout(Some(Duration::from_millis(150)));
        let _ = s.write_all(wire);
        let mut buf = [0u8; 1024];
        let n = s.read(&mut buf).unwrap_or(0);
        let resp = String::from_utf8_lossy(&buf[..n]);
        assert!(!resp.contains("500 "), "SSE attack `{name}` caused 500: {resp}");
        assert!(!resp.contains("X-Smuggled") && !resp.contains("X-Injected"), "SSE response header injection `{name}`: {resp}");
        if *must_reject {
            assert!(resp.starts_with("HTTP/1.1 400"), "SSE attack `{name}` should be 400, got: {resp}");
        }
        drop(s);
    }

    // 2. Rapid SSE connect / read open / publish / abrupt-close storm (40 cycles).
    for i in 0..40 {
        let mut s = TcpStream::connect(&host).unwrap();
        let _ = s.set_read_timeout(Some(Duration::from_millis(150)));
        let req = format!("GET /feed HTTP/1.1\r\nHost: {host}\r\nAccept: text/event-stream\r\nLast-Event-ID: evt-{i}\r\n\r\n");
        let _ = s.write_all(req.as_bytes());
        let mut buf = [0u8; 256];
        let _ = s.read(&mut buf);
        if i % 10 == 0 {
            let (st, _, _) = request(&host, "POST", "/items", &[JSON], &format!(r#"{{"body":"sse-storm-{i}"}}"#));
            assert_eq!(st, 200);
        }
        let _ = s.shutdown(Shutdown::Both);
        drop(s);
    }

    // 3. Clean recovery: open a legitimate SSE stream, trigger a write, and confirm push arrives!
    assert!(server.child.try_wait().unwrap().is_none(), "server crashed during SSE storm:\n{}", server.log());
    assert!(!server.log().contains("panicked"), "server panicked during SSE storm:\n{}", server.log());
    {
        let mut s = TcpStream::connect(&host).unwrap();
        let _ = s.set_read_timeout(Some(Duration::from_millis(2000)));
        let req = format!("GET /feed HTTP/1.1\r\nHost: {host}\r\nAccept: text/event-stream\r\n\r\n");
        s.write_all(req.as_bytes()).unwrap();
        let mut seen = String::new();
        let mut buf = [0u8; 4096];
        // Read the `: open` handshake so the server has registered the subscription.
        while !seen.contains(": open") {
            let n = s.read(&mut buf).expect("read SSE open");
            assert!(n > 0, "SSE closed before open");
            seen.push_str(&String::from_utf8_lossy(&buf[..n]));
        }
        assert!(seen.contains("text/event-stream"), "{seen}");

        let (st, _, _) = request(&host, "POST", "/items", &[JSON], r#"{"body":"sse-recovered-live"}"#);
        assert_eq!(st, 200);

        let deadline = Instant::now() + Duration::from_secs(3);
        while !seen.contains("sse-recovered-live") && Instant::now() < deadline {
            match s.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => seen.push_str(&String::from_utf8_lossy(&buf[..n])),
                Err(_) => break,
            }
        }
        assert!(seen.contains("sse-recovered-live"), "SSE did not push new item after storm:\n{seen}");
    }

    assert!(started.elapsed().as_secs() < 15, "SSE storm took {:?}", started.elapsed());
    drop(server);
    let _ = std::fs::remove_file(&db);
}
