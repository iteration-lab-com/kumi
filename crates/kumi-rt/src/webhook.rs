//! Incoming webhooks: a script says how the requests it is sent are signed (`[webhook]` in
//! its spec), and the server checks every request's signature over the raw bytes of its body,
//! before the body is parsed and before the script runs. A request that does not carry a
//! right signature is answered `401 unauthorized`, and the script never sees it.
//!
//! The schemes:
//!
//! - `stripe`: the header `Stripe-Signature: t=<unix seconds>,v1=<hex>[,v1=<hex>]`, where
//!   each `v1` is HMAC-SHA-256 of `<t>.<body>` under the endpoint's signing secret. Several
//!   `v1` values are sent while a secret is being rolled; one that matches is enough. Senders
//!   that copied the form under another name for the signature run as this scheme with that
//!   name in `prefix`: TikTok's `TikTok-Signature: t=<unix seconds>,s=<hex>`, signed with the
//!   app's client secret, is `prefix = "s="` (the spec's `scheme = "tiktok"`).
//! - `hmac-sha256`: a header the spec names holds HMAC-SHA-256 of the body, as hex or as
//!   base64, after an optional fixed prefix (`sha256=`). With a timestamp header (Unix
//!   seconds) the signed bytes are `<timestamp>.<body>`.
//! - `token`: a header the spec names holds a shared secret token (after an optional fixed
//!   prefix such as `Bearer `), compared in constant time against the secret env var.
//!
//! With a timestamp, a request older (or newer) than the tolerance is refused: a recorded
//! request cannot be sent again later. The comparison of the signature or token is constant-time.
//! The secret is the value of an environment variable the spec names; the server refuses to
//! start without it, as it does for the secret of an outbound host.
use crate::json::Json;
use crate::sha;
use std::collections::HashMap;
use std::sync::OnceLock;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Scheme {
    Stripe,
    Svix,
    Hmac,
    Token,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Encoding {
    Hex,
    Base64,
}

/// How the requests of one script are signed: what generated code hands over from the spec.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Webhook {
    pub script: &'static str,
    /// The environment variable that holds the signing secret.
    pub secret: &'static str,
    pub scheme: Scheme,
    /// The header that carries the signature, in lower case.
    pub header: &'static str,
    pub encoding: Encoding,
    /// Text in front of the signature in the header (`sha256=`), or empty. For `Stripe`: the
    /// name of a signature entry with its `=` (`s=`); empty is Stripe's own `v1=`.
    pub prefix: &'static str,
    /// For `hmac-sha256`: the header that carries the time of signing, in Unix seconds.
    pub timestamp: Option<&'static str>,
    /// How many seconds a signed time may lie from now, either way. 0: not checked.
    pub tolerance: i64,
}

/// The header of the `stripe` scheme.
pub const STRIPE_HEADER: &str = "stripe-signature";
/// The header of the spec's `tiktok` scheme (`t=<seconds>,s=<hex>`), and the name of its
/// signature entries: it runs as [`Scheme::Stripe`] with this prefix.
pub const TIKTOK_HEADER: &str = "tiktok-signature";
pub const TIKTOK_PREFIX: &str = "s=";
/// The headers of the `svix` (Standard Webhooks / Clerk) scheme.
pub const SVIX_HEADER: &str = "svix-signature";
pub const SVIX_ID_HEADER: &str = "svix-id";
pub const SVIX_TIMESTAMP_HEADER: &str = "svix-timestamp";
/// The tolerance when the spec gives none and the scheme signs a time.
pub const DEFAULT_TOLERANCE: i64 = 300;
/// The longest tolerance a spec may ask for: a day.
pub const MAX_TOLERANCE: i64 = 86_400;
/// The secret generated tests sign with. Never read from the environment, never used by a server.
pub const TEST_SECRET: &str = "whsec_kumi_test_secret";
/// At most this many signatures of one header are tried.
const MAX_SIGNATURES: usize = 8;

/// Why a request was refused. The caller is told which, so that whoever set the webhook up
/// can see what is wrong; none of it says anything about the secret.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Refused {
    /// The signature header is not there.
    NoSignature,
    /// The header is there and cannot be read: not `t=..,v1=..`, not hex, not base64.
    Unreadable,
    /// The scheme signs a time and the request carries none that can be read.
    NoTimestamp,
    /// The signed time is further from now than the tolerance.
    Stale,
    /// No signature in the header is the right one for this body.
    Mismatch,
}

impl Refused {
    pub fn text(self) -> &'static str {
        match self {
            Refused::NoSignature => "the request carries no signature header",
            Refused::Unreadable => "the signature header cannot be read",
            Refused::NoTimestamp => "the request carries no time of signing that can be read",
            Refused::Stale => "the signature's time is too far from now",
            Refused::Mismatch => "the signature does not match the request's body",
        }
    }
}

/// Unix seconds as a sender writes them: 1 to 12 digits, nothing else.
pub fn seconds(text: &str) -> Option<i64> {
    let t = text.trim();
    if t.is_empty() || t.len() > 12 || !t.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    t.parse().ok()
}

/// The bytes of a hex text of even length; at most 64 bytes (a signature is 32).
pub fn hex_decode(text: &str) -> Option<Vec<u8>> {
    let b = text.as_bytes();
    if b.is_empty() || !b.len().is_multiple_of(2) || b.len() > 128 {
        return None;
    }
    let digit = |c: u8| match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        b'A'..=b'F' => Some(c - b'A' + 10),
        _ => None,
    };
    b.chunks(2).map(|p| Some(digit(p[0])? << 4 | digit(p[1])?)).collect()
}

/// The bytes of a base64 text, in the standard or the URL-safe alphabet, with or without
/// its padding; at most 64 bytes.
pub fn base64_decode(text: &str) -> Option<Vec<u8>> {
    let t = text.trim_end_matches('=');
    if t.is_empty() || t.len() > 88 || text.len() - t.len() > 2 || t.len() % 4 == 1 {
        return None;
    }
    let value = |c: u8| match c {
        b'A'..=b'Z' => Some(u32::from(c - b'A')),
        b'a'..=b'z' => Some(u32::from(c - b'a') + 26),
        b'0'..=b'9' => Some(u32::from(c - b'0') + 52),
        b'+' | b'-' => Some(62),
        b'/' | b'_' => Some(63),
        _ => None,
    };
    let mut out = Vec::with_capacity(t.len() * 3 / 4);
    for chunk in t.as_bytes().chunks(4) {
        let mut n = 0u32;
        for (i, c) in chunk.iter().enumerate() {
            n |= value(*c)? << (18 - 6 * i);
        }
        let bytes = [(n >> 16) as u8, (n >> 8) as u8, n as u8];
        out.extend_from_slice(&bytes[..chunk.len() - 1]);
    }
    Some(out)
}

/// `Stripe-Signature`: the time of signing and every `v1` signature, as bytes. Other
/// entries (`v0`, schemes yet to come) are passed over. `None` when there is no time, no
/// `v1`, or one of them cannot be read.
pub fn stripe_header(value: &str) -> Option<(i64, Vec<Vec<u8>>)> {
    timed_header(value, "v1")
}

/// `TikTok-Signature`: the time of signing and every `s` signature, read as
/// [`stripe_header`] reads its `v1`.
pub fn tiktok_header(value: &str) -> Option<(i64, Vec<Vec<u8>>)> {
    timed_header(value, "s")
}

/// A header of `<name>=<value>` entries joined by commas: the time of signing (`t`, once)
/// and every signature named `sig` (hex, 32 bytes; at most eight are kept). Entries with
/// other names are passed over. `None` when there is no time, no signature, an entry
/// without `=`, or a time or signature that cannot be read.
pub fn timed_header(value: &str, sig: &str) -> Option<(i64, Vec<Vec<u8>>)> {
    let (mut time, mut signatures) = (None, Vec::new());
    for part in value.split(',') {
        let (key, text) = part.split_once('=')?;
        match key.trim() {
            "t" if time.is_none() => time = Some(seconds(text)?),
            "t" => return None,
            k if k == sig && signatures.len() < MAX_SIGNATURES => signatures.push(hex_decode(text.trim()).filter(|s| s.len() == 32)?),
            _ => {}
        }
    }
    (!signatures.is_empty()).then_some((time?, signatures))
}

/// The name of the signature entries of a [`Scheme::Stripe`] header: its prefix without the
/// `=`, or Stripe's `v1`.
fn signature_name(w: &Webhook) -> &'static str {
    match w.prefix.strip_suffix('=') {
        Some(name) if !name.is_empty() && name != "t" => name,
        _ => "v1",
    }
}

/// `svix-signature` (Standard Webhooks / Clerk): space-separated `<version>,<base64>` entries.
/// Only `v1` signatures are returned; unknown versions are ignored.
pub fn svix_header(value: &str) -> Option<Vec<Vec<u8>>> {
    let mut signatures = Vec::new();
    for part in value.split_whitespace() {
        let (ver, b64) = part.split_once(',')?;
        if ver == "v1" && signatures.len() < MAX_SIGNATURES {
            signatures.push(base64_decode(b64).filter(|s| s.len() == 32)?);
        }
    }
    (!signatures.is_empty()).then_some(signatures)
}

/// Svix / Standard Webhooks signing secrets start with `whsec_` followed by base64 key bytes.
fn svix_key(secret: &str) -> Vec<u8> {
    if let Some(rest) = secret.strip_prefix("whsec_")
        && let Some(bytes) = base64_decode(rest)
    {
        return bytes;
    }
    secret.as_bytes().to_vec()
}

fn svix_signed_bytes(id: &str, time: i64, body: &[u8]) -> Vec<u8> {
    let mut msg = format!("{id}.{time}.").into_bytes();
    msg.extend_from_slice(body);
    msg
}

fn header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
}

/// The bytes a signature is made over: the body, or `<time>.<body>`.
fn signed_bytes(time: Option<i64>, body: &[u8]) -> Vec<u8> {
    let mut msg = match time {
        Some(t) => format!("{t}.").into_bytes(),
        None => Vec::new(),
    };
    msg.extend_from_slice(body);
    msg
}

/// Decide whether a request is signed as `w` says, with `secret`. `headers` are the
/// request's, `body` its bytes as they arrived, `now_ms` the server's clock.
pub fn check(w: &Webhook, secret: &str, headers: &[(String, String)], body: &[u8], now_ms: i64) -> Result<(), Refused> {
    if w.scheme == Scheme::None {
        return Ok(());
    }
    if secret.is_empty() {
        return Err(Refused::NoSignature);
    }
    let value = match w.scheme {
        Scheme::Svix => header(headers, SVIX_HEADER).or_else(|| header(headers, "webhook-signature")),
        _ => header(headers, w.header),
    }
    .ok_or(Refused::NoSignature)?;
    let (time, signatures, key, msg) = match w.scheme {
        Scheme::Stripe => {
            let (t, s) = timed_header(value, signature_name(w)).ok_or(Refused::Unreadable)?;
            (Some(t), s, secret.as_bytes().to_vec(), signed_bytes(Some(t), body))
        }
        Scheme::Svix => {
            let id = header(headers, SVIX_ID_HEADER).or_else(|| header(headers, "webhook-id")).filter(|s| !s.is_empty()).ok_or(Refused::Unreadable)?;
            let t = header(headers, SVIX_TIMESTAMP_HEADER).or_else(|| header(headers, "webhook-timestamp")).and_then(seconds).ok_or(Refused::NoTimestamp)?;
            let s = svix_header(value).ok_or(Refused::Unreadable)?;
            (Some(t), s, svix_key(secret), svix_signed_bytes(id, t, body))
        }
        Scheme::None => return Ok(()),
        Scheme::Token => {
            let token = value.trim().strip_prefix(w.prefix).ok_or(Refused::Unreadable)?;
            return if sha::same(token.as_bytes(), secret.as_bytes()) { Ok(()) } else { Err(Refused::Mismatch) };
        }
        Scheme::Hmac => {
            let time = match w.timestamp {
                Some(name) => Some(header(headers, name).and_then(seconds).ok_or(Refused::NoTimestamp)?),
                None => None,
            };
            let mut signatures = Vec::new();
            for part in value.split(',').take(MAX_SIGNATURES) {
                let text = part.trim().strip_prefix(w.prefix).ok_or(Refused::Unreadable)?;
                let bytes = match w.encoding {
                    Encoding::Hex => hex_decode(text),
                    Encoding::Base64 => base64_decode(text),
                };
                signatures.push(bytes.filter(|s| s.len() == 32).ok_or(Refused::Unreadable)?);
            }
            (time, signatures, secret.as_bytes().to_vec(), signed_bytes(time, body))
        }
    };
    if let (Some(t), true) = (time, w.tolerance > 0)
        && (now_ms.div_euclid(1000) - t).abs() > w.tolerance
    {
        return Err(Refused::Stale);
    }
    let right = sha::hmac(&key, &msg);
    // Every signature is compared, each in constant time: how long this takes says nothing
    // about which one matched or how far a wrong one was right.
    let mut matched = false;
    for s in &signatures {
        matched |= sha::same(s, &right);
    }
    if matched { Ok(()) } else { Err(Refused::Mismatch) }
}

/// The headers of a request with `body`, signed with `secret` at `now_ms` as `w` says: what
/// a sender does. For tests, and for sending a development server a request by hand.
pub fn sign(w: &Webhook, secret: &str, body: &[u8], now_ms: i64) -> Vec<(String, String)> {
    let now = now_ms.div_euclid(1000);
    match w.scheme {
        Scheme::Stripe => {
            let mac = sha::hmac(secret.as_bytes(), &signed_bytes(Some(now), body));
            vec![(w.header.to_string(), format!("t={now},{}={}", signature_name(w), sha::hex(&mac)))]
        }
        Scheme::Svix => {
            let id = "msg_kumi_test";
            let mac = sha::hmac(&svix_key(secret), &svix_signed_bytes(id, now, body));
            vec![
                (SVIX_ID_HEADER.to_string(), id.to_string()),
                (SVIX_TIMESTAMP_HEADER.to_string(), now.to_string()),
                (SVIX_HEADER.to_string(), format!("v1,{}", crate::smtp::base64(&mac))),
            ]
        }
        Scheme::None => Vec::new(),
        Scheme::Token => vec![(w.header.to_string(), format!("{}{secret}", w.prefix))],
        Scheme::Hmac => {
            let time = w.timestamp.map(|_| now);
            let mac = sha::hmac(secret.as_bytes(), &signed_bytes(time, body));
            let text = match w.encoding {
                Encoding::Hex => sha::hex(&mac),
                Encoding::Base64 => crate::smtp::base64(&mac),
            };
            let mut headers = vec![(w.header.to_string(), format!("{}{text}", w.prefix))];
            if let Some(name) = w.timestamp {
                headers.push((name.to_string(), now.to_string()));
            }
            headers
        }
    }
}

/// What a generated test sends: a request signed with the test secret, or, for an example
/// that says `signed = false`, with another secret, which is what a forger has.
pub fn test_headers(w: &Webhook, body: &[u8], now_ms: i64, signed: bool) -> Vec<(String, String)> {
    sign(w, if signed { TEST_SECRET } else { "not the secret" }, body, now_ms)
}

/// The body of a signed request as its script reads it: `cx.payload`. A sender's JSON is
/// nested and names its fields as it likes (`type`, `data.object.customer`), so it is read
/// by path instead of being declared field by field: keys and list positions joined by
/// dots. A body that is not JSON has nothing at any path.
pub struct Payload {
    json: Option<Json>,
    raw: String,
    digest: String,
}

impl Payload {
    pub fn new(body: &[u8]) -> Payload {
        let raw = std::str::from_utf8(body).unwrap_or("").to_string();
        let json = (!raw.is_empty()).then(|| crate::json::parse(&raw).ok()).flatten();
        Payload { json, raw, digest: crate::sha::hex(&crate::sha::sha256(body)) }
    }
    /// Lowercase hex SHA-256 digest of the raw signed request body bytes.
    pub fn sha256(&self) -> &str {
        &self.digest
    }
    /// The raw UTF-8 request body text (empty if the body was not valid UTF-8).
    pub fn raw(&self) -> &str {
        &self.raw
    }
    fn at(&self, path: &str) -> Option<&Json> {
        let mut v = self.json.as_ref()?;
        for part in path.split('.').filter(|p| !p.is_empty()) {
            v = match v {
                Json::Obj(kv) => &kv.iter().find(|(k, _)| k == part)?.1,
                Json::Arr(a) => a.get(part.parse::<usize>().ok()?)?,
                _ => return None,
            };
        }
        Some(v)
    }
    /// Any JSON value (object, array, or scalar), by dotted path (`"data"` or `""` for the whole body).
    pub fn json(&self, path: &str) -> Option<Json> {
        self.at(path).cloned()
    }
    /// A text value, by path (`data.object.customer`). `None` when it is absent or not text.
    pub fn text(&self, path: &str) -> Option<String> {
        self.at(path)?.as_str().map(str::to_string)
    }
    /// A whole number, by path.
    pub fn int(&self, path: &str) -> Option<i64> {
        self.at(path)?.as_int()
    }
    /// A `true` or `false`, by path.
    pub fn flag(&self, path: &str) -> Option<bool> {
        match self.at(path)? {
            Json::Bool(b) => Some(*b),
            _ => None,
        }
    }
    /// Alias for [`Payload::flag`]: a `true` or `false`, by path.
    pub fn bool(&self, path: &str) -> Option<bool> {
        self.flag(path)
    }
}

/// The webhooks of the app this process serves, by script, each with its secret's value.
static HOOKS: OnceLock<HashMap<&'static str, (Webhook, String)>> = OnceLock::new();

/// Called by a generated `main` before the server starts, with every webhook the app's
/// scripts declare. Refuses to start when a secret is not set: a server that cannot check
/// signatures must not take the requests.
pub fn declare(declared: &[Webhook]) -> Result<(), String> {
    let entries: Vec<(Webhook, bool)> = declared.iter().map(|w| (*w, false)).collect();
    declare_with_optional(&entries)
}

/// Like [`declare`], where webhooks marked `optional = true` allow the server to start when
/// their secret env var is unset (incoming requests are refused with 401 until configured).
pub fn declare_with_optional(declared: &[(Webhook, bool)]) -> Result<(), String> {
    let mut hooks = HashMap::new();
    let mut missing = Vec::new();
    for &(w, optional) in declared {
        if w.scheme == Scheme::None {
            hooks.insert(w.script, (w, String::new()));
            continue;
        }
        match std::env::var(w.secret) {
            // A space or a tab at either end is not part of anyone's secret: it came with
            // the file or the shell it was set from, and with it every request would be
            // refused as wrongly signed, with nothing to say why.
            Ok(v) if !v.trim().is_empty() && v == v.trim() && !v.contains(['\r', '\n', '\0']) => {
                hooks.insert(w.script, (w, v));
            }
            // A process that only runs one recorded call again (`kumi replay`) takes no
            // request, so it checks no signature and needs no secret.
            _ if optional || std::env::var_os("KUMI_REPLAY").is_some_and(|v| !v.is_empty()) => {
                hooks.insert(w.script, (w, String::new()));
            }
            _ => {
                missing.push(format!(
                    "set {}: script {} checks the signature of every request it is sent with it ([webhook] in its spec.toml). It must be one line, not empty, and without a space at its beginning or end (or mark `optional = true` on [webhook]).",
                    w.secret, w.script
                ));
            }
        }
    }
    if !missing.is_empty() {
        return Err(missing.join("\n"));
    }
    let _ = HOOKS.set(hooks);
    Ok(())
}

/// The webhook of a script and its secret, when it has one. One load of a pointer for an
/// app without webhooks.
pub fn of(script: &str) -> Option<&'static (Webhook, String)> {
    HOOKS.get()?.get(script)
}

#[cfg(test)]
mod tests {
    use super::*;

    const STRIPE: Webhook = Webhook {
        script: "billing/webhook",
        secret: "S",
        scheme: Scheme::Stripe,
        header: STRIPE_HEADER,
        encoding: Encoding::Hex,
        prefix: "",
        timestamp: None,
        tolerance: 300,
    };
    const GITHUB: Webhook = Webhook {
        script: "hooks/github",
        secret: "S",
        scheme: Scheme::Hmac,
        header: "x-hub-signature-256",
        encoding: Encoding::Hex,
        prefix: "sha256=",
        timestamp: None,
        tolerance: 0,
    };
    const TIKTOK: Webhook = Webhook {
        script: "hooks/tiktok",
        secret: "S",
        scheme: Scheme::Stripe,
        header: TIKTOK_HEADER,
        encoding: Encoding::Hex,
        prefix: TIKTOK_PREFIX,
        timestamp: None,
        tolerance: 300,
    };
    const TIMED: Webhook = Webhook {
        script: "hooks/timed",
        secret: "S",
        scheme: Scheme::Hmac,
        header: "x-signature",
        encoding: Encoding::Base64,
        prefix: "",
        timestamp: Some("x-timestamp"),
        tolerance: 60,
    };

    fn h(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    #[test]
    fn a_known_signature_of_each_scheme_is_accepted() {
        // HMAC-SHA-256("It's a Secret to Everybody", "Hello, World!"): the vector GitHub's documentation gives.
        let headers = h(&[("X-Hub-Signature-256", "sha256=757107ea0eb2509fc211221cce984b8a37570b6d7586c22c46f4379c8b043e17")]);
        assert_eq!(check(&GITHUB, "It's a Secret to Everybody", &headers, b"Hello, World!", 0), Ok(()));
        assert_eq!(check(&GITHUB, "It's a Secret to Everybody", &headers, b"Hello, World?", 0), Err(Refused::Mismatch));
        assert_eq!(check(&GITHUB, "another secret", &headers, b"Hello, World!", 0), Err(Refused::Mismatch));
        // The stripe scheme signs "<t>.<body>": made here with the HMAC whose vectors `sha.rs` holds.
        let body = br#"{"id":"evt_1","type":"checkout.session.completed"}"#;
        let mac = sha::hex(&sha::hmac(b"whsec_x", &[b"1700000000.".as_slice(), body].concat()));
        let headers = h(&[("Stripe-Signature", &format!("t=1700000000,v1={mac},v0=ffff"))]);
        assert_eq!(check(&STRIPE, "whsec_x", &headers, body, 1_700_000_100_000), Ok(()));
        // A second v1 from a rolled secret: either one is enough, in either order.
        let other = "00".repeat(32);
        for value in [format!("t=1700000000,v1={other},v1={mac}"), format!("t=1700000000, v1={mac}, v1={other}")] {
            assert_eq!(check(&STRIPE, "whsec_x", &h(&[("stripe-signature", &value)]), body, 1_700_000_100_000), Ok(()), "{value}");
        }
        // Static header token (plain and prefixed).
        let token_hook = Webhook {
            script: "hooks/token",
            secret: "S",
            scheme: Scheme::Token,
            header: "x-webhook-token",
            encoding: Encoding::Hex,
            prefix: "",
            timestamp: None,
            tolerance: 0,
        };
        assert_eq!(check(&token_hook, "tok_secret_123", &h(&[("X-Webhook-Token", "tok_secret_123")]), body, 0), Ok(()));
        assert_eq!(check(&token_hook, "tok_secret_123", &h(&[("x-webhook-token", " tok_secret_123 ")]), body, 0), Ok(()));
        assert_eq!(check(&token_hook, "tok_secret_123", &h(&[("x-webhook-token", "tok_secret_124")]), body, 0), Err(Refused::Mismatch));
        assert_eq!(check(&token_hook, "tok_secret_123", &h(&[]), body, 0), Err(Refused::NoSignature));
        assert_eq!(check(&token_hook, "", &h(&[("x-webhook-token", "")]), body, 0), Err(Refused::NoSignature));
        let signed = sign(&token_hook, "tok_secret_123", body, 0);
        assert_eq!(check(&token_hook, "tok_secret_123", &signed, body, 0), Ok(()));

        let bearer_hook = Webhook { prefix: "Bearer ", header: "authorization", ..token_hook };
        let signed_bearer = sign(&bearer_hook, "tok_secret_123", body, 0);
        assert_eq!(signed_bearer, h(&[("authorization", "Bearer tok_secret_123")]));
        assert_eq!(check(&bearer_hook, "tok_secret_123", &signed_bearer, body, 0), Ok(()));
        assert_eq!(check(&bearer_hook, "tok_secret_123", &h(&[("authorization", "tok_secret_123")]), body, 0), Err(Refused::Unreadable));
        assert_eq!(check(&bearer_hook, "tok_secret_123", &h(&[("authorization", "Bearer wrong")]), body, 0), Err(Refused::Mismatch));
    }

    #[test]
    fn what_was_signed_is_what_is_checked_and_nothing_else_passes() {
        for w in [STRIPE, TIKTOK, GITHUB, TIMED] {
            let now = 1_800_000_000_000;
            let body = b"{\"a\":1}";
            let headers = sign(&w, "s3cret", body, now);
            assert_eq!(check(&w, "s3cret", &headers, body, now), Ok(()), "{w:?}");
            assert_eq!(check(&w, "s3cret", &headers, b"{\"a\":2}", now), Err(Refused::Mismatch), "another body");
            assert_eq!(check(&w, "s3cret ", &headers, body, now), Err(Refused::Mismatch), "another secret");
            assert_eq!(check(&w, "s3cret", &[], body, now), Err(Refused::NoSignature));
            assert_eq!(check(&w, "s3cret", &test_headers(&w, body, now, false), body, now), Err(Refused::Mismatch));
            assert_eq!(check(&w, TEST_SECRET, &test_headers(&w, body, now, true), body, now), Ok(()));
            // An empty body is a body.
            assert_eq!(check(&w, "s3cret", &sign(&w, "s3cret", b"", now), b"", now), Ok(()));
        }
    }

    #[test]
    fn a_signed_time_outside_the_tolerance_is_refused_either_way() {
        let now = 1_800_000_000_000;
        for (w, limit) in [(STRIPE, 300), (TIKTOK, 300), (TIMED, 60)] {
            for (age, want) in [(0, Ok(())), (limit, Ok(())), (limit + 1, Err(Refused::Stale)), (-limit, Ok(())), (-limit - 1, Err(Refused::Stale))] {
                let headers = sign(&w, "k", b"x", now - age * 1000);
                assert_eq!(check(&w, "k", &headers, b"x", now), want, "{} s old", age);
            }
        }
        // The time is part of what is signed: moving it to now breaks the signature.
        let old = sign(&TIMED, "k", b"x", now - 3_600_000);
        let moved: Vec<(String, String)> =
            old.iter().map(|(k, v)| if k == "x-timestamp" { (k.clone(), (now / 1000).to_string()) } else { (k.clone(), v.clone()) }).collect();
        assert_eq!(check(&TIMED, "k", &moved, b"x", now), Err(Refused::Mismatch));
        // No time where one is signed.
        let no_time: Vec<(String, String)> = old.into_iter().filter(|(k, _)| k != "x-timestamp").collect();
        assert_eq!(check(&TIMED, "k", &no_time, b"x", now), Err(Refused::NoTimestamp));
    }

    #[test]
    fn headers_that_cannot_be_read_are_refused_as_such() {
        let bad = [
            "",
            "t=1",
            "v1=aa",
            "t=,v1=",
            "t=1,v1=zz",
            "t=1,v1=abc",
            "t=-1,v1=00",
            "t=1.5,v1=00",
            "t=1,t=2,v1=00",
            "garbage",
            "t=1;v1=00",
            "t=9999999999999,v1=00",
        ];
        for value in bad {
            assert_eq!(stripe_header(value), None, "{value:?}");
            assert_eq!(check(&STRIPE, "k", &h(&[("stripe-signature", value)]), b"x", 1000), Err(Refused::Unreadable), "{value:?}");
        }
        for value in ["", "757107", "sha1=00", "sha256=", "sha256=zz", &format!("sha256={}", "0".repeat(63)), &format!("sha256={}", "0".repeat(66))] {
            assert_eq!(check(&GITHUB, "k", &h(&[("x-hub-signature-256", value)]), b"x", 0), Err(Refused::Unreadable), "{value:?}");
        }
        assert_eq!(stripe_header(&format!("t=12,v1={}", "ab".repeat(32))), Some((12, vec![vec![0xab; 32]])));
        // TikTok's `s` is read where Stripe's `v1` is, and neither reader takes the other's.
        assert_eq!(tiktok_header(&format!("t=12,s={}", "ab".repeat(32))), Some((12, vec![vec![0xab; 32]])));
        assert_eq!(tiktok_header(&format!("t=12,v1={}", "ab".repeat(32))), None);
        assert_eq!(stripe_header(&format!("t=12,s={}", "ab".repeat(32))), None);
    }

    #[test]
    fn a_payload_is_read_by_path() {
        let p = Payload::new(br#"{"id":"evt_1","type":"invoice.paid","livemode":false,"data":{"object":{"customer":"cus_9","amount":1250,"lines":[{"id":"il_1"},{"id":"il_2"}]}}}"#);
        assert_eq!(p.text("type").as_deref(), Some("invoice.paid"));
        assert_eq!(p.text("data.object.customer").as_deref(), Some("cus_9"));
        assert_eq!(p.int("data.object.amount"), Some(1250));
        assert_eq!(p.flag("livemode"), Some(false));
        assert_eq!(p.text("data.object.lines.1.id").as_deref(), Some("il_2"));
        // Absent, of another type, past the end of a list: nothing, never a guess.
        assert_eq!(
            (p.text("data.object.amount"), p.int("type"), p.text("data.object.lines.2.id"), p.text("data.nothing.here"), p.flag("id")),
            (None, None, None, None, None)
        );
        // A body that is not JSON has nothing anywhere.
        for body in [&b""[..], b"a=1&b=2", b"[1,2", &[0xff, 0xfe]] {
            let p = Payload::new(body);
            assert_eq!((p.text("a"), p.int("a"), p.flag("a")), (None, None, None));
        }
    }

    #[test]
    fn hex_and_base64_read_what_senders_write() {
        assert_eq!(hex_decode("00ffAb"), Some(vec![0, 255, 0xab]));
        for bad in ["", "0", "0g", "0x00", " 00"] {
            assert_eq!(hex_decode(bad), None, "{bad:?}");
        }
        let bytes: Vec<u8> = (0u8..32).map(|i| i.wrapping_mul(37).wrapping_add(200)).collect();
        let standard = crate::smtp::base64(&bytes);
        assert_eq!(base64_decode(&standard), Some(bytes.clone()));
        assert_eq!(base64_decode(standard.trim_end_matches('=')), Some(bytes.clone()));
        assert_eq!(base64_decode(&standard.replace('+', "-").replace('/', "_")), Some(bytes.clone()));
        for n in 0..10usize {
            assert_eq!(base64_decode(&crate::smtp::base64(&bytes[..n])), if n == 0 { None } else { Some(bytes[..n].to_vec()) }, "{n} bytes");
        }
        for bad in ["", "=", "A", "A===", "AA=A", "A A=", "AAAA====", "*AAA"] {
            assert_eq!(base64_decode(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn svix_signatures_check_id_timestamp_and_whsec_key() {
        const SVIX: Webhook = Webhook {
            script: "clerk/webhook",
            secret: "CLERK_WEBHOOK_SECRET",
            scheme: Scheme::Svix,
            header: SVIX_HEADER,
            encoding: Encoding::Base64,
            prefix: "",
            timestamp: Some(SVIX_TIMESTAMP_HEADER),
            tolerance: DEFAULT_TOLERANCE,
        };
        let secret = "whsec_MfKQ9r8GKYqrTwjUPD8ILPZIo2LaLaSw";
        let body = br#"{"type":"user.created","data":{"id":"user_1"}}"#;
        let now_ms = 1_700_000_000_000;
        let headers = sign(&SVIX, secret, body, now_ms);
        assert_eq!(check(&SVIX, secret, &headers, body, now_ms), Ok(()));
        // Key rotation: second valid signature after a stale one passes.
        let mut rotated = headers.clone();
        rotated[2].1 = format!("v1,{} {}", crate::smtp::base64(&[0u8; 32]), rotated[2].1);
        assert_eq!(check(&SVIX, secret, &rotated, body, now_ms), Ok(()));
        // Tampered body, wrong secret, stale timestamp, missing svix-id are refused.
        assert_eq!(check(&SVIX, secret, &headers, b"{}", now_ms), Err(Refused::Mismatch));
        assert_eq!(check(&SVIX, "whsec_other", &headers, body, now_ms), Err(Refused::Mismatch));
        assert_eq!(check(&SVIX, secret, &headers, body, now_ms + 301_000), Err(Refused::Stale));
        assert_eq!(check(&SVIX, secret, &headers[1..], body, now_ms), Err(Refused::Unreadable));
    }

    #[test]
    fn scheme_none_accepts_unsigned_requests_without_secret() {
        const UNSIGNED: Webhook = Webhook {
            script: "hooks/inbound",
            secret: "",
            scheme: Scheme::None,
            header: "",
            encoding: Encoding::Hex,
            prefix: "",
            timestamp: None,
            tolerance: 0,
        };
        assert_eq!(check(&UNSIGNED, "", &[], b"{}", 1_700_000_000_000), Ok(()));
        assert!(sign(&UNSIGNED, "", b"{}", 1_700_000_000_000).is_empty());
    }

    #[test]
    fn payload_json_and_raw_expose_nested_objects_and_arrays() {
        let body = br#"{"name":"risk.changed","data":{"cvr":"12345678","reasons":[{"code":"A","weight":10},{"code":"B","weight":20}]}}"#;
        let p = Payload::new(body);
        assert_eq!(p.raw(), std::str::from_utf8(body).unwrap());
        let data = p.json("data").unwrap();
        assert_eq!(data.text("cvr"), Some("12345678"));
        assert_eq!(data.path_items("reasons").len(), 2);
        assert_eq!(data.path_items("reasons")[1].int("weight"), Some(20));
        assert_eq!(p.json("data.reasons").unwrap().items().len(), 2);
        assert_eq!(p.json("").unwrap().text("name"), Some("risk.changed"));
        assert!(p.json("data.missing").is_none());
    }
}
