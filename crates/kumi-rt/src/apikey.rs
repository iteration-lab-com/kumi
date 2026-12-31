//! API keys as callers: a request that carries `Authorization: Bearer <key>` is made by
//! whoever the app's own query says that key belongs to.
//!
//! The app says how a key becomes a caller, once, in `kumi.toml`:
//!
//! ```toml
//! [api_keys]
//! query = "SELECT user_id FROM api_keys WHERE key_hash = :key_hash AND revoked_ms IS NULL"
//! ```
//!
//! The server never sees a stored key and the app never stores one: what the query is given
//! is the SHA-256 of the key, as 64 hex characters. Its first column is the caller's id; a
//! second one, when there is one, their role (`user` otherwise); a third, which of their keys
//! it is, as text or a number (`cx.actor.key_id`). No row: no caller, and a
//! script that needs one answers `401`. A request that names a key is not also a session:
//! a wrong key is nobody, whatever cookie came with it.
//!
//! `used`, when the app gives it, is a statement that notes a key's use (`:key_hash`,
//! `:now`). It runs at most once a minute per key and per server, so reading with a key
//! does not become a write per request.
use crate::db::{Conn, Val};
use crate::http::Req;
use crate::run::Actor;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

struct Keys {
    query: &'static str,
    used: Option<&'static str>,
    /// Lowercase request headers to extract the key from, in priority order.
    /// `"authorization"` reads `Authorization: Bearer <token>`; any other header
    /// (e.g. `"x-api-key"`) reads the raw trimmed header value directly.
    headers: &'static [&'static str],
    /// When each key's use was last noted, by its hash.
    noted: Mutex<HashMap<String, i64>>,
}

static KEYS: OnceLock<Keys> = OnceLock::new();

/// How often one key's use is noted, at most.
const NOTE_EVERY_MS: i64 = 60_000;
/// Above this many keys, the memory of what was noted starts over.
const NOTED_MOST: usize = 10_000;

/// Called by a generated `main` before the server starts, for an app with `[api_keys]`.
/// The statements take the key's hash as their first argument, and `used` the time as its second.
pub fn declare(query: &'static str, used: Option<&'static str>) {
    declare_with_headers(query, used, &["authorization"]);
}

/// Like [`declare`], with explicit lowercase header names (e.g. `&["x-api-key"]` or
/// `&["x-api-key", "authorization"]`).
pub fn declare_with_headers(query: &'static str, used: Option<&'static str>, headers: &'static [&'static str]) {
    let headers = if headers.is_empty() { &["authorization"][..] } else { headers };
    let _ = KEYS.set(Keys { query, used, headers, noted: Mutex::new(HashMap::new()) });
}

/// True when this app takes API keys.
pub fn declared() -> bool {
    KEYS.get().is_some()
}

/// True when `[api_keys]` reads any header other than `Authorization`.
pub fn has_custom_headers() -> bool {
    KEYS.get().is_some_and(|k| k.headers.iter().any(|h| *h != "authorization"))
}

/// All lowercase header names declared under `[api_keys]` (empty when `[api_keys]` is not declared).
pub fn declared_headers() -> &'static [&'static str] {
    KEYS.get().map_or(&[], |k| k.headers)
}

/// True when `[api_keys]` accepts `Authorization: Bearer <key>`.
pub fn accepts_authorization() -> bool {
    KEYS.get().is_some_and(|k| k.headers.contains(&"authorization"))
}

fn valid_token(token: &str) -> bool {
    (8..=200).contains(&token.len()) && token.bytes().all(|b| b.is_ascii_graphic())
}

/// The key a request carries: the token of `Authorization: Bearer <token>`, when it is one
/// word of printable ASCII of a sensible length. Anything else is no key.
pub fn bearer(req: &Req) -> Option<&str> {
    let value = req.header("authorization")?;
    let (scheme, token) = value.split_once(' ')?;
    let token = token.trim();
    (scheme.eq_ignore_ascii_case("bearer") && valid_token(token)).then_some(token)
}

/// Extract an API key from `req` according to the headers declared under `[api_keys]`.
/// Returns `Some(Ok(token))` when a declared header carries a syntactically valid key,
/// `Some(Err(()))` when a declared header (or `Authorization: Bearer ...`) is present with an
/// invalid value (so the server treats it as a refused credential rather than anonymous or a
/// session cookie), and `None` when no declared header is present.
pub fn extract(req: &Req) -> Option<Result<&str, ()>> {
    let headers = KEYS.get().map_or(&["authorization"][..], |k| k.headers);
    for &h in headers {
        if h == "authorization" {
            if let Some(raw) = req.header("authorization") {
                if let Some(tok) = bearer(req) {
                    return Some(Ok(tok));
                }
                let trimmed = raw.trim_start();
                // By bytes: whoever sends the header decides where its characters begin and end.
                let raw = trimmed.as_bytes();
                if raw.get(..6).is_some_and(|scheme| scheme.eq_ignore_ascii_case(b"bearer")) && raw.get(6).is_none_or(u8::is_ascii_whitespace) {
                    return Some(Err(()));
                }
            }
        } else if let Some(raw) = req.header(h) {
            let tok = raw.trim();
            return Some(if valid_token(tok) { Ok(tok) } else { Err(()) });
        }
    }
    None
}

/// The hash of the key a request carries, in an app that takes keys: what a live stream
/// keeps of the key it was opened with, to ask about it again.
pub fn hash_of(req: &Req) -> Option<String> {
    declared().then(|| extract(req).and_then(Result::ok)).flatten().map(crate::sha::sha256_hex)
}

/// Who the key with this hash is now, by the app's query. What a key keeps open (a live
/// stream, a WebSocket) is held to the whole answer and not to there being one: a key that
/// was given another role, scope or owner is not the key it was opened with. A query that
/// fails is no answer: what cannot be vouched for is not kept open.
pub fn holder(conn: &mut dyn Conn, hash: &str) -> Option<(Actor, crate::run::ApiKey)> {
    let rows = conn.query(KEYS.get()?.query, &[Val::Text(hash.to_string())]).ok()?;
    caller_of(rows.first()?)
}

/// Whose key this is, by the app's query. `None` for a key the query does not know, a row
/// that does not start with an id, and a query that fails.
pub fn actor(conn: &mut dyn Conn, token: &str, now_ms: i64) -> Option<Actor> {
    authenticate(conn, token, now_ms).map(|(actor, _)| actor)
}

/// The caller a row of the app's query names: `(user_id, role?, key_id?, scope?)`. A key id is
/// an integer or text and is `actor.key_id`. A query of three columns whose third is text has
/// always filled `cx.api_key.scope` with it, and still does.
fn caller_of(row: &[Val]) -> Option<(Actor, crate::run::ApiKey)> {
    let role = match row.get(1) {
        Some(Val::Text(role)) if !role.is_empty() && !role.contains(';') && !role.chars().any(|c| c.is_control()) => role.clone(),
        _ => "user".to_string(),
    };
    let actor = match row.first() {
        Some(Val::Int(id)) => Actor::new(*id, &role),
        Some(Val::Text(sub)) if crate::run::sub_ok(sub) => Actor::with_sub(sub, &role),
        _ => return None,
    };
    let (key_id, scope) = match (row.get(2), row.get(3)) {
        (Some(Val::Int(kid)), Some(Val::Text(sc))) => (*kid, sc.clone()),
        (Some(Val::Int(kid)), _) => (*kid, String::new()),
        (Some(Val::Text(_)), Some(Val::Text(sc))) => (0, sc.clone()),
        (Some(Val::Text(sc)), _) => (0, sc.clone()),
        _ => (0, String::new()),
    };
    let actor = match row.get(2) {
        Some(Val::Int(kid)) => actor.with_key(Some(&kid.to_string())),
        Some(Val::Text(kid)) => actor.with_key(Some(kid)),
        _ => actor.with_key(None),
    };
    Some((actor, crate::run::ApiKey { id: key_id, scope }))
}

/// Authenticate an API key, returning both its `Actor` and `ApiKey` metadata (`caller_of`).
pub fn authenticate(conn: &mut dyn Conn, token: &str, now_ms: i64) -> Option<(Actor, crate::run::ApiKey)> {
    let keys = KEYS.get()?;
    let hash = crate::sha::sha256_hex(token);
    let caller = holder(conn, &hash)?;
    if let Some(used) = keys.used {
        let due = {
            let mut noted = keys.noted.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            if noted.len() >= NOTED_MOST {
                noted.clear();
            }
            let due = noted.get(&hash).is_none_or(|at| now_ms - at >= NOTE_EVERY_MS);
            if due {
                noted.insert(hash.clone(), now_ms);
            }
            due
        };
        if due {
            // Noting a use is a courtesy to whoever reads the list of keys: a failure here
            // does not refuse the caller. It is a write like any other: in a transaction of
            // its own (on SQLite that is what waits for the one writer), and what it changed
            // is not left on the connection for the next call to find as its own.
            let noted = conn.begin(true).and_then(|()| conn.exec(used, &[Val::Text(hash), Val::Int(now_ms)])).and_then(|_| conn.commit());
            if noted.is_err() {
                let _ = conn.rollback();
            }
            let _ = conn.take_topics();
        }
    }
    Some(caller)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(header: &str) -> Req {
        let mut r = Req::test("GET", "/", "");
        r.headers.push(("Authorization".into(), header.into()));
        r
    }

    #[test]
    fn a_bearer_token_is_one_printable_word() {
        assert_eq!(bearer(&with("Bearer ek_0123456789abcdef")), Some("ek_0123456789abcdef"));
        assert_eq!(bearer(&with("bearer   ek_0123456789abcdef ")), Some("ek_0123456789abcdef"));
        for bad in [
            "",
            "Bearer",
            "Bearer ",
            "Bearer short",
            "Basic dXNlcjpwYXNz",
            "Bearer two words here",
            "Bearer ek_\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}",
            &format!("Bearer {}", "k".repeat(201)),
        ] {
            assert_eq!(bearer(&with(bad)), None, "{bad:?}");
        }
        assert_eq!(bearer(&Req::test("GET", "/", "")), None);
    }

    #[test]
    fn extract_marks_malformed_bearer_as_refused_but_ignores_basic_or_absent() {
        assert_eq!(extract(&Req::test("GET", "/", "")), None);
        assert_eq!(extract(&with("Basic dXNlcjpwYXNz")), None);
        assert_eq!(extract(&with("Bearer ek_0123456789abcdef")), Some(Ok("ek_0123456789abcdef")));
        assert_eq!(extract(&with("Bearer short")), Some(Err(())));
        assert_eq!(extract(&with("Bearer ")), Some(Err(())));
        assert_eq!(extract(&with("Bearer")), Some(Err(())));
    }

    /// The scheme was cut out by bytes, and a header whose sixth byte lies inside a character
    /// ended the thread that read it.
    #[test]
    fn a_header_cut_inside_a_character_is_some_other_scheme() {
        for other in ["abcde\u{e9}", "abcde\u{e9} token", "beare\u{e9}", "bear\u{20ac}", "\u{1f600}\u{1f600}", "\u{e9}", "bearer\u{e9}"] {
            assert_eq!(extract(&with(other)), None, "{other:?}");
        }
        assert_eq!(extract(&with("bearer\tshort")), Some(Err(())));
    }
}
