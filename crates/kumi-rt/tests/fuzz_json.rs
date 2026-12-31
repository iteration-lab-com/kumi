//! Fuzz target: the JSON reader and writer (`json.rs`), and a JSON request body as a script's
//! input fields read it.
//!
//! What must hold:
//!
//! 1. Nothing panics on any text, and nesting is bounded: a body of a megabyte of `[` is an
//!    error, not a stack overflow.
//! 2. A value written in any of the spellings JSON allows (escapes of every kind, surrogate
//!    pairs, white space, exponents) reads as exactly that value.
//! 3. Whatever the reader accepts, written out and read again, is the same value, and the
//!    writer's own output is stable.
//! 4. Text is never made up: bytes that are not UTF-8 and half a surrogate pair are refused,
//!    not replaced by something else.
//!
//! The named tests at the end are the inputs that once broke a property, and the places where
//! the reader takes more than JSON allows.
mod fuzzkit;

use fuzzkit::{below, mutate, noise, one_in, pick};
use kumi_rt::http::{Fields, Req};
use kumi_rt::json::{self, Json};
use kumi_rt::run::Rng;

/// The deepest nesting the reader takes: a value inside 64 arrays or objects.
const MAX_DEPTH: usize = 64;

fn a_char(rng: &mut Rng) -> char {
    match below(rng, 10) {
        0 => *pick(rng, &[&'"', &'\\', &'/', &'\n', &'\r', &'\t', &'\u{8}', &'\u{c}', &'\0', &'\u{1f}', &'\u{7f}']),
        1 => *pick(rng, &[&'\u{e9}', &'\u{fffd}', &'\u{ffff}', &'\u{d7ff}', &'\u{e000}', &'\u{2028}', &'\u{feff}', &'\u{10000}', &'\u{1f600}', &'\u{10ffff}']),
        2 => char::from_u32(rng.next() as u32 % 0x11_0000).unwrap_or('\u{fffd}'),
        _ => (b' ' + below(rng, 95) as u8) as char,
    }
}

fn a_string(rng: &mut Rng) -> String {
    (0..below(rng, 12)).map(|_| a_char(rng)).collect()
}

fn a_value(rng: &mut Rng, depth: usize) -> Json {
    match below(rng, if depth > 5 { 6 } else { 9 }) {
        0 => Json::Null,
        1 => Json::Bool(one_in(rng, 2)),
        2 => Json::Int(*pick(rng, &[&0, &1, &-1, &i64::MAX, &i64::MIN, &42, &1_000_000])),
        3 => Json::Int(rng.next() as i64 >> below(rng, 64)),
        4 => Json::Float(loop {
            let f = match below(rng, 3) {
                0 => f64::from_bits(rng.next()),
                1 => (rng.next() as i64 >> 40) as f64 / 1000.0,
                _ => *pick(rng, &[&0.5, &-0.0, &1e300, &1e-300, &f64::MAX, &f64::MIN_POSITIVE, &5e-324, &1.0, &0.1]),
            };
            if f.is_finite() {
                break f;
            }
        }),
        5 => Json::Str(a_string(rng)),
        6 | 7 => Json::Arr((0..below(rng, 4)).map(|_| a_value(rng, depth + 1)).collect()),
        _ => Json::Obj((0..below(rng, 4)).map(|_| (a_string(rng), a_value(rng, depth + 1))).collect()),
    }
}

fn space(rng: &mut Rng, out: &mut String) {
    if one_in(rng, 4) {
        for _ in 0..1 + below(rng, 3) {
            out.push(*pick(rng, &[&' ', &'\n', &'\r', &'\t']));
        }
    }
}

/// A string in one of the spellings JSON allows for it.
fn spell_string(rng: &mut Rng, s: &str, out: &mut String) {
    out.push('"');
    for c in s.chars() {
        let escape = (c as u32) < 0x20 || c == '"' || c == '\\' || one_in(rng, 4);
        if !escape {
            out.push(c);
            continue;
        }
        let short = match c {
            '"' => Some("\\\""),
            '\\' => Some("\\\\"),
            '/' => Some("\\/"),
            '\n' => Some("\\n"),
            '\r' => Some("\\r"),
            '\t' => Some("\\t"),
            '\u{8}' => Some("\\b"),
            '\u{c}' => Some("\\f"),
            _ => None,
        };
        match short {
            Some(short) if !one_in(rng, 3) => out.push_str(short),
            _ => {
                let upper = one_in(rng, 2);
                for unit in c.encode_utf16(&mut [0; 2]) {
                    out.push_str(&if upper { format!("\\u{unit:04X}") } else { format!("\\u{unit:04x}") });
                }
            }
        }
    }
    out.push('"');
}

/// A value in one of the spellings JSON allows for it.
fn spell(rng: &mut Rng, v: &Json, out: &mut String) {
    match v {
        Json::Null => out.push_str("null"),
        Json::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Json::Int(n) => out.push_str(&n.to_string()),
        Json::Float(f) => match below(rng, 3) {
            0 => out.push_str(&format!("{f:e}")),
            1 => out.push_str(&format!("{f:E}").replace("E", "E+").replace("E+-", "E-")),
            _ => out.push_str(&format!("{f:?}")),
        },
        Json::Str(s) => spell_string(rng, s, out),
        Json::Arr(a) => {
            out.push('[');
            for (i, v) in a.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                space(rng, out);
                spell(rng, v, out);
                space(rng, out);
            }
            space(rng, out);
            out.push(']');
        }
        Json::Obj(kv) => {
            out.push('{');
            for (i, (k, v)) in kv.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                space(rng, out);
                spell_string(rng, k, out);
                space(rng, out);
                out.push(':');
                space(rng, out);
                spell(rng, v, out);
            }
            space(rng, out);
            out.push('}');
        }
    }
}

/// A value read back from its own text is the same value, and writes the same text.
fn assert_round_trip(v: &Json) {
    let text = v.to_text();
    let back = json::parse(&text).unwrap_or_else(|e| panic!("the writer's own output is refused ({e}): {text}"));
    assert_eq!(&back, v, "written and read again it is another value: {text}");
    assert_eq!(back.to_text(), text);
}

#[test]
fn fuzz_json_values_in_every_spelling() {
    fuzzkit::run("fuzz_json_values_in_every_spelling", 60_000, |rng| {
        let v = a_value(rng, 0);
        let mut text = String::new();
        space(rng, &mut text);
        spell(rng, &v, &mut text);
        space(rng, &mut text);
        fuzzkit::input(text.as_bytes());
        assert!(is_json(&text), "the test's own grammar refuses a spelling the test wrote");
        assert_eq!(json::parse(&text).as_ref(), Ok(&v), "a value does not read as itself");
        assert_round_trip(&v);
    });
}

#[test]
fn fuzz_json_from_hostile_text() {
    #[rustfmt::skip]
    const PIECES: &[&str] = &[
        "{", "}", "[", "]", ",", ":", "\"", "\\", "\\u", "\\ud800", "\\udc00", "\\ud83d\\ude00", "\\u0000", "\\u+041", "\\u 041", "\\x41", "\\'", "null", "true", "false", "nul", "tru", "NaN", "Infinity",
        "-Infinity", "-", "+1", "01", "1.", ".5", "1e", "1e999", "-1e999", "1e-999", "1E+5", "0x10", "9223372036854775807", "9223372036854775808", "-9223372036854775808", "1_000", "'a'", "//", "/**/",
        "\u{feff}", "\0", "\u{2028}", " ", "\n", "\"a\":1", "\"a\"", "\"\\", "a", "\u{e9}", "1", "0", "-0", "0.0", "1e5",
    ];
    fuzzkit::run("fuzz_json_from_hostile_text", 150_000, |rng| {
        let mut bytes = match below(rng, 3) {
            0 => {
                let (value, mut text) = (a_value(rng, 0), String::new());
                spell(rng, &value, &mut text);
                text.into_bytes()
            }
            1 => (0..below(rng, 14)).flat_map(|_| pick(rng, PIECES).bytes()).collect(),
            _ => noise(rng, 40),
        };
        for _ in 0..below(rng, 4) {
            mutate(rng, &mut bytes);
        }
        any_json_bytes(&bytes);
    });
}

/// What must hold for any bytes where JSON is expected. Also the entry point of the
/// coverage-guided target in `fuzz/`.
/// Whether some object of the value names a key twice: the plain way, key against key.
fn names_a_key_twice(v: &Json) -> bool {
    match v {
        Json::Obj(kv) => {
            kv.iter().enumerate().any(|(i, (k, _))| kv[..i].iter().any(|(earlier, _)| earlier == k)) || kv.iter().any(|(_, v)| names_a_key_twice(v))
        }
        Json::Arr(items) => items.iter().any(names_a_key_twice),
        _ => false,
    }
}

/// A second opinion on what JSON is: RFC 8259's grammar, written down as plainly as it
/// can be, with no values built. Where it ends after one value, or `None` when the text at
/// `i` is no value. It knows no limits (nesting, the size of a number): the reader may
/// refuse what this takes, never the other way round.
fn grammar(b: &[u8], mut i: usize) -> Option<usize> {
    let ws = |mut i: usize| {
        while matches!(b.get(i), Some(b' ' | b'\n' | b'\r' | b'\t')) {
            i += 1;
        }
        i
    };
    let digits = |mut i: usize| {
        let from = i;
        while b.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1;
        }
        (i > from).then_some(i)
    };
    let string = |mut i: usize| -> Option<usize> {
        if b.get(i) != Some(&b'"') {
            return None;
        }
        i += 1;
        loop {
            match *b.get(i)? {
                b'"' => return Some(i + 1),
                b'\\' => match *b.get(i + 1)? {
                    b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't' => i += 2,
                    b'u' if b.get(i + 2..i + 6).is_some_and(|h| h.iter().all(u8::is_ascii_hexdigit)) => i += 6,
                    _ => return None,
                },
                c if c < 0x20 => return None,
                _ => i += 1,
            }
        }
    };
    match *b.get(i)? {
        b'{' | b'[' => {
            let (object, close) = (b[i] == b'{', if b[i] == b'{' { b'}' } else { b']' });
            i = ws(i + 1);
            if b.get(i) == Some(&close) {
                return Some(i + 1);
            }
            loop {
                if object {
                    i = ws(string(i)?);
                    if b.get(i) != Some(&b':') {
                        return None;
                    }
                    i = ws(i + 1);
                }
                i = ws(grammar(b, i)?);
                match *b.get(i)? {
                    b',' => i = ws(i + 1),
                    c if c == close => return Some(i + 1),
                    _ => return None,
                }
            }
        }
        b'"' => string(i),
        b't' => b[i..].starts_with(b"true").then_some(i + 4),
        b'f' => b[i..].starts_with(b"false").then_some(i + 5),
        b'n' => b[i..].starts_with(b"null").then_some(i + 4),
        b'-' | b'0'..=b'9' => {
            if b[i] == b'-' {
                i += 1;
            }
            i = if b.get(i) == Some(&b'0') { i + 1 } else { digits(i)? };
            if b.get(i) == Some(&b'.') {
                i = digits(i + 1)?;
            }
            if matches!(b.get(i), Some(b'e' | b'E')) {
                i += 1;
                if matches!(b.get(i), Some(b'+' | b'-')) {
                    i += 1;
                }
                i = digits(i)?;
            }
            Some(i)
        }
        _ => None,
    }
}

/// Whether `text` is one JSON value with nothing but white space around it, by `grammar`.
fn is_json(text: &str) -> bool {
    let b = text.as_bytes();
    let space = |i: usize| b[i..].iter().take_while(|c| matches!(c, b' ' | b'\n' | b'\r' | b'\t')).count();
    let start = space(0);
    grammar(b, start).is_some_and(|end| end + space(end) == b.len())
}

pub fn any_json_bytes(bytes: &[u8]) {
    fuzzkit::input(bytes);
    // As the body of a request: bytes that are not UTF-8 never become input.
    let mut req = Req::test("POST", "/x", "");
    req.body = bytes.to_vec();
    let fields = Fields::from_req(&req);
    let Ok(text) = std::str::from_utf8(bytes) else {
        assert!(bytes.is_empty() || fields.is_err(), "a body that is not UTF-8 was read");
        return;
    };
    match json::parse(text) {
        Ok(v) => {
            assert!(is_json(text), "the reader took text that JSON's grammar does not allow");
            assert_round_trip(&v);
            assert_eq!(fields.is_ok(), matches!(v, Json::Obj(_)) && !names_a_key_twice(&v), "only a JSON object that names no key twice is a request body");
            // No text in it was made up: a replacement character is only there if the input had one.
            assert!(
                text.contains('\u{fffd}') || text.to_ascii_lowercase().contains("\\ufffd") || !v.to_text().contains('\u{fffd}'),
                "the reader invented a character"
            );
        }
        Err(why) => {
            assert!(!why.is_empty());
            assert!(bytes.is_empty() || fields.is_err());
        }
    }
}

#[test]
fn fuzz_json_nesting() {
    fuzzkit::run("fuzz_json_nesting", 600, |rng| {
        // A tower of arrays and objects, sometimes far deeper than any stack.
        let depth = match below(rng, 40) {
            0 => 100_000 + below(rng, 100_000),
            1..=13 => below(rng, MAX_DEPTH + 1),
            14..=26 => MAX_DEPTH + 1 + below(rng, 4),
            _ => 200 + below(rng, 2000),
        };
        let mut text = String::new();
        let mut closers = Vec::new();
        for _ in 0..depth {
            if one_in(rng, 2) {
                text.push('[');
                closers.push("]");
            } else {
                text.push_str("{\"a\":");
                closers.push("}");
            }
        }
        text.push('1');
        if !one_in(rng, 4) {
            closers.reverse();
            text.push_str(&closers.concat());
        }
        fuzzkit::input(&text.as_bytes()[..text.len().min(200)]);
        let read = json::parse(&text);
        if depth > MAX_DEPTH {
            assert!(read.is_err(), "nesting {depth} deep was read");
        } else if closers.is_empty() || text.ends_with([']', '}']) || depth == 0 {
            assert!(read.is_ok(), "nesting {depth} deep was refused: {read:?}");
        }
    });
}

// ---------------------------------------------------------------- what once broke a property

fn refused(text: &str) -> bool {
    json::parse(text).is_err()
}

/// Half a surrogate pair used to become U+FFFD, and a high half followed by any other escape
/// became a character made of both: `"\ud800\u0041"` read as U+10041.
#[test]
fn half_a_surrogate_pair_is_refused() {
    for text in [
        r#""\ud800""#,
        r#""\udbff""#,
        r#""\udc00""#,
        r#""\udfff""#,
        r#""\ud800\u0041""#,
        r#""\ud800\ud800""#,
        r#""\udc00\ud800""#,
        r#""a\ud83dz""#,
        r#""\ud83d\n""#,
        r#"{"\ud800":1}"#,
    ] {
        assert!(refused(text), "{text}");
    }
    assert_eq!(json::parse(r#""\ud83d\ude00\uD83D\uDE00""#), Ok(Json::Str("\u{1f600}\u{1f600}".into())));
    assert_eq!(json::parse(r#""\ud7ff\ue000\uffff""#), Ok(Json::Str("\u{d7ff}\u{e000}\u{ffff}".into())));
}

/// `\u` takes four hexadecimal digits. A sign passed for one: `"\u+041"` read as `A`.
#[test]
fn a_unicode_escape_is_four_hex_digits() {
    for text in [r#""\u+041""#, r#""\u-041""#, r#""\u 041""#, r#""\u004""#, r#""\u00g1""#, r#""\u""#, "\"\\u00\u{e9}\"", r#""\U0041""#] {
        assert!(refused(text), "{text}");
    }
    assert_eq!(json::parse(r#""\u0041\u00e9\u00E9""#), Ok(Json::Str("A\u{e9}\u{e9}".into())));
}

/// `1e999` read as infinity, which was then written as `inf`: not JSON. And a float was
/// written the short way, so `1.0` came back as the integer `1` and `1e300` as 301 digits,
/// which the reader refuses as too large for an integer.
#[test]
fn a_number_reads_back_as_the_number_it_was() {
    for text in ["1e999", "-1e999", "1E400", "[1e999]"] {
        assert!(refused(text), "{text}");
    }
    for (value, text) in [(1.0, "1.0"), (1e300, "1e300"), (-0.5, "-0.5"), (1e-7, "1e-7"), (f64::MAX, "1.7976931348623157e308")] {
        assert_eq!(Json::Float(value).to_text(), text);
        assert_eq!(json::parse(text), Ok(Json::Float(value)));
    }
    // A float that is no number cannot come out of the reader. Built in code, it is written as null.
    assert_eq!(Json::Arr(vec![Json::Float(f64::NAN), Json::Float(f64::INFINITY)]).to_text(), "[null,null]");
    // Integers beyond 64-bit signed range fall back to finite f64 (matching RFC 8259 / JSON.parse),
    // while non-finite overflow (e.g. 400 digits) is refused.
    assert!(matches!(json::parse("9223372036854775808"), Ok(Json::Float(f)) if f.is_finite()));
    assert!(matches!(json::parse("-9223372036854775809"), Ok(Json::Float(f)) if f.is_finite()));
    assert!(refused(&"9".repeat(400)));
    assert_eq!(json::parse("-9223372036854775808"), Ok(Json::Int(i64::MIN)));
}

#[test]
fn nesting_is_bounded() {
    let deep = |n: usize| format!("{}1{}", "[".repeat(n), "]".repeat(n));
    assert!(json::parse(&deep(MAX_DEPTH)).is_ok());
    assert!(refused(&deep(MAX_DEPTH + 1)));
    // A megabyte of open brackets is an error, not a stack overflow.
    assert!(refused(&"[".repeat(1 << 20)));
    assert!(refused(&"{\"a\":".repeat(1 << 18)));
}

#[test]
fn a_body_that_is_not_utf8_is_refused() {
    for body in [&b"{\"a\":\"\xff\"}"[..], b"{\"a\":\"\xc3\"}", b"{\"a\":\"\xed\xa0\x80\"}", b"{\"a\":\"\xc0\xaf\"}", b"{\"\xf4\x90\x80\x80\":1}"] {
        let mut req = Req::test("POST", "/x", "");
        req.body = body.to_vec();
        assert!(Fields::from_req(&req).is_err(), "{}", fuzzkit::show(body));
    }
}

/// The reader takes what RFC 8259's grammar allows and nothing else. It used to take a
/// number with a leading zero, a number ending in a dot and a control character written out
/// inside a string; `strict_review.rs` has every such spelling.
#[test]
fn the_reader_takes_nothing_beyond_json() {
    for text in ["007", "1.", "-.5", "1.e5", "\"a\u{1}b\"", "\"tab\there\""] {
        assert!(refused(text), "{text:?}");
    }
    // A key given twice: the reader keeps both, and a lookup finds the first. That one does
    // read as another value than most readers give (they take the last), so a script's
    // input is not read from such an object at all (`input_review.rs`).
    let twice = json::parse(r#"{"role":"user","role":"admin"}"#).unwrap();
    assert_eq!(twice.get("role"), Some(&Json::Str("user".into())));
    assert!(Fields::from_json(r#"{"n":1,"n":2}"#).is_err());
    // What it does not take.
    for text in [
        "",
        " ",
        "+1",
        ".5",
        "-",
        "1e",
        "0x10",
        "NaN",
        "Infinity",
        "'a'",
        "[1,]",
        "{,}",
        "{\"a\"}",
        "[1 2]",
        "nul",
        "1 2",
        "\"a",
        "\"\\x41\"",
        "\u{feff}1",
        "// x\n1",
    ] {
        assert!(refused(text), "{text:?}");
    }
}

#[test]
fn escaping_across_blocks_preserves_unicode_and_control_bytes() {
    for pad in 0..48 {
        for special in (0u8..32).chain(*b"\"\\") {
            let s = format!("{}💧{}more ordinary text", "a".repeat(pad), char::from(special));
            let mut out = String::new();
            json::str_into(&mut out, &s);
            assert!(is_json(&out));
            assert_eq!(json::parse(&out).unwrap(), Json::Str(s));
        }
    }
}
