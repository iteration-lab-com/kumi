//! Readers that took what they should refuse (the open notes of the fourth review,
//! 2026-12-05). Each test failed on the reader as it was.
//!
//!   cargo test -p kumi-rt --test strict_review
use kumi_rt::http::parse_head;

/// A header value with bytes that are not UTF-8 was read with U+FFFD in their place: text
/// the sender never sent. Everywhere else such bytes are refused (paths, query strings,
/// forms, JSON), and here they are now too.
#[test]
fn a_header_value_that_is_not_utf8_is_refused() {
    let head = |value: &[u8]| {
        let mut h = b"GET / HTTP/1.1\r\nhost: x\r\nx-note: ".to_vec();
        h.extend_from_slice(value);
        h.extend_from_slice(b"\r\n\r\n");
        h
    };
    // Latin-1, a lone byte, a sequence cut short, an overlong form, half a surrogate pair.
    for value in [&b"caf\xe9"[..], b"\xff", b"\xc3", b"ok \xf0\x9f\x98", b"\xc0\xaf", b"\xed\xa0\x80", b"a\x80b"] {
        match parse_head(&head(value)) {
            Err(status) => assert_eq!(status, 400, "{value:?}"),
            Ok(h) => panic!("{value:?} was read as {:?}", h.req.header("x-note")),
        }
    }
    // Text that is UTF-8 is read as it was sent.
    let h = parse_head(&head("caf\u{e9} \u{2713} \u{1f600}".as_bytes())).ok().unwrap();
    assert_eq!(h.req.header("x-note"), Some("caf\u{e9} \u{2713} \u{1f600}"));
}

/// The JSON reader took three things JSON does not allow: a number with a leading zero, a
/// number that ends in a dot (or begins its fraction or exponent with nothing), and a
/// control character written out inside a string. A strict reader refuses each, so a body
/// that one reader in front takes and this one refuses, or the other way round, is a body
/// two programs disagree about. RFC 8259's grammar is the whole of what is read now.
#[test]
fn the_json_reader_takes_what_the_grammar_allows_and_nothing_else() {
    use kumi_rt::json::{Json, parse};
    for text in [
        // A leading zero.
        "007",
        "-01",
        "00",
        "[01]",
        "{\"n\":010}",
        "-00.5",
        "01e2",
        // A fraction or an exponent with no digits, a dot with nothing before it.
        "1.",
        "-1.",
        "1.e5",
        "1.E5",
        "-.5",
        "0.",
        "1e",
        "1e+",
        "1E-",
        "2.e",
        "1.2.3",
        "1e2e3",
        "1e2.5",
        "--1",
        "-",
        "1-",
        "1+1",
        // A control character written out inside a string, every one of them, also in a key.
        "\"a\u{1}b\"",
        "\"\ttab\"",
        "\"line\nbreak\"",
        "\"\r\"",
        "\"\u{0}\"",
        "\"\u{1f}\"",
        "{\"a\nb\":1}",
    ] {
        assert!(parse(text).is_err(), "{text:?} was read as {:?}", parse(text));
    }
    for byte in 0u8..0x20 {
        let text = format!("\"x{}y\"", byte as char);
        assert!(parse(&text).is_err(), "a string with the raw byte {byte:#04x} was read");
    }
    // What the grammar allows is read as before.
    for (text, want) in [
        ("0", Json::Int(0)),
        ("-0", Json::Int(0)),
        ("10", Json::Int(10)),
        ("-9223372036854775808", Json::Int(i64::MIN)),
        ("0.5", Json::Float(0.5)),
        ("-0.0", Json::Float(-0.0)),
        ("1e2", Json::Float(100.0)),
        ("1E+2", Json::Float(100.0)),
        ("12.5e-1", Json::Float(1.25)),
        ("0e0", Json::Float(0.0)),
        ("\"a\\u0001b\\tc\\n\"", Json::Str("a\u{1}b\tc\n".into())),
        ("\"\u{7f}\u{80}\u{2028}\"", Json::Str("\u{7f}\u{80}\u{2028}".into())),
        (" [ 1 , 2 ] ", Json::Arr(vec![Json::Int(1), Json::Int(2)])),
    ] {
        assert_eq!(parse(text), Ok(want), "{text:?}");
    }
    // White space between values is the four characters of the grammar; in a string they
    // are escaped. What the runtime's own writer makes is read back.
    let written = Json::Obj(vec![("k\n".into(), Json::Str("a\tb\u{0}\u{1f}".into())), ("n".into(), Json::Float(1.0))]).to_text();
    assert_eq!(parse(&written).map(|j| j.to_text()), Ok(written));
}
