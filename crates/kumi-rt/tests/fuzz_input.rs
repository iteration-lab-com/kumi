//! Fuzz target: query strings and forms, a script's input fields, cookies, and the session
//! cookie (`http.rs`).
//!
//! What must hold:
//!
//! 1. Nothing panics on any query string, form body, cookie header or session cookie.
//! 2. Pairs written in any spelling a browser may use (`%XX` in either case, `+` for a space)
//!    read as exactly those pairs, and a query string or form never becomes more than 1,000
//!    of them.
//! 3. Text a script receives never holds a zero byte or another control character except tab,
//!    line feed and carriage return, wherever it came from.
//! 4. A session cookie yields an actor only if it is, byte for byte, a cookie this server
//!    signed, and then it yields the actor it was signed for. Every byte flipped, every
//!    truncation, every extension, a signature moved from another cookie: no actor.
//!
//! The named tests at the end are the inputs that once broke a property.
mod fuzzkit;

use fuzzkit::{below, mutate, noise, one_in, pick};
use kumi_rt::http::{self, Fields, MAX_PAIRS, Req, SESSION_COOKIE};
use kumi_rt::run::{Actor, Rng};

const SECRET: &str = "a-secret-of-at-least-16-characters";
const NOW: i64 = 1_800_000_000_000;

fn a_text(rng: &mut Rng, max: usize) -> String {
    (0..below(rng, max + 1))
        .map(|_| match below(rng, 8) {
            0 => *pick(rng, &[&'&', &'=', &'+', &'%', &' ', &';', &'#', &'?', &'/', &'"', &'\'', &'<']),
            1 => *pick(rng, &[&'\0', &'\n', &'\r', &'\t', &'\u{1b}', &'\u{7f}', &'\u{e9}', &'\u{1f600}', &'\u{fffd}']),
            _ => (b' ' + below(rng, 95) as u8) as char,
        })
        .collect()
}

/// Text as a browser may write it into a query string or a form body.
fn encode(rng: &mut Rng, text: &str, out: &mut String) {
    for b in text.bytes() {
        let plain = b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~' | b'*');
        if b == b' ' && one_in(rng, 2) {
            out.push('+');
        } else if plain && !one_in(rng, 8) {
            out.push(b as char);
        } else if one_in(rng, 2) {
            out.push_str(&format!("%{b:02X}"));
        } else {
            out.push_str(&format!("%{b:02x}"));
        }
    }
}

#[test]
fn fuzz_pairs_in_every_spelling() {
    fuzzkit::run("fuzz_pairs_in_every_spelling", 60_000, |rng| {
        // A pair with an empty name and an empty value is the empty piece between two `&`,
        // which is no pair: names here are not empty.
        let want: Vec<(String, String)> = (0..below(rng, 6)).map(|_| (format!("k{}", a_text(rng, 6)), a_text(rng, 10))).collect();
        let mut wire = String::new();
        for (i, (k, v)) in want.iter().enumerate() {
            if i > 0 {
                wire.push('&');
            }
            // Empty pieces are skipped: `a=1&&b=2`.
            if one_in(rng, 10) {
                wire.push('&');
            }
            encode(rng, k, &mut wire);
            if !v.is_empty() || one_in(rng, 2) {
                wire.push('=');
                encode(rng, v, &mut wire);
            }
        }
        fuzzkit::input(wire.as_bytes());
        assert_eq!(http::pairs(&wire).as_ref(), Ok(&want), "pairs do not read as themselves");
        assert_eq!(http::parse_pairs(&wire), want);
    });
}

/// A second decoder: `%` and two hexadecimal digits is a byte, `+` is a space, everything
/// else is itself.
fn decode(text: &str) -> String {
    let hex = |c: Option<&u8>| c.and_then(|c| (*c as char).to_digit(16)).map(|d| d as u8);
    let (b, mut out, mut i) = (text.as_bytes(), Vec::new(), 0);
    while i < b.len() {
        match (b[i], hex(b.get(i + 1)), hex(b.get(i + 2))) {
            (b'%', Some(high), Some(low)) => {
                out.push(high * 16 + low);
                i += 2;
            }
            (b'+', ..) => out.push(b' '),
            (c, ..) => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[test]
fn fuzz_pairs_and_fields_from_hostile_text() {
    #[rustfmt::skip]
    const PIECES: &[&str] = &[
        "a", "b", "id", "name", "n", "ok", "=", "=", "&", "&", "%", "%%", "%4", "%41", "%zz", "%+1", "%+a", "%-1", "% 1", "%0", "%00", "%0a", "%0D", "%1f", "%7f", "%80", "%c3%a9", "%C3", "%ff", "%ed%a0%80",
        "+", " ", "1", "-1", "9223372036854775807", "9223372036854775808", " 7 ", "true", "on", "off", "0", "TRUE", "\u{e9}", "\0", "\n", ";", "#", "?", "a[]", "a.b", "\u{a0}7",
    ];
    fuzzkit::run("fuzz_pairs_and_fields_from_hostile_text", 100_000, |rng| {
        let text = |rng: &mut Rng| -> String {
            let mut bytes: Vec<u8> = if one_in(rng, 5) { noise(rng, 30) } else { (0..below(rng, 12)).flat_map(|_| pick(rng, PIECES).bytes()).collect() };
            if one_in(rng, 4) {
                mutate(rng, &mut bytes);
            }
            String::from_utf8_lossy(&bytes).into_owned()
        };
        let (query, body) = (text(rng), text(rng));
        fuzzkit::input(format!("{query}\n{body}").as_bytes());
        assert_eq!(http::url_decode(&query), decode(&query), "an escape was read another way than a strict reader reads it");
        if let Ok(pairs) = http::pairs(&query) {
            assert!(pairs.len() <= MAX_PAIRS);
            assert_eq!(pairs, http::parse_pairs(&query));
        }
        // The same text as the query string and the form body of a request.
        let mut req = Req::test("POST", "/x", &body);
        req.query = query.clone();
        req.headers = vec![("content-type".into(), "application/x-www-form-urlencoded".into())];
        if one_in(rng, 3) {
            req.params.push(("id", query.clone()));
        }
        let Ok(fields) = Fields::from_req(&req) else { return };
        for name in ["a", "b", "id", "name", "n", "ok", "missing", ""] {
            let _ = fields.int(name);
            let _ = fields.bool(name);
            if let Ok(Some(text)) = fields.text(name) {
                assert!(!text.is_empty(), "an empty form field is an absent one");
                assert!(!text.bytes().any(|b| b < 0x20 && !matches!(b, b'\t' | b'\n' | b'\r')), "text input {text:?} holds a control character");
            }
        }
    });
}

#[test]
fn a_query_string_or_form_never_becomes_more_than_a_thousand_fields() {
    fuzzkit::run("a_query_string_or_form_never_becomes_more_than_a_thousand_fields", 300, |rng| {
        let n = MAX_PAIRS - 3 + below(rng, 7);
        let piece = *pick(rng, &[&"a", &"a=1", &"%41=%42", &"=", &"x=&"]);
        let text = vec![piece; n].join("&");
        fuzzkit::input(&text.as_bytes()[..40]);
        let count = text.split('&').filter(|p| !p.is_empty()).count();
        assert_eq!(http::pairs(&text).is_ok(), count <= MAX_PAIRS);
        assert_eq!(http::parse_pairs(&text).len(), count.min(MAX_PAIRS));
    });
}

// ---------------------------------------------------------------- cookies and sessions

fn an_actor(rng: &mut Rng) -> Actor {
    let id = *pick(rng, &[&1i64, &7, &42, &-1, &0, &i64::MAX, &1_000_000]);
    let role = *pick(rng, &[&"user", &"admin", &"billing.admin.eu", &"a.1", &"1", &"", &"user.9999999999999", &"x-y_z", &"7.admin"]);
    Actor::new(id, role)
}

/// The actor a request's cookies name, as the server works it out.
fn actor_of(req: &Req, now: i64) -> Option<Actor> {
    req.cookie(SESSION_COOKIE).and_then(|c| http::read_session(SECRET, c, now))
}

fn with_cookies(headers: &[String]) -> Req {
    let mut req = Req::test("GET", "/", "");
    req.headers = headers.iter().map(|h| ("cookie".to_string(), h.clone())).collect();
    req
}

#[test]
fn fuzz_session_cookies() {
    fuzzkit::run("fuzz_session_cookies", 40_000, |rng| {
        let actor = an_actor(rng);
        let signed_at = NOW - below(rng, 40) as i64 * 86_400_000;
        let cookie = http::sign_session(SECRET, &actor, signed_at);
        fuzzkit::input(cookie.as_bytes());
        // As signed, it names its actor until its 30 days are over, and never afterwards.
        let fresh = signed_at + 30 * 86_400_000 >= NOW;
        assert_eq!(http::read_session(SECRET, &cookie, NOW), fresh.then(|| actor.clone()));
        assert_eq!(http::read_session("another-secret-of-16-chars", &cookie, NOW), None);
        // Changed in any way, it names nobody.
        let other = http::sign_session(SECRET, &an_actor(rng), NOW);
        let (body, sig) = cookie.rsplit_once('.').unwrap();
        let (other_body, other_sig) = other.rsplit_once('.').unwrap();
        let mut bytes = cookie.clone().into_bytes();
        let forged: String = match below(rng, 12) {
            0 => format!("{body}.{other_sig}"),
            1 => format!("{other_body}.{sig}"),
            2 => format!("{body}.{}", sig.to_ascii_uppercase()),
            3 => format!("{}{body}.{sig}", pick(rng, &["0", "+", "-", " ", "1"])),
            4 => {
                // A later end time, or another id or role, under the old signature.
                let (id_role, exp) = body.rsplit_once('.').unwrap();
                let exp = exp.parse::<i64>().unwrap() + 1 + below(rng, 1 << 40) as i64;
                if one_in(rng, 2) { format!("{id_role}.{exp}.{sig}") } else { format!("8.admin.{exp}.{sig}") }
            }
            5 => cookie[..below(rng, cookie.len())].to_string(),
            6 => format!("{cookie}{}", String::from_utf8_lossy(&noise(rng, 6))),
            7 => format!("{body}.{sig}.{sig}"),
            8 => body.to_string(),
            9 => format!("{body}."),
            _ => {
                mutate(rng, &mut bytes);
                String::from_utf8_lossy(&bytes).into_owned()
            }
        };
        fuzzkit::input(forged.as_bytes());
        if forged != cookie && forged != other {
            assert_eq!(http::read_session(SECRET, &forged, NOW), None, "a cookie the server did not sign names an actor");
            assert_eq!(http::read_session(SECRET, &forged, i64::MIN), None, "a cookie the server did not sign names an actor");
        }
        // In a request: the first cookie of that name is the one that counts, and only as signed.
        let mut jar: Vec<String> = Vec::new();
        for _ in 0..below(rng, 4) {
            jar.push(match below(rng, 5) {
                0 => format!("{SESSION_COOKIE}={forged}"),
                1 => format!("{SESSION_COOKIE}={cookie}"),
                2 => format!("x{SESSION_COOKIE}={cookie}"),
                3 => format!("theme=dark; {SESSION_COOKIE} ={cookie}"),
                _ => String::from_utf8_lossy(&noise(rng, 10)).into_owned(),
            });
        }
        let sep = *pick(rng, &[&"; ", &";", &" ; ", &";  "]);
        let headers = if one_in(rng, 2) { vec![jar.join(sep)] } else { jar.clone() };
        let req = with_cookies(&headers);
        if let Some(found) = actor_of(&req, NOW) {
            let named = req.cookie(SESSION_COOKIE).unwrap();
            assert!(named == cookie || named == other, "a cookie the server did not sign names an actor: {named:?}");
            assert_eq!(found, http::read_session(SECRET, named, NOW).unwrap());
        }
    });
}

/// Every single byte of a signed cookie, replaced by every other value: no actor. And every
/// truncation and every one-byte extension.
#[test]
fn every_byte_of_a_session_cookie_is_signed() {
    for actor in [Actor::new(7, "admin"), Actor::new(1, "billing.admin.eu"), Actor::new(-3, ""), Actor::new(i64::MAX, "a.1")] {
        let cookie = http::sign_session(SECRET, &actor, NOW);
        assert_eq!(http::read_session(SECRET, &cookie, NOW), Some(actor.clone()));
        let bytes = cookie.as_bytes();
        for at in 0..bytes.len() {
            for value in 0..=255u8 {
                if value == bytes[at] {
                    continue;
                }
                let mut changed = bytes.to_vec();
                changed[at] = value;
                // A cookie arrives as header text: what is not UTF-8 arrives with replacement characters.
                let changed = String::from_utf8_lossy(&changed);
                assert_eq!(http::read_session(SECRET, &changed, NOW), None, "byte {at} set to {value:#04x}");
            }
            assert_eq!(http::read_session(SECRET, &cookie[..at], NOW), None, "cut at {at}");
        }
        for value in 0..=127u8 {
            assert_eq!(http::read_session(SECRET, &format!("{cookie}{}", value as char), NOW), None);
            assert_eq!(http::read_session(SECRET, &format!("{}{cookie}", value as char), NOW), None);
        }
    }
}

#[test]
fn a_session_cookie_cannot_be_read_as_another_actor() {
    // The id ends at the first dot and the end time starts at the last, so however a role is
    // spelled, the signed text has one reading, and two actors never sign to the same text.
    let mut seen = std::collections::HashMap::new();
    for id in [0i64, 1, 7, 71, -1] {
        for role in ["", "1", "7", "admin", "1.admin", "7.1", "a.b.c", ".", "..", "1.", ".1"] {
            let cookie = http::sign_session(SECRET, &Actor::new(id, role), NOW);
            let body = cookie.rsplit_once('.').unwrap().0.to_string();
            assert_eq!(http::read_session(SECRET, &cookie, NOW), Some(Actor::new(id, role)));
            assert_eq!(seen.insert(body, (id, role)), None, "two actors sign to the same text");
        }
    }
}

// ---------------------------------------------------------------- what once broke a property

/// `%` is followed by two hexadecimal digits. A plus sign passed for the first, so `%+a` was
/// a line feed and `%+0` a zero byte: a second spelling of a control character, which a
/// filter in front of the app that looks for `%0a` does not see.
#[test]
fn a_percent_escape_is_two_hex_digits() {
    for (text, want) in
        [("%+a", "% a"), ("%+0", "% 0"), ("a%+9b", "a% 9b"), ("%-1", "%-1"), ("% 1", "% 1"), ("%4", "%4"), ("%", "%"), ("%zz", "%zz"), ("%%41", "%A")]
    {
        assert_eq!(http::url_decode(text), want, "{text}");
    }
    assert_eq!(http::url_decode("%41%0a%C3%a9+%2B"), "A\n\u{e9} +");
    assert_eq!(http::pairs("a=%+a").unwrap(), vec![("a".to_string(), "% a".to_string())]);
}
