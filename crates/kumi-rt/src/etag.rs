//! Entity tags and conditional GETs.
//!
//! A static file always carries a strong `ETag`, worked out once from its bytes, and a
//! request that names it in `If-None-Match` is answered `304` without the file.
//!
//! Pages and JSON answers get one only when the server is started with `KUMI_ETAG=1`: the
//! tag is a hash of the uncompressed bytes, with a suffix for the gzip variant.
use crate::http::{Req, Resp};
use crate::server::App;
use std::sync::OnceLock;

/// `KUMI_ETAG=1`: tag the answers of pages and JSON GETs too. Read once.
pub fn dynamic() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("KUMI_ETAG").is_ok_and(|v| v == "1"))
}

/// The strong tag of some bytes, quotes included: the first 16 bytes of their SHA-256.
pub fn tag_of(body: &[u8]) -> String {
    let mut tag = String::with_capacity(34);
    tag.push('"');
    crate::sha::push_hex(&mut tag, &crate::checksum::of_body(body)[..16]);
    tag.push('"');
    tag
}

/// Whether an `If-None-Match` header names `tag`. The comparison is the weak one the header
/// asks for: `W/"x"` and `"x"` are the same tag here. `*` names any.
pub fn named(if_none_match: &str, tag: &str) -> bool {
    if_none_match.split(',').map(str::trim).any(|t| {
        let t = t.strip_prefix("W/").unwrap_or(t);
        // The compressed form of the same answer carries the same tag with a mark (`gzip`).
        t == "*" || t == tag || t.strip_suffix('"').and_then(|x| x.strip_suffix(GZIP_MARK)).is_some_and(|x| tag.strip_suffix('"') == Some(x))
    })
}

/// What the tag of an answer ends with when the answer was sent compressed: the bytes
/// differ, so the strong tag does.
pub const GZIP_MARK: &str = "-gzip";

fn header<'a>(resp: &'a Resp, name: &str) -> Option<&'a str> {
    resp.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
}

/// The answer that says "what you have is current": no body, the same tag and cache rules.
fn not_modified(ctype: &'static str, headers: Vec<(String, String)>) -> Resp {
    Resp { status: 304, ctype, body: Vec::new(), headers }
}

/// Bytes that never change while the server runs, with the tag they were given: the whole
/// answer, or `304` when the request already has them.
pub fn fixed(req: &Req, ctype: &'static str, body: &'static [u8], tag: &str, cache: &str) -> Resp {
    let headers = vec![("cache-control".to_string(), cache.to_string()), ("etag".to_string(), tag.to_string())];
    match req.header("if-none-match") {
        Some(given) if named(given, tag) => not_modified(ctype, headers),
        _ => Resp { status: 200, ctype, body: body.to_vec(), headers },
    }
}

/// Pre-computed static asset metadata: strong ETag + optional pre-compressed gzip bytes & gzip ETag.
struct Precompressed {
    tag: String,
    gz_tag: String,
    gz: Option<Vec<u8>>,
}

impl Precompressed {
    fn of(ctype: &str, body: &[u8]) -> Precompressed {
        let tag = tag_of(body);
        let gz_tag = format!("{}{GZIP_MARK}\"", tag.trim_end_matches('"'));
        let gz = if body.len() >= 256 && crate::gzip::text(ctype) {
            let z = crate::gzip::gzip(body);
            (z.len() < body.len()).then_some(z)
        } else {
            None
        };
        Precompressed { tag, gz_tag, gz }
    }
}

fn fixed_pre(req: &Req, ctype: &'static str, body: &[u8], pre: &Precompressed, cache: &str) -> Resp {
    let want_gz = pre.gz.is_some() && crate::gzip::on() && req.has_accept_encoding() && req.header("accept-encoding").is_some_and(crate::gzip::accepted);
    if want_gz && let Some(gz) = &pre.gz {
        let mut headers = vec![
            ("cache-control".to_string(), cache.to_string()),
            ("etag".to_string(), pre.gz_tag.clone()),
            ("vary".to_string(), "accept-encoding".to_string()),
        ];
        return match req.header("if-none-match") {
            Some(given) if named(given, &pre.tag) => not_modified(ctype, headers),
            _ => {
                headers.push(("content-encoding".to_string(), "gzip".to_string()));
                Resp { status: 200, ctype, body: gz.clone(), headers }
            }
        };
    }
    let mut headers = vec![("cache-control".to_string(), cache.to_string()), ("etag".to_string(), pre.tag.clone())];
    if pre.gz.is_some() && crate::gzip::on() {
        headers.push(("vary".to_string(), "accept-encoding".to_string()));
    }
    match req.header("if-none-match") {
        Some(given) if named(given, &pre.tag) => not_modified(ctype, headers),
        _ => Resp { status: 200, ctype, body: body.to_vec(), headers },
    }
}

/// The script live pages load.
pub fn live_js(req: &Req) -> Resp {
    static PRE: OnceLock<Precompressed> = OnceLock::new();
    let body = crate::live::LIVE_JS.as_bytes();
    fixed_pre(req, "text/javascript", body, PRE.get_or_init(|| Precompressed::of("text/javascript", body)), "public, max-age=86400")
}

/// The declarative hypermedia and local-state runtime loaded by interactive pages.
pub fn ui_js(req: &Req) -> Resp {
    static PRE: OnceLock<Precompressed> = OnceLock::new();
    let body = crate::ui::UI_JS.as_bytes();
    fixed_pre(req, "text/javascript", body, PRE.get_or_init(|| Precompressed::of("text/javascript", body)), "public, max-age=86400")
}

/// A static file of the app. Each asset's tag and pre-compressed gzip copy are computed lazily
/// on its own first request (lock-free `OnceLock` per asset), never upfront for unused assets.
pub fn static_file(app: &'static App, at: usize, req: &Req) -> Resp {
    // Per-asset lazy slots for one app's files. A process serves one app; another one's files
    // (a test that builds several) fall back to computing on the fly.
    static PRE: OnceLock<(usize, Vec<OnceLock<Precompressed>>)> = OnceLock::new();
    let key = app as *const App as usize;
    let (of, items) = PRE.get_or_init(|| (key, (0..app.statics.len()).map(|_| OnceLock::new()).collect()));
    let st = &app.statics[at];
    let own;
    let pre = match items.get(at).filter(|_| *of == key) {
        Some(slot) => slot.get_or_init(|| Precompressed::of(st.ctype, st.body)),
        None => {
            own = Precompressed::of(st.ctype, st.body);
            &own
        }
    };
    let has_matching_v = pre.tag.len() >= 14 && {
        let want = &pre.tag[1..13];
        req.query.split('&').any(|pair| pair.strip_prefix("v=") == Some(want))
    };
    let cc = if has_matching_v || st.path.starts_with("/_kumi/islands/") || (st.path.starts_with("/_kumi/app.") && st.path.ends_with(".css")) {
        "public, max-age=31536000, immutable"
    } else {
        "public, no-cache"
    };
    fixed_pre(req, st.ctype, st.body, pre, cc)
}

fn static_ctype(path: &std::path::Path) -> Option<&'static str> {
    match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "css" => Some("text/css; charset=utf-8"),
        "js" | "mjs" => Some("text/javascript; charset=utf-8"),
        "svg" => Some("image/svg+xml"),
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "webp" => Some("image/webp"),
        "avif" => Some("image/avif"),
        "ico" => Some("image/x-icon"),
        "txt" => Some("text/plain; charset=utf-8"),
        "xml" => Some("application/xml; charset=utf-8"),
        "json" => Some("application/json; charset=utf-8"),
        "webmanifest" => Some("application/manifest+json"),
        "woff2" => Some("font/woff2"),
        "woff" => Some("font/woff"),
        "ttf" => Some("font/ttf"),
        "otf" => Some("font/otf"),
        _ => None,
    }
}

/// Development-only live-from-disk serving for `/static/<rel>` when `KUMI_DEV_STATIC` is set by
/// `kumi serve`, so CSS/JS/image edits take effect immediately without recompiling or restarting.
pub fn dev_static_file(req: &Req) -> Option<Resp> {
    let rel = req.path.strip_prefix("/static/")?;
    let dir = std::env::var_os("KUMI_DEV_STATIC")?;
    if rel.is_empty()
        || rel.starts_with('/')
        || rel.contains('\\')
        || rel.contains('\0')
        || rel.split('/').any(|s| s.is_empty() || s == "." || s == ".." || s.starts_with('.'))
    {
        return None;
    }
    let root = std::fs::canonicalize(dir).ok()?;
    let target = std::fs::canonicalize(root.join(rel)).ok()?;
    if !target.starts_with(&root) || !target.is_file() {
        return None;
    }
    let ctype = static_ctype(&target)?;
    let bytes = std::fs::read(&target).ok()?;
    let tag = tag_of(&bytes);
    // Binary fonts are never live-edited during CSS/JS iteration; cache them in dev so
    // page navigations over remote tunnels do not revalidate font files on every click.
    let cc = if ctype.starts_with("font/") { "public, max-age=86400" } else { "public, no-cache" };
    let headers = vec![("cache-control".to_string(), cc.to_string()), ("etag".to_string(), tag.clone())];
    match req.header("if-none-match") {
        Some(given) if named(given, &tag) => Some(not_modified(ctype, headers)),
        _ => Some(crate::gzip::encode(req, Resp { status: 200, ctype, body: bytes, headers })),
    }
}

/// For the answer of a script, when `KUMI_ETAG=1`: a successful GET gets a tag made from
/// its bytes, and becomes `304` when the request names that tag. Anything else passes
/// through: other methods, other statuses, an answer that sets a cookie, an empty one.
pub fn conditional(req: &Req, mut resp: Resp) -> Resp {
    if !dynamic()
        || req.method != "GET"
        || resp.status != 200
        || resp.body.is_empty()
        || header(&resp, "set-cookie").is_some()
        || header(&resp, "etag").is_some()
    {
        return resp;
    }
    let tag = tag_of(&resp.body);
    if header(&resp, "cache-control").is_none() {
        // Kept by the browser, asked about every time, and never by a cache in between: the
        // answer belongs to whoever is signed in. The same address answers HTML or JSON.
        resp.headers.push(("cache-control".into(), "private, no-cache".into()));
        resp.headers.push(("vary".into(), "accept".into()));
    }
    let hit = req.header("if-none-match").is_some_and(|given| named(given, &tag));
    resp.headers.push(("etag".into(), tag));
    if hit { not_modified(resp.ctype, resp.headers) } else { resp }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tag_is_the_same_for_the_same_bytes_and_another_for_others() {
        let a = tag_of(b"<h1>Invoices</h1>");
        assert_eq!(a, tag_of(b"<h1>Invoices</h1>"));
        assert_ne!(a, tag_of(b"<h1>Invoices</h1> "));
        assert!(a.len() == 34 && a.starts_with('"') && a.ends_with('"'), "{a}");
        // The first 16 bytes of the SHA-256 of nothing.
        assert_eq!(tag_of(b""), "\"e3b0c44298fc1c149afbf4c8996fb924\"");
    }

    #[test]
    fn if_none_match_names_a_tag_alone_in_a_list_weakly_or_as_a_star() {
        let tag = "\"abc\"";
        for given in ["\"abc\"", "W/\"abc\"", "\"x\", \"abc\"", "\"x\",W/\"abc\" , \"y\"", "*", "\"abc-gzip\"", "W/\"abc-gzip\""] {
            assert!(named(given, tag), "{given}");
        }
        for given in ["", "abc", "\"ab\"", "\"abcd\"", "W/\"x\"", "\"x\", \"y\"", "\"ab-gzip\"", "\"abc-gzip-gzip\"", "\"abc-br\""] {
            assert!(!named(given, tag), "{given}");
        }
    }

    #[test]
    fn fixed_bytes_are_sent_once() {
        let mut req = Req::test("GET", "/static/app.css", "");
        let first = fixed(&req, "text/css", b"body{}", "\"t1\"", "public, max-age=3600");
        assert_eq!((first.status, first.body.as_slice()), (200, &b"body{}"[..]));
        assert_eq!(header(&first, "etag"), Some("\"t1\""));
        req.headers.push(("if-none-match".into(), "\"t1\"".into()));
        let again = fixed(&req, "text/css", b"body{}", "\"t1\"", "public, max-age=3600");
        assert!(again.status == 304 && again.body.is_empty());
        assert_eq!((header(&again, "etag"), header(&again, "cache-control")), (Some("\"t1\""), Some("public, max-age=3600")));
    }

    #[test]
    fn precompressed_static_serves_gzip_and_304() {
        let big = "body { color: #111; margin: 0; padding: 0; }\n".repeat(20);
        let pre = Precompressed::of("text/css; charset=utf-8", big.as_bytes());
        assert!(pre.gz.is_some());
        let mut req = Req::test("GET", "/static/app.css", "");
        req.headers.push(("accept-encoding".into(), "gzip, deflate".into()));
        let r = fixed_pre(&req, "text/css; charset=utf-8", big.as_bytes(), &pre, "public, no-cache");
        assert_eq!(r.status, 200);
        assert_eq!(header(&r, "content-encoding"), Some("gzip"));
        assert_eq!(header(&r, "vary"), Some("accept-encoding"));
        assert!(r.body.len() < big.len());
        req.headers.push(("if-none-match".into(), pre.gz_tag.clone()));
        let r304 = fixed_pre(&req, "text/css; charset=utf-8", big.as_bytes(), &pre, "public, no-cache");
        assert_eq!(r304.status, 304);
        assert!(r304.body.is_empty());
    }
}
