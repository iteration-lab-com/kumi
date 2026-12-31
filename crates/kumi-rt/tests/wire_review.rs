//! The connection layer on the wire (fourth review, 2026-12-05): the same bytes must get the
//! same answer however the network cuts them. A request is sent whole, and cut in two at
//! every place it has, to the real server (this test binary started a second time with a
//! small app written by hand, as `dash_postgres.rs` does), and every answer is compared with
//! the answer to the whole.
//!
//!   cargo test -p kumi-rt --test wire_review -- --nocapture
#[path = "../../kumi/tests/tmpkit/mod.rs"]
mod tmpkit;
use kumi_rt::http::{Req, Resp};
use kumi_rt::run::{Actor, Env};
use kumi_rt::server::{App, Handled, Route, Seg};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

fn answer(resp: Resp) -> Handled {
    Handled { resp, session: None, cookies: Vec::new(), queued: false, code: None }
}

fn hello(_env: &mut Env, _req: &Req, _actor: Option<Actor>) -> Handled {
    answer(Resp::html(200, "<p>hello</p>".to_string()))
}

/// Says what arrived: how many bytes of body, their hash, and the query.
fn echo(_env: &mut Env, req: &Req, _actor: Option<Actor>) -> Handled {
    let sum = kumi_rt::sha::hex(&kumi_rt::sha::sha256(&req.body));
    answer(Resp::json(200, format!("{{\"bytes\":{},\"sum\":\"{sum}\",\"query\":{:?}}}", req.body.len(), req.query)))
}

static APP: App = App {
    name: "wire",
    database: "sqlite",
    schema: "CREATE TABLE things (id INTEGER PRIMARY KEY);",
    migrations: &[],
    routes: &[
        Route { method: "GET", path: &[Seg::Lit("hello")], script: "wire/hello", actor: "public", doc: "", handle: hello, live: None, shared: false },
        Route { method: "POST", path: &[Seg::Lit("echo")], script: "wire/echo", actor: "public", doc: "", handle: echo, live: None, shared: false },
    ],
    jobs: &[],
    watch: &[],
    statics: &[],
    error_page: None,
};

/// Not a test of its own: the tests start this binary again with `KUMI_WIRE_SERVE` set,
/// and then this function is the server.
#[test]
#[ignore = "the server side of this file's tests"]
fn serve_child() {
    if std::env::var("KUMI_WIRE_SERVE").is_ok()
        && let Err(e) = kumi_rt::server::serve(&APP)
    {
        eprintln!("serve: {e}");
        std::process::exit(1);
    }
}

struct Server {
    child: Child,
    addr: String,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn serve(tag: &str, env: &[(&str, &str)]) -> Server {
    let db = tmpkit::own(std::env::temp_dir().join(format!("kumi-wire-{}-{tag}.db", std::process::id())));
    let mut cmd = Command::new(std::env::current_exe().unwrap());
    cmd.args(["serve_child", "--exact", "--ignored", "--nocapture"])
        .env("KUMI_WIRE_SERVE", "1")
        .env("KUMI_DEV", "1")
        .env("KUMI_ADDR", "127.0.0.1:0")
        .env("KUMI_DB", &db);
    for (k, v) in env {
        cmd.env(k, v);
    }
    let mut child = cmd.stdout(Stdio::piped()).stderr(Stdio::null()).spawn().expect("start the server");
    let mut out = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    while !line.contains("listening on") {
        line.clear();
        assert!(out.read_line(&mut line).unwrap() > 0, "the server ended before it listened");
    }
    // Whatever else it prints is read and dropped, so that it never waits for a reader.
    let addr = line.trim().rsplit("http://").next().unwrap().to_string();
    std::thread::spawn(move || {
        let _ = std::io::copy(&mut out, &mut std::io::sink());
    });
    Server { child, addr }
}

/// Send `request` in the given pieces, with a pause between them long enough for the server
/// to have read each one, and return everything it answers until it closes, without the
/// line that says what time it is and without the interim `100 Continue` (which is sent or
/// not by whether the body was already there: the one thing that may depend on the cut).
fn exchange(addr: &str, pieces: &[&[u8]]) -> String {
    let mut c = TcpStream::connect(addr).unwrap();
    c.set_nodelay(true).unwrap();
    c.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    for (i, piece) in pieces.iter().enumerate() {
        if i > 0 {
            std::thread::sleep(Duration::from_millis(12));
        }
        // The server may have answered and closed already (a request it refused).
        if c.write_all(piece).is_err() {
            break;
        }
    }
    let mut all = Vec::new();
    let _ = c.read_to_end(&mut all);
    let text = String::from_utf8_lossy(&all).replace("HTTP/1.1 100 Continue\r\n\r\n", "");
    text.split("\r\n").filter(|l| !l.starts_with("date: ")).collect::<Vec<_>>().join("\r\n")
}

fn statuses(answer: &str) -> Vec<u16> {
    answer.split("HTTP/1.1 ").skip(1).filter_map(|r| r.get(..3)?.parse().ok()).collect()
}

/// Every request here ends the connection (`Connection: close` on its last request, or an
/// error), so that an exchange has an end.
fn requests() -> Vec<(&'static str, Vec<u8>, Vec<u16>)> {
    let close = "Host: wire\r\nConnection: close\r\n";
    let keep = "Host: wire\r\n";
    vec![
        ("a GET", format!("GET /hello HTTP/1.1\r\n{close}\r\n").into_bytes(), vec![200]),
        ("a GET after an empty line", format!("\r\nGET /hello HTTP/1.1\r\n{close}\r\n").into_bytes(), vec![200]),
        ("a GET after two empty lines", format!("\r\n\r\nGET /hello HTTP/1.1\r\n{close}\r\n").into_bytes(), vec![200]),
        ("a HEAD", format!("HEAD /hello HTTP/1.1\r\n{close}\r\n").into_bytes(), vec![200]),
        ("a POST with a length", format!("POST /echo?a=1 HTTP/1.1\r\n{close}Content-Length: 11\r\n\r\nhello world").into_bytes(), vec![200]),
        (
            "a POST in chunks",
            format!("POST /echo HTTP/1.1\r\n{close}Transfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n6;x=y\r\n world\r\n0\r\nTrailer: t\r\n\r\n").into_bytes(),
            vec![200],
        ),
        (
            "a POST that waits to be told to go on",
            format!("POST /echo HTTP/1.1\r\n{close}Expect: 100-continue\r\nContent-Length: 5\r\n\r\nhello").into_bytes(),
            vec![200],
        ),
        (
            "two requests on one connection",
            format!("POST /echo HTTP/1.1\r\n{keep}Content-Length: 3\r\n\r\nabcGET /hello HTTP/1.1\r\n{close}\r\n").into_bytes(),
            vec![200, 200],
        ),
        (
            "two requests with an empty line between them",
            format!("GET /hello HTTP/1.1\r\n{keep}\r\n\r\nGET /hello HTTP/1.1\r\n{close}\r\n").into_bytes(),
            vec![200, 200],
        ),
        (
            "a chunked request and one after it",
            format!("POST /echo HTTP/1.1\r\n{keep}Transfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n0\r\n\r\nGET /hello HTTP/1.1\r\n{close}\r\n").into_bytes(),
            vec![200, 200],
        ),
        (
            "a length and chunks at once",
            format!("POST /echo HTTP/1.1\r\n{keep}Content-Length: 3\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n0\r\n\r\n").into_bytes(),
            vec![400],
        ),
        ("a line ended with a bare line feed", format!("GET /hello HTTP/1.1\r\n{keep}X: y\n\r\n").into_bytes(), vec![400]),
        (
            "a chunk size that is no number",
            format!("POST /echo HTTP/1.1\r\n{keep}Transfer-Encoding: chunked\r\n\r\nzz\r\nabc\r\n0\r\n\r\n").into_bytes(),
            vec![400],
        ),
        ("an address nobody has", format!("GET /nowhere HTTP/1.1\r\n{close}\r\n").into_bytes(), vec![404]),
    ]
}

#[test]
fn a_request_is_answered_the_same_wherever_the_network_cuts_it() {
    let server = serve("cuts", &[]);
    for (what, request, expected) in requests() {
        let whole = exchange(&server.addr, &[&request]);
        assert_eq!(statuses(&whole), expected, "{what}, sent whole:\n{whole}");
        for at in 1..request.len() {
            let cut = exchange(&server.addr, &[&request[..at], &request[at..]]);
            assert_eq!(
                cut,
                whole,
                "{what}, cut after {at} of {} bytes ({:?} | {:?})",
                request.len(),
                String::from_utf8_lossy(&request[at.saturating_sub(12)..at]),
                String::from_utf8_lossy(&request[at..(at + 12).min(request.len())])
            );
        }
    }
}

/// A GET of exactly `total` bytes: its head padded with one long header.
fn padded(total: usize) -> Vec<u8> {
    let (start, end) = ("GET /hello HTTP/1.1\r\nHost: wire\r\nConnection: close\r\nX-Pad: ", "\r\n\r\n");
    format!("{start}{}{end}", "y".repeat(total - start.len() - end.len())).into_bytes()
}

/// The limits of a request hold to the byte, and the same whole and in pieces: the head
/// (64 KB), the request line (8 KB), the number of header lines (100), and the body
/// (`KUMI_MAX_BODY`, here 4096 bytes) with a length and in chunks.
#[test]
fn the_limits_of_a_request_hold_to_the_byte_however_it_arrives() {
    let server = serve("limits", &[("KUMI_MAX_BODY", "4096")]);
    let ask = |request: &[u8]| {
        let whole = statuses(&exchange(&server.addr, &[request]));
        // In two at a few places (the middle, around the end of the head), and in pieces of 1000 bytes.
        let end = request.windows(4).position(|w| w == b"\r\n\r\n").map_or(request.len(), |p| p + 4);
        for at in [request.len() / 2, end.saturating_sub(3), end.saturating_sub(1), end.min(request.len() - 1)] {
            if at > 0 && at < request.len() {
                assert_eq!(statuses(&exchange(&server.addr, &[&request[..at], &request[at..]])), whole, "cut after {at} of {}", request.len());
            }
        }
        let pieces: Vec<&[u8]> = request.chunks(1000).collect();
        assert_eq!(statuses(&exchange(&server.addr, &pieces)), whole, "{} bytes in pieces of 1000", request.len());
        whole
    };
    // The head.
    assert_eq!(ask(&padded(64 * 1024)), [200]);
    assert_eq!(ask(&padded(64 * 1024 + 1)), [431]);
    // The request line: 8192 bytes of it, without its line end.
    let line =
        |n: usize| format!("GET /hello?{} HTTP/1.1\r\nHost: wire\r\nConnection: close\r\n\r\n", "q".repeat(n - "GET /hello? HTTP/1.1".len())).into_bytes();
    assert_eq!(ask(&line(8192)), [200]);
    assert_eq!(ask(&line(8193)), [414]);
    // Header lines.
    let lines = |n: usize| format!("GET /hello HTTP/1.1\r\nHost: wire\r\nConnection: close\r\n{}\r\n", "X-A: b\r\n".repeat(n - 2)).into_bytes();
    assert_eq!(ask(&lines(100)), [200]);
    assert_eq!(ask(&lines(101)), [431]);
    // The body, with a length: refused by what the length says, before any of it is read.
    let with_length =
        |n: usize| [format!("POST /echo HTTP/1.1\r\nHost: wire\r\nConnection: close\r\nContent-Length: {n}\r\n\r\n").into_bytes(), vec![b'b'; n]].concat();
    assert_eq!(ask(&with_length(4096)), [200]);
    assert_eq!(ask(&with_length(4097)), [413]);
    // In chunks: by what the chunks add up to, at the chunk that passes it.
    let in_chunks = |sizes: &[usize]| {
        let mut r = b"POST /echo HTTP/1.1\r\nHost: wire\r\nConnection: close\r\nTransfer-Encoding: chunked\r\n\r\n".to_vec();
        for n in sizes {
            r.extend_from_slice(format!("{n:x}\r\n").as_bytes());
            r.extend(std::iter::repeat_n(b'c', *n));
            r.extend_from_slice(b"\r\n");
        }
        r.extend_from_slice(b"0\r\n\r\n");
        r
    };
    assert_eq!(ask(&in_chunks(&[4096])), [200]);
    assert_eq!(ask(&in_chunks(&[1000, 3000, 96])), [200]);
    assert_eq!(ask(&in_chunks(&[4097])), [413]);
    assert_eq!(ask(&in_chunks(&[1000, 3000, 97])), [413]);
    // What arrived is what was sent: the body's hash, whole and in chunks.
    let sum = kumi_rt::sha::hex(&kumi_rt::sha::sha256(&vec![b'b'; 4096]));
    assert!(exchange(&server.addr, &[&with_length(4096)]).contains(&format!("\"bytes\":4096,\"sum\":\"{sum}\"")));
    let sum = kumi_rt::sha::hex(&kumi_rt::sha::sha256(&vec![b'c'; 4096]));
    assert!(exchange(&server.addr, &[&in_chunks(&[1000, 3000, 96])]).contains(&format!("\"bytes\":4096,\"sum\":\"{sum}\"")));
}
