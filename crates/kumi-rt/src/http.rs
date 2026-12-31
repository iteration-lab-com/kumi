//! Request and response types, input field reading, cookies and sessions.
use crate::json::Json;
use crate::run::Actor;
use crate::sha;

const F_PARSED: u16 = 1 << 0;
const F_COOKIE: u16 = 1 << 1;
const F_AUTH: u16 = 1 << 2;
const F_ACTOR: u16 = 1 << 3;
const F_ORIGIN: u16 = 1 << 4;
const F_JSON: u16 = 1 << 5;
const F_HTML: u16 = 1 << 6;
const F_SSE: u16 = 1 << 7;
const F_ACCEPT_JSON: u16 = 1 << 8;
const F_ACCEPT_ENC: u16 = 1 << 9;
const F_IF_NONE_MATCH: u16 = 1 << 10;

#[derive(Default)]
pub struct Req {
    pub method: String,
    pub path: String,
    pub query: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    /// Path parameters filled in by the router, e.g. `("id", "42")`.
    pub params: Vec<(&'static str, String)>,
    /// Recycled parameter value buffers kept across keep-alive requests.
    pub(crate) param_pool: Vec<String>,
    /// The files of a `multipart/form-data` body. Its other fields are in `body`, written
    /// as a form (`a=1&b=2`), which is what `content-type` then says.
    pub uploads: Vec<std::sync::Arc<crate::multipart::Upload>>,
    /// Bitmask of common header properties recorded by `parse_head_into` to avoid repeated scans.
    pub(crate) flags: u16,
}

impl Req {
    #[inline]
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }
    #[inline]
    pub fn has_cookie(&self) -> bool {
        if self.flags & F_PARSED != 0 { self.flags & F_COOKIE != 0 } else { self.header("cookie").is_some() }
    }
    #[inline]
    pub fn has_auth(&self) -> bool {
        if self.flags & F_PARSED != 0 { self.flags & F_AUTH != 0 } else { self.header("authorization").is_some() }
    }
    #[inline]
    pub fn has_actor(&self) -> bool {
        if self.flags & F_PARSED != 0 { self.flags & F_ACTOR != 0 } else { self.header("x-kumi-actor").is_some() }
    }
    #[inline]
    pub fn has_origin(&self) -> bool {
        if self.flags & F_PARSED != 0 { self.flags & F_ORIGIN != 0 } else { self.header("origin").is_some() }
    }
    #[inline]
    pub fn accepts_sse(&self) -> bool {
        if self.flags & F_PARSED != 0 { self.flags & F_SSE != 0 } else { self.header("accept").is_some_and(|a| a.contains("text/event-stream")) }
    }
    /// The name of a content type is not case-sensitive (`Application/JSON` is JSON).
    #[inline]
    pub fn is_json(&self) -> bool {
        if self.flags & F_PARSED != 0 {
            return self.flags & F_JSON != 0;
        }
        const JSON: &str = "application/json";
        self.header("content-type").is_some_and(|c| c.get(..JSON.len()).is_some_and(|start| start.eq_ignore_ascii_case(JSON)))
    }
    /// True when the caller is a browser form or page load rather than an API client.
    #[inline]
    pub fn wants_html(&self) -> bool {
        if self.flags & F_PARSED != 0 {
            return (self.flags & F_JSON == 0) && (self.flags & F_HTML != 0);
        }
        !self.is_json() && self.header("accept").is_some_and(|a| a.contains("text/html"))
    }
    /// True when the caller explicitly asks for JSON via `Accept: application/json`.
    #[inline]
    pub fn wants_json(&self) -> bool {
        if self.flags & F_PARSED != 0 {
            return self.flags & F_ACCEPT_JSON != 0;
        }
        self.header("accept").is_some_and(|a| a.contains("application/json"))
    }
    #[inline]
    pub fn has_accept_encoding(&self) -> bool {
        if self.flags & F_PARSED != 0 { self.flags & F_ACCEPT_ENC != 0 } else { self.header("accept-encoding").is_some() }
    }
    #[inline]
    pub fn has_if_none_match(&self) -> bool {
        if self.flags & F_PARSED != 0 { self.flags & F_IF_NONE_MATCH != 0 } else { self.header("if-none-match").is_some() }
    }
    /// A cookie by name. A proxy may pass cookies on as several `Cookie` headers; all are searched.
    pub fn cookie(&self, name: &str) -> Option<&str> {
        if self.flags & F_PARSED != 0 && self.flags & F_COOKIE == 0 {
            return None;
        }
        self.headers
            .iter()
            .filter(|(k, _)| k.eq_ignore_ascii_case("cookie"))
            .flat_map(|(_, v)| v.split(';'))
            // A space and a tab, no more: a browser lets a page of a sibling domain set a cookie
            // whose name begins with another kind of space, and `trim` made `__Host-` names of it.
            .filter_map(|p| p.trim_matches([' ', '\t']).split_once('='))
            .find(|(k, _)| *k == name)
            .map(|(_, v)| v)
    }
    /// A request built in code, for tests.
    pub fn test(method: &str, path: &str, json_body: &str) -> Req {
        let (p, q) = path.split_once('?').unwrap_or((path, ""));
        Req {
            method: method.to_string(),
            path: p.to_string(),
            query: q.to_string(),
            headers: vec![("content-type".into(), "application/json".into())],
            body: json_body.as_bytes().to_vec(),
            params: Vec::new(),
            param_pool: Vec::new(),
            uploads: Vec::new(),
            flags: 0,
        }
    }
}

pub struct Resp {
    pub status: u16,
    pub ctype: &'static str,
    pub body: Vec<u8>,
    pub headers: Vec<(String, String)>,
}

impl Resp {
    #[inline]
    pub fn json(status: u16, body: String) -> Resp {
        Resp { status, ctype: "application/json", body: body.into_bytes(), headers: Vec::new() }
    }
    #[inline]
    pub fn html(status: u16, body: String) -> Resp {
        Resp { status, ctype: "text/html; charset=utf-8", body: body.into_bytes(), headers: Vec::new() }
    }
    pub fn redirect(to: &str) -> Resp {
        Resp { status: 303, ctype: "text/plain", body: Vec::new(), headers: vec![("location".into(), to.to_string())] }
    }
    /// Redirect with an explicit 3xx status (`301`, `302`, `303`, `307`, `308`) after
    /// rejecting unsafe URLs: anything not starting with `/` (excluding protocol-relative
    /// `//` or `/\`), `https://`, or `http://`, or containing control characters (CR/LF/NUL).
    /// Refused targets return `500` with no `Location` header.
    pub fn redirect_safe(status: u16, to: &str) -> Resp {
        let status_ok = matches!(status, 301 | 302 | 303 | 307 | 308);
        let scheme_ok = (to.starts_with('/') && !to.starts_with("//") && !to.starts_with("/\\")) || to.starts_with("https://") || to.starts_with("http://");
        let chars_ok = !to.is_empty() && !to.chars().any(char::is_control);
        if status_ok && scheme_ok && chars_ok {
            Resp { status, ctype: "text/plain", body: Vec::new(), headers: vec![("location".into(), to.to_string())] }
        } else {
            Resp::error(500, "invalid_redirect", false)
        }
    }
    pub fn error(status: u16, code: &str, html: bool) -> Resp {
        Resp::fail_page(status, code, &humanize(code), None, html, None, None)
    }
    /// An error response. API clients get `{"error": code, "message": ..., "detail": ...}`
    /// (or `{"error": message}` when `[messages] envelope = "message-as-error"` is set).
    /// Browsers get a page with the message and a link back: the app's `layouts/error.html`
    /// when it has one (`{{ message }}`, `{{ code }}`, `{{ status }}`, `{{ back }}`), else a plain page.
    #[cold]
    #[inline(never)]
    pub fn fail_page(status: u16, code: &str, message: &str, detail: Option<&str>, html: bool, back: Option<&str>, page: Option<&str>) -> Resp {
        let effective_msg = custom_message(code).unwrap_or(message);
        if !html {
            let mut b = String::from("{\"error\":");
            let env_msg = error_envelope_message();
            let top = if env_msg { detail.filter(|d| !d.is_empty() && !d.contains('\n')).unwrap_or(effective_msg) } else { effective_msg };
            if env_msg {
                crate::json::str_into(&mut b, top);
            } else {
                crate::json::str_into(&mut b, code);
                b.push_str(",\"message\":");
                crate::json::str_into(&mut b, effective_msg);
            }
            if let Some(d) = detail {
                if !env_msg || d != top {
                    b.push_str(",\"detail\":");
                    crate::json::str_into(&mut b, d);
                }
                if d.contains('\n') {
                    let mut fields: Vec<(&str, &str)> = Vec::new();
                    for line in d.lines() {
                        if let Some((k, v)) = line.split_once(": ")
                            && !fields.iter().any(|(ek, _)| *ek == k)
                        {
                            fields.push((k, v));
                        }
                    }
                    if !fields.is_empty() {
                        b.push_str(",\"fields\":{");
                        for (i, (k, v)) in fields.into_iter().enumerate() {
                            if i > 0 {
                                b.push(',');
                            }
                            crate::json::str_into(&mut b, k);
                            b.push(':');
                            crate::json::str_into(&mut b, v);
                        }
                        b.push('}');
                    }
                }
            }
            b.push('}');
            return Resp::json(status, b);
        }
        let esc = |t: &str| {
            let mut o = String::new();
            crate::fmt::esc(&mut o, t);
            o
        };
        let back = back.filter(|b| b.starts_with("http://") || b.starts_with("https://") || b.starts_with('/')).unwrap_or("/");
        let body = match page {
            Some(p) => render_error_template(p, status, code, effective_msg, back),
            None => format!(
                "<!doctype html><html lang=\"{}\"><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width, initial-scale=1\"><title>{}</title><body style=\"font: 16px/1.5 system-ui, sans-serif; max-width: 32rem; margin: 15vh auto; padding: 0 1rem\"><h1 style=\"font-size: 1.25rem\">{}</h1><p><a href=\"{}\">Go back</a></p></body></html>",
                esc(app_lang()),
                esc(effective_msg),
                esc(effective_msg),
                esc(back)
            ),
        };
        Resp::html(status, body)
    }
    /// An error response carrying a caller-built raw JSON object body (`[errors] foo = { status = ..., json = true }`).
    /// For API clients (`!html`), sends `raw_json` verbatim when it is a JSON object (`{...}`);
    /// falls back to [`Resp::fail_page`] for browsers or non-object strings.
    #[cold]
    #[inline(never)]
    pub fn fail_json(status: u16, code: &str, raw_json: &str, html: bool, back: Option<&str>, page: Option<&str>) -> Resp {
        if !html && raw_json.trim_start().starts_with('{') && raw_json.trim_end().ends_with('}') {
            return Resp::json(status, raw_json.to_string());
        }
        Resp::fail_page(status, code, raw_json, None, html, back, page)
    }
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
    /// Redirect to the configured `login` path, substituting `{path}` (when present) with the
    /// percent-encoded request path and query string so sign-in can return the caller.
    pub fn login_redirect(template: &str, req: &Req) -> Resp {
        if !template.contains("{path}") {
            return Resp::redirect(template);
        }
        let mut full = req.path.clone();
        if !req.query.is_empty() {
            full.push('?');
            full.push_str(&req.query);
        }
        let target = template.replace("{path}", &crate::fmt::url(&full));
        Resp::redirect_safe(303, &target)
    }
}

/// True for `localhost`, `127.0.0.1` (the whole 127/8 block) and `[::1]`, with or without a port.
pub fn loopback(hostport: &str) -> bool {
    let port_ok = |p: &str| !p.is_empty() && p.len() <= 5 && p.bytes().all(|b| b.is_ascii_digit());
    // By far the most common, without the address parser: this is asked on every request a
    // development server answers.
    if hostport.strip_prefix("127.0.0.1").is_some_and(|port| port.is_empty() || port.strip_prefix(':').is_some_and(port_ok)) {
        return true;
    }
    let host = if let Some(rest) = hostport.strip_prefix('[') {
        let Some((h, after)) = rest.split_once(']') else { return false };
        if !after.is_empty() && !after.strip_prefix(':').is_some_and(port_ok) {
            return false;
        }
        h
    } else if let Some((h, p)) = hostport.rsplit_once(':') {
        if !port_ok(p) {
            return false;
        }
        h
    } else {
        hostport
    };
    host.eq_ignore_ascii_case("localhost") || host == "::1" || host.parse::<std::net::Ipv4Addr>().is_ok_and(|ip| ip.is_loopback())
}

/// Extract a single percent-decoded value from a raw query string (e.g. `provider=acme&tab=2`).
/// Returns an empty string when absent or invalid UTF-8. Used by layouts (`{{ query.provider }}`).
pub fn query_value(query: &str, key: &str) -> String {
    if query.is_empty() || key.is_empty() {
        return String::new();
    }
    for pair in query.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        if url_decode_strict(k).as_deref() == Some(key) {
            return url_decode_strict(v).unwrap_or_default();
        }
    }
    String::new()
}

/// Custom error message overrides declared under `[messages]` in `kumi.toml`.
static MESSAGES: std::sync::OnceLock<&'static [(&'static str, &'static str)]> = std::sync::OnceLock::new();

/// App-wide `<html lang="...">` declared under `[ui] lang` in `kumi.toml` (defaults to `"en"`).
static APP_LANG: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();

/// Register the app's default HTML language tag (from `[ui] lang`).
pub fn set_lang(lang: &'static str) {
    let _ = APP_LANG.set(lang);
}

/// The app's configured HTML language tag, or `"en"` when unset.
pub fn app_lang() -> &'static str {
    APP_LANG.get().copied().unwrap_or("en")
}

/// Register process-wide localized error message overrides (`unauthorized`, `forbidden`,
/// `not_found`, `rate_limited`, `cross_origin`, `invalid`, `internal`, `script_stuck`, `insufficient_storage`).
pub fn declare_messages(list: &'static [(&'static str, &'static str)]) {
    let _ = MESSAGES.set(list);
}

fn custom_message(code: &str) -> Option<&'static str> {
    MESSAGES.get().and_then(|list| list.iter().find(|(k, _)| *k == code).map(|(_, v)| *v))
}

static ERROR_ENVELOPE_MESSAGE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Configure JSON error responses to put the human message in `"error"` (`{"error": "<message>"}`)
/// instead of `{"error": "<code>", "message": "<message>"}` (`[messages] envelope = "message-as-error"`).
pub fn set_error_envelope_message(on: bool) {
    ERROR_ENVELOPE_MESSAGE.store(on, std::sync::atomic::Ordering::Release);
}

/// True when `[messages] envelope = "message-as-error"` is active.
pub fn error_envelope_message() -> bool {
    ERROR_ENVELOPE_MESSAGE.load(std::sync::atomic::Ordering::Acquire)
}

/// Render `layouts/error.html`, substituting `{{ status }}`, `{{ code }}`, `{{ message }}`, `{{ back }}`
/// and evaluating `{% if status == 404 %}` / `{% if code == "not_found" %}` (`==` / `!=`, `{% else %}`, `{% end %}`).
pub fn render_error_template(tmpl: &str, status: u16, code: &str, message: &str, back: &str) -> String {
    let esc = |t: &str| {
        let mut o = String::new();
        crate::fmt::esc(&mut o, t);
        o
    };
    let status_s = status.to_string();
    let msg_esc = esc(message);
    let code_esc = esc(code);
    let back_esc = esc(back);

    let mut out = String::with_capacity(tmpl.len() + 64);
    // Stack of (parent_active, branch_active, branch_matched) for nested {% if %}...{% else %}...{% end %}.
    let mut stack: Vec<(bool, bool, bool)> = Vec::new();
    let active = |st: &[(bool, bool, bool)]| st.last().is_none_or(|&(p, b, _)| p && b);

    let mut rest = tmpl;
    while !rest.is_empty() {
        let next_expr = rest.find("{{");
        let next_tag = rest.find("{%");
        let next = match (next_expr, next_tag) {
            (Some(a), Some(b)) => Some((a.min(b), a <= b)),
            (Some(a), None) => Some((a, true)),
            (None, Some(b)) => Some((b, false)),
            (None, None) => None,
        };
        let Some((at, is_expr)) = next else {
            if active(&stack) {
                out.push_str(rest);
            }
            break;
        };
        if at > 0 && active(&stack) {
            out.push_str(&rest[..at]);
        }
        rest = &rest[at + 2..];
        let close = if is_expr { "}}" } else { "%}" };
        let Some(end) = rest.find(close) else {
            if active(&stack) {
                out.push_str(if is_expr { "{{" } else { "{%" });
                out.push_str(rest);
            }
            break;
        };
        let inner = rest[..end].trim();
        rest = &rest[end + 2..];
        if is_expr {
            if active(&stack) {
                match inner {
                    "message" => out.push_str(&msg_esc),
                    "code" => out.push_str(&code_esc),
                    "status" => out.push_str(&status_s),
                    "back" => out.push_str(&back_esc),
                    _ => {}
                }
            }
        } else if inner == "else" {
            if let Some(top) = stack.last_mut() {
                top.1 = !top.2;
                top.2 = true;
            }
        } else if inner == "end" || inner == "endif" {
            stack.pop();
        } else if let Some(cond) = inner.strip_prefix("if ") {
            let parent = active(&stack);
            let matched = eval_error_cond(cond.trim(), status, code, back);
            stack.push((parent, matched, matched));
        }
    }
    out
}

fn eval_error_cond(cond: &str, status: u16, code: &str, back: &str) -> bool {
    if cond == "back" {
        return !back.is_empty();
    }
    let (lhs, neg, rhs) = if let Some((a, b)) = cond.split_once("==") {
        (a.trim(), false, b.trim())
    } else if let Some((a, b)) = cond.split_once("!=") {
        (a.trim(), true, b.trim())
    } else {
        return false;
    };
    let unquoted = rhs.strip_prefix('"').and_then(|t| t.strip_suffix('"')).unwrap_or(rhs);
    let eq = match lhs {
        "status" => rhs.parse::<u16>().ok() == Some(status),
        "code" => unquoted == code,
        "back" => unquoted == back,
        _ => false,
    };
    if neg { !eq } else { eq }
}

/// A database path or URL that is safe to print: `scheme://user:password@host` loses its password.
pub fn redact_url(db: &str) -> String {
    let Some((scheme, rest)) = db.split_once("://") else { return db.to_string() };
    let rest = rest.split('?').next().unwrap_or(rest);
    match rest.rsplit_once('@') {
        Some((user, host)) => format!("{scheme}://{}@{host}", user.split(':').next().unwrap_or("")),
        None => format!("{scheme}://{rest}"),
    }
}

/// `not_a_draft` → `Not a draft`. Multi-line validation details join with `; `.
pub fn humanize(code: &str) -> String {
    if code.contains('\n') {
        return code.lines().map(humanize).collect::<Vec<_>>().join("; ");
    }
    let t = code.replace('_', " ");
    let mut c = t.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => t,
    }
}

/// Decode a query string or form value: `%XX` escapes, and `+` for a space. Bytes that are
/// not UTF-8 once decoded become U+FFFD: for text that is shown, never for input (`pairs`).
pub fn url_decode(s: &str) -> String {
    String::from_utf8_lossy(&url_bytes(s)).into_owned()
}

/// `url_decode` for input: `None` when what the escapes decode to is not UTF-8. A path and a
/// JSON body with such bytes are refused, and so is a query string or a form: replacing them
/// would hand a script a value its caller never sent.
pub fn url_decode_strict(s: &str) -> Option<String> {
    String::from_utf8(url_bytes(s)).ok()
}

fn url_bytes(s: &str) -> Vec<u8> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            // Two hexadecimal digits: `from_str_radix` alone would take `%+a` for a line feed.
            b'%' if i + 2 < b.len() && b[i + 1] != b'+' => match u8::from_str_radix(std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or(""), 16) {
                Ok(x) => {
                    out.push(x);
                    i += 2;
                }
                Err(_) => out.push(b'%'),
            },
            c => out.push(c),
        }
        i += 1;
    }
    out
}

/// Where a browser is sent after a form post that names no page to go to: back to the page
/// it came from, when that page is this app's own, and to `/` otherwise. The `Referer` header
/// is the caller's to write, so only its path is used, and only when its host is the one the
/// request was sent to: a post can then never send a browser on to another site.
pub fn back(req: &Req) -> String {
    back_or(req, "/")
}

/// Like [`back`], returning `fallback` instead of `"/"` when `Referer` is absent or cross-origin.
pub fn back_or(req: &Req, fallback: &str) -> String {
    let (Some(from), Some(host)) = (req.header("referer"), req.header("host")) else { return fallback.to_string() };
    let Some(rest) = from.strip_prefix("https://").or_else(|| from.strip_prefix("http://")) else { return fallback.to_string() };
    let (authority, path) = rest.split_at(rest.find(['/', '?', '#']).unwrap_or(rest.len()));
    let path = path.split('#').next().unwrap_or("");
    let plain = path.starts_with('/') && !path.starts_with("//") && !path.contains('\\') && !path.bytes().any(|b| b <= b' ' || b == 0x7f);
    if authority.eq_ignore_ascii_case(host) && plain { path.to_string() } else { fallback.to_string() }
}

/// The path of a request target as the router, the static files and the dashboard see it.
/// The raw path is split on `/` first and each segment is decoded afterwards, so an escaped
/// slash can never become a path separator: a proxy that filters by path and this server
/// always agree on where the segments are. Anything they could still read differently is
/// refused with `Err`: a broken `%` escape, an escaped or decoded `/`, a backslash, a control
/// character (a zero byte included), bytes that are not UTF-8, a `.` or `..` segment, and an
/// empty segment anywhere but at the very end (`//`).
// Every refusal is the same answer to the caller (`400`), so the error carries nothing.
#[allow(clippy::result_unit_err)]
pub fn normalize_path(raw: &str) -> Result<String, ()> {
    let mut out = String::new();
    normalize_path_into(raw, &mut out)?;
    Ok(out)
}

#[allow(clippy::result_unit_err)]
pub fn normalize_path_into(raw: &str, out: &mut String) -> Result<(), ()> {
    out.clear();
    let rest = raw.strip_prefix('/').ok_or(())?;
    let mut start = 0;
    for (i, c) in rest.bytes().enumerate() {
        match c {
            b'%' => return decode_path(raw, out),
            b'/' => {
                if matches!(&rest[start..i], "" | "." | "..") {
                    return Err(());
                }
                start = i + 1;
            }
            0..=31 | 127 | b'\\' => return Err(()),
            _ => {}
        }
    }
    if matches!(&rest[start..], "." | "..") {
        return Err(());
    }
    out.push_str(raw);
    Ok(())
}

// Decode into the existing path allocation. A literal slash terminates a segment, an
// escaped slash is invalid, and a UTF-8 sequence can never span a literal slash.
fn decode_path(raw: &str, out: &mut String) -> Result<(), ()> {
    let mut bytes = std::mem::take(out).into_bytes();
    bytes.reserve(raw.len());
    bytes.push(b'/');
    let mut start = 1;
    let mut src = raw.as_bytes()[1..].iter().copied();
    while let Some(c) = src.next() {
        if c == b'/' {
            if matches!(&bytes[start..], b"" | b"." | b"..") {
                return Err(());
            }
            bytes.push(c);
            start = bytes.len();
            continue;
        }
        let c = if c == b'%' {
            let hi = char::from(src.next().ok_or(())?).to_digit(16).ok_or(())?;
            let lo = char::from(src.next().ok_or(())?).to_digit(16).ok_or(())?;
            (hi * 16 + lo) as u8
        } else {
            c
        };
        if c < b' ' || c == 0x7f || c == b'/' || c == b'\\' {
            return Err(());
        }
        bytes.push(c);
    }
    if matches!(&bytes[start..], b"." | b"..") {
        return Err(());
    }
    *out = String::from_utf8(bytes).map_err(|_| ())?;
    Ok(())
}

/// The most `name=value` pairs read out of one query string or form body. A body of a
/// megabyte of `&a` would otherwise become half a million small strings.
pub const MAX_PAIRS: usize = 1000;

/// The pairs of a query string or form body, decoded. `Err` when there are more than `MAX_PAIRS`.
/// Fields written as a form body (`a=1&b=two%20words`): what `pairs` reads back.
pub fn form_text(fields: &[(String, String)]) -> String {
    let mut out = String::new();
    let put = |out: &mut String, s: &str| {
        for b in s.bytes() {
            if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
                out.push(b as char);
            } else {
                out.push_str(&format!("%{b:02X}"));
            }
        }
    };
    for (i, (k, v)) in fields.iter().enumerate() {
        if i > 0 {
            out.push('&');
        }
        put(&mut out, k);
        out.push('=');
        put(&mut out, v);
    }
    out
}

impl Req {
    /// Take in what a `multipart/form-data` body held: its fields become the body of a
    /// plain form, which everything that reads a request already knows, and its files are
    /// kept beside it.
    pub fn take_form(&mut self, form: crate::multipart::Form) {
        self.body = form_text(&form.fields).into_bytes();
        self.uploads = form.files;
        self.headers.retain(|(k, _)| !k.eq_ignore_ascii_case("content-type"));
        self.headers.push(("content-type".into(), "application/x-www-form-urlencoded".into()));
    }
}

pub fn pairs(s: &str) -> Result<Vec<(String, String)>, String> {
    let mut out = Vec::new();
    for p in s.split('&').filter(|p| !p.is_empty()) {
        if out.len() == MAX_PAIRS {
            return Err(format!("more than {MAX_PAIRS} fields"));
        }
        let (k, v) = p.split_once('=').unwrap_or((p, ""));
        match (url_decode_strict(k), url_decode_strict(v)) {
            (Some(k), Some(v)) => out.push((k, v)),
            _ => return Err("a name or a value that is not UTF-8 once its %XX escapes are decoded".to_string()),
        }
    }
    Ok(out)
}

/// `pairs`, cut off after `MAX_PAIRS` instead of failing.
pub fn parse_pairs(s: &str) -> Vec<(String, String)> {
    s.split('&').filter(|p| !p.is_empty()).take(MAX_PAIRS).map(|p| p.split_once('=').unwrap_or((p, ""))).map(|(k, v)| (url_decode(k), url_decode(v))).collect()
}

/// True when text input may hold `s`: no zero byte and no other control character below a
/// space except tab, line feed and carriage return. PostgreSQL cannot store a zero byte in
/// text at all, and the others have no business in a form field.
pub fn clean_text(s: &str) -> bool {
    !s.bytes().any(|b| b < b' ' && !matches!(b, b'\t' | b'\n' | b'\r'))
}

/// The input a script reads through `Fields` on this thread, while `reading_input` runs.
struct Read {
    /// A `Fields` was built from a request.
    from_req: bool,
    text: String,
}

static READING_ACTIVE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

thread_local! {
    static READING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static READ: std::cell::RefCell<Option<Read>> = const { std::cell::RefCell::new(None) };
}

/// Run `f` and also return the input it read through `Fields`, written out value by value.
/// Two requests that give a script the same input give the same text, however differently
/// they spell it: the order of a query string, fields the script does not have, `1` for
/// `true`. `None` when `f` built no `Fields` from a request, so nothing is known about its input.
pub fn reading_input<T>(f: impl FnOnce() -> T) -> (T, Option<String>) {
    /// Puts back what was there, also when `f` panics.
    struct Restore(Option<Read>, bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            READING.with(|flag| flag.set(self.1));
            READ.with(|r| *r.borrow_mut() = self.0.take());
            READING_ACTIVE.fetch_sub(1, std::sync::atomic::Ordering::Release);
        }
    }
    READING_ACTIVE.fetch_add(1, std::sync::atomic::Ordering::Acquire);
    let prev_flag = READING.with(|flag| flag.replace(true));
    let _restore = Restore(READ.with(|r| r.borrow_mut().replace(Read { from_req: false, text: String::new() })), prev_flag);
    let out = f();
    let read = READ.with(|r| r.borrow_mut().take());
    (out, read.filter(|r| r.from_req).map(|r| r.text))
}

#[inline(always)]
fn is_reading() -> bool {
    READING_ACTIVE.load(std::sync::atomic::Ordering::Relaxed) != 0 && READING.with(|flag| flag.get())
}

/// Write one field a script read into the record, if one is being kept.
#[inline(always)]
fn note(name: &str, value: std::fmt::Arguments) {
    if !is_reading() {
        return;
    }
    note_slow(name, value);
}

#[cold]
#[inline(never)]
fn note_slow(name: &str, value: std::fmt::Arguments) {
    READ.with(|r| {
        if let Some(read) = r.borrow_mut().as_mut() {
            use std::fmt::Write;
            // Name and value are length-prefixed, so no value can imitate another field.
            let _ = write!(read.text, "{}:{name}=", name.len());
            let at = read.text.len();
            let _ = read.text.write_fmt(value);
            let len = read.text.len() - at;
            let _ = write!(read.text, "/{len};");
        }
    });
}

/// The input fields of a request: path parameters, then the query string, then the body
/// (a JSON object or a form). Generated parsers read typed values out of this.
pub struct Fields<'a> {
    /// Path parameters borrowed directly from `Req::params` (zero allocation on the hot path).
    params: &'a [(&'static str, String)],
    /// Query string and form body pairs.
    strs: Vec<(String, String)>,
    json: Option<Json>,
    files: &'a [std::sync::Arc<crate::multipart::Upload>],
    allow_raw_file: bool,
}

/// A key some object of `j` names twice, at any depth. Such a body has two readings: the
/// first value (this reader's) and the last (a browser's, Python's, Go's), and whatever
/// checked or signed the body before it came here may be the other kind.
fn named_twice(j: &Json) -> Option<&str> {
    match j {
        Json::Obj(kv) => {
            if kv.len() <= 16 {
                for i in 1..kv.len() {
                    let k = kv[i].0.as_str();
                    if kv[..i].iter().any(|(prev, _)| prev == k) {
                        return Some(k);
                    }
                }
                return kv.iter().find_map(|(_, v)| named_twice(v));
            }
            let mut seen = std::collections::HashSet::with_capacity(kv.len());
            kv.iter().find(|(k, _)| !seen.insert(k.as_str())).map(|(k, _)| k.as_str()).or_else(|| kv.iter().find_map(|(_, v)| named_twice(v)))
        }
        Json::Arr(items) => items.iter().find_map(named_twice),
        _ => None,
    }
}

/// A JSON object as a script's input, or why it is none.
fn json_object(text: &str) -> Result<Json, String> {
    let j = crate::json::parse(text)?;
    if !matches!(j, Json::Obj(_)) {
        return Err("must be a JSON object".into());
    }
    match named_twice(&j) {
        Some(key) => Err(format!("names `{key}` twice")),
        None => Ok(j),
    }
}

impl<'a> Fields<'a> {
    /// `Err` says why the request cannot be read at all (a body that is not JSON, not UTF-8,
    /// not an object; too many fields). That is the caller's `400`, not a problem with one
    /// field of the input.
    #[inline]
    pub fn from_req(req: &'a Req) -> Result<Fields<'a>, String> {
        if is_reading() {
            Self::mark_reading();
        }
        if req.query.is_empty() && req.body.is_empty() {
            return Ok(Fields { params: &req.params, strs: Vec::new(), json: None, files: &req.uploads, allow_raw_file: false });
        }
        Self::from_req_slow(req)
    }
    #[cold]
    #[inline(never)]
    fn mark_reading() {
        READ.with(|r| {
            if let Some(read) = r.borrow_mut().as_mut() {
                read.from_req = true;
            }
        });
    }
    fn from_req_slow(req: &'a Req) -> Result<Fields<'a>, String> {
        let mut strs: Vec<(String, String)> = Vec::new();
        if !req.query.is_empty() {
            strs = pairs(&req.query).map_err(|e| format!("the query string cannot be read: {e}"))?;
        }
        let mut json = None;
        if !req.body.is_empty() {
            if req.is_json() {
                let text = std::str::from_utf8(&req.body).map_err(|_| "the request body is not UTF-8".to_string())?;
                json = Some(json_object(text).map_err(|e| match e.as_str() {
                    "must be a JSON object" => "the request body must be a JSON object".to_string(),
                    e if e.starts_with("names ") => format!("the request body {e}"),
                    e => format!("the request body is not valid JSON: {e}"),
                })?);
            } else if let Some(ct) = req.header("content-type")
                && ct.split(';').next().is_some_and(|k| k.trim().eq_ignore_ascii_case("multipart/form-data"))
            {
                let boundary = crate::multipart::boundary_of(ct).ok_or_else(|| "the multipart/form-data request body has no valid boundary".to_string())?;
                let fields =
                    crate::multipart::fields_of(&boundary, &req.body).map_err(|e| format!("the multipart/form-data request body cannot be read: {}", e.1))?;
                strs.extend(fields);
            } else {
                let text = std::str::from_utf8(&req.body).map_err(|_| "the request body is not UTF-8".to_string())?;
                for (k, v) in pairs(text).map_err(|e| format!("the request body is not a form that can be read: {e}"))? {
                    strs.push((k, v));
                }
            }
        }
        Ok(Fields { params: &req.params, strs, json, files: &req.uploads, allow_raw_file: false })
    }
    pub fn from_json(text: &str) -> Result<Fields<'static>, String> {
        let j = json_object(text).map_err(|e| if e.starts_with("must be") || e.starts_with("names ") { format!("payload {e}") } else { e })?;
        Ok(Fields { params: &[], strs: Vec::new(), json: Some(j), files: &[], allow_raw_file: true })
    }
    /// How many times a request gives the field `name` outside its path: in the query
    /// string and a form, and once more when its JSON body has it. A path parameter of that
    /// name decides alone, so then the answer is "not at all".
    ///
    /// One field has one value from one place. Given twice (`?n=1&n=2`), or in the query
    /// string and in the body, it has two readings, the first and the last, and this reader
    /// used to take the first and the query string's: a caller could put another value in
    /// front of the one a body carried, also a body that was signed.
    #[inline]
    fn given(&self, name: &str) -> (usize, bool) {
        if self.params.iter().any(|(k, _)| *k == name) {
            return (0, false);
        }
        (self.strs.iter().filter(|(k, _)| k == name).count(), self.j(name).is_some())
    }
    /// True when a single value is asked for and `name` is given more than once.
    #[inline]
    fn twice(&self, name: &str) -> bool {
        let (times, in_json) = self.given(name);
        times + usize::from(in_json) > 1
    }
    #[inline]
    fn s(&self, name: &str) -> Option<&str> {
        if let Some((_, v)) = self.params.iter().find(|(k, _)| *k == name) {
            return Some(v.as_str());
        }
        self.strs.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }
    /// Extract a scalar string value for `name` (from path/query/form or JSON) for pre-script
    /// checks like `limit = "... per input.<field>"`.
    pub fn raw_scalar(&self, name: &str) -> Option<String> {
        if let Some(v) = self.s(name) {
            return Some(v.to_string());
        }
        match self.j(name)? {
            Json::Str(s) => Some(s.clone()),
            Json::Int(n) => Some(n.to_string()),
            Json::Bool(b) => Some(b.to_string()),
            _ => None,
        }
    }
    /// What was sent under `name` as a tree, for a nested value (`nested::read`), and
    /// whether it came from a form. From JSON it is the value as sent. From a form, a
    /// query string or the path it is put together from the fields whose names spell the
    /// places below `name`: `lines[0].quantity=2`, `address.zip=8000`. Every leaf is then
    /// text (a name given several times is a list of texts), and the numbers in brackets
    /// only give the order. `Err` for names that cannot be one tree.
    pub(crate) fn tree(&self, name: &str) -> Result<Option<(Json, bool)>, ()> {
        let (mut root, mut plain) = (None, None);
        for (k, v) in self.params.iter().map(|(k, v)| (*k, v)).chain(self.strs.iter().map(|(k, v)| (k.as_str(), v))) {
            match k.strip_prefix(name) {
                Some("") => plain = Some(v),
                Some(rest) if rest.starts_with(['.', '[']) => Node::put(&mut root, &steps_of(rest).ok_or(())?, v)?,
                _ => {}
            }
        }
        match (root, plain) {
            (Some(_), Some(_)) => Err(()),
            (Some(root), None) => Ok(Some((root.json(), true))),
            (None, Some(v)) if !v.trim().is_empty() => Ok(Some((Json::Str(v.clone()), true))),
            (None, Some(_)) => Ok(None),
            (None, None) => Ok(self.j(name).map(|j| (j.clone(), false))),
        }
    }
    /// Write a nested value a script read into the record of its input.
    pub(crate) fn note_nested(&self, name: &str, v: &Result<Option<crate::nested::Val>, String>) {
        note(name, format_args!("N{v:?}"));
    }
    fn j(&self, name: &str) -> Option<&Json> {
        self.json.as_ref().and_then(|j| j.get(name)).filter(|j| !matches!(j, Json::Null))
    }
    /// True when the JSON request body explicitly gave `name` as `null` (`{"name": null}`),
    /// with no path/query/form value taking precedence. Used by `nullable = true` optional
    /// inputs to distinguish omitted (`None`) from explicit `null` (`Some(None)`).
    pub fn is_null(&self, name: &str) -> bool {
        let v = self.s(name).is_none() && matches!(self.json.as_ref().and_then(|j| j.get(name)), Some(Json::Null));
        if is_reading() {
            note(name, format_args!("null={v}"));
        }
        v
    }
    /// `Ok(None)` when the field is absent or empty.
    #[inline]
    pub fn int(&self, name: &str) -> Result<Option<i64>, String> {
        let v = self.read_int(name);
        if is_reading() {
            note(name, format_args!("i{v:?}"));
        }
        v
    }
    #[inline]
    fn read_int(&self, name: &str) -> Result<Option<i64>, String> {
        if self.twice(name) {
            return Err(name.to_string());
        }
        if let Some(s) = self.s(name) {
            let s = s.trim();
            return if s.is_empty() { Ok(None) } else { s.parse().map(Some).map_err(|_| name.to_string()) };
        }
        match self.j(name) {
            None => Ok(None),
            Some(Json::Int(n)) => Ok(Some(*n)),
            Some(_) => Err(name.to_string()),
        }
    }
    /// Text never holds a zero byte or another control character except tab, line feed and
    /// carriage return (`clean_text`), wherever it came from: such a value is an error.
    #[inline]
    pub fn text(&self, name: &str) -> Result<Option<String>, String> {
        let v = self.read_text(name);
        if is_reading() {
            note(name, format_args!("t{v:?}"));
        }
        v
    }
    fn read_text(&self, name: &str) -> Result<Option<String>, String> {
        if self.twice(name) {
            return Err(name.to_string());
        }
        let (s, form) = match self.s(name) {
            Some(s) => (s, true),
            None => match self.j(name) {
                None => return Ok(None),
                Some(Json::Str(s)) => (s.as_str(), false),
                Some(_) => return Err(name.to_string()),
            },
        };
        if !clean_text(s) {
            return Err(name.to_string());
        }
        // An empty form field is an absent one; an empty JSON string is a value.
        Ok(if form && s.is_empty() { None } else { Some(s.to_string()) })
    }
    /// A date, written `2026-12-31` (what `<input type="date">` sends). `Ok(None)` when absent or empty.
    pub fn date(&self, name: &str) -> Result<Option<crate::time::Date>, String> {
        let v = self.read_time(name, crate::time::Date::parse);
        note(name, format_args!("d{v:?}"));
        v
    }
    /// A time, written `2026-12-31T09:30:00Z`; without `Z` or an offset it is taken as UTC
    /// (what `<input type="datetime-local">` sends), with an offset it is converted.
    pub fn datetime(&self, name: &str) -> Result<Option<crate::time::DateTime>, String> {
        let v = self.read_time(name, crate::time::DateTime::parse);
        note(name, format_args!("D{v:?}"));
        v
    }
    /// A canonical lowercase RFC 4122 UUID. `Ok(None)` when absent or empty.
    pub fn uuid(&self, name: &str) -> Result<Option<String>, String> {
        let v = self.read_time(name, crate::fmt::parse_uuid);
        note(name, format_args!("u{v:?}"));
        v
    }
    /// Validated JSON text: accepts any JSON value in a JSON request body (without double-encoding)
    /// or valid JSON text in a form/query field. `Ok(None)` when absent or empty.
    pub fn json_text(&self, name: &str) -> Result<Option<String>, String> {
        let v = self.read_json_text(name);
        note(name, format_args!("j{v:?}"));
        v
    }
    fn read_json_text(&self, name: &str) -> Result<Option<String>, String> {
        if self.twice(name) {
            return Err(name.to_string());
        }
        if let Some(s) = self.s(name) {
            let s = s.trim();
            return if s.is_empty() { Ok(None) } else { crate::json::parse(s).map(|j| Some(j.to_text())).map_err(|_| name.to_string()) };
        }
        match self.j(name) {
            None => Ok(None),
            Some(j) => Ok(Some(j.to_text())),
        }
    }
    /// A finite floating-point number. Accepts JSON floats and integers, or form text.
    pub fn float(&self, name: &str) -> Result<Option<f64>, String> {
        let v = self.read_float(name);
        note(name, format_args!("f{v:?}"));
        v
    }
    fn read_float(&self, name: &str) -> Result<Option<f64>, String> {
        if self.twice(name) {
            return Err(name.to_string());
        }
        if let Some(s) = self.s(name) {
            let s = s.trim();
            return if s.is_empty() { Ok(None) } else { s.parse::<f64>().ok().filter(|f| f.is_finite()).map(Some).ok_or_else(|| name.to_string()) };
        }
        match self.j(name) {
            None => Ok(None),
            Some(Json::Float(f)) if f.is_finite() => Ok(Some(*f)),
            Some(Json::Int(n)) => Ok(Some(*n as f64)),
            Some(_) => Err(name.to_string()),
        }
    }
    fn read_time<T>(&self, name: &str, parse: impl Fn(&str) -> Option<T>) -> Result<Option<T>, String> {
        if self.twice(name) {
            return Err(name.to_string());
        }
        let s = match self.s(name) {
            Some(s) => s.trim(),
            None => match self.j(name) {
                None => return Ok(None),
                Some(Json::Str(s)) => s.as_str(),
                Some(_) => return Err(name.to_string()),
            },
        };
        if s.is_empty() { Ok(None) } else { parse(s).map(Some).ok_or_else(|| name.to_string()) }
    }
    /// A file, held to `rule` (its size and its content type): a part of a form sent as
    /// `multipart/form-data`, or from a JSON caller an object `{"name": "a.png", "type":
    /// "image/png", "base64": "..."}`. `Err` says what is wrong with it.
    pub fn file(&self, name: &str, rule: &crate::files::Rule) -> Result<Option<crate::files::File>, String> {
        let mut all = self.files(name, rule)?;
        match all.len() {
            0 => Ok(None),
            1 => Ok(all.pop()),
            n => Err(format!("is {n} files, and one is taken")),
        }
    }
    /// The files sent under one name: several parts of a form, or a JSON array of the
    /// objects `file` takes (one object alone is a list of one).
    pub fn files(&self, name: &str, rule: &crate::files::Rule) -> Result<Vec<crate::files::File>, String> {
        let mut out = Vec::new();
        for upload in self.files.iter().filter(|u| u.field == name) {
            out.push(crate::files::File::of(upload, rule)?);
        }
        if out.is_empty() {
            let given: Vec<&Json> = match self.j(name) {
                None | Some(Json::Null) => Vec::new(),
                Some(Json::Arr(items)) => items.iter().collect(),
                Some(one) => vec![one],
            };
            for j in given {
                let upload = crate::files::from_json_with_raw(name, j, rule.max_bytes, self.allow_raw_file)?;
                out.push(crate::files::File::of(&std::sync::Arc::new(upload), rule)?);
            }
        }
        note(name, format_args!("F{:?}", out.iter().map(|f| f.sha256.as_str()).collect::<Vec<_>>()));
        Ok(out)
    }
    /// A list of whole numbers: a JSON array, or a form or query field given once per item
    /// (`ids=1&ids=2`). Absent is the empty list, and so are form fields left empty.
    pub fn ints(&self, name: &str) -> Result<Vec<i64>, String> {
        let v = self.read_list(name, |s| s.trim().parse().ok(), |j| j.as_int());
        note(name, format_args!("I{v:?}"));
        v
    }
    /// A list of texts, each held to the rule of `text`: no control characters.
    pub fn texts(&self, name: &str) -> Result<Vec<String>, String> {
        let clean = |s: &str| clean_text(s).then(|| s.to_string());
        let v = self.read_list(name, clean, |j| j.as_str().and_then(clean));
        note(name, format_args!("T{v:?}"));
        v
    }
    /// A list of canonical lowercase UUIDs.
    pub fn uuids(&self, name: &str) -> Result<Vec<String>, String> {
        let v = self.read_list(name, |s| crate::fmt::parse_uuid(s.trim()), |j| j.as_str().and_then(|s| crate::fmt::parse_uuid(s.trim())));
        note(name, format_args!("U{v:?}"));
        v
    }
    fn read_list<T>(&self, name: &str, from_str: impl Fn(&str) -> Option<T>, from_json: impl Fn(&Json) -> Option<T>) -> Result<Vec<T>, String> {
        // A list is what a form or the query string gives several times, or an array of the
        // body: not both.
        if matches!(self.given(name), (1.., true)) {
            return Err(name.to_string());
        }
        let mut given = self
            .params
            .iter()
            .map(|(k, v)| (*k, v.as_str()))
            .chain(self.strs.iter().map(|(k, v)| (k.as_str(), v.as_str())))
            .filter(|(k, _)| *k == name)
            .peekable();
        if given.peek().is_some() {
            return given.filter(|(_, v)| !v.trim().is_empty()).map(|(_, v)| from_str(v).ok_or_else(|| name.to_string())).collect();
        }
        match self.j(name) {
            None => Ok(Vec::new()),
            Some(Json::Arr(items)) => items.iter().map(|j| from_json(j).ok_or_else(|| name.to_string())).collect(),
            Some(_) => Err(name.to_string()),
        }
    }
    /// The fields `names` as the caller sent them in the path, the query string or a form:
    /// what a form is filled with again after a post that failed. A field given several
    /// times (a list) is its items joined with a comma.
    ///
    /// The parts of a nested field come with it, each under the name the form gave it
    /// (`lines[0].sku`, `ship_to.zip`): the place a refusal names is the name of the field
    /// to fill in again.
    pub fn typed(&self, names: &[&str]) -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> = Vec::new();
        for name in names {
            let given: Vec<&str> = self
                .params
                .iter()
                .map(|(k, v)| (*k, v.as_str()))
                .chain(self.strs.iter().map(|(k, v)| (k.as_str(), v.as_str())))
                .filter(|(k, _)| *k == *name)
                .map(|(_, v)| v)
                .collect();
            if !given.is_empty() {
                out.push((name.to_string(), given.join(", ")));
            }
            for (k, v) in self
                .params
                .iter()
                .map(|(k, v)| (*k, v.as_str()))
                .chain(self.strs.iter().map(|(k, v)| (k.as_str(), v.as_str())))
                .filter(|(k, _)| k.strip_prefix(name).is_some_and(|rest| rest.starts_with(['.', '['])))
            {
                match out.iter_mut().find(|(have, _)| have.as_str() == k) {
                    Some((_, joined)) => {
                        joined.push_str(", ");
                        joined.push_str(v);
                    }
                    None => out.push((k.to_string(), v.to_string())),
                }
            }
        }
        out
    }
    pub fn bool(&self, name: &str) -> Result<Option<bool>, String> {
        let v = self.read_bool(name);
        note(name, format_args!("b{v:?}"));
        v
    }
    fn read_bool(&self, name: &str) -> Result<Option<bool>, String> {
        if self.twice(name) {
            return Err(name.to_string());
        }
        if let Some(s) = self.s(name) {
            return match s {
                "true" | "on" | "1" => Ok(Some(true)),
                "false" | "off" | "0" | "" => Ok(Some(false)),
                _ => Err(name.to_string()),
            };
        }
        match self.j(name) {
            None => Ok(None),
            Some(Json::Bool(b)) => Ok(Some(*b)),
            Some(_) => Err(name.to_string()),
        }
    }
}

/// One step of a nested field's name in a form: `.zip` or `[2]`.
enum Step<'a> {
    Key(&'a str),
    At(usize),
}

/// How many steps a form's field name may have. The tree they build is made, read and
/// dropped by functions that call themselves once per step, so its depth is bounded, as the
/// JSON reader bounds a body's. No declared type comes near it (`nested::MAX_DEPTH`).
const MAX_STEPS: usize = 64;

/// `.address.zip` or `[2].quantity` as steps. `None` for anything else.
fn steps_of(mut rest: &str) -> Option<Vec<Step<'_>>> {
    let mut out = Vec::new();
    while !rest.is_empty() {
        if out.len() == MAX_STEPS {
            return None;
        }
        if let Some(after) = rest.strip_prefix('.') {
            let end = after.find(['.', '[']).unwrap_or(after.len());
            let key = &after[..end];
            if key.is_empty() || !key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
                return None;
            }
            out.push(Step::Key(key));
            rest = &after[end..];
        } else {
            let (digits, after) = rest.strip_prefix('[')?.split_once(']')?;
            if digits.is_empty() || digits.len() > 5 || !digits.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            out.push(Step::At(digits.parse().ok()?));
            rest = after;
        }
    }
    Some(out)
}

/// A nested value as a form spells it, while it is put together.
enum Node {
    Leaf(Vec<String>),
    Obj(Vec<(String, Node)>),
    Arr(std::collections::BTreeMap<usize, Node>),
}

impl Node {
    fn put(at: &mut Option<Node>, steps: &[Step], value: &str) -> Result<(), ()> {
        match (steps.split_first(), at) {
            (None, at @ None) => *at = Some(Node::Leaf(vec![value.to_string()])),
            (None, Some(Node::Leaf(values))) => values.push(value.to_string()),
            (Some((Step::Key(_), _)), at @ None) => {
                *at = Some(Node::Obj(Vec::new()));
                return Node::put(at, steps, value);
            }
            (Some((Step::At(_), _)), at @ None) => {
                *at = Some(Node::Arr(Default::default()));
                return Node::put(at, steps, value);
            }
            (Some((Step::Key(key), rest)), Some(Node::Obj(fields))) => {
                let mut slot = fields.iter().position(|(k, _)| k == key).map(|i| fields.remove(i).1);
                Node::put(&mut slot, rest, value)?;
                fields.push((key.to_string(), slot.ok_or(())?));
            }
            (Some((Step::At(i), rest)), Some(Node::Arr(items))) => {
                let mut slot = items.remove(i);
                Node::put(&mut slot, rest, value)?;
                items.insert(*i, slot.ok_or(())?);
            }
            // A value where parts are, parts where a value is, a key in a list.
            _ => return Err(()),
        }
        Ok(())
    }
    fn json(self) -> Json {
        match self {
            Node::Leaf(mut values) if values.len() == 1 => Json::Str(values.remove(0)),
            Node::Leaf(values) => Json::Arr(values.into_iter().map(Json::Str).collect()),
            Node::Obj(fields) => Json::Obj(fields.into_iter().map(|(k, v)| (k, v.json())).collect()),
            Node::Arr(items) => Json::Arr(items.into_values().map(Node::json).collect()),
        }
    }
}

/// What a failed form post leaves for the page that holds the form: what was typed, and why
/// it was refused. A page shown the ordinary way gets `FormState::none()`, where every value
/// and every message is empty.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FormState {
    values: Vec<(String, String)>,
    /// Each field that broke a rule, and how (`must be at most 80 characters`).
    errors: Vec<(String, String)>,
    /// The sentence for the failure as a whole.
    message: String,
    /// Script id of the action that failed (e.g. `"site/signup"`), empty when no form failed.
    action: String,
    /// Optional HTML element id (`form_anchor`) to scroll into view on re-render.
    anchor: String,
    /// True when this render is a re-render after a failed form post (false on initial GET).
    shown: bool,
}

static NO_FORM: FormState =
    FormState { values: Vec::new(), errors: Vec::new(), message: String::new(), action: String::new(), anchor: String::new(), shown: false };

impl FormState {
    /// No form was posted.
    pub fn none() -> &'static FormState {
        &NO_FORM
    }
    /// A post that failed. `detail` is one or more `field: reason` lines, `message` the
    /// sentence a person is shown for the error.
    pub fn failed(values: Vec<(String, String)>, detail: Option<&str>, message: &str) -> FormState {
        let mut errors: Vec<(String, String)> = Vec::new();
        if let Some(d) = detail {
            for line in d.lines() {
                if let Some((f, r)) = line.split_once(": ")
                    && !errors.iter().any(|(k, _)| k == f)
                {
                    errors.push((f.to_string(), r.to_string()));
                }
            }
        }
        FormState { values, errors, message: message.to_string(), action: String::new(), anchor: String::new(), shown: true }
    }
    /// Attach the failing action's script id (`form_action`) and optional `form_anchor`.
    pub fn with_context(mut self, action: &str, anchor: &str) -> FormState {
        self.action = action.to_string();
        self.anchor = anchor.to_string();
        self
    }
    /// What was typed into the field `name`; empty when nothing was, or no form was posted.
    pub fn value(&self, name: &str) -> &str {
        self.values.iter().find(|(k, _)| k == name).map_or("", |(_, v)| v.as_str())
    }
    /// Why the field `name` was refused; empty when it was not.
    pub fn invalid(&self, name: &str) -> &str {
        self.errors.iter().find(|(k, _)| k == name).map_or("", |(_, r)| r.as_str())
    }
    /// Every name the state has something for: what was typed, and every field that was refused.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.values.iter().map(|(k, _)| k.as_str()).chain(self.errors.iter().map(|(k, _)| k.as_str()))
    }
    /// The sentence for the failed post; empty when no form was posted.
    pub fn error(&self) -> &str {
        &self.message
    }
    /// The sentence for a form-wide failure only; empty when one or more field errors (`invalid.<field>`)
    /// are present, preventing duplicate messages and English field-name prefixes on localized pages.
    pub fn general_error(&self) -> &str {
        if self.errors.is_empty() { &self.message } else { "" }
    }
    /// Script id of the action whose post failed (e.g. `"site/signup"`), so a page with multiple
    /// forms can target errors to the specific form that was submitted.
    pub fn action(&self) -> &str {
        &self.action
    }
    /// Optional HTML element id (`form_anchor`) to scroll into view on validation re-render.
    pub fn anchor(&self) -> &str {
        &self.anchor
    }
    /// True when a form post failed and this page is re-rendering with submitted values.
    pub fn shown(&self) -> bool {
        self.shown
    }
}

/// How the body of a request is framed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Framing {
    /// `Content-Length`, or no body at all.
    Length(usize),
    /// `Transfer-Encoding: chunked`.
    Chunked,
}

/// A parsed request head: the request without its body, and what the connection layer needs
/// to know to read the body and answer.
pub struct Head {
    pub req: Req,
    pub framing: Framing,
    /// The connection may stay open after the response.
    pub keep_alive: bool,
    /// The client waits for `100 Continue` before it sends the body.
    pub expect_continue: bool,
}

/// The longest request line (method, target, version) the server reads.
pub const MAX_REQUEST_LINE: usize = 8 * 1024;
/// The most header lines in one request.
pub const MAX_HEADERS: usize = 100;

/// Where the request head in `buf` ends: the index just past its empty line. `None` while the
/// head is incomplete. `from` is how many bytes an earlier call already searched.
pub fn head_end(buf: &[u8], from: usize) -> Option<usize> {
    let mut i = from.saturating_sub(2);
    // Skip eight bytes at a time until a word might contain LF. Subtracting one
    // from a zero lane sets its high bit. A borrow can flag the following lane too,
    // so only use the first hit in little-endian order and check its suffix exactly.
    while let Some(word) = buf[i..].first_chunk::<8>() {
        let x = u64::from_le_bytes(*word) ^ 0x0a0a_0a0a_0a0a_0a0a;
        let hits = x.wrapping_sub(0x0101_0101_0101_0101) & !x & 0x8080_8080_8080_8080;
        if hits == 0 {
            i += 8;
            continue;
        }
        i += (hits.trailing_zeros() / 8) as usize + 1;
        match &buf[i..] {
            [b'\n', ..] => return Some(i + 1),
            [b'\r', b'\n', ..] => return Some(i + 2),
            _ => {}
        }
    }
    while let Some(k) = buf[i..].iter().position(|&b| b == b'\n') {
        let nl = i + k;
        match (buf.get(nl + 1), buf.get(nl + 2)) {
            (Some(b'\n'), _) => return Some(nl + 2),
            (Some(b'\r'), Some(b'\n')) => return Some(nl + 3),
            _ => i = nl + 1,
        }
    }
    None
}

/// What a byte may be part of in a request head: `TOKEN` for the characters allowed in a
/// method or a header name (RFC 9110 `token`), `VALUE` for those allowed in a header's value.
const TOKEN: u8 = 1;
const VALUE: u8 = 2;
static HEAD_BYTES: [u8; 256] = {
    let mut t = [0u8; 256];
    let mut i = 0;
    while i < 256 {
        let b = i as u8;
        if b.is_ascii_alphanumeric() || matches!(b, b'!' | b'#' | b'$' | b'%' | b'&' | b'\'' | b'*' | b'+' | b'-' | b'.' | b'^' | b'_' | b'`' | b'|' | b'~') {
            t[i] |= TOKEN;
        }
        if (b >= b' ' && b != 0x7f) || b == b'\t' {
            t[i] |= VALUE;
        }
        i += 1;
    }
    t
};

/// How many bytes at the start of `b` are all of `kind`.
#[inline]
fn run_of(b: &[u8], kind: u8) -> usize {
    b.iter().position(|&c| HEAD_BYTES[c as usize] & kind == 0).unwrap_or(b.len())
}

fn is_token(b: &[u8]) -> bool {
    !b.is_empty() && run_of(b, TOKEN) == b.len()
}

/// Framing and connection metadata returned by `parse_head_into`.
pub struct HeadMeta {
    pub framing: Framing,
    pub keep_alive: bool,
    pub expect_continue: bool,
}

/// Parse a request head: everything up to and including the empty line. Strict on purpose:
/// anything two HTTP parsers could read differently is refused, because that difference is
/// how requests get smuggled past a proxy. Returns the status to answer with on failure.
pub fn parse_head(head: &[u8]) -> Result<Head, u16> {
    let mut req = Req::default();
    let mut pool = Vec::new();
    let meta = parse_head_into(head, &mut req, &mut pool)?;
    Ok(Head { req, framing: meta.framing, keep_alive: meta.keep_alive, expect_continue: meta.expect_continue })
}

fn request_line(line: &[u8]) -> Result<(&[u8], &[u8], bool), u16> {
    // With both delimiters fixed, only the target remains to validate.
    // The common target check below rejects every space, CR and NUL.
    if line.len() <= MAX_REQUEST_LINE
        && let Some(target) = line.strip_prefix(b"GET ").and_then(|rest| rest.strip_suffix(b" HTTP/1.1"))
    {
        return Ok((b"GET", target, true));
    }
    if line.iter().any(|&b| b == b'\r' || b == 0) {
        return Err(400);
    }
    if line.len() > MAX_REQUEST_LINE {
        return Err(414);
    }
    let mut parts = line.split(|&b| b == b' ');
    let (Some(method), Some(target), Some(version), None) = (parts.next(), parts.next(), parts.next(), parts.next()) else { return Err(400) };
    if !is_token(method) || method.len() > 32 {
        return Err(400);
    }
    let http11 = match version {
        b"HTTP/1.1" => true,
        b"HTTP/1.0" => false,
        v if v.starts_with(b"HTTP/") => return Err(505),
        _ => return Err(400),
    };
    Ok((method, target, http11))
}

/// Parse a request head into an existing `Req`, reusing its string buffers and `header_pool`
/// so keep-alive connections allocate nothing in steady state.
pub fn parse_head_into(head: &[u8], req: &mut Req, header_pool: &mut Vec<(String, String)>) -> Result<HeadMeta, u16> {
    req.method.clear();
    req.path.clear();
    req.query.clear();
    req.body.clear();
    for (_, s) in req.params.drain(..) {
        req.param_pool.push(s);
    }
    req.uploads.clear();
    req.flags = F_PARSED;
    header_pool.append(&mut req.headers);
    // Every line ends in CRLF. A bare LF or a stray CR is refused.
    let nl = head.iter().position(|&b| b == b'\n').ok_or(400u16)?;
    let line = head[..nl].strip_suffix(b"\r").ok_or(400u16)?;
    let (method, target, http11) = request_line(line)?;
    if target.is_empty() || target.iter().any(|&b| b <= b' ' || b == 0x7f) {
        return Err(400);
    }
    // The target is only looked at once the headers are read: absolute-form is checked against Host.
    let target = std::str::from_utf8(target).map_err(|_| 400u16)?;

    let mut host_count = 0usize;
    let mut host_idx = 0usize;
    let mut cl_count = 0usize;
    let mut cl_idx = 0usize;
    let mut te_count = 0usize;
    let mut te_idx = 0usize;
    let mut keep_alive = http11;
    let mut expect_continue = false;
    let mut bad_expect = false;
    let mut seen_ct = false;
    let mut seen_accept = false;
    // Validate the header block as a whole. Delimiters are ASCII, so no UTF-8
    // sequence can straddle two fields. Token and value checks reject stray CR/NUL.
    let mut rest = std::str::from_utf8(&head[nl + 1..]).map_err(|_| 400u16)?;
    loop {
        if let Some(tail) = rest.strip_prefix("\r\n") {
            rest = tail;
            break;
        }
        if req.headers.len() == MAX_HEADERS {
            let end = rest.bytes().position(|b| b == b'\n').ok_or(400u16)?;
            return Err(if rest[..end].ends_with('\r') { 431 } else { 400 });
        }
        // One pass over the line: a name, a colon, and a value up to the first byte a value
        // may not hold, which has to be the line's CRLF. No folding or whitespace before the
        // colon. Only SP and HTAB are OWS.
        let colon = run_of(rest.as_bytes(), TOKEN);
        if colon == 0 || rest.as_bytes().get(colon) != Some(&b':') {
            return Err(400);
        }
        let (name, value) = (&rest[..colon], &rest[colon + 1..]);
        let end = run_of(value.as_bytes(), VALUE);
        rest = value[end..].strip_prefix("\r\n").ok_or(400u16)?;
        let ows = |b: &u8| matches!(b, b' ' | b'\t');
        let start = value.as_bytes()[..end].iter().position(|b| !ows(b)).unwrap_or(end);
        let stop = value.as_bytes()[start..end].iter().rposition(|b| !ows(b)).map_or(start, |i| start + i + 1);
        let value = &value[start..stop];
        let (mut k, mut v) = header_pool.pop().unwrap_or_else(|| (String::new(), String::new()));
        k.clear();
        k.push_str(name);
        k.make_ascii_lowercase();
        v.clear();
        v.push_str(value);
        let idx = req.headers.len();
        match k.as_str() {
            "host" => {
                host_count += 1;
                if host_count == 1 {
                    host_idx = idx;
                }
            }
            "content-length" => {
                cl_count += 1;
                cl_idx = idx;
            }
            "transfer-encoding" => {
                te_count += 1;
                te_idx = idx;
            }
            "connection" => {
                for token in v.split(',') {
                    if token.trim().eq_ignore_ascii_case("close") {
                        keep_alive = false;
                    }
                }
            }
            "expect" => {
                if !v.eq_ignore_ascii_case("100-continue") {
                    bad_expect = true;
                } else {
                    expect_continue = http11;
                }
            }
            "cookie" => req.flags |= F_COOKIE,
            "authorization" => req.flags |= F_AUTH,
            "x-kumi-actor" => req.flags |= F_ACTOR,
            "origin" => req.flags |= F_ORIGIN,
            "content-type" => {
                // Only the first `content-type` header counts (matches `Req::header`).
                if !seen_ct {
                    seen_ct = true;
                    if v.get(..16).is_some_and(|start| start.eq_ignore_ascii_case("application/json")) {
                        req.flags |= F_JSON;
                    }
                }
            }
            "accept" => {
                if !seen_accept {
                    seen_accept = true;
                    if v == "text/html" {
                        req.flags |= F_HTML;
                    } else if v == "application/json" {
                        req.flags |= F_ACCEPT_JSON;
                    } else {
                        if v.contains("text/html") {
                            req.flags |= F_HTML;
                        }
                        if v.contains("text/event-stream") {
                            req.flags |= F_SSE;
                        }
                        if v.contains("application/json") {
                            req.flags |= F_ACCEPT_JSON;
                        }
                    }
                }
            }
            "accept-encoding" => req.flags |= F_ACCEPT_ENC,
            "if-none-match" => req.flags |= F_IF_NONE_MATCH,
            _ => {}
        }
        req.headers.push((k, v));
    }
    if !rest.is_empty() {
        return Err(400);
    }

    // One Host header in HTTP/1.1, never two: the cross-site check compares against it.
    if host_count > 1 || (http11 && host_count == 0) {
        return Err(400);
    }
    // The body length must be unambiguous: one Content-Length of plain digits, or chunked, never both.
    let framing = match (cl_count, te_count) {
        (0, 0) => Framing::Length(0),
        (1, 0) => {
            let len = req.headers[cl_idx].1.as_str();
            if len.is_empty() || len.len() > 18 || !len.bytes().all(|b| b.is_ascii_digit()) {
                return Err(400);
            }
            Framing::Length(len.parse().map_err(|_| 400u16)?)
        }
        (0, 1) if http11 && req.headers[te_idx].1.eq_ignore_ascii_case("chunked") => Framing::Chunked,
        // A transfer coding this server does not implement (gzip, or a list of several).
        (0, _) if http11 => return Err(501),
        _ => return Err(400),
    };
    if bad_expect {
        return Err(417);
    }
    // origin-form (`/path?query`) is what a client and a proxy send to a server. absolute-form
    // (`http://host/path`) is accepted as HTTP/1.1 requires, but only when it names the same
    // host as the Host header, and its path starts at the first `/`, `?` or `#` after the
    // authority, never later. Everything else (`*`, `host:port`, another scheme) is refused.
    let origin = if target.starts_with('/') {
        target
    } else {
        let after = ["http://", "https://"]
            .iter()
            .find_map(|p| target.get(..p.len()).filter(|t| t.eq_ignore_ascii_case(p)).map(|_| &target[p.len()..]))
            .ok_or(400u16)?;
        let (authority, rest) = after.split_at(after.find(['/', '?', '#']).unwrap_or(after.len()));
        if authority.is_empty() || host_count == 0 || !req.headers[host_idx].1.eq_ignore_ascii_case(authority) {
            return Err(400);
        }
        rest
    };
    // A fragment never travels in a request, and a path never contains a raw `?` or `#`.
    if origin.contains('#') {
        return Err(400);
    }
    let (path, query) = origin.split_once('?').unwrap_or((origin, ""));
    if path.is_empty() {
        req.path.push('/');
    } else {
        normalize_path_into(path, &mut req.path).map_err(|()| 400u16)?;
    }
    // `is_token` guarantees `method` is valid ASCII.
    req.method.push_str(std::str::from_utf8(method).unwrap_or(""));
    req.query.push_str(query);
    Ok(HeadMeta { framing, keep_alive, expect_continue })
}

/// Decoder for a `Transfer-Encoding: chunked` request body, fed the bytes as they arrive.
pub struct Chunked {
    pub body: Vec<u8>,
    max: usize,
    state: ChunkState,
    /// The chunk size being read, then the bytes of the chunk still to come.
    size: usize,
    /// Characters seen in the current size line, extension or trailer section.
    seen: usize,
}

enum ChunkState {
    Size,
    Extension,
    SizeLf,
    Data,
    DataCr,
    DataLf,
    TrailerStart,
    Trailer,
    TrailerLf,
    EndLf,
    Done,
}

impl Chunked {
    /// `max` is the largest decoded body to accept.
    pub fn new(max: usize) -> Chunked {
        Chunked { body: Vec::new(), max, state: ChunkState::Size, size: 0, seen: 0 }
    }

    /// Consume bytes. Returns how many were used and whether the body is complete; bytes after
    /// the end of the body are left alone. An error is the status to answer with.
    pub fn feed(&mut self, input: &[u8]) -> Result<(usize, bool), u16> {
        use ChunkState::*;
        let mut i = 0;
        while i < input.len() {
            let b = input[i];
            match self.state {
                Size => match b {
                    b'0'..=b'9' | b'a'..=b'f' | b'A'..=b'F' if self.seen < 15 => {
                        self.size = self.size * 16 + (b as char).to_digit(16).unwrap_or(0) as usize;
                        self.seen += 1;
                    }
                    b';' if self.seen > 0 => self.state = Extension,
                    b'\r' if self.seen > 0 => self.state = SizeLf,
                    _ => return Err(400),
                },
                // A chunk extension means nothing to this server; it is read strictly and dropped.
                Extension => match b {
                    b'\r' => self.state = SizeLf,
                    b'\t' | b' '..=b'~' if self.seen < 256 => self.seen += 1,
                    _ => return Err(400),
                },
                SizeLf => {
                    if b != b'\n' {
                        return Err(400);
                    }
                    self.seen = 0;
                    if self.size == 0 {
                        self.state = TrailerStart;
                    } else if self.size > self.max - self.body.len() {
                        return Err(413);
                    } else {
                        self.state = Data;
                    }
                }
                Data => {
                    let n = self.size.min(input.len() - i);
                    self.body.extend_from_slice(&input[i..i + n]);
                    self.size -= n;
                    i += n;
                    if self.size == 0 {
                        self.state = DataCr;
                    }
                    continue;
                }
                DataCr if b == b'\r' => self.state = DataLf,
                DataLf if b == b'\n' => self.state = Size,
                // Trailer fields are read and dropped, within a small budget.
                TrailerStart if b == b'\r' => self.state = EndLf,
                TrailerStart | Trailer if b != b'\n' && self.seen < 8192 => {
                    self.seen += 1;
                    self.state = if b == b'\r' { TrailerLf } else { Trailer };
                }
                TrailerLf if b == b'\n' => self.state = TrailerStart,
                EndLf if b == b'\n' => {
                    self.state = Done;
                    return Ok((i + 1, true));
                }
                Done => return Ok((i, true)),
                _ => return Err(400),
            }
            i += 1;
        }
        Ok((i, matches!(self.state, Done)))
    }
}

/// Unix seconds as an HTTP date: `Thu, 03 Dec 2026 10:39:29 GMT`.
pub fn http_date(secs: u64) -> String {
    let (days, rem) = (secs / 86_400, secs % 86_400);
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    const DAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    format!("{}, {:02} {} {} {:02}:{:02}:{:02} GMT", DAYS[(days % 7) as usize], day, MONTHS[(month - 1) as usize], year, rem / 3600, rem % 3600 / 60, rem % 60)
}

/// The session cookie in development mode (plain HTTP on this machine), and the name every
/// server gave it before the `__Host-` one.
pub const SESSION_COOKIE: &str = "kumi_session";
/// The session cookie outside development mode. A browser accepts a cookie of this name only
/// with `Secure`, `Path=/` and no `Domain`, from the host itself over HTTPS, so a site on a
/// sibling subdomain cannot set one for this app.
pub const HOST_SESSION_COOKIE: &str = "__Host-kumi_session";

/// The name a server sets its session cookie under.
pub fn session_cookie_name(dev: bool) -> &'static str {
    if dev { SESSION_COOKIE } else { HOST_SESSION_COOKIE }
}

/// The session cookie a request carries. Outside development mode only `__Host-kumi_session`
/// is accepted, so a sibling subdomain cannot plant a plain `kumi_session` cookie. In
/// development mode (plain HTTP on loopback) `kumi_session` is used.
pub fn session_cookie(req: &Req, dev: bool) -> Option<&str> {
    if dev { req.cookie(SESSION_COOKIE).or_else(|| req.cookie(HOST_SESSION_COOKIE)) } else { req.cookie(HOST_SESSION_COOKIE) }
}

/// Render a declared app cookie mutation (`[effects] cookies = [...]`) as a `Set-Cookie` header.
/// Always sets `Path=/; HttpOnly; SameSite=Lax`, plus `; Secure` outside development mode.
pub fn app_set_cookie(dev: bool, change: &crate::run::CookieChange) -> String {
    let secure = if dev { "" } else { "; Secure" };
    match change {
        crate::run::CookieChange::Set { name, value, max_age } => {
            format!("{name}={value}; Path=/; HttpOnly; SameSite=Lax; Max-Age={max_age}{secure}")
        }
        crate::run::CookieChange::Clear { name } => {
            format!("{name}=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0{secure}")
        }
    }
}

/// The `Set-Cookie` lines that set (`Some`) or end (`None`) a session. Outside development
/// mode the cookie of the earlier name is ended with it, so that one session never lives
/// under two names.
pub fn session_set_cookies(dev: bool, value: Option<(&str, i64)>) -> Vec<String> {
    let secure = if dev { "" } else { "; Secure" };
    let gone = |name: &str| format!("{name}=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0{secure}");
    let mut out = vec![match value {
        Some((v, max_age)) => format!("{}={v}; Path=/; HttpOnly; SameSite=Lax; Max-Age={max_age}{secure}", session_cookie_name(dev)),
        None => gone(session_cookie_name(dev)),
    }];
    if !dev {
        out.push(gone(SESSION_COOKIE));
    }
    out
}
const SESSION_DAYS: i64 = 30;
/// Default session cookie lifetime in seconds (30 days).
pub const DEFAULT_SESSION_MAX_AGE_SECS: i64 = SESSION_DAYS * 86_400;
/// Default session cookie lifetime in milliseconds (30 days).
pub const SESSION_MS: i64 = SESSION_DAYS * 86_400_000;

static SESSION_MAX_AGE_SECS: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(DEFAULT_SESSION_MAX_AGE_SECS);
static SESSION_IDLE_SECS: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);

/// Configure the session cookie lifetime in seconds (clamped to `60..=31_536_000`, from `[sessions] max_age`).
pub fn set_session_max_age_secs(secs: i64) {
    SESSION_MAX_AGE_SECS.store(secs.clamp(60, 31_536_000), std::sync::atomic::Ordering::Release);
}

/// Active session cookie lifetime in seconds.
pub fn session_max_age_secs() -> i64 {
    SESSION_MAX_AGE_SECS.load(std::sync::atomic::Ordering::Acquire)
}

/// Configure the sliding session idle timeout in seconds (`0` disables; otherwise clamped to
/// `60..=31_536_000`, from `[sessions] idle_timeout`).
pub fn set_session_idle_secs(secs: i64) {
    let v = if secs <= 0 { 0 } else { secs.clamp(60, 31_536_000) };
    SESSION_IDLE_SECS.store(v, std::sync::atomic::Ordering::Release);
}

/// Active sliding session idle timeout in seconds (`0` when disabled).
pub fn session_idle_secs() -> i64 {
    SESSION_IDLE_SECS.load(std::sync::atomic::Ordering::Acquire)
}

/// Active session cookie lifetime in milliseconds (`[sessions] max_age`).
pub fn session_ms() -> i64 {
    session_max_age_secs() * 1000
}

fn b64url_encode(bytes: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity((bytes.len() * 4).div_ceil(3));
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(T[((n >> 18) & 63) as usize] as char);
        out.push(T[((n >> 12) & 63) as usize] as char);
        if chunk.len() > 1 {
            out.push(T[((n >> 6) & 63) as usize] as char);
        }
        if chunk.len() > 2 {
            out.push(T[(n & 63) as usize] as char);
        }
    }
    out
}

fn b64url_decode(s: &str) -> Option<Vec<u8>> {
    if s.is_empty() || s.len() % 4 == 1 {
        return None;
    }
    let val = |b: u8| -> Option<u32> {
        match b {
            b'A'..=b'Z' => Some((b - b'A') as u32),
            b'a'..=b'z' => Some((b - b'a' + 26) as u32),
            b'0'..=b'9' => Some((b - b'0' + 52) as u32),
            b'-' => Some(62),
            b'_' => Some(63),
            _ => None,
        }
    };
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    for chunk in s.as_bytes().chunks(4) {
        let a = val(chunk[0])?;
        let b = val(chunk[1])?;
        out.push(((a << 2) | (b >> 4)) as u8);
        if chunk.len() >= 3 {
            let c = val(chunk[2])?;
            out.push((((b & 0xf) << 4) | (c >> 2)) as u8);
            if chunk.len() == 4 {
                let d = val(chunk[3])?;
                out.push((((c & 0x3) << 6) | d) as u8);
            }
        }
    }
    Some(out)
}

fn sign_session_with_expiry(secret: &str, a: &Actor, exp_ms: i64, idle_until_ms: Option<i64>, began_ms: i64) -> String {
    let head = if a.sub.is_empty() { format!("{}", a.id) } else { format!("{}~{}", a.id, b64url_encode(a.sub.as_bytes())) };
    let mut body = format!("{head}.{}.{exp_ms}", a.role);
    // When it began is written down only where it does not follow from when it ends.
    let writes_began = session_ms() != SESSION_MS;
    if idle_until_ms.is_some() || writes_began {
        body.push('~');
        if let Some(idle) = idle_until_ms {
            body.push_str(&idle.to_string());
        }
    }
    if writes_began {
        body.push('~');
        body.push_str(&began_ms.to_string());
    }
    format!("{body}.{}", sha::hex(&sha::hmac(secret.as_bytes(), body.as_bytes())))
}

/// `id[~sub_b64url].role.expiry_ms[~[idle_until_ms][~began_ms]].signature`.
pub fn sign_session(secret: &str, a: &Actor, now_ms: i64) -> String {
    let exp_ms = now_ms + session_ms();
    let idle_secs = session_idle_secs();
    let idle_until = if idle_secs > 0 { Some((now_ms + idle_secs * 1000).min(exp_ms)) } else { None };
    sign_session_with_expiry(secret, a, exp_ms, idle_until, now_ms)
}

pub fn read_session(secret: &str, cookie: &str, now_ms: i64) -> Option<Actor> {
    read_session_until(secret, cookie, now_ms).map(|(actor, _)| actor)
}

/// What a valid session cookie says.
pub(crate) struct Session {
    pub actor: Actor,
    /// When it stops being valid, in milliseconds.
    pub until_ms: i64,
    /// When it was given out. Whether it is from before its user's sessions were ended
    /// depends on this (`SessionEnds::ended`), and a guess from `until_ms` and the setting
    /// of today is wrong as soon as `[sessions] max_age` changes: shortened from 30 days to
    /// one, every ended session of the last weeks would count as newer than its end.
    pub began_ms: i64,
    exp_ms: i64,
    idle_until_ms: Option<i64>,
}

pub(crate) fn read_session_parts(secret: &str, cookie: &str, now_ms: i64) -> Option<Session> {
    let (body, sig) = cookie.rsplit_once('.')?;
    if !sha::same(sha::hex(&sha::hmac(secret.as_bytes(), body.as_bytes())).as_bytes(), sig.as_bytes()) {
        return None;
    }
    // The id (with optional `~<b64url(sub)>`) is before the first dot and the expiry field after the last: a role may hold dots.
    let (id_part, rest) = body.split_once('.')?;
    let (role, times) = rest.rsplit_once('.')?;
    let (id_str, sub) = match id_part.split_once('~') {
        Some((i, s_b64)) => {
            let decoded = String::from_utf8(b64url_decode(s_b64)?).ok()?;
            if !crate::run::sub_ok(&decoded) {
                return None;
            }
            (i, decoded)
        }
        None => (id_part, String::new()),
    };
    let id: i64 = id_str.parse().ok()?;
    let mut times = times.splitn(3, '~');
    let exp_ms: i64 = times.next()?.parse().ok()?;
    let idle_until_ms: Option<i64> = match times.next() {
        None | Some("") => None,
        Some(idle) => Some(idle.parse().ok()?),
    };
    let began_ms: i64 = match times.next() {
        Some(began) => began.parse().ok()?,
        // Written without it: by a server with the standard lifetime. Where today's is
        // longer, the earlier of the two times, which ends too many sessions and never too few.
        None => exp_ms.saturating_sub(session_ms().max(SESSION_MS)),
    };
    // A shorter `max_age` holds for the sessions given out before it was set, too.
    let until_ms = exp_ms.min(began_ms.saturating_add(session_ms()));
    if until_ms < now_ms {
        return None;
    }
    if let Some(idle) = idle_until_ms
        && idle < now_ms
    {
        return None;
    }
    Some(Session { actor: Actor { sub, ..Actor::new(id, role) }, until_ms, began_ms, exp_ms, idle_until_ms })
}

/// `read_session`, with the time in milliseconds at which the cookie stops being valid.
pub fn read_session_until(secret: &str, cookie: &str, now_ms: i64) -> Option<(Actor, i64)> {
    read_session_parts(secret, cookie, now_ms).map(|s| (s.actor, s.until_ms))
}

/// When `[sessions] idle_timeout` is active and at least 25% of the idle window has elapsed
/// (or the cookie predates `idle_timeout`), emit refreshed `Set-Cookie` headers that extend the
/// idle deadline without extending the original absolute `max_age` expiry.
pub fn refresh_session_cookie(secret: &str, dev: bool, cookie: &str, now_ms: i64) -> Option<Vec<String>> {
    let idle_secs = session_idle_secs();
    if idle_secs <= 0 {
        return None;
    }
    let Session { actor, until_ms, began_ms, exp_ms, idle_until_ms: idle_until } = read_session_parts(secret, cookie, now_ms)?;
    let idle_ms = idle_secs * 1000;
    let new_idle = (now_ms + idle_ms).min(until_ms);
    let should_refresh = match idle_until {
        None => true,
        Some(prev) => new_idle > prev && (new_idle - prev) >= (idle_ms / 4).max(1),
    };
    if !should_refresh {
        return None;
    }
    let value = sign_session_with_expiry(secret, &actor, exp_ms, Some(new_idle), began_ms);
    let max_age = ((new_idle - now_ms) / 1000).max(1);
    Some(session_set_cookies(dev, Some((&value, max_age))))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sessions_and_fields() {
        let a = Actor::new(7, "admin");
        let c = sign_session("s3cret", &a, 1000);
        assert_eq!(read_session("s3cret", &c, 2000), Some(a));
        assert_eq!(read_session("other", &c, 2000), None);
        assert_eq!(read_session("s3cret", &c, 1000 + 31 * 86_400_000), None);
        let tampered = c.replacen("7.admin", "8.admin", 1);
        assert_eq!(read_session("s3cret", &tampered, 2000), None);
        // A role may hold dots: the id ends at the first one and the end time starts at the last.
        let dotted = Actor::new(7, "billing.admin.eu");
        let c = sign_session("s3cret", &dotted, 1000);
        assert_eq!(read_session_until("s3cret", &c, 2000), Some((dotted, 1000 + SESSION_DAYS * 86_400_000)));
        // Text/UUID subjects round-trip through the signed cookie alongside dotted roles and special chars.
        for sub in ["550e8400-e29b-41d4-a716-446655440000", "user_2abcXYZ", "ada.lovelace@example.com", "auth0|12345"] {
            let a = Actor::with_sub(sub, "org.admin");
            assert!(a.id > 0 && a.sub == sub);
            let tok = sign_session("s3cret", &a, 1000);
            assert_eq!(read_session("s3cret", &tok, 2000), Some(a));
            let bad = tok.replacen('~', "~X", 1);
            assert_eq!(read_session("s3cret", &bad, 2000), None);
        }

        let mut r = Req::test("POST", "/x?page=2", r#"{"name":"Ada","n":3,"ok":true,"gone":null}"#);
        r.params.push(("id", "42".into()));
        let f = Fields::from_req(&r).unwrap();
        assert_eq!(f.int("id"), Ok(Some(42)));
        assert_eq!(f.int("page"), Ok(Some(2)));
        assert_eq!(f.text("name"), Ok(Some("Ada".into())));
        assert_eq!(f.bool("ok"), Ok(Some(true)));
        assert_eq!(f.int("gone"), Ok(None));
        assert!(f.int("name").is_err());
        assert_eq!(url_decode("a%20b+c%C3%A9%"), "a b cé%");
        assert_eq!(redact_url("postgres://app:s3cr%40t@db.internal:5432/shop?options=x"), "postgres://app@db.internal:5432/shop");
        assert_eq!(redact_url("postgres://db/shop"), "postgres://db/shop");
        assert_eq!(redact_url("/var/lib/app.db"), "/var/lib/app.db");
        assert_eq!(parse_pairs("a=1&b=x%26y"), vec![("a".into(), "1".into()), ("b".into(), "x&y".into())]);
    }

    #[test]
    fn a_query_or_form_with_bytes_that_are_not_utf8_is_refused_not_repaired() {
        assert_eq!(url_decode_strict("a%20b+c%C3%A9"), Some("a b cé".to_string()));
        for bad in ["%FF", "caf%E9", "%C3", "%C3%28", "%ED%A0%80", "ok%80"] {
            assert_eq!(url_decode_strict(bad), None, "{bad}");
            assert!(pairs(&format!("q={bad}")).unwrap_err().contains("not UTF-8"), "{bad}");
            assert!(pairs(&format!("{bad}=1")).is_err(), "{bad}");
            // The request is refused as a whole, as one with a body that is not UTF-8 is.
            assert!(Fields::from_req(&Req::test("GET", &format!("/x?q={bad}"), "")).err().unwrap().contains("the query string cannot be read"), "{bad}");
            let mut form = Req::test("POST", "/x", &format!("name={bad}"));
            form.headers = vec![("content-type".into(), "application/x-www-form-urlencoded".into())];
            assert!(Fields::from_req(&form).err().unwrap().contains("not a form that can be read"), "{bad}");
        }
        assert!(pairs("q=%41&r=%E2%82%AC").is_ok());
    }

    #[test]
    fn a_post_without_a_page_to_go_to_goes_back_only_within_the_app() {
        let from = |referer: Option<&str>, host: Option<&str>| {
            let mut r = Req::test("POST", "/notes", "");
            if let Some(x) = referer {
                r.headers.push(("referer".into(), x.into()));
            }
            if let Some(x) = host {
                r.headers.push(("host".into(), x.into()));
            }
            back(&r)
        };
        // The app's own page: its path and query, nothing else of what the header says.
        assert_eq!(from(Some("https://shop.example/invoices/4?tab=lines#top"), Some("shop.example")), "/invoices/4?tab=lines");
        assert_eq!(from(Some("http://127.0.0.1:8080/"), Some("127.0.0.1:8080")), "/");
        assert_eq!(from(Some("https://SHOP.example/a"), Some("shop.example")), "/a");
        // Another site, another port, a name that only starts like ours, no host, no header, no http.
        for other in [
            "https://evil.example/login",
            "https://shop.example.evil.example/",
            "https://shop.example:8443/a",
            "https://shop.example@evil.example/a",
            "//evil.example/a",
            "/\\\\evil.example",
            "javascript:alert(1)",
            "data:text/html,x",
            "https://shop.example//evil.example/",
            "https://shop.example/a\\b",
            "https://shop.example/a b",
            "",
        ] {
            assert_eq!(from(Some(other), Some("shop.example")), "/", "{other}");
        }
        assert_eq!(from(None, Some("shop.example")), "/");
        assert_eq!(from(Some("https://shop.example/a"), None), "/");
    }

    #[test]
    fn paths_are_split_before_they_are_decoded() {
        assert_eq!(normalize_path("/"), Ok("/".into()));
        assert_eq!(normalize_path("/invoices/7/"), Ok("/invoices/7/".into()));
        assert_eq!(normalize_path("/a%20b/%C3%A9/c+d/..."), Ok("/a b/é/c+d/...".into()));
        assert_eq!(normalize_path("/%2e%2ehidden/.well-known"), Ok("/..hidden/.well-known".into()));
        // What comes out never holds more separators than what went in.
        for bad in [
            "",
            "a",
            "/a%2Fb",
            "/a%2fb",
            "/%2F",
            "/a%5cb",
            "/a\\b",
            "/a%00",
            "/a%1F",
            "/a%7f",
            "/.",
            "/..",
            "/a/%2E",
            "/a/%2e%2e/",
            "//",
            "/a//",
            "/%",
            "/%1",
            "/%g0",
            "/%80",
        ] {
            assert_eq!(normalize_path(bad), Err(()), "{bad:?}");
        }
    }

    #[test]
    fn text_input_never_holds_control_characters() {
        let text = |r: &Req| Fields::from_req(r).unwrap().text("name");
        // Query string, form and JSON: a zero byte or another control character is refused.
        for bad in ["a%00b", "%00", "a%01", "a%1Bb", "a%08"] {
            assert_eq!(text(&Req::test("GET", &format!("/x?name={bad}"), "")), Err("name".into()), "query {bad}");
            let mut form = Req::test("POST", "/x", &format!("name={bad}"));
            form.headers = vec![("content-type".into(), "application/x-www-form-urlencoded".into())];
            assert_eq!(text(&form), Err("name".into()), "form {bad}");
        }
        for bad in [r#"{"name":"a\u0000b"}"#, r#"{"name":"\u0000"}"#, r#"{"name":"a\u001fb"}"#, r#"{"name":"\b"}"#] {
            assert_eq!(text(&Req::test("POST", "/x", bad)), Err("name".into()), "json {bad}");
            assert_eq!(Fields::from_json(bad).unwrap().text("name"), Err("name".into()), "job payload {bad}");
        }
        // Tab, line feed and carriage return are text; so is everything from a space up.
        assert_eq!(text(&Req::test("GET", "/x?name=a%09b%0D%0Ac%7F%C3%A9", "")), Ok(Some("a\tb\r\nc\u{7f}é".into())));
        assert_eq!(text(&Req::test("POST", "/x", r#"{"name":"a\tb\nc"}"#)), Ok(Some("a\tb\nc".into())));
        // An empty form field is absent; an empty JSON string is a value.
        assert_eq!(text(&Req::test("GET", "/x?name=", "")), Ok(None));
        assert_eq!(text(&Req::test("POST", "/x", r#"{"name":""}"#)), Ok(Some(String::new())));
    }

    #[test]
    fn a_form_has_a_bounded_number_of_fields() {
        let many = "a&".repeat(MAX_PAIRS + 1);
        let mut form = Req::test("POST", "/x", &many);
        form.headers = vec![("content-type".into(), "application/x-www-form-urlencoded".into())];
        assert!(Fields::from_req(&form).err().is_some_and(|e| e.contains("more than 1000 fields")));
        assert!(Fields::from_req(&Req::test("GET", &format!("/x?{many}"), "")).is_err());
        let fits = "a=1&".repeat(MAX_PAIRS);
        assert!(Fields::from_req(&Req::test("GET", &format!("/x?{fits}"), "")).is_ok());
        assert_eq!(parse_pairs(&many).len(), MAX_PAIRS);
    }

    #[test]
    fn the_input_a_script_read_is_the_same_text_for_the_same_input() {
        let read = |target: &str, body: &str| {
            let mut req = Req::test("GET", target, body);
            req.params.push(("id", "7".into()));
            reading_input(|| {
                let f = Fields::from_req(&req).unwrap();
                (f.int("id"), f.text("q"), f.bool("open"), f.int("page"))
            })
            .1
            .unwrap()
        };
        let plain = read("/x?q=a+b&open=1", "");
        // Order, unknown fields, another spelling of a value, and where the value came from.
        assert_eq!(read("/x?open=true&junk=1&q=a%20b&more=2", ""), plain);
        assert_eq!(read("/x?open=on&q=a+b&page=", ""), plain);
        assert_eq!(read("/x", r#"{"q":"a b","open":true}"#), plain);
        // Another value is another text, and a value cannot pass for two fields.
        assert_ne!(read("/x?q=a+b&open=0", ""), plain);
        assert_ne!(read("/x?q=a+b&open=1&page=2", ""), plain);
        assert_ne!(read("/x?q=a+b%2F3%3B4%3Aopen%3Db&open=1", ""), plain);
        // Nothing is written down outside `reading_input`, and nothing is known without a `Fields`.
        let req = Req::test("GET", "/x?n=1", "");
        let f = Fields::from_req(&req).unwrap();
        assert_eq!(f.int("n"), Ok(Some(1)));
        assert_eq!(reading_input(|| 5), (5, None));
        assert_eq!(reading_input(|| Fields::from_req(&Req::test("GET", "/x?n=1", "")).is_ok()), (true, Some(String::new())));
        // A panic inside leaves no record behind for the thread's next call.
        assert!(std::panic::catch_unwind(|| reading_input(|| panic!("in a script"))).is_err());
        assert!(READ.with(|r| r.borrow().is_none()));
    }

    fn head(text: &str) -> Result<Head, u16> {
        let bytes = text.as_bytes();
        assert_eq!(head_end(bytes, 0), Some(bytes.len()), "the test head must end with an empty line: {text:?}");
        parse_head(bytes)
    }

    #[test]
    fn a_request_head_is_parsed() {
        let h = head("POST /invoices/7/lines?page=2&q=a+b HTTP/1.1\r\nHost: example.com\r\nContent-Type: application/json\r\nContent-Length: 12\r\nCookie: a=1\r\nCookie: kumi_session=xyz; b=2\r\n\r\n").ok().unwrap();
        assert_eq!((h.req.method.as_str(), h.req.path.as_str(), h.req.query.as_str()), ("POST", "/invoices/7/lines", "page=2&q=a+b"));
        assert_eq!(h.framing, Framing::Length(12));
        assert!(h.keep_alive && !h.expect_continue);
        assert_eq!(h.req.header("content-type"), Some("application/json"));
        // A session cookie in a second Cookie header is still found.
        assert_eq!(h.req.cookie("kumi_session"), Some("xyz"));
        assert_eq!(h.req.cookie("b"), Some("2"));
        assert_eq!(h.req.cookie("missing"), None);

        // In a path a plus is a plus, and escapes are decoded; the query is left for the field parser.
        let h = head("GET /a+b/%C3%A9%20x/?n=1+2&p=%2F HTTP/1.1\r\nhost: x\r\n\r\n").ok().unwrap();
        assert_eq!((h.req.path.as_str(), h.req.query.as_str()), ("/a+b/é x/", "n=1+2&p=%2F"));
        // The whole URL, as HTTP/1.1 says a server must accept: the path starts right after the authority.
        let h = head("GET http://example.com:8080/x/y?z=1 HTTP/1.1\r\nhost: example.com:8080\r\n\r\n").ok().unwrap();
        assert_eq!((h.req.path.as_str(), h.req.query.as_str()), ("/x/y", "z=1"));
        let h = head("GET HTTPS://example.com HTTP/1.1\r\nhost: Example.com\r\n\r\n").ok().unwrap();
        assert_eq!(h.req.path, "/");
        let h = head("GET http://example.com?next=/admin HTTP/1.1\r\nhost: example.com\r\n\r\n").ok().unwrap();
        assert_eq!((h.req.path.as_str(), h.req.query.as_str()), ("/", "next=/admin"));

        // Keep-alive: on by default in 1.1, off in 1.0 and when the client says close.
        assert!(!head("GET / HTTP/1.0\r\n\r\n").ok().unwrap().keep_alive);
        assert!(!head("GET / HTTP/1.1\r\nhost: x\r\nconnection: keep-alive, Close\r\n\r\n").ok().unwrap().keep_alive);
        // Expect: 100-continue, and only that.
        assert!(head("POST / HTTP/1.1\r\nhost: x\r\ncontent-length: 3\r\nexpect: 100-Continue\r\n\r\n").ok().unwrap().expect_continue);
        assert_eq!(head("POST / HTTP/1.1\r\nhost: x\r\nexpect: something-else\r\n\r\n").err(), Some(417));
        assert_eq!(head("GET / HTTP/1.1\r\nhost: x\r\ntransfer-encoding: Chunked\r\n\r\n").ok().unwrap().framing, Framing::Chunked);
    }

    #[test]
    fn a_head_two_parsers_could_read_differently_is_refused() {
        let cases: &[(&str, u16)] = &[
            // Framing: the length of the body must have one reading.
            ("POST / HTTP/1.1\r\nhost: x\r\ncontent-length: 5\r\ncontent-length: 5\r\n\r\n", 400),
            ("POST / HTTP/1.1\r\nhost: x\r\ncontent-length: 5\r\ncontent-length: 6\r\n\r\n", 400),
            ("POST / HTTP/1.1\r\nhost: x\r\ncontent-length: 5, 5\r\n\r\n", 400),
            ("POST / HTTP/1.1\r\nhost: x\r\ncontent-length: +5\r\n\r\n", 400),
            ("POST / HTTP/1.1\r\nhost: x\r\ncontent-length: -1\r\n\r\n", 400),
            ("POST / HTTP/1.1\r\nhost: x\r\ncontent-length: 0x10\r\n\r\n", 400),
            ("POST / HTTP/1.1\r\nhost: x\r\ncontent-length: 5 \t6\r\n\r\n", 400),
            ("POST / HTTP/1.1\r\nhost: x\r\ncontent-length:\r\n\r\n", 400),
            ("POST / HTTP/1.1\r\nhost: x\r\ncontent-length: 99999999999999999999\r\n\r\n", 400),
            ("POST / HTTP/1.1\r\nhost: x\r\ncontent-length: 5\r\ntransfer-encoding: chunked\r\n\r\n", 400),
            ("POST / HTTP/1.1\r\nhost: x\r\ntransfer-encoding: chunked\r\ncontent-length: 5\r\n\r\n", 400),
            ("POST / HTTP/1.1\r\nhost: x\r\ntransfer-encoding: chunked\r\ntransfer-encoding: chunked\r\n\r\n", 501),
            ("POST / HTTP/1.1\r\nhost: x\r\ntransfer-encoding: gzip, chunked\r\n\r\n", 501),
            ("POST / HTTP/1.1\r\nhost: x\r\ntransfer-encoding: identity\r\n\r\n", 501),
            ("POST / HTTP/1.1\r\nhost: x\r\ntransfer-encoding: xchunked\r\n\r\n", 501),
            ("POST / HTTP/1.0\r\ntransfer-encoding: chunked\r\n\r\n", 400),
            // Header syntax.
            ("GET / HTTP/1.1\r\nhost: x\r\ncontent-length : 5\r\n\r\n", 400),
            ("GET / HTTP/1.1\r\nhost: x\r\n transfer-encoding: chunked\r\n\r\n", 400),
            ("GET / HTTP/1.1\r\nhost: x\r\nx-a: b\r\n\tfolded\r\n\r\n", 400),
            ("GET / HTTP/1.1\r\nhost: x\r\nno colon here\r\n\r\n", 400),
            ("GET / HTTP/1.1\r\nhost: x\r\n: empty name\r\n\r\n", 400),
            ("GET / HTTP/1.1\r\nhost: x\r\nx-a: b\0c\r\n\r\n", 400),
            ("GET / HTTP/1.1\r\nhost: x\r\nx-a: b\rc\r\n\r\n", 400),
            ("GET / HTTP/1.1\r\nhost: x\r\nx-(a): b\r\n\r\n", 400),
            // Line endings: a bare line feed is not a line ending here.
            ("GET / HTTP/1.1\nhost: x\n\n", 400),
            ("GET / HTTP/1.1\r\nhost: x\nx-a: b\r\n\r\n", 400),
            // Host: exactly one in HTTP/1.1.
            ("GET / HTTP/1.1\r\n\r\n", 400),
            ("GET / HTTP/1.1\r\nhost: a\r\nhost: b\r\n\r\n", 400),
            // The request line.
            ("GET  HTTP/1.1\r\nhost: x\r\n\r\n", 400),
            ("GET /?a=\rb HTTP/1.1\r\nhost: x\r\n\r\n", 400),
            ("GET /?a=\0b HTTP/1.1\r\nhost: x\r\n\r\n", 400),
            ("GET / HTTP/1.0 HTTP/1.1\r\nhost: x\r\n\r\n", 400),
            ("GET  / HTTP/1.1\r\nhost: x\r\n\r\n", 400),
            ("GET / HTTP/1.1 \r\nhost: x\r\n\r\n", 400),
            ("GET /a b HTTP/1.1\r\nhost: x\r\n\r\n", 400),
            ("GET /\t HTTP/1.1\r\nhost: x\r\n\r\n", 400),
            ("GET / HTTP/2.0\r\nhost: x\r\n\r\n", 505),
            ("GET / HTTP/1.11\r\nhost: x\r\n\r\n", 505),
            ("GET / FTP/1.1\r\nhost: x\r\n\r\n", 400),
            ("GET /\r\nhost: x\r\n\r\n", 400),
            ("G@T / HTTP/1.1\r\nhost: x\r\n\r\n", 400),
            ("GET example.com:443 HTTP/1.1\r\nhost: x\r\n\r\n", 400),
            ("GET ftp://example.com/ HTTP/1.1\r\nhost: x\r\n\r\n", 400),
            // The target: origin-form, or the whole URL for the host the request is for. Nothing else.
            ("OPTIONS * HTTP/1.1\r\nhost: x\r\n\r\n", 400),
            ("GET http://other.example/admin HTTP/1.1\r\nhost: x\r\n\r\n", 400),
            ("GET http:///admin HTTP/1.1\r\nhost: x\r\n\r\n", 400),
            ("GET http://x@x/admin HTTP/1.1\r\nhost: x\r\n\r\n", 400),
            ("GET /a#b HTTP/1.1\r\nhost: x\r\n\r\n", 400),
            // The path: where its segments are must have one reading.
            ("GET /_kumi%2Fdata HTTP/1.1\r\nhost: x\r\n\r\n", 400),
            ("GET /admin%2fx HTTP/1.1\r\nhost: x\r\n\r\n", 400),
            ("GET /a%5Cb HTTP/1.1\r\nhost: x\r\n\r\n", 400),
            ("GET /a\\b HTTP/1.1\r\nhost: x\r\n\r\n", 400),
            ("GET /a%00b HTTP/1.1\r\nhost: x\r\n\r\n", 400),
            ("GET /a%0Ab HTTP/1.1\r\nhost: x\r\n\r\n", 400),
            ("GET /a/../b HTTP/1.1\r\nhost: x\r\n\r\n", 400),
            ("GET /a/./b HTTP/1.1\r\nhost: x\r\n\r\n", 400),
            ("GET /a/%2e%2E/b HTTP/1.1\r\nhost: x\r\n\r\n", 400),
            ("GET /a/.. HTTP/1.1\r\nhost: x\r\n\r\n", 400),
            ("GET //a HTTP/1.1\r\nhost: x\r\n\r\n", 400),
            ("GET /a//b HTTP/1.1\r\nhost: x\r\n\r\n", 400),
            ("GET /a%zzb HTTP/1.1\r\nhost: x\r\n\r\n", 400),
            ("GET /a% HTTP/1.1\r\nhost: x\r\n\r\n", 400),
            ("GET /a%4 HTTP/1.1\r\nhost: x\r\n\r\n", 400),
            ("GET /a%+1 HTTP/1.1\r\nhost: x\r\n\r\n", 400),
            ("GET /a%FFb HTTP/1.1\r\nhost: x\r\n\r\n", 400),
            ("GET http://x/a%2Fb HTTP/1.1\r\nhost: x\r\n\r\n", 400),
            ("\r\n\r\n", 400),
        ];
        for (text, want) in cases {
            assert_eq!(head(text).err(), Some(*want), "{text:?}");
        }
        let long = format!("GET /{} HTTP/1.1\r\nhost: x\r\n\r\n", "a".repeat(MAX_REQUEST_LINE));
        assert_eq!(head(&long).err(), Some(414));
        let many = format!("GET / HTTP/1.1\r\nhost: x\r\n{}\r\n", "x-a: b\r\n".repeat(MAX_HEADERS));
        assert_eq!(head(&many).err(), Some(431));
    }

    #[test]
    fn the_end_of_a_head_is_found_across_reads() {
        let text = b"GET / HTTP/1.1\r\nhost: x\r\n\r\nGET /next";
        for cut in 0..text.len() {
            // Whatever was searched before, the end is found once it is there, and not earlier.
            let found = head_end(&text[..cut], 0);
            assert_eq!(found, if cut >= 27 { Some(27) } else { None }, "cut at {cut}");
            assert_eq!(head_end(text, cut.min(26)), Some(27));
        }
        assert_eq!(head_end(b"GET / HTTP/1.1\n\nrest", 0), Some(16));
    }

    #[test]
    fn chunked_bodies_decode_whatever_the_read_sizes() {
        let wire = b"4\r\nWiki\r\n6;name=value\r\npedia \r\nE\r\nin \r\n\r\nchunks.\r\n0\r\nx-trailer: 1\r\n\r\nNEXT";
        for step in 1..wire.len() {
            let mut c = Chunked::new(1000);
            let (mut used, mut done) = (0, false);
            for piece in wire.chunks(step) {
                let (n, d) = c.feed(piece).unwrap();
                used += n;
                done = d;
                if d {
                    break;
                }
            }
            assert!(done, "step {step}");
            assert_eq!(c.body, b"Wikipedia in \r\n\r\nchunks.", "step {step}");
            assert_eq!(&wire[used..], b"NEXT", "step {step}");
        }
        let fails: &[(&[u8], u16)] = &[
            (b"5\r\nabc\r\n0\r\n\r\n", 400),   // shorter than it says
            (b"3\r\nabcde\r\n0\r\n\r\n", 400), // longer than it says
            (b"3\nabc\r\n0\r\n\r\n", 400),     // bare line feed after the size
            (b" 3\r\nabc\r\n0\r\n\r\n", 400),  // space before the size
            (b"+3\r\nabc\r\n0\r\n\r\n", 400),
            (b"0x3\r\nabc\r\n0\r\n\r\n", 400),
            (b"\r\nabc\r\n0\r\n\r\n", 400),         // no size at all
            (b"3;a=\x01\r\nabc\r\n0\r\n\r\n", 400), // control character in an extension
            (b"ffffffffffffffff\r\n", 400),         // a size that would overflow
            (b"3e9\r\n", 413),                      // bigger than the body limit
            (b"0\r\nbad trailer\nx: y\r\n\r\n", 400),
        ];
        for (wire, want) in fails {
            let mut c = Chunked::new(1000);
            assert_eq!(c.feed(wire).err(), Some(*want), "{:?}", String::from_utf8_lossy(wire));
        }
        // The limit counts the decoded body across chunks.
        let mut c = Chunked::new(5);
        assert_eq!(c.feed(b"3\r\nabc\r\n3\r\ndef\r\n0\r\n\r\n").err(), Some(413));
        let mut c = Chunked::new(6);
        assert_eq!(c.feed(b"3\r\nabc\r\n3\r\ndef\r\n0\r\n\r\n"), Ok((21, true)));
    }

    #[test]
    fn http_dates() {
        assert_eq!(http_date(0), "Thu, 01 Jan 1970 00:00:00 GMT");
        assert_eq!(http_date(784_111_777), "Sun, 06 Nov 1994 08:49:37 GMT");
        assert_eq!(http_date(1_709_164_800), "Thu, 29 Feb 2024 00:00:00 GMT");
        assert_eq!(http_date(1_796_294_369), "Thu, 03 Dec 2026 10:39:29 GMT");
    }

    #[test]
    fn redirect_safe_allows_safe_urls_and_refuses_unsafe() {
        for (status, url) in [
            (301, "https://example.com/landing?ref=1"),
            (302, "http://127.0.0.1:8080/callback"),
            (303, "/invoices/42"),
            (307, "/"),
            (308, "https://sub.example.org/a/b"),
        ] {
            let r = Resp::redirect_safe(status, url);
            assert_eq!(r.status, status, "{url}");
            assert_eq!(r.headers, vec![("location".to_string(), url.to_string())]);
        }
        for (status, bad) in [
            (302, "javascript:alert(1)"),
            (302, "JAVASCRIPT:alert(1)"),
            (302, "data:text/html,<script>alert(1)</script>"),
            (302, "//evil.example/phish"),
            (302, "/\\evil.example/phish"),
            (302, ""),
            (302, "https://ok.example/\r\nSet-Cookie: a=b"),
            (302, "/ok\nLocation: https://evil.example"),
            (302, "/ok\x00bad"),
            (200, "/ok"),
            (404, "https://ok.example/"),
        ] {
            let r = Resp::redirect_safe(status, bad);
            assert_eq!(r.status, 500, "{status} {bad:?}");
            assert!(r.headers.iter().all(|(k, _)| !k.eq_ignore_ascii_case("location")), "{bad:?}: {:?}", r.headers);
        }
    }

    #[test]
    fn loopback_rejects_spoofed_brackets_and_non_numeric_ports() {
        for good in ["localhost", "LOCALHOST:8080", "127.0.0.1", "127.0.0.1:3000", "127.8.9.1:80", "[::1]", "[::1]:8080"] {
            assert!(loopback(good), "expected loopback: {good}");
        }
        for bad in [
            "[::1].evil.com",
            "[::1].evil.com:8080",
            "[127.0.0.1]evil.com",
            "[::1]:abc",
            "[::1]:",
            "[::1",
            "localhost:abc",
            "localhost:",
            "127.0.0.1:evil",
            "localhost.evil.com",
            "0.0.0.0:8080",
        ] {
            assert!(!loopback(bad), "must not count as loopback: {bad}");
        }
    }

    #[test]
    fn fields_from_req_reads_multipart_text_fields_without_files() {
        let mut req = Req {
            method: "POST".into(),
            path: "/speak".into(),
            headers: vec![("content-type".into(), "multipart/form-data; boundary=----FormBoundary123".into())],
            body: concat!(
                "------FormBoundary123\r\n",
                "Content-Disposition: form-data; name=\"voice\"\r\n\r\n",
                "alice\r\n",
                "------FormBoundary123\r\n",
                "Content-Disposition: form-data; name=\"text\"\r\n\r\n",
                "hello world\r\n",
                "------FormBoundary123--\r\n",
            )
            .as_bytes()
            .to_vec(),
            ..Req::default()
        };
        let f = Fields::from_req(&req).expect("multipart text fields parse");
        assert_eq!(f.text("voice").unwrap(), Some("alice".to_string()));
        assert_eq!(f.text("text").unwrap(), Some("hello world".to_string()));

        // Missing boundary is refused clearly instead of producing misleading missing-field errors.
        req.headers = vec![("content-type".into(), "multipart/form-data".into())];
        let err = Fields::from_req(&req).err().expect("missing boundary refused");
        assert!(err.contains("boundary"), "{err}");

        // An unexpected non-empty file upload on a non-file action is refused clearly.
        req.headers = vec![("content-type".into(), "multipart/form-data; boundary=----FormBoundary123".into())];
        req.body = concat!(
            "------FormBoundary123\r\n",
            "Content-Disposition: form-data; name=\"clip\"; filename=\"a.wav\"\r\n",
            "Content-Type: audio/wav\r\n\r\n",
            "RIFF\r\n",
            "------FormBoundary123--\r\n",
        )
        .as_bytes()
        .to_vec();
        let err = Fields::from_req(&req).err().expect("unexpected file refused");
        assert!(err.contains("multipart/form-data"), "{err}");
    }

    /// What a form's field names spell is built, turned into JSON and dropped by functions
    /// that call themselves once per step, so a name of a hundred thousand steps ended the
    /// process with a stack overflow: one request without a session took the server down.
    #[test]
    fn a_form_name_with_thousands_of_steps_is_an_invalid_field_and_not_a_stack_overflow() {
        for (step, times) in [(".a", 400_000), ("[0]", 300_000), (".a[1]", 150_000)] {
            let mut r = Req::test("POST", "/x", "");
            r.headers = vec![("content-type".into(), "application/x-www-form-urlencoded".into())];
            r.body = format!("lines{}=1", step.repeat(times)).into_bytes();
            let f = Fields::from_req(&r).unwrap();
            assert_eq!(f.tree("lines"), Err(()), "{times} times `{step}`");
        }
        // What a declared type can hold is far below the bound.
        let mut r = Req::test("POST", "/x", "");
        r.headers = vec![("content-type".into(), "application/x-www-form-urlencoded".into())];
        r.body = b"lines[0].a[1].b.c=1".to_vec();
        let (tree, form) = Fields::from_req(&r).unwrap().tree("lines").unwrap().unwrap();
        assert_eq!((tree.to_string().as_str(), form), (r#"[{"a":[{"b":{"c":"1"}}]}]"#, true));
        let at = format!("lines{}=1", ".a".repeat(MAX_STEPS));
        r.body = at.clone().into_bytes();
        assert!(Fields::from_req(&r).unwrap().tree("lines").is_ok());
        r.body = at.replacen("lines", "lines.a", 1).into_bytes();
        assert_eq!(Fields::from_req(&r).unwrap().tree("lines"), Err(()));
    }

    /// A browser refuses `__Host-` names from a sibling subdomain, and lets it set a name that
    /// begins with some other kind of space. That is another cookie, and stays one.
    #[test]
    fn a_cookie_whose_name_begins_with_an_odd_space_is_another_cookie() {
        let with = |cookies: &str| {
            let mut r = Req::test("GET", "/", "");
            r.headers.push(("cookie".into(), cookies.into()));
            r
        };
        for space in ["\u{2000}", "\u{a0}", "\u{3000}", "\u{85}", "\u{b}", "\u{c}"] {
            let planted = with(&format!("{space}__Host-kumi_session=evil; __Host-kumi_session=own"));
            assert_eq!(planted.cookie("__Host-kumi_session"), Some("own"), "{space:?}");
            assert_eq!(with(&format!("{space}__Host-kumi_session=evil")).cookie("__Host-kumi_session"), None, "{space:?}");
        }
        assert_eq!(with("a=1;\t __Host-kumi_session=own \t; b=2").cookie("__Host-kumi_session"), Some("own"));
    }
}
