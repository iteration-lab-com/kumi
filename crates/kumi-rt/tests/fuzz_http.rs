//! Fuzz target: the HTTP request parser and path handling (`http.rs`).
//!
//! What must hold for every byte string, however hostile:
//!
//! 1. Nothing panics, and nothing is read or kept beyond its limit.
//! 2. A request head the parser accepts has one reading. `reference` below is a second
//!    reader, written for this test from the grammar alone: it refuses whatever a strict
//!    reader refuses. Everything the parser accepts, the reference accepts too, with the same
//!    method, path, query, headers, body framing and connection handling. And the accepted
//!    head, written out again from what the parser returned, parses to the same thing.
//! 3. A path the parser accepts is in normal form (no dot segments, no empty segment in the
//!    middle, no escaped slash or backslash, no control character), and its segments are the
//!    raw path's segments, each decoded on its own: where the slashes are is never in doubt.
//! 4. A chunked body decodes to the same bytes, ends at the same byte and fails with the same
//!    status however the network cuts it up, and agrees with a second decoder.
//!
//! The named tests at the end are the inputs that once broke a property.
mod fuzzkit;

use fuzzkit::{below, mutate, noise, one_in, pick, pieces};
use kumi_rt::http::{self, Chunked, Framing, Head, MAX_HEADERS, MAX_REQUEST_LINE};
use kumi_rt::run::Rng;
use std::sync::atomic::{AtomicUsize, Ordering};

// ---------------------------------------------------------------- the second reader

/// A request head as the second reader understands it.
#[derive(Debug, PartialEq)]
struct Reading {
    method: String,
    path: String,
    query: String,
    headers: Vec<(String, String)>,
    framing: Framing,
    keep_alive: bool,
    expect_continue: bool,
}

fn token(b: &[u8]) -> bool {
    !b.is_empty() && b.iter().all(|c| c.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(c))
}

/// Optional whitespace in a header value is a space or a tab. Nothing else.
fn ows(b: &[u8]) -> &[u8] {
    let from = b.iter().position(|c| !matches!(c, b' ' | b'\t')).unwrap_or(b.len());
    let to = b.iter().rposition(|c| !matches!(c, b' ' | b'\t')).map_or(from, |p| p + 1);
    &b[from..to]
}

fn hex(c: u8) -> Option<u8> {
    match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        b'A'..=b'F' => Some(c - b'A' + 10),
        _ => None,
    }
}

/// One path segment, decoded on its own. `None` for what a path may not hold.
fn segment(raw: &[u8]) -> Option<String> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < raw.len() {
        let c = if raw[i] == b'%' {
            let c = hex(*raw.get(i + 1)?)? * 16 + hex(*raw.get(i + 2)?)?;
            i += 3;
            c
        } else {
            i += 1;
            raw[i - 1]
        };
        if c < 0x20 || c == 0x7f || c == b'/' || c == b'\\' {
            return None;
        }
        out.push(c);
    }
    let text = String::from_utf8(out).ok()?;
    (text != "." && text != "..").then_some(text)
}

/// The path as the segments of the raw path, each decoded on its own.
fn path_of(raw: &[u8]) -> Option<String> {
    if raw.is_empty() {
        return Some("/".into());
    }
    if raw[0] != b'/' {
        return None;
    }
    let parts: Vec<&[u8]> = raw[1..].split(|c| *c == b'/').collect();
    let mut out = String::new();
    for (i, part) in parts.iter().enumerate() {
        out.push('/');
        if part.is_empty() {
            // Only the very last segment may be empty: a trailing slash.
            if i + 1 != parts.len() {
                return None;
            }
            break;
        }
        out.push_str(&segment(part)?);
    }
    Some(out)
}

/// Read a request head strictly. `None` for anything that is malformed or that two readers
/// could take differently.
fn reference(head: &[u8]) -> Option<Reading> {
    let lines = head.strip_suffix(b"\r\n\r\n")?;
    let mut lines: Vec<&[u8]> = lines.split(|c| *c == b'\n').collect();
    // Every line but the last one of the split ends in the CR of its CRLF.
    let last = lines.len() - 1;
    for (i, line) in lines.iter_mut().enumerate() {
        if i != last {
            *line = line.strip_suffix(b"\r")?;
        }
        if line.iter().any(|c| matches!(c, b'\r' | b'\n' | 0)) {
            return None;
        }
    }
    let request = lines[0];
    if request.len() > MAX_REQUEST_LINE || lines.len() - 1 > MAX_HEADERS {
        return None;
    }
    let parts: Vec<&[u8]> = request.split(|c| *c == b' ').collect();
    let [method, target, version] = parts[..] else { return None };
    if !token(method) || method.len() > 32 {
        return None;
    }
    let http11 = match version {
        b"HTTP/1.1" => true,
        b"HTTP/1.0" => false,
        _ => return None,
    };
    if target.is_empty() || target.iter().any(|c| *c <= b' ' || *c == 0x7f) || std::str::from_utf8(target).is_err() {
        return None;
    }
    let mut headers = Vec::new();
    for line in &lines[1..] {
        let colon = line.iter().position(|c| *c == b':')?;
        let (name, value) = (&line[..colon], ows(&line[colon + 1..]));
        if !token(name) || value.iter().any(|c| (*c < 0x20 && *c != b'\t') || *c == 0x7f) {
            return None;
        }
        headers.push((String::from_utf8_lossy(name).to_ascii_lowercase(), String::from_utf8(value.to_vec()).ok()?));
    }
    let all = |name: &str| -> Vec<&str> { headers.iter().filter(|(k, _)| k == name).map(|(_, v)| v.as_str()).collect() };
    let hosts = all("host");
    if hosts.len() > 1 || (http11 && hosts.is_empty()) {
        return None;
    }
    let framing = match (&all("content-length")[..], &all("transfer-encoding")[..]) {
        ([], []) => Framing::Length(0),
        ([n], []) if !n.is_empty() && n.len() <= 18 && n.bytes().all(|c| c.is_ascii_digit()) => Framing::Length(n.parse().ok()?),
        ([], [coding]) if http11 && coding.eq_ignore_ascii_case("chunked") => Framing::Chunked,
        _ => return None,
    };
    let keep_alive = http11 && !all("connection").iter().flat_map(|v| v.split(',')).any(|t| t.trim().eq_ignore_ascii_case("close"));
    let expects = all("expect");
    if expects.iter().any(|v| !v.eq_ignore_ascii_case("100-continue")) {
        return None;
    }
    let expect_continue = http11 && !expects.is_empty();
    let origin: &[u8] = if target[0] == b'/' {
        target
    } else {
        let lower = target.to_ascii_lowercase();
        let after = if lower.starts_with(b"http://") {
            &target[7..]
        } else if lower.starts_with(b"https://") {
            &target[8..]
        } else {
            return None;
        };
        let end = after.iter().position(|c| matches!(c, b'/' | b'?' | b'#')).unwrap_or(after.len());
        let authority = std::str::from_utf8(&after[..end]).ok()?;
        if authority.is_empty() || !hosts.first().is_some_and(|h| h.eq_ignore_ascii_case(authority)) {
            return None;
        }
        &after[end..]
    };
    if origin.contains(&b'#') {
        return None;
    }
    let cut = origin.iter().position(|c| *c == b'?');
    let (path, query) = match cut {
        Some(q) => (&origin[..q], &origin[q + 1..]),
        None => (origin, &b""[..]),
    };
    Some(Reading {
        method: String::from_utf8_lossy(method).into_owned(),
        path: path_of(path)?,
        query: String::from_utf8_lossy(query).into_owned(),
        headers,
        framing,
        keep_alive,
        expect_continue,
    })
}

fn reading(h: &Head) -> Reading {
    Reading {
        method: h.req.method.clone(),
        path: h.req.path.clone(),
        query: h.req.query.clone(),
        headers: h.req.headers.clone(),
        framing: h.framing,
        keep_alive: h.keep_alive,
        expect_continue: h.expect_continue,
    }
}

/// A decoded path, written the way a client sends it: everything escaped that could matter.
fn encode_path(path: &str) -> String {
    let mut out = String::new();
    for b in path.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The accepted head again, from what the parser returned.
fn write_out(r: &Reading, version: &str) -> Vec<u8> {
    let mut out = format!("{} {}", r.method, encode_path(&r.path));
    if !r.query.is_empty() {
        out.push('?');
        out.push_str(&r.query);
    }
    out.push_str(&format!(" {version}\r\n"));
    for (k, v) in &r.headers {
        out.push_str(&format!("{k}: {v}\r\n"));
    }
    out.push_str("\r\n");
    out.into_bytes()
}

/// A path the parser accepted is in normal form.
fn assert_normal(path: &str) {
    assert!(path.starts_with('/'), "{path:?} does not start with a slash");
    assert!(!path.bytes().any(|b| b < 0x20 || b == 0x7f), "{path:?} holds a control character");
    assert!(!path.contains('\\'), "{path:?} holds a backslash");
    let segments: Vec<&str> = path[1..].split('/').collect();
    for (i, s) in segments.iter().enumerate() {
        assert!(*s != "." && *s != "..", "{path:?} holds a dot segment");
        assert!(!s.is_empty() || i + 1 == segments.len(), "{path:?} holds an empty segment");
    }
}

/// How many heads were accepted, and how many chunked bodies decoded to their end: a target
/// that accepts nothing tests nothing.
static ACCEPTED: AtomicUsize = AtomicUsize::new(0);
static DECODED: AtomicUsize = AtomicUsize::new(0);

/// Everything that must be true of a head the parser accepted.
fn check_accepted(raw: &[u8], h: &Head) {
    ACCEPTED.fetch_add(1, Ordering::Relaxed);
    let got = reading(h);
    let want = reference(raw);
    assert_eq!(Some(&got), want.as_ref(), "the parser accepted a head that a strict reader refuses or reads differently");
    assert_normal(&got.path);
    assert!(got.headers.len() <= MAX_HEADERS);
    // Written out again and parsed again, it is the same request.
    let request_line = raw.split(|b| *b == b'\n').next().unwrap_or(raw);
    let version = if request_line.ends_with(b" HTTP/1.0\r") { "HTTP/1.0" } else { "HTTP/1.1" };
    let again = write_out(&got, version);
    let second = http::parse_head(&again).unwrap_or_else(|status| panic!("written out again it is refused with {status}: {}", fuzzkit::show(&again)));
    assert_eq!(reading(&second), got, "written out again it reads differently: {}", fuzzkit::show(&again));
}

// ---------------------------------------------------------------- generating heads

// In each list the well-formed values come first: `choose` takes one of the first `sane`
// most of the time, so that many heads are accepted and the properties have work to do.
#[rustfmt::skip]
const METHODS: (&[&str], usize) = (&["GET", "GET", "GET", "POST", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS", "get", "M-SEARCH", "G@T", "", "GET\t", "CONNECT"], 12);
#[rustfmt::skip]
const SEGMENTS: (&[&str], usize) = (
    &[
        "a", "invoices", "7", "_kumi", "static", "app.css", "%41", "...", "\u{e9}", "%C3%A9", "+", "%20", "%25", "%252F", ";x", "~", "a=b&c", "%2e", "%2E%2e", "%2e%2E", "..", ".", "", "%2F", "%2f", "%5c",
        "%5C", "\\", "%00", "a%00b", "%0a", "%0D", "%7f", "%ff", "%c0%af", "%ed%a0%80", "a b", "%", "%4", "%zz", "%%34", "x#y", "x?y", "*", "a\tb",
    ],
    17,
);
#[rustfmt::skip]
const QUERIES: (&[&str], usize) = (&["", "", "n=1", "a=1&b=2", "q=a+b&x=%2F", "next=/admin", "%", "\u{e9}", "?", "a#b", "a b", "x=\0"], 9);
#[rustfmt::skip]
const VERSIONS: (&[&str], usize) = (&["HTTP/1.1", "HTTP/1.1", "HTTP/1.1", "HTTP/1.1", "HTTP/1.0", "HTTP/2.0", "HTTP/1.11", "http/1.1", "HTTP/1.1 ", "FTP/1.1", ""], 5);
#[rustfmt::skip]
const HOSTS: (&[&str], usize) = (&["x", "example.com", "example.com:8080", "localhost", "127.0.0.1", "[::1]", "X", ""], 7);
#[rustfmt::skip]
const NAMES: (&[&str], usize) = (
    &[
        "host", "content-length", "transfer-encoding", "connection", "expect", "cookie", "content-type", "accept", "origin", "x-forwarded-for", "x-kumi-actor", "x-a", "te", "trailer", "upgrade",
        "transfer_encoding", "content_length", "content-length ", " content-length", "content-length\t", "content-length\0", "transfer-encoding ", " transfer-encoding", "x(a)", "", "x y",
        "tr\u{e4}nsfer-encoding", "content-length\x0c", "\x0ccontent-length", "host ",
    ],
    17,
);
#[rustfmt::skip]
const LENGTHS: (&[&str], usize) = (
    &["0", "5", "12", "005", " 5", "5 ", "5\t", "999999999999999999", "+5", "-1", "5, 5", "5,6", "\x0c5", "5\x0c", "\x0b5", "5\x0b", "0x5", "5e1", "", "99999999999999999999", "5 6", "\u{665}", "5;x"],
    8,
);
#[rustfmt::skip]
const CODINGS: (&[&str], usize) = (
    &[
        "chunked", "Chunked", "CHUNKED", " chunked", "chunked ", "\tchunked", "\x0cchunked", "chunked\x0c", "\x0bchunked", "chunked\x0b", "gzip, chunked", "chunked, chunked", "identity", "xchunked", "chunked;q=1", "",
        "\"chunked\"", "chunke\u{64}", "chunked\0",
    ],
    6,
);
#[rustfmt::skip]
const VALUES: (&[&str], usize) = (
    &[
        "keep-alive", "close", "keep-alive, Close", "100-continue", "100-Continue", "application/json", "text/html", "a=1; kumi_session=1.user.9.abc", "1:admin", "203.0.113.9", "\u{e9}", "a\tb", "",
        "something-else", "x\0y", "x\ry", "\x7f", "\x0c", "a\x0bb",
    ],
    13,
);
#[rustfmt::skip]
const ENDINGS: (&[&str], usize) = (&["\r\n", "\n", "\r", "\r\r\n", "\n\r", "\r\n ", "\r\n\t", "\0\r\n"], 1);
#[rustfmt::skip]
const COLONS: (&[&str], usize) = (&[": ", ":", ":  ", ":\t", " : ", ""], 4);

/// One of a list: when not `wild`, almost always one of its well-formed values.
fn choose(rng: &mut Rng, (list, sane): (&[&'static str], usize), wild: bool) -> &'static str {
    if wild || one_in(rng, 25) { pick(rng, list) } else { list[below(rng, sane)] }
}

fn name_case(rng: &mut Rng, name: &str) -> String {
    match below(rng, 4) {
        0 => name.to_ascii_uppercase(),
        1 => name.chars().enumerate().map(|(i, c)| if i % 2 == 0 { c.to_ascii_uppercase() } else { c }).collect(),
        _ => name.to_string(),
    }
}

/// A request head: half of them wild, with the hostile variants of every part mixed in, the
/// other half well-formed but for the odd hostile part.
fn a_head(rng: &mut Rng) -> Vec<u8> {
    let wild = one_in(rng, 2);
    let host = choose(rng, HOSTS, wild);
    let mut target = String::new();
    match below(rng, 12) {
        0 => target.push_str(&format!("http://{host}")),
        1 => target.push_str(&format!("HTTPS://{}", if wild { choose(rng, HOSTS, true) } else { host })),
        2 if wild => target.push_str(pick(rng, &["*", "ftp://x/", "http:///", "http://x@x", "x:443", "//x"])),
        _ => {}
    }
    let had_authority = !target.is_empty();
    for _ in 0..below(rng, 5) + usize::from(!had_authority) {
        target.push('/');
        target.push_str(choose(rng, SEGMENTS, wild));
    }
    if one_in(rng, 5) {
        target.push('/');
    }
    let query = choose(rng, QUERIES, wild);
    if !query.is_empty() || one_in(rng, 10) {
        target.push('?');
        target.push_str(query);
    }
    let mut out = Vec::new();
    out.extend_from_slice(format!("{} {} {}", choose(rng, METHODS, wild), target, choose(rng, VERSIONS, wild)).as_bytes());
    out.extend_from_slice(choose(rng, ENDINGS, wild).as_bytes());
    let mut lines: Vec<(String, String)> = Vec::new();
    if !one_in(rng, if wild { 12 } else { 100 }) {
        lines.push(("host".into(), host.to_string()));
    }
    let extra = if one_in(rng, 300) { 95 + below(rng, 10) } else { below(rng, 5) };
    for _ in 0..extra {
        // A second Host, or a length next to a coding, ends most heads: not too often.
        let name = match choose(rng, NAMES, wild) {
            "host" | "transfer-encoding" if !wild && !one_in(rng, 4) => "x-a",
            name => name,
        };
        let value = match name.trim() {
            "content-length" | "content_length" => choose(rng, LENGTHS, wild),
            "transfer-encoding" | "transfer_encoding" => choose(rng, CODINGS, wild),
            "host" => choose(rng, HOSTS, wild),
            _ => choose(rng, VALUES, wild),
        };
        lines.push((name_case(rng, name), value.to_string()));
    }
    // Order matters to a reader that takes the first or the last of two.
    if lines.len() > 1 && one_in(rng, 2) {
        let (a, b) = (below(rng, lines.len()), below(rng, lines.len()));
        lines.swap(a, b);
    }
    for (name, value) in lines {
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(choose(rng, COLONS, wild).as_bytes());
        out.extend_from_slice(value.as_bytes());
        if wild && one_in(rng, 30) {
            out.extend_from_slice(b"\r\n folded");
        }
        out.extend_from_slice(choose(rng, ENDINGS, wild).as_bytes());
    }
    out.extend_from_slice(if wild { pick(rng, &["\r\n", "\r\n", "\r\n", "\r\n", "\n", ""]) } else { "\r\n" }.as_bytes());
    if one_in(rng, if wild { 4 } else { 12 }) {
        mutate(rng, &mut out);
    }
    if one_in(rng, 8) {
        out.extend_from_slice(&noise(rng, 12));
    }
    out
}

/// What the connection layer does with the bytes of a connection: find the end of the head as
/// the bytes arrive, then parse exactly the head.
fn read_like_the_server(rng: &mut Rng, raw: &[u8]) -> Option<usize> {
    let whole = http::head_end(raw, 0);
    // Fed piece by piece, with the search continued where it stopped, the end is the same.
    let (mut have, mut searched, mut found) = (0, 0, None);
    for piece in pieces(rng, raw) {
        have += piece.len();
        if let Some(n) = http::head_end(&raw[..have], searched) {
            found = Some(n);
            break;
        }
        searched = have;
    }
    assert_eq!(found, whole, "the end of the head depends on how the bytes arrived");
    if let Some(n) = whole {
        assert!(n <= raw.len());
        assert!(raw[..n].ends_with(b"\n\n") || raw[..n].ends_with(b"\n\r\n"), "the head does not end with an empty line");
        let before = &raw[..n - 1];
        assert!(
            !before.windows(2).any(|w| w == b"\n\n") && !before[..before.len().saturating_sub(1)].windows(3).any(|w| w == b"\n\r\n"),
            "an earlier empty line was passed over"
        );
    }
    whole
}

/// What must hold for any bytes a connection may send where a request is expected. Also the
/// entry point of the coverage-guided target in `fuzz/`.
pub fn any_request_bytes(rng: &mut Rng, raw: &[u8]) {
    fuzzkit::input(raw);
    // The whole buffer, which may hold more than a head or less: never a panic.
    let _ = http::parse_head(raw);
    if let Some(n) = read_like_the_server(rng, raw) {
        match http::parse_head(&raw[..n]) {
            Ok(h) => check_accepted(&raw[..n], &h),
            Err(status) => assert!(matches!(status, 400 | 414 | 417 | 431 | 501 | 505), "a status the connection layer has no answer for: {status}"),
        }
    }
}

#[test]
fn fuzz_request_heads() {
    fuzzkit::run("fuzz_request_heads", 200_000, |rng| {
        let raw = a_head(rng);
        any_request_bytes(rng, &raw);
    });
    let accepted = ACCEPTED.load(Ordering::Relaxed);
    assert!(accepted * 5 >= fuzzkit::cases(200_000), "only {accepted} heads were accepted: the generator no longer reaches the properties");
}

#[test]
fn fuzz_request_heads_from_noise() {
    fuzzkit::run("fuzz_request_heads_from_noise", 100_000, |rng| {
        let mut raw = match below(rng, 3) {
            0 => noise(rng, 200),
            1 => b"GET / HTTP/1.1\r\nhost: x\r\ncontent-length: 3\r\ncookie: a=b\r\n\r\n".to_vec(),
            _ => b"POST /a/b?c=d HTTP/1.1\r\nHost: x\r\nTransfer-Encoding: chunked\r\nConnection: close\r\nExpect: 100-continue\r\n\r\n".to_vec(),
        };
        for _ in 0..below(rng, 6) {
            mutate(rng, &mut raw);
        }
        any_request_bytes(rng, &raw);
    });
}

#[test]
fn fuzz_paths() {
    fuzzkit::run("fuzz_paths", 200_000, |rng| {
        let wild = one_in(rng, 2);
        let mut raw = String::new();
        for _ in 0..below(rng, 6) {
            if !one_in(rng, 20) {
                raw.push('/');
            }
            raw.push_str(choose(rng, SEGMENTS, wild));
            if one_in(rng, 10) {
                raw.push_str(choose(rng, SEGMENTS, wild));
            }
        }
        if one_in(rng, 4) {
            raw.push('/');
        }
        let mut bytes = raw.into_bytes();
        if one_in(rng, 5) {
            mutate(rng, &mut bytes);
        }
        // `normalize_path` takes text: the parser has refused a target that is not UTF-8 by then.
        let Ok(raw) = String::from_utf8(bytes) else { return };
        any_path(&raw);
    });
}

/// What must hold for any text where a path is expected.
pub fn any_path(raw: &str) {
    fuzzkit::input(raw.as_bytes());
    match http::normalize_path(raw) {
        Ok(path) => {
            assert_normal(&path);
            assert_eq!(Some(&path), path_of(raw.as_bytes()).as_ref(), "the path is not the raw segments, each decoded on its own");
            assert_eq!(path.matches('/').count(), raw.matches('/').count(), "decoding changed the number of segments");
            // The normal form, written out as a client would, is itself.
            assert_eq!(http::normalize_path(&encode_path(&path)), Ok(path.clone()));
        }
        Err(()) => assert!(raw.is_empty() || path_of(raw.as_bytes()).is_none(), "a path a strict reader accepts was refused"),
    }
}

// ---------------------------------------------------------------- chunked bodies

/// A second decoder for a chunked body, over the whole wire: the body and where it ends.
/// `None` for anything malformed.
fn dechunk(wire: &[u8], max: usize) -> Option<(Vec<u8>, usize)> {
    let mut body = Vec::new();
    let mut at = 0;
    loop {
        let line_end = at + wire[at..].windows(2).position(|w| w == b"\r\n")?;
        let line = &wire[at..line_end];
        let digits = line.iter().position(|c| *c == b';').unwrap_or(line.len());
        let (size, ext) = (&line[..digits], &line[digits..]);
        if size.is_empty() || size.len() > 15 || !size.iter().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
        if ext.len() > 257 || ext.iter().skip(1).any(|c| !matches!(c, b'\t' | b' '..=b'~')) {
            return None;
        }
        let size = usize::from_str_radix(std::str::from_utf8(size).ok()?, 16).ok()?;
        at = line_end + 2;
        if size == 0 {
            break;
        }
        if size > max - body.len() {
            return None;
        }
        body.extend_from_slice(wire.get(at..at + size)?);
        at += size;
        if wire.get(at..at + 2)? != b"\r\n" {
            return None;
        }
        at += 2;
    }
    // Trailer lines, then the empty line.
    let mut budget = 8192usize;
    loop {
        let line_end = at + wire[at..].windows(2).position(|w| w == b"\r\n")?;
        let line = &wire[at..line_end];
        at = line_end + 2;
        if line.is_empty() {
            return Some((body, at));
        }
        // The line and its CR count against the budget for trailers.
        budget = budget.checked_sub(line.len() + 1)?;
        if line.iter().any(|c| matches!(c, b'\r' | b'\n')) {
            return None;
        }
    }
}

fn a_chunked_body(rng: &mut Rng) -> Vec<u8> {
    let mut wire = Vec::new();
    for _ in 0..below(rng, 5) {
        let data = noise(rng, 40);
        if data.is_empty() {
            continue;
        }
        let size = match below(rng, 12) {
            0 => format!("{:X}", data.len()),
            1 => format!("{:04x}", data.len()),
            2 => format!("{:x}", data.len() + 1 + below(rng, 3)),
            3 => format!("{:x}", data.len().saturating_sub(1)),
            4 => pick(rng, &["0x3", "+3", "-3", " 3", "3 ", "ffffffffffffffff", "fffffffffffffff", "3e9", "", "g", "\u{663}"]).to_string(),
            _ => format!("{:x}", data.len()),
        };
        wire.extend_from_slice(size.as_bytes());
        if one_in(rng, 6) {
            wire.extend_from_slice(pick(rng, &[";a=b", ";", ";a=\"b c\"", ";\x01", ";a\nb", " ;a"]).as_bytes());
        }
        wire.extend_from_slice(pick(rng, &["\r\n", "\r\n", "\r\n", "\r\n", "\r\n", "\r\n", "\n", "\r", "\r\r\n"]).as_bytes());
        wire.extend_from_slice(&data);
        wire.extend_from_slice(pick(rng, &["\r\n", "\r\n", "\r\n", "\r\n", "\r\n", "\r\n", "\n", "", "\r\n\r\n"]).as_bytes());
    }
    wire.extend_from_slice(pick(rng, &["0", "0", "0", "0", "00", "0;x=y", "", "0 "]).as_bytes());
    wire.extend_from_slice(b"\r\n");
    for _ in 0..below(rng, 3) {
        wire.extend_from_slice(
            pick(
                rng,
                &["x-trailer: 1\r\n", "content-length: 99\r\n", "transfer-encoding: chunked\r\n", "bad trailer\n", "x: \0\r\n", " folded\r\n", "x\ry\r\n"],
            )
            .as_bytes(),
        );
    }
    if !one_in(rng, 12) {
        wire.extend_from_slice(b"\r\n");
    }
    if one_in(rng, 5) {
        mutate(rng, &mut wire);
    }
    if one_in(rng, 3) {
        wire.extend_from_slice(b"GET /next HTTP/1.1\r\n");
    }
    wire
}

/// Feed `wire` in pieces: the outcome, the body, and how many bytes were used.
fn feed(parts: &[&[u8]], max: usize) -> (Result<bool, u16>, Vec<u8>, usize) {
    let mut c = Chunked::new(max);
    let mut used = 0;
    for part in parts {
        match c.feed(part) {
            Ok((n, done)) => {
                assert!(n <= part.len(), "more bytes used than given");
                assert!(c.body.len() <= max, "the body grew past its limit");
                used += n;
                if done {
                    return (Ok(true), c.body, used);
                }
                assert_eq!(n, part.len(), "bytes left unread before the body ended");
            }
            Err(status) => {
                assert!(c.body.len() <= max, "the body grew past its limit");
                return (Err(status), c.body, used);
            }
        }
    }
    (Ok(false), c.body, used)
}

/// What must hold for any bytes where a chunked body is expected, with `max` as the largest
/// body the server takes.
pub fn any_chunked_bytes(rng: &mut Rng, wire: &[u8], max: usize) {
    fuzzkit::input(wire);
    let (whole, body, used) = feed(&[wire], max);
    // However the network cuts it up, the outcome is the same.
    let (cut, cut_body, cut_used) = feed(&pieces(rng, wire), max);
    assert_eq!((&whole, &body), (&cut, &cut_body), "the outcome depends on how the bytes arrived");
    match whole {
        Ok(true) => {
            DECODED.fetch_add(1, Ordering::Relaxed);
            assert_eq!(used, cut_used);
            assert_eq!(Some((body.clone(), used)), dechunk(wire, max), "the decoder accepted a body a strict decoder refuses or reads differently");
            // Written out again as one chunk, it is the same body and nothing more.
            let mut again = format!("{:x}\r\n", body.len()).into_bytes();
            if !body.is_empty() {
                again.extend_from_slice(&body);
                again.extend_from_slice(b"\r\n0\r\n");
            }
            again.extend_from_slice(b"\r\n");
            assert_eq!(feed(&[&again], max), (Ok(true), body, again.len()));
        }
        Ok(false) => assert_eq!(used, wire.len()),
        Err(status) => assert!(matches!(status, 400 | 413), "{status}"),
    }
}

#[test]
fn fuzz_chunked_bodies() {
    fuzzkit::run("fuzz_chunked_bodies", 150_000, |rng| {
        let wire = a_chunked_body(rng);
        let max = *pick(rng, &[&0usize, &1, &7, &64, &1000, &1000]);
        any_chunked_bytes(rng, &wire, max);
    });
    let decoded = DECODED.load(Ordering::Relaxed);
    assert!(decoded * 20 >= fuzzkit::cases(150_000), "only {decoded} bodies decoded to their end: the generator no longer reaches the properties");
}

// ---------------------------------------------------------------- what once broke a property

fn status_of(head: &str) -> Option<u16> {
    http::parse_head(head.as_bytes()).err()
}

/// A form feed is whitespace to some readers and not to others. Around a header value it was
/// trimmed away, so `Transfer-Encoding: \x0cchunked` was read as chunked: a proxy that does
/// not know that coding and forwards the request reads the body as the next request.
#[test]
fn a_form_feed_around_a_header_value_is_refused() {
    for value in ["\x0cchunked", "chunked\x0c", "\x0c chunked", "chunked \x0c"] {
        assert_eq!(status_of(&format!("POST / HTTP/1.1\r\nhost: x\r\ntransfer-encoding: {value}\r\n\r\n")), Some(400), "{value:?}");
    }
    for value in ["\x0c5", "5\x0c", "\x0c", "5 \x0c"] {
        assert_eq!(status_of(&format!("POST / HTTP/1.1\r\nhost: x\r\ncontent-length: {value}\r\n\r\n")), Some(400), "{value:?}");
    }
    assert_eq!(status_of("GET / HTTP/1.1\r\nhost: \x0cx\r\n\r\n"), Some(400));
    // Spaces and tabs around a value are optional whitespace, as before.
    let h = http::parse_head(b"POST / HTTP/1.1\r\nhost:\t x \t\r\ncontent-length: \t5 \r\n\r\n").ok().unwrap();
    assert_eq!((h.req.header("host"), h.framing), (Some("x"), Framing::Length(5)));
}

#[test]
fn the_first_empty_line_wins_at_every_word_and_read_boundary() {
    for pad in 0..24 {
        for suffix in [b"\n\n".as_slice(), b"\n\r\n"] {
            let mut raw = vec![b'x'; pad];
            // A vertical tab just after LF can also be marked by a word subtraction.
            raw.extend_from_slice(b"\n\x0b\n\rX");
            raw.extend_from_slice(suffix);
            let end = raw.len();
            raw.extend_from_slice(b"GET /next HTTP/1.1\r\nHost: x\r\n\r\n");
            for cut in 0..end {
                assert_eq!(http::head_end(&raw[..cut], 0), None);
                assert_eq!(http::head_end(&raw, cut), Some(end));
            }
        }
    }
}
