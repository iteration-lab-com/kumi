//! Deterministic adversarial raw-TCP HTTP/1.1, multipart/form-data, and rate-limiter
//! boundary fuzzer against a live compiled Kumi server.
use crate::pgkit;
use kumi_rt::ratelimit::{AllowHeader, Counters, Who, parse as parse_limit, parse_cidr_list};
use kumi_rt::run::Rng;
use pgkit::*;
use std::io::{Read, Write};
use std::net::{Shutdown, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

static PROTO_BIN: OnceLock<PathBuf> = OnceLock::new();

fn proto_binary() -> &'static Path {
    PROTO_BIN
        .get_or_init(|| {
            let dir = tmp("fuzz-proto-app");
            write(&dir, "kumi.toml", "name = \"protofuzz\"\n");
            write(&dir, "schema.sql", "CREATE TABLE uploads (id INTEGER PRIMARY KEY AUTOINCREMENT, title TEXT NOT NULL, file_id INTEGER NOT NULL);\n");
            script(
                &dir,
                "core/ping",
                r#"kind = "page"
route = "GET /ping"
actor = "public"
title = "Ping"

[output]
ok = "bool"

[[example]]
name = "pings"
input = {}
ok = { ok = true }
"#,
                "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> { Ok(Output { ok: true }) }\n",
            );
            write(&dir, "scripts/core/ping/view.html", "<p>{{ ok }}</p>\n");
            script(
                &dir,
                "core/echo",
                r#"kind = "action"
route = "POST /echo"
actor = "public"

[input]
msg = { type = "text", max = 256 }

[output]
msg = "text"

[[example]]
name = "echoes"
input = { msg = "hi" }
ok = { msg = "hi" }
"#,
                "pub fn run(_cx: &mut Cx, input: Input) -> Result<Output, Error> { Ok(Output { msg: input.msg }) }\n",
            );
            script(
                &dir,
                "core/upload",
                r#"kind = "action"
route = "POST /upload"
actor = "public"

[input]
title = { type = "text", max = 100 }
doc = { type = "file", max_bytes = 32768, accept = ["text/plain", "image/png"] }

[output]
name = "text"
size = "int"

[effects]
write = ["uploads"]
files = true

[query.save]
sql = "INSERT INTO uploads (title, file_id) VALUES (:title, :file_id)"
args = { title = "text", file_id = "int" }
returns = "id"

[[example]]
name = "keeps text upload"
input = { title = "Hello", doc = { name = "note.txt", text = "hello" } }
ok = { name = "note.txt", size = 5 }
"#,
                r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let file_id = cx.files.keep(&input.doc)?;
    let _ = cx.db.save(&input.title, file_id)?;
    Ok(Output { name: input.doc.name.clone(), size: input.doc.size })
}
"#,
            );
            script(
                &dir,
                "core/limited",
                r#"kind = "action"
route = "POST /limited"
actor = "public"
limit = "3/minute per address"

[output]
ok = "bool"

[[example]]
name = "allows"
input = {}
ok = { ok = true }
"#,
                "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> { Ok(Output { ok: true }) }\n",
            );
            script(
                &dir,
                "core/limited_email",
                r#"kind = "action"
route = "POST /limited_email"
actor = "public"
limit = "2/minute per input.email"

[input]
email = { type = "text", max = 120 }

[output]
ok = "bool"

[[example]]
name = "allows"
input = { email = "a@example.com" }
ok = { ok = true }
"#,
                "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> { Ok(Output { ok: true }) }\n",
            );
            build_plain(&dir)
        })
        .as_path()
}

fn raw_exchange(addr: &str, payload: &[u8], timeout_ms: u64) -> Vec<u8> {
    let mut s = TcpStream::connect(addr).expect("connect to live server");
    let _ = s.set_nodelay(true);
    let _ = s.set_read_timeout(Some(Duration::from_millis(timeout_ms)));
    let _ = s.set_write_timeout(Some(Duration::from_millis(500)));
    let _ = s.write_all(payload);
    let mut out = Vec::new();
    let mut buf = [0u8; 4096];
    while let Ok(n) = s.read(&mut buf) {
        if n == 0 {
            break;
        }
        out.extend_from_slice(&buf[..n]);
        if out.len() > 64 * 1024 {
            break;
        }
    }
    out
}

fn status_codes(resp: &[u8]) -> Vec<u16> {
    let mut out = Vec::new();
    let needle = b"HTTP/1.";
    let mut i = 0;
    while i + 12 <= resp.len() {
        if &resp[i..i + needle.len()] == needle
            && let Some(sp) = resp[i..].iter().position(|&b| b == b' ')
            && i + sp + 4 <= resp.len()
            && let Ok(s) = std::str::from_utf8(&resp[i + sp + 1..i + sp + 4])
            && let Ok(code) = s.parse::<u16>()
        {
            out.push(code);
            i += sp + 4;
            continue;
        }
        i += 1;
    }
    out
}

fn assert_server_healthy(server: &mut Server, context: &str) {
    assert!(server.child.try_wait().unwrap().is_none(), "server crashed ({context}):\n{}", server.log());
    let log = server.log();
    assert!(!log.contains("panicked"), "server panicked ({context}):\n{log}");
    let (st, head, body) = request(&server.addr, "GET", "/ping", &[], "");
    assert_eq!(st, 200, "healthy GET /ping failed ({context}): {head}\n{body}");
    assert!(body.contains("true"), "unexpected /ping body: {body}");
}

#[test]
fn fuzz_raw_tcp_http1_smuggling_and_framing() {
    let bin = proto_binary();
    let db = tmp("fuzz-http1.db");
    let files = tmp("fuzz-http1-files");
    std::fs::create_dir_all(&files).unwrap();
    let mut server = Server::start(bin, db.to_str().unwrap(), "fuzz-http1", &[("KUMI_FILES", files.to_str().unwrap())]).unwrap();
    let host = server.addr.clone();
    let started = Instant::now();

    // 1. Targeted RFC 9112 smuggling & framing attacks (each with a pipelined smuggled GET /ping).
    let smuggled_tail = format!("GET /ping HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n");
    let big_uri = format!("GET /{} HTTP/1.1\r\nHost: {host}\r\n\r\n", "a".repeat(9000));
    let too_many_headers = {
        let mut s = format!("GET /ping HTTP/1.1\r\nHost: {host}\r\n");
        for i in 0..115 {
            s.push_str(&format!("X-H{i}: v{i}\r\n"));
        }
        s.push_str("\r\n");
        s
    };
    let huge_header = format!("GET /ping HTTP/1.1\r\nHost: {host}\r\nX-Big: {}\r\n\r\n", "x".repeat(70_000));
    let huge_trailers = format!("POST /echo HTTP/1.1\r\nHost: {host}\r\nTransfer-Encoding: chunked\r\n\r\n0\r\nX-Tr: {}\r\n\r\n", "t".repeat(9000));

    let attacks: Vec<(&str, Vec<u8>)> = vec![
        (
            "TE+CL smuggling",
            format!("POST /echo HTTP/1.1\r\nHost: {host}\r\nTransfer-Encoding: chunked\r\nContent-Length: 4\r\n\r\n0\r\n\r\n{smuggled_tail}").into_bytes(),
        ),
        (
            "CL+TE smuggling",
            format!("POST /echo HTTP/1.1\r\nHost: {host}\r\nContent-Length: 5\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n{smuggled_tail}").into_bytes(),
        ),
        (
            "duplicate conflicting CL",
            format!("POST /echo HTTP/1.1\r\nHost: {host}\r\nContent-Length: 2\r\nContent-Length: 10\r\n\r\n{{}}{smuggled_tail}").into_bytes(),
        ),
        (
            "duplicate matching CL",
            format!("POST /echo HTTP/1.1\r\nHost: {host}\r\nContent-Length: 2\r\nContent-Length: 2\r\n\r\n{{}}{smuggled_tail}").into_bytes(),
        ),
        ("negative CL", format!("POST /echo HTTP/1.1\r\nHost: {host}\r\nContent-Length: -5\r\n\r\n{smuggled_tail}").into_bytes()),
        ("plus CL", format!("POST /echo HTTP/1.1\r\nHost: {host}\r\nContent-Length: +2\r\n\r\n{{}}{smuggled_tail}").into_bytes()),
        ("overflow CL", format!("POST /echo HTTP/1.1\r\nHost: {host}\r\nContent-Length: 999999999999999999999\r\n\r\n{smuggled_tail}").into_bytes()),
        ("duplicate Host", format!("GET /ping HTTP/1.1\r\nHost: {host}\r\nHost: evil.example\r\n\r\n{smuggled_tail}").into_bytes()),
        ("missing Host HTTP/1.1", format!("GET /ping HTTP/1.1\r\nConnection: close\r\n\r\n{smuggled_tail}").into_bytes()),
        ("chained TE", format!("POST /echo HTTP/1.1\r\nHost: {host}\r\nTransfer-Encoding: gzip, chunked\r\n\r\n0\r\n\r\n{smuggled_tail}").into_bytes()),
        (
            "duplicate TE",
            format!("POST /echo HTTP/1.1\r\nHost: {host}\r\nTransfer-Encoding: chunked\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n{smuggled_tail}")
                .into_bytes(),
        ),
        ("bad hex chunk negative", format!("POST /echo HTTP/1.1\r\nHost: {host}\r\nTransfer-Encoding: chunked\r\n\r\n-1\r\n\r\n{smuggled_tail}").into_bytes()),
        (
            "bad hex chunk 0x",
            format!("POST /echo HTTP/1.1\r\nHost: {host}\r\nTransfer-Encoding: chunked\r\n\r\n0x4\r\n1234\r\n0\r\n\r\n{smuggled_tail}").into_bytes(),
        ),
        (
            "huge hex chunk",
            format!("POST /echo HTTP/1.1\r\nHost: {host}\r\nTransfer-Encoding: chunked\r\n\r\nFFFFFFFFFFFFFFF\r\n\r\n{smuggled_tail}").into_bytes(),
        ),
        (
            "16-digit hex chunk",
            format!("POST /echo HTTP/1.1\r\nHost: {host}\r\nTransfer-Encoding: chunked\r\n\r\n1000000000000000\r\n\r\n{smuggled_tail}").into_bytes(),
        ),
        ("bare LF request", format!("GET /ping HTTP/1.1\nHost: {host}\n\n{smuggled_tail}").into_bytes()),
        ("bare CR in line", format!("GET /ping HTTP/1.1\rHost: {host}\r\n\r\n{smuggled_tail}").into_bytes()),
        ("obs-fold header", format!("GET /ping HTTP/1.1\r\nHost: {host}\r\nX-Fold: a\r\n b\r\n\r\n{smuggled_tail}").into_bytes()),
        ("space before colon", format!("GET /ping HTTP/1.1\r\nHost : {host}\r\n\r\n{smuggled_tail}").into_bytes()),
        ("NUL in path", format!("GET /pi\0ng HTTP/1.1\r\nHost: {host}\r\n\r\n{smuggled_tail}").into_bytes()),
        ("NUL in header value", format!("GET /ping HTTP/1.1\r\nHost: {host}\r\nX-Bad: a\0b\r\n\r\n{smuggled_tail}").into_bytes()),
        ("NUL in header name", format!("GET /ping HTTP/1.1\r\nHost: {host}\r\nX-B\0ad: 1\r\n\r\n{smuggled_tail}").into_bytes()),
        ("chunk bare LF", format!("POST /echo HTTP/1.1\r\nHost: {host}\r\nTransfer-Encoding: chunked\r\n\r\n2\n{{}}\r\n0\r\n\r\n{smuggled_tail}").into_bytes()),
        ("chunk ext NUL", format!("POST /echo HTTP/1.1\r\nHost: {host}\r\nTransfer-Encoding: chunked\r\n\r\n0;a=\0\r\n\r\n{smuggled_tail}").into_bytes()),
        ("oversized request line", big_uri.into_bytes()),
        ("too many headers", too_many_headers.into_bytes()),
        ("oversized header block", huge_header.into_bytes()),
        ("oversized chunk trailers", huge_trailers.into_bytes()),
        ("HTTP/2.0 version", format!("GET /ping HTTP/2.0\r\nHost: {host}\r\n\r\n{smuggled_tail}").into_bytes()),
        (
            "bad Expect header",
            format!("POST /echo HTTP/1.1\r\nHost: {host}\r\nExpect: bogus-expect\r\nContent-Length: 2\r\n\r\n{{}}{smuggled_tail}").into_bytes(),
        ),
        ("path traversal %2f", format!("GET /..%2fping HTTP/1.1\r\nHost: {host}\r\n\r\n{smuggled_tail}").into_bytes()),
        ("backslash in path", format!("GET /\\ping HTTP/1.1\r\nHost: {host}\r\n\r\n{smuggled_tail}").into_bytes()),
    ];

    for (name, wire) in &attacks {
        let resp = raw_exchange(&host, wire, 200);
        let codes = status_codes(&resp);
        assert!(!codes.is_empty(), "attack `{name}` got no HTTP response");
        assert!(
            codes.len() == 1 && matches!(codes[0], 400..=499 | 501 | 505),
            "attack `{name}` got unexpected codes {codes:?}:\n{}",
            String::from_utf8_lossy(&resp)
        );
        assert!(!codes.contains(&200), "attack `{name}` smuggled a 200 response: {codes:?}");
    }

    // 2. Slow/partial-byte trickle & abrupt EOF mid-header / mid-body / mid-chunk.
    for partial in [
        &b"GET /pi"[..],
        &b"POST /echo HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 500\r\n\r\n{\"msg\":\"ab"[..],
        &b"POST /echo HTTP/1.1\r\nHost: 127.0.0.1\r\nTransfer-Encoding: chunked\r\n\r\n1a\r\nhalf"[..],
    ] {
        let mut s = TcpStream::connect(&host).unwrap();
        let _ = s.set_nodelay(true);
        for b in partial.chunks(3) {
            let _ = s.write_all(b);
        }
        let _ = s.shutdown(Shutdown::Both);
        drop(s);
    }
    // Valid chunked request trickled in tiny pieces must succeed with 200.
    {
        let valid_chunked = format!(
            "POST /echo HTTP/1.1\r\nHost: {host}\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n10\r\n{{\"msg\":\"trickle\"\r\n1\r\n}}\r\n0\r\n\r\n"
        );
        let mut s = TcpStream::connect(&host).unwrap();
        let _ = s.set_nodelay(true);
        let _ = s.set_read_timeout(Some(Duration::from_millis(500)));
        for chunk in valid_chunked.as_bytes().chunks(5) {
            s.write_all(chunk).unwrap();
        }
        let mut resp = Vec::new();
        let _ = s.read_to_end(&mut resp);
        assert_eq!(status_codes(&resp), vec![200], "trickled valid chunked failed: {}", String::from_utf8_lossy(&resp));
    }

    // 3. Deterministic seeded mutation storm (160 hostile mutated wire payloads).
    let mut rng = Rng::new(0x0001_1779_2026);
    let seeds: Vec<Vec<u8>> = vec![
        format!("GET /ping HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n").into_bytes(),
        format!("POST /echo HTTP/1.1\r\nHost: {host}\r\nContent-Type: application/json\r\nContent-Length: 12\r\nConnection: close\r\n\r\n{{\"msg\":\"ok\"}}").into_bytes(),
        format!("POST /echo HTTP/1.1\r\nHost: {host}\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n4\r\n{{}}\r\n\r\n0\r\n\r\n").into_bytes(),
    ];
    let nasty = b"\0\r\n\t :;/\\?%#[]{}()\"'019aAfFzZ\x7f\x80\xff";
    for case in 0..160 {
        let mut wire = seeds[(rng.next() as usize) % seeds.len()].clone();
        let edits = 1 + (rng.next() % 5) as usize;
        for _ in 0..edits {
            let at = (rng.next() as usize) % (wire.len() + 1);
            match rng.next() % 5 {
                0 if at < wire.len() => wire[at] = nasty[(rng.next() as usize) % nasty.len()],
                1 => wire.insert(at, nasty[(rng.next() as usize) % nasty.len()]),
                2 if at < wire.len() => {
                    wire.remove(at);
                }
                3 => wire.truncate(at),
                _ => wire.extend_from_slice(b"\r\nTransfer-Encoding: chunked\r\n"),
            }
        }
        let resp = raw_exchange(&host, &wire, 60);
        let codes = status_codes(&resp);
        assert!(!codes.contains(&500), "HTTP/1.1 fuzz case {case} triggered 500: {}", String::from_utf8_lossy(&resp));
    }

    assert!(started.elapsed().as_secs() < 15, "HTTP/1.1 fuzz storm took {:?}", started.elapsed());
    assert_server_healthy(&mut server, "after HTTP/1.1 fuzz storm");
    let (st, _, body) = request(&host, "POST", "/echo", &[JSON], r#"{"msg":"recovered"}"#);
    assert_eq!(st, 200);
    assert!(body.contains("recovered"), "{body}");
    drop(server);
    let _ = std::fs::remove_file(&db);
    let _ = std::fs::remove_dir_all(&files);
}

#[test]
fn fuzz_raw_tcp_multipart_uploads() {
    let bin = proto_binary();
    let db = tmp("fuzz-multipart.db");
    let files = tmp("fuzz-multipart-files");
    std::fs::create_dir_all(&files).unwrap();
    let mut server = Server::start(bin, db.to_str().unwrap(), "fuzz-multipart", &[("KUMI_FILES", files.to_str().unwrap())]).unwrap();
    let host = server.addr.clone();
    let started = Instant::now();

    let send_mp = |ct: &str, body: &[u8]| -> Vec<u8> {
        let mut req =
            format!("POST /upload HTTP/1.1\r\nHost: {host}\r\nContent-Type: {ct}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).into_bytes();
        req.extend_from_slice(body);
        raw_exchange(&host, &req, 200)
    };

    let giant_boundary = "b".repeat(80);
    let huge_boundary = "b".repeat(8192);
    let huge_part_head = format!("--B\r\nContent-Disposition: form-data; name=\"title\"\r\nX-Pad: {}\r\n\r\nhi\r\n--B--\r\n", "p".repeat(9000));
    let many_parts = {
        let mut b = Vec::new();
        for i in 0..1005 {
            b.extend_from_slice(format!("--B\r\nContent-Disposition: form-data; name=\"f{i}\"\r\n\r\nv\r\n").as_bytes());
        }
        b.extend_from_slice(b"--B--\r\n");
        b
    };
    let oversized_file = {
        let mut b = b"--B\r\nContent-Disposition: form-data; name=\"title\"\r\n\r\nbig\r\n--B\r\nContent-Disposition: form-data; name=\"doc\"; filename=\"big.txt\"\r\nContent-Type: text/plain\r\n\r\n".to_vec();
        b.extend(std::iter::repeat_n(b'A', 40_000));
        b.extend_from_slice(b"\r\n--B--\r\n");
        b
    };
    let invalid_utf8_filename = b"--B\r\nContent-Disposition: form-data; name=\"title\"\r\n\r\nhi\r\n--B\r\nContent-Disposition: form-data; name=\"doc\"; filename=\"\xff\xfe.txt\"\r\nContent-Type: text/plain\r\n\r\nhello\r\n--B--\r\n".to_vec();
    let nested_boundaries = b"--B\r\nContent-Disposition: form-data; name=\"title\"\r\n\r\n--B\r\n--B--\r\n--B\r\nContent-Disposition: form-data; name=\"doc\"; filename=\"nested.txt\"\r\nContent-Type: multipart/mixed; boundary=INNER\r\n\r\n--INNER\r\n\r\nx\r\n--INNER--\r\n--B--\r\n".to_vec();

    let mp_attacks: Vec<(&str, String, Vec<u8>)> = vec![
        ("missing boundary", "multipart/form-data".into(), b"--B--\r\n".to_vec()),
        ("empty boundary", "multipart/form-data; boundary=".into(), b"----\r\n".to_vec()),
        ("duplicate boundary", "multipart/form-data; boundary=A; boundary=B".into(), b"--A--\r\n".to_vec()),
        ("space around boundary =", "multipart/form-data; boundary = B".into(), b"--B--\r\n".to_vec()),
        ("trailing space in boundary", "multipart/form-data; boundary=\"B \"".into(), b"--B --\r\n".to_vec()),
        ("boundary > 70 chars", format!("multipart/form-data; boundary={giant_boundary}"), format!("--{giant_boundary}--\r\n").into_bytes()),
        ("8 KB boundary", format!("multipart/form-data; boundary={huge_boundary}"), b"--x--\r\n".to_vec()),
        ("invalid boundary chars", "multipart/form-data; boundary=a*b$c".into(), b"--a*b$c--\r\n".to_vec()),
        (
            "truncated no closing boundary",
            "multipart/form-data; boundary=B".into(),
            b"--B\r\nContent-Disposition: form-data; name=\"title\"\r\n\r\nabc".to_vec(),
        ),
        ("truncated mid part header", "multipart/form-data; boundary=B".into(), b"--B\r\nContent-Disposition: form-data".to_vec()),
        ("missing leading boundary", "multipart/form-data; boundary=B".into(), b"garbage without boundary at all".to_vec()),
        ("bad bytes after boundary", "multipart/form-data; boundary=B".into(), b"--BXX\r\n--B--\r\n".to_vec()),
        ("invalid UTF-8 filename", "multipart/form-data; boundary=B".into(), invalid_utf8_filename),
        ("nested boundaries", "multipart/form-data; boundary=B".into(), nested_boundaries),
        ("empty part body", "multipart/form-data; boundary=B".into(), b"--B\r\nContent-Disposition: form-data; name=\"title\"\r\n\r\n--B--\r\n".to_vec()),
        ("oversized part header", "multipart/form-data; boundary=B".into(), huge_part_head.into_bytes()),
        ("empty multipart body", "multipart/form-data; boundary=B".into(), Vec::new()),
        ("missing Content-Disposition", "multipart/form-data; boundary=B".into(), b"--B\r\nContent-Type: text/plain\r\n\r\nhi\r\n--B--\r\n".to_vec()),
        (">1000 parts", "multipart/form-data; boundary=B".into(), many_parts),
        ("oversized file >32KB", "multipart/form-data; boundary=B".into(), oversized_file),
    ];

    for (name, ct, body) in &mp_attacks {
        let resp = send_mp(ct, body);
        let codes = status_codes(&resp);
        assert!(
            !codes.is_empty() && codes.iter().all(|&c| (400..=499).contains(&c)),
            "multipart attack `{name}` expected 4xx, got {codes:?}:\n{}",
            String::from_utf8_lossy(&resp)
        );
    }

    // Path traversal filenames (`../`, `..\`, `/etc/passwd`, NUL): must either reject (4xx) or strip path safely.
    for bad_name in ["../../../etc/passwd", "..\\..\\win.ini", "/etc/shadow", "dir/sub/evil.txt", "a\0b.txt"] {
        let mut body =
            b"--B\r\nContent-Disposition: form-data; name=\"title\"\r\n\r\ntraversal\r\n--B\r\nContent-Disposition: form-data; name=\"doc\"; filename=\""
                .to_vec();
        body.extend_from_slice(bad_name.as_bytes());
        body.extend_from_slice(b"\"\r\nContent-Type: text/plain\r\n\r\nsafe bytes\r\n--B--\r\n");
        let resp = send_mp("multipart/form-data; boundary=B", &body);
        let codes = status_codes(&resp);
        assert!(!codes.contains(&500), "filename `{bad_name:?}` caused 500: {}", String::from_utf8_lossy(&resp));
        if codes == vec![200] {
            let text = String::from_utf8_lossy(&resp);
            assert!(!text.contains("..") && !text.contains("/etc/"), "unsanitized traversal filename leaked: {text}");
        }
    }

    // Trailing garbage after closing boundary on a valid upload must still parse safely (200) without corrupting bytes.
    {
        let body = b"--B\r\nContent-Disposition: form-data; name=\"title\"\r\n\r\nok\r\n--B\r\nContent-Disposition: form-data; name=\"doc\"; filename=\"a.txt\"\r\nContent-Type: text/plain\r\n\r\nhello\r\n--B--\r\ntrailing garbage\r\n";
        let resp = send_mp("multipart/form-data; boundary=B", body);
        assert_eq!(status_codes(&resp), vec![200], "trailing garbage upload failed: {}", String::from_utf8_lossy(&resp));
    }

    // Chunked-encoded malformed multipart.
    {
        let chunked = format!(
            "POST /upload HTTP/1.1\r\nHost: {host}\r\nContent-Type: multipart/form-data; boundary=B\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n10\r\n--B\r\nbad-header\r\n0\r\n\r\n"
        );
        let resp = raw_exchange(&host, chunked.as_bytes(), 200);
        let codes = status_codes(&resp);
        assert!(!codes.is_empty() && codes.iter().all(|&c| (400..=499).contains(&c)), "chunked malformed multipart: {codes:?}");
    }

    // Seeded multipart body mutation storm (100 cases).
    let mut rng = Rng::new(0x004D_5046_2026);
    let base = b"--B\r\nContent-Disposition: form-data; name=\"title\"\r\n\r\nok\r\n--B\r\nContent-Disposition: form-data; name=\"doc\"; filename=\"f.txt\"\r\nContent-Type: text/plain\r\n\r\nhello\r\n--B--\r\n";
    let nasty = b"\0\r\n-\";=\\/:*?\xff\xfeB";
    for case in 0..100 {
        let mut body = base.to_vec();
        for _ in 0..1 + (rng.next() % 5) {
            let at = (rng.next() as usize) % (body.len() + 1);
            match rng.next() % 4 {
                0 if at < body.len() => body[at] = nasty[(rng.next() as usize) % nasty.len()],
                1 => body.insert(at, nasty[(rng.next() as usize) % nasty.len()]),
                2 if at < body.len() => {
                    body.remove(at);
                }
                _ => body.truncate(at),
            }
        }
        let resp = send_mp("multipart/form-data; boundary=B", &body);
        let codes = status_codes(&resp);
        assert!(!codes.contains(&500), "multipart fuzz case {case} triggered 500: {}", String::from_utf8_lossy(&resp));
    }

    assert!(started.elapsed().as_secs() < 15, "multipart fuzz storm took {:?}", started.elapsed());
    assert_server_healthy(&mut server, "after multipart fuzz storm");
    // Healthy upload after the entire storm still works end-to-end.
    let ok_resp = send_mp("multipart/form-data; boundary=B", base);
    assert_eq!(status_codes(&ok_resp), vec![200], "post-storm healthy upload failed: {}", String::from_utf8_lossy(&ok_resp));
    assert!(String::from_utf8_lossy(&ok_resp).contains("\"size\":5"));
    drop(server);
    let _ = std::fs::remove_file(&db);
    let _ = std::fs::remove_dir_all(&files);
}

#[test]
fn fuzz_ratelimit_boundaries_and_parsers() {
    let bin = proto_binary();
    let db = tmp("fuzz-ratelimit.db");
    let files = tmp("fuzz-ratelimit-files");
    std::fs::create_dir_all(&files).unwrap();
    let mut server = Server::start(bin, db.to_str().unwrap(), "fuzz-ratelimit", &[("KUMI_FILES", files.to_str().unwrap())]).unwrap();
    let host = server.addr.clone();

    // 1. Live `per address` boundary: 3 allowed, 4th returns 429 with retry-after.
    //    Leftmost X-Forwarded-For spoofing and malformed X-Forwarded-For cannot bypass the limit.
    for i in 1..=3 {
        let (st, head, body) = request(&host, "POST", "/limited", &[JSON], "{}");
        assert_eq!(st, 200, "call {i} of 3 should pass: {head}\n{body}");
    }
    let (st, head, body) = request(&host, "POST", "/limited", &[JSON], "{}");
    assert_eq!(st, 429, "4th call must be 429: {head}\n{body}");
    assert!(head.to_ascii_lowercase().contains("retry-after:"), "missing retry-after: {head}");
    assert!(body.contains("rate_limited"), "missing rate_limited code: {body}");
    let (st, head, _) = request(&host, "POST", "/limited", &[JSON, ("x-forwarded-for", "198.51.100.42, 127.0.0.1")], "{}");
    assert_eq!(st, 429, "leftmost spoofed X-Forwarded-For must stay 429: {head}");
    let (st, head, _) = request(&host, "POST", "/limited", &[JSON, ("x-forwarded-for", "not-an-ip")], "{}");
    assert_eq!(st, 429, "malformed X-Forwarded-For must fall back to peer and stay 429: {head}");
    // A distinct proxied client IP gets its own independent 3-call window and then hits 429.
    for i in 1..=3 {
        let (st, head, _) = request(&host, "POST", "/limited", &[JSON, ("x-forwarded-for", "203.0.113.9")], "{}");
        assert_eq!(st, 200, "proxied client call {i} of 3 should pass: {head}");
    }
    let (st, head, _) = request(&host, "POST", "/limited", &[JSON, ("x-forwarded-for", "203.0.113.9")], "{}");
    assert_eq!(st, 429, "proxied client 4th call must be 429: {head}");

    // 2. Live `per input.email` boundary + case/whitespace normalization + high-cardinality spray.
    let (st, _, _) = request(&host, "POST", "/limited_email", &[JSON], r#"{"email":"Alice@Example.COM"}"#);
    assert_eq!(st, 200);
    let (st, _, _) = request(&host, "POST", "/limited_email", &[JSON], r#"{"email":"  alice@example.com  "}"#);
    assert_eq!(st, 200);
    let (st, head, _) = request(&host, "POST", "/limited_email", &[JSON], r#"{"email":"alice@example.com"}"#);
    assert_eq!(st, 429, "normalized 3rd call for alice must be 429: {head}");
    assert!(head.to_ascii_lowercase().contains("retry-after:"), "{head}");
    // High-cardinality spray of distinct emails must not crash or un-throttle alice.
    for i in 0..50 {
        let (st, _, _) = request(&host, "POST", "/limited_email", &[JSON], &format!(r#"{{"email":"spray-{i}@example.com"}}"#));
        assert_eq!(st, 200, "spray-{i} should pass");
    }
    let (st, _, _) = request(&host, "POST", "/limited_email", &[JSON], r#"{"email":"ALICE@example.com"}"#);
    assert_eq!(st, 429, "alice must remain throttled after spray");

    assert_server_healthy(&mut server, "after rate-limit boundary fuzz");

    // 3. Seeded deterministic fuzzer over ratelimit parsers & counter window boundaries.
    let mut rng = Rng::new(0x00A1_7E11_2026);
    let tokens = [
        "0",
        "1",
        "10",
        "1000000",
        "1000001",
        "-1",
        "/",
        " per ",
        "second",
        "minute",
        "hour",
        "day",
        "week",
        "actor",
        "address",
        "ip",
        "key",
        "input.",
        "email",
        "bad-field",
        "10.0.0.0/8",
        "10.0.0.0/33",
        "::1/128",
        "::1/129",
        "256.0.0.1",
        "X-Bot: true",
        "NoColon",
        ":val",
        "k:",
        ",",
        " ",
        "\0",
        "\r\n",
    ];
    for _ in 0..2_000 {
        let n = 1 + (rng.next() % 5) as usize;
        let mut s = String::new();
        for _ in 0..n {
            s.push_str(tokens[(rng.next() as usize) % tokens.len()]);
        }
        let _ = parse_limit(&s);
        let _ = parse_cidr_list(&s);
        let _ = AllowHeader::parse(&s);
    }

    // Exact window boundary property across randomized timestamps and limits.
    let counters = Counters::default();
    let lim = parse_limit("3/second per actor").unwrap();
    for step in 0..500i64 {
        let win = step * 1_000;
        let who = Who::Actor(step % 17);
        assert_eq!(counters.hit("fuzz/win", &lim, who.clone(), win), Ok(()));
        assert_eq!(counters.hit("fuzz/win", &lim, who.clone(), win + 500), Ok(()));
        assert_eq!(counters.hit("fuzz/win", &lim, who.clone(), win + 999), Ok(()));
        assert_eq!(counters.hit("fuzz/win", &lim, who, win + 999), Err(1));
    }

    drop(server);
    let _ = std::fs::remove_file(&db);
    let _ = std::fs::remove_dir_all(&files);
}
