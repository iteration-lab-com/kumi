//! Requests to other servers, for scripts that declare the hosts they talk to
//! (`[effects] http = [...]`, which adds `cx.http`).
//!
//! Two ways to send, chosen per call:
//!
//! - **Stored** (`post_json_later`): the request is written with the script's transaction and
//!   sent by the worker after the commit, with retries. Stored exactly once, delivered at
//!   least once, with the same `Idempotency-Key` header every time.
//! - **Waited for** (`get`, `post_json`, `post_form`): the script gets the answer. A
//!   transaction never waits on the network, so the transaction the script has open is ended
//!   first, which is refused once it has written (see `tx`).
//!
//! A request can only go to a host the script declared: checked here for every request, and
//! by `kumi check` where the address is written out in the body. The transport is an
//! in-process HTTP/1.1 client over the shared `rustls` TLS layer (`tls.rs`), with a bounded
//! keep-alive connection pool per `(scheme, host, port)`. Request bodies, headers and paths
//! are never logged.
//!
//! Files go both ways without being read into an answer: `get_file` saves an answer's body
//! to a file piece by piece, held to a size and to the content types the script names, and
//! `post_file`/`put_file` send a file's bytes as the body under its own content type.
use crate::db::{Conn, DbError, Val};
use crate::files::{File, Rule};
use crate::json::{self, Json};
use crate::multipart::{Bytes, TempFile, Upload};
use crate::run::Rng;
use crate::tx::Shared;
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::io::{self, ErrorKind, Read, Write};
use std::net::{IpAddr, SocketAddr, TcpStream, ToSocketAddrs};
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// The sentinel `Host.header` value stored in `HttpOut`/`kumi_http` for HTTP Basic auth
/// (`Authorization: Basic <base64(secret)>`, where the secret holds `client_id:client_secret`).
pub const BASIC_AUTH: &str = ":basic:";

/// The sentinel `Host.header` value stored in `HttpOut`/`kumi_http` for secrets placed inside
/// the URL path or query via `{secret}` (`url_secret = true`), substituted only on the wire.
pub const URL_SECRET: &str = ":url:";

static DEFAULT_UA: OnceLock<&'static str> = OnceLock::new();

/// Set the app-wide default `User-Agent` header for outbound HTTP requests (`[http] user_agent`
/// in `kumi.toml`). A host's own `user_agent` or a per-call `.header("user-agent", ...)`
/// overrides it.
pub fn set_default_user_agent(ua: &'static str) {
    let _ = DEFAULT_UA.set(ua);
}

/// A host a script declared.
pub struct Host {
    pub host: &'static str,
    /// The environment variable whose value is sent to this host with every request.
    pub secret: Option<&'static str>,
    /// The header it is sent in. Without one: `authorization: Bearer <secret>`.
    pub header: Option<&'static str>,
    /// What a request to this host is answered with in tests when the example says nothing.
    pub answer: (i64, &'static str),
    /// The headers a body may set on a request to this host, in lower case.
    pub headers: &'static [&'static str],
    /// Whether a body may send this host a token the host itself gave out, as
    /// `authorization: Bearer <token>` (`cx.http.bearer`).
    pub bearer: bool,
    /// The form field the secret is sent as, with form posts only (an OAuth client's
    /// `client_secret`). Then it is in no header.
    pub field: Option<&'static str>,
    /// Optional per-host request timeout in seconds (`1..=300`); `None` uses `KUMI_HTTP_TIMEOUT` (default 10s).
    pub timeout_secs: Option<u64>,
    /// Optional per-host max response/request body bytes (`1024..=50_000_000`); `None` uses 1 MiB.
    pub max_bytes: Option<usize>,
    /// Optional per-host `User-Agent` header overriding the default `"kumi"`.
    pub user_agent: Option<&'static str>,
    /// Follow HTTP 301/302/303/307/308 redirects (up to 5 hops on GET) while re-checking the host
    /// allowlist and private-IP SSRF guard on every hop and stripping credentials if the host changes.
    pub follow_redirects: bool,
    /// Send the host secret as HTTP Basic auth (`Authorization: Basic <base64(secret)>`),
    /// for OAuth token endpoints (Zoom, GoTo, etc.) whose secret is `client_id:client_secret`.
    pub basic: bool,
    /// Allow `cx.http.authorization(&value)` to send a raw `Authorization` header (without `Bearer `)
    /// to this named host (e.g. APIs that expect `Authorization: <api_key>`).
    pub raw_authorization: bool,
    /// For `{ host = "*" }` only: transparently rewrite pasted `http://` URLs to `https://`
    /// before checking the private-IP guard and sending.
    pub upgrade_http: bool,
    /// For `{ host = "*" }` only (mutually exclusive with `upgrade_http`): permit plain `http://`
    /// URLs (and redirects to `http://`) on read-only `GET` requests while keeping the resolved-IP
    /// private-network SSRF guard and DNS pinning active on every hop.
    pub allow_http: bool,
    /// On a named host only (refused on `"*"`): allow plain `http://` and private/Tailscale
    /// addresses for internal control planes talking to trusted nodes.
    pub allow_private: bool,
    /// Secrets injected into a JSON request body at dot-separated object paths (e.g.
    /// `("configuration.account_key", "AZURE_RECORDINGS_ACCOUNT_KEY")`) only on the wire,
    /// never exposed to the script body or logs.
    pub json_secrets: &'static [(&'static str, &'static str)],
}

/// A public-only allowlist. The marker survives in the outbox so delivery
/// rechecks membership even after a restart with different settings.
pub const HOST_LIST_PREFIX: &str = "env:";

fn listed(name: &str, host: &str, testing: bool) -> bool {
    let value = if testing { crate::run::test_env_get(name) } else { std::env::var(name).ok() };
    value.is_some_and(|v| v.split(',').any(|entry| entry.trim().eq_ignore_ascii_case(host)))
}

impl Host {
    fn public_list(&self) -> bool {
        self.host.starts_with(HOST_LIST_PREFIX)
    }

    /// True when this host entry is configured via an environment variable (`host_env = "VAR"`,
    /// encoded internally as `"$VAR"`).
    pub(crate) fn is_env_host(&self) -> bool {
        self.host.starts_with(ENV_HOST_PREFIX) || self.public_list()
    }

    /// True when `candidate` (lower-case host without port) matches this entry.
    pub(crate) fn matches(&self, candidate: &str, testing: bool) -> bool {
        if let Some(name) = self.host.strip_prefix(HOST_LIST_PREFIX) {
            listed(name, candidate, testing)
        } else if let Some(env_name) = self.host.strip_prefix(ENV_HOST_PREFIX) {
            if testing {
                match crate::run::test_env_get(env_name) {
                    Some(v) => normalize_env_host(&v).is_some_and(|h| h.eq_ignore_ascii_case(candidate)),
                    None => !candidate.is_empty(),
                }
            } else {
                ENV_HOSTS.get().and_then(|v| v.iter().find(|(k, _)| *k == env_name)).is_some_and(|(_, h)| h.eq_ignore_ascii_case(candidate))
            }
        } else {
            self.host.eq_ignore_ascii_case(candidate)
        }
    }
}

fn find_declared_host<'a>(hosts: &'a [Host], candidate: &str, testing: bool) -> Option<&'a Host> {
    hosts
        .iter()
        .find(|h| !h.is_env_host() && h.host != ANY_HOST && h.host.eq_ignore_ascii_case(candidate))
        .or_else(|| hosts.iter().find(|h| h.is_env_host() && h.matches(candidate, testing)))
        .or_else(|| hosts.iter().find(|h| h.host == ANY_HOST))
}

/// The answer to a request the script waited for. `status` 0 means no answer came: the
/// server could not be reached, or did not answer in time; `error` holds a stable reason
/// code (`""` when `status > 0`, otherwise one of `"private_address"`, `"invalid_url"`,
/// `"timeout"`, `"dns"`, `"tls"`, `"connect"`, `"redirect"`, `"too_large"`, `"network"`).
#[derive(Debug, Clone, PartialEq)]
pub struct HttpAnswer {
    pub status: i64,
    pub body: String,
    pub headers: Vec<(String, String)>,
    /// The URL that actually answered the request (equals the requested URL unless redirects
    /// were followed under `follow_redirects = true`).
    pub final_url: String,
    /// Elapsed round-trip time in milliseconds (`0` for offline/test answers).
    pub ms: i64,
    /// Stable reason code when `status == 0` (`""` when a response was received).
    pub error: String,
}

/// Stable reason codes allowed for `HttpAnswer.error` (and `[[example]]` `http = [{ status = 0, error = "..." }]`).
pub const HTTP_ERROR_KINDS: &[&str] = &["private_address", "invalid_url", "timeout", "dns", "tls", "connect", "redirect", "too_large", "network"];

fn classify_error_kind(why: &str) -> &'static str {
    if why.contains("private network") || why.contains("private address") || why.contains("under \"*\" may go to") {
        "private_address"
    } else if why.contains("timed out") || why.contains("deadline") || why.contains("in time") {
        "timeout"
    } else if why.contains("could not be resolved") {
        "dns"
    } else if why.contains("TLS") || why.contains("certificate") {
        "tls"
    } else if why.contains("redirect") {
        "redirect"
    } else if why.contains("larger than") || why.contains("too many response headers") || why == NO_ROOM {
        "too_large"
    } else if why.contains("refused the connection") || why.contains("could not be opened") || why.contains("ended before an answer") {
        "connect"
    } else if why.contains("not an address") || why.contains("address is not one") || why.contains("https://") {
        "invalid_url"
    } else {
        "network"
    }
}

impl HttpAnswer {
    pub fn none() -> HttpAnswer {
        HttpAnswer { status: 0, body: String::new(), headers: Vec::new(), final_url: String::new(), ms: 0, error: String::new() }
    }
    pub fn failed(kind: &str) -> HttpAnswer {
        HttpAnswer { status: 0, body: String::new(), headers: Vec::new(), final_url: String::new(), ms: 0, error: kind.to_string() }
    }
    /// A status from 200 to 299.
    pub fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }
    /// Parse the response body as JSON (`Json`).
    pub fn json(&self) -> Result<Json, String> {
        json::parse(&self.body)
    }
    /// Look up a response header by name (case-insensitive).
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }
    /// The value at `path` in a JSON body: keys and list positions joined by dots (`data.0.id`).
    fn at(&self, path: &str) -> Option<Json> {
        let mut v = json::parse(&self.body).ok()?;
        for part in path.split('.').filter(|p| !p.is_empty()) {
            v = match v {
                Json::Obj(kv) => kv.into_iter().find(|(k, _)| k == part)?.1,
                Json::Arr(mut a) => {
                    let i: usize = part.parse().ok()?;
                    if i >= a.len() {
                        return None;
                    }
                    a.swap_remove(i)
                }
                _ => return None,
            };
        }
        Some(v)
    }
    /// A text value of a JSON body, by path. `None` when it is absent or not text.
    pub fn text(&self, path: &str) -> Option<String> {
        match self.at(path)? {
            Json::Str(s) => Some(s),
            _ => None,
        }
    }
    /// A whole number of a JSON body, by path.
    pub fn int(&self, path: &str) -> Option<i64> {
        self.at(path)?.as_int()
    }
    /// A `true` or `false` of a JSON body, by path.
    pub fn flag(&self, path: &str) -> Option<bool> {
        match self.at(path)? {
            Json::Bool(b) => Some(b),
            _ => None,
        }
    }
    /// Alias for [`HttpAnswer::flag`]: a `true` or `false` of a JSON body, by path.
    pub fn bool(&self, path: &str) -> Option<bool> {
        self.flag(path)
    }
    /// Owned array items at `path` in a JSON body (empty when absent or not an array).
    pub fn items(&self, path: &str) -> Vec<Json> {
        match self.at(path) {
            Some(Json::Arr(a)) => a,
            _ => Vec::new(),
        }
    }
}

/// `s` as a JSON string, quotes included: the way to put text into a JSON body.
pub fn json_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    json::str_into(&mut out, s);
    out
}

/// A request of one call, as it was made or stored.
#[derive(Debug, Clone, PartialEq)]
pub struct HttpOut {
    pub script: &'static str,
    pub method: &'static str,
    pub url: String,
    /// The body's content type; empty for a request without a body.
    pub ctype: String,
    pub body: String,
    /// Sent as `Idempotency-Key` with every request that has a body.
    pub key: String,
    /// Whether the body chose the key (`cx.http.key`): then it is what the body made of the
    /// app's own data, the same for every call about the same thing, and an example sees it.
    pub own_key: bool,
    /// Stored with the transaction and sent after the commit.
    pub later: bool,
    pub secret: Option<&'static str>,
    pub header: Option<&'static str>,
    /// The form field the secret is added as when the request is sent (never before: it is
    /// in no stored body and no test's view of the request).
    pub field: Option<&'static str>,
    /// The headers the body set for this request, from the host's declared list: (name, value).
    pub headers: Vec<(String, String)>,
    /// A file sent as the body (`post_file`, `put_file`): its bytes go out under its own
    /// content type, and `body` is empty.
    pub file: Option<File>,
    /// JSON object paths to inject with named secrets on the wire (`(dot_path, env_name)`).
    pub json_secrets: &'static [(&'static str, &'static str)],
}

/// Inject secret values (or test placeholders) into a JSON object body at each dot-separated
/// path `(path, env_name)`. Existing sibling keys are preserved; absent intermediate objects
/// are created. Returns a clean error (never containing a secret value) if `body` is not a
/// JSON object or an intermediate path segment is a non-object value.
pub(crate) fn inject_json_secrets(body: &str, pairs: &[(&str, &str)], mut lookup: impl FnMut(&str) -> Result<String, String>) -> Result<String, String> {
    let mut doc = json::parse(body).map_err(|_| "cx.http: `json_secrets` requires a valid JSON object body".to_string())?;
    if !matches!(doc, Json::Obj(_)) {
        return Err("cx.http: `json_secrets` requires a JSON object body at the top level".to_string());
    }
    for (path, env_name) in pairs {
        let val = lookup(env_name)?;
        let parts: Vec<&str> = path.split('.').collect();
        let mut cur = &mut doc;
        for seg in &parts[..parts.len() - 1] {
            let Json::Obj(kv) = cur else {
                return Err(format!("cx.http: `json_secrets` path `{path}` cannot traverse a non-object value"));
            };
            if let Some(pos) = kv.iter().position(|(k, _)| k == seg) {
                if matches!(kv[pos].1, Json::Null) {
                    kv[pos].1 = Json::Obj(Vec::new());
                } else if !matches!(kv[pos].1, Json::Obj(_)) {
                    return Err(format!("cx.http: `json_secrets` path `{path}` conflicts with non-object field `{seg}`"));
                }
                cur = &mut kv[pos].1;
            } else {
                kv.push(((*seg).to_string(), Json::Obj(Vec::new())));
                cur = &mut kv.last_mut().unwrap().1;
            }
        }
        let leaf = *parts.last().unwrap();
        let Json::Obj(kv) = cur else {
            return Err(format!("cx.http: `json_secrets` path `{path}` cannot traverse a non-object value"));
        };
        if let Some(pos) = kv.iter().position(|(k, _)| k == leaf) {
            kv[pos].1 = Json::Str(val);
        } else {
            kv.push((leaf.to_string(), Json::Str(val)));
        }
    }
    Ok(doc.to_text())
}

impl HttpOut {
    /// What an example's `http_contains` is looked for in: the method and the address, the
    /// headers the body set (one `name: value` line each), any declared secret injection shown
    /// by env-var name placeholder (never its value), then the body.
    pub fn shown(&self) -> String {
        let key = if self.own_key { format!("idempotency-key: {}\n", self.key) } else { String::new() };
        let shown_url = match (self.secret, self.header) {
            (Some(name), Some(URL_SECRET)) => self.url.replace("{secret}", &format!("<{name}>")),
            _ => self.url.clone(),
        };
        let auth = match (self.secret, self.header, self.field) {
            (Some(name), _, Some(field)) => format!("{field}=<{name}>\n"),
            (Some(_), Some(URL_SECRET), None) => String::new(),
            (Some(name), Some(BASIC_AUTH), None) => format!("authorization: Basic <{name}>\n"),
            (Some(name), Some(h), None) if h != ANY_HOST && h != ANY_HOST_HTTP => format!("{h}: <{name}>\n"),
            (Some(name), None, None) => format!("authorization: Bearer <{name}>\n"),
            _ => String::new(),
        };
        let shown_body = if !self.json_secrets.is_empty() {
            inject_json_secrets(&self.body, self.json_secrets, |name| Ok(format!("<{name}>"))).unwrap_or_else(|_| self.body.clone())
        } else {
            self.body.clone()
        };
        let ctype = if self.file.is_none() && !self.ctype.is_empty() && self.ctype != JSON && self.ctype != FORM {
            format!("content-type: {}\n", self.ctype)
        } else {
            String::new()
        };
        let file = self.file.as_ref().map(|f| format!("file {} {} {} bytes", f.name, f.content_type, f.size)).unwrap_or_default();
        format!("{} {}\n{key}{auth}{ctype}{}{}{file}", self.method, shown_url, self.header_lines().unwrap_or_default(), shown_body)
    }
    /// The body's own headers as they are stored with a request that is sent later.
    fn header_lines(&self) -> Option<String> {
        (!self.headers.is_empty()).then(|| self.headers.iter().map(|(k, v)| format!("{k}: {v}\n")).collect())
    }
}

/// Stored header lines, read back.
fn headers_of(lines: Option<&str>) -> Vec<(String, String)> {
    lines.unwrap_or("").lines().filter_map(|l| l.split_once(": ")).map(|(k, v)| (k.to_string(), v.to_string())).collect()
}

/// The answers a call already got, kept across the runs of one call that PostgreSQL made
/// run again: the second run gets the first run's answers instead of asking twice.
/// A file an answer was saved to (`get_file`) is kept with it, so the second run is given
/// the same file.
#[derive(Default)]
pub struct Memo(Vec<(u64, HttpAnswer, Option<Arc<Upload>>)>);

/// The capability: `cx.http`.
pub struct Http<'a> {
    script: &'static str,
    hosts: &'static [Host],
    tx: Shared<'a>,
    rng: Rng,
    job: bool,
    test: bool,
    started: Instant,
    sent: Vec<HttpOut>,
    refused: Option<DbError>,
    memo: Memo,
    made: usize,
    /// Headers set with `header` for the request that comes next.
    pending: Vec<(String, String)>,
    /// A token set with `bearer` for the request that comes next.
    token: Option<String>,
    /// A raw `Authorization` header value set with `authorization` for the request that comes next.
    raw_auth: Option<String>,
    /// A key set with `key` for the request that comes next.
    own_key: Option<String>,
    /// Retry budget set with `retries` for the waited request that comes next (`0..=5`).
    pending_retries: Option<i64>,
    /// Why the last request got no answer, in words that hold nothing of the request.
    why: String,
}

impl<'a> Http<'a> {
    pub fn new(script: &'static str, hosts: &'static [Host], tx: Shared<'a>, seed: u64, job: bool, test: bool, memo: Memo) -> Http<'a> {
        Http {
            script,
            hosts,
            tx,
            // Its tokens are the keys of requests, and those are the call's, not the
            // system's: a call that is run again must send its requests under the same
            // keys, in a server too. They are not secrets.
            rng: Rng::with_tokens(seed ^ 0x0B0E_17A5_C0FF_EE11, false),
            job,
            test,
            started: Instant::now(),
            sent: Vec::new(),
            refused: None,
            memo,
            made: 0,
            pending: Vec::new(),
            token: None,
            raw_auth: None,
            own_key: None,
            pending_retries: None,
            why: String::new(),
        }
    }

    /// Set a header on the next request, and on that one only: `cx.http.header("x-request-id",
    /// &id).post_json(url, body)`. The name must be one the host declares under `headers`;
    /// any other fails the call. The value is one line.
    pub fn header(&mut self, name: &str, value: &str) -> &mut Self {
        self.pending.push((name.to_ascii_lowercase(), value.to_string()));
        self
    }

    /// Send the next request, and that one only, with `authorization: Bearer <token>`: a
    /// token this host gave out a moment ago (an OAuth access token), sent back to it. The
    /// host must say `bearer = true`; any other fails the call, and so does a request that
    /// is stored for later, since a token is not kept in the database.
    pub fn bearer(&mut self, token: &str) -> &mut Self {
        self.token = Some(token.to_string());
        self
    }

    /// Send the next request, and that one only, with a raw `authorization: <value>` header
    /// (without the `Bearer ` prefix). The host must declare `raw_authorization = true` under
    /// `[effects] http`; refused for stored (`post_json_later`) requests.
    pub fn authorization(&mut self, value: &str) -> &mut Self {
        self.raw_auth = Some(value.to_string());
        self
    }

    /// Give the next request, and that one only, an `Idempotency-Key` of the script's own
    /// making: `cx.http.key(&format!("checkout-{}", order.id)).post_form(url, &fields)`.
    ///
    /// Without it a request's key belongs to the call: the same when the server runs the
    /// call again by itself, another one for every new call. So when a caller tries again
    /// after an answer that never arrived, the receiver sees a second request and does the
    /// work twice. A key made from what the request is *about* (an order's id, an id the
    /// caller sent) is the same for every such try, and a receiver that honours keys answers
    /// the second with what it answered the first.
    ///
    /// One to 255 printable characters without a space; anything else fails the call. It
    /// goes out as written: it is not a secret, and nothing secret belongs in it.
    pub fn key(&mut self, key: &str) -> &mut Self {
        self.own_key = Some(key.to_string());
        self
    }

    /// Retry the next waited request up to `max_retries` times (`0..=5`) on transient
    /// failures (HTTP 408, 409, 429, 500, 502, 503, 504 or network/timeout errors), waiting
    /// with exponential backoff (0.5 s, 1 s, 2 s, 4 s, 8 s) or numeric `Retry-After` (capped
    /// at 15 s) while staying within the call's deadline. Not for `post_json_later`.
    pub fn retries(&mut self, max_retries: i64) -> &mut Self {
        self.pending_retries = Some(max_retries);
        self
    }

    /// `GET url`, waited for.
    pub fn get(&mut self, url: &str) -> HttpAnswer {
        self.wait("GET", url, "", String::new())
    }

    /// `POST url` with a JSON body, waited for.
    pub fn post_json(&mut self, url: &str, body: &str) -> HttpAnswer {
        self.wait("POST", url, "application/json", body.to_string())
    }

    /// `POST url` with a JSON body and stream the response body line-by-line into `on_line`
    /// as chunks arrive (zero buffering). Return `false` from `on_line` to stop reading early.
    /// Non-2xx responses do not invoke `on_line`; their body is returned in `HttpAnswer.body`.
    pub fn stream_post_json<F>(&mut self, url: &str, body: &str, on_line: F) -> HttpAnswer
    where
        F: FnMut(&str) -> bool,
    {
        self.stream_wait("POST", url, "application/json", body.to_string(), on_line)
    }

    /// `POST url` with a JSON body and stream a Server-Sent Events (`text/event-stream`)
    /// response (such as OpenRouter / OpenAI / Anthropic LLM completions) into
    /// `on_event(event_name, data)` as each event arrives. Return `false` to stop early.
    pub fn stream_post_json_sse<F>(&mut self, url: &str, body: &str, mut on_event: F) -> HttpAnswer
    where
        F: FnMut(&str, &str) -> bool,
    {
        let mut event_name = String::new();
        let mut data_lines: Vec<String> = Vec::new();
        let mut stopped = false;
        let flush_event = |event_name: &mut String, data_lines: &mut Vec<String>, on_event: &mut F, stopped: &mut bool| -> bool {
            if data_lines.is_empty() {
                event_name.clear();
                return true;
            }
            let ev = if event_name.is_empty() { "message" } else { event_name.as_str() };
            let data = data_lines.join("\n");
            let cont = on_event(ev, &data);
            event_name.clear();
            data_lines.clear();
            if !cont {
                *stopped = true;
            }
            cont
        };
        let ans = self.stream_wait("POST", url, "application/json", body.to_string(), |line| {
            if line.is_empty() {
                return flush_event(&mut event_name, &mut data_lines, &mut on_event, &mut stopped);
            }
            if line.starts_with(':') {
                return true;
            }
            let (field, val) = match line.split_once(':') {
                Some((k, v)) => (k, v.strip_prefix(' ').unwrap_or(v)),
                None => (line, ""),
            };
            match field {
                "event" => {
                    event_name.clear();
                    event_name.push_str(val);
                }
                "data" => data_lines.push(val.to_string()),
                _ => {}
            }
            true
        });
        if !stopped && ans.ok() && !data_lines.is_empty() {
            let _ = flush_event(&mut event_name, &mut data_lines, &mut on_event, &mut stopped);
        }
        ans
    }

    /// `POST url` with a text body under `content_type` (for example `"text/plain"`,
    /// `"application/x-ndjson"`, or `"text/csv"`), waited for.
    pub fn post_text(&mut self, url: &str, content_type: &str, body: &str) -> HttpAnswer {
        if !valid_content_type(content_type) {
            self.refused.get_or_insert_with(|| DbError(bad_content_type_err(content_type)));
            return HttpAnswer::none();
        }
        self.wait("POST", url, content_type.trim(), body.to_string())
    }

    /// `PUT url` with a text body under `content_type`, waited for.
    pub fn put_text(&mut self, url: &str, content_type: &str, body: &str) -> HttpAnswer {
        if !valid_content_type(content_type) {
            self.refused.get_or_insert_with(|| DbError(bad_content_type_err(content_type)));
            return HttpAnswer::none();
        }
        self.wait("PUT", url, content_type.trim(), body.to_string())
    }

    /// `POST url` with a form body made from `fields`, waited for.
    pub fn post_form(&mut self, url: &str, fields: &[(&str, &str)]) -> HttpAnswer {
        let body: Vec<String> = fields.iter().map(|(k, v)| format!("{}={}", crate::fmt::url(k), crate::fmt::url(v))).collect();
        self.wait("POST", url, FORM, body.join("&"))
    }

    /// `PUT url` with a JSON body, waited for.
    pub fn put_json(&mut self, url: &str, body: &str) -> HttpAnswer {
        self.wait("PUT", url, "application/json", body.to_string())
    }

    /// `PATCH url` with a JSON body, waited for.
    pub fn patch_json(&mut self, url: &str, body: &str) -> HttpAnswer {
        self.wait("PATCH", url, "application/json", body.to_string())
    }

    /// `DELETE url`, waited for.
    pub fn delete(&mut self, url: &str) -> HttpAnswer {
        self.wait("DELETE", url, "", String::new())
    }

    /// `DELETE url` with a JSON body, waited for.
    pub fn delete_json(&mut self, url: &str, body: &str) -> HttpAnswer {
        self.wait("DELETE", url, "application/json", body.to_string())
    }

    /// `GET url`, its answer's body saved to a file instead of read into memory: an image or
    /// a video another server made. Keep it with `cx.files.keep(&file)?`, or read it.
    ///
    /// `name` is the file's name (a label), `types` the content types it may be (as an
    /// upload field's `accept`: labelled by its bytes where they say; empty: any), and
    /// `max_bytes` the most it may hold. `Err` says why there is no file: no answer, a
    /// status outside 200 to 299, more than `max_bytes`, a type outside `types`, a disk
    /// without room. Then nothing is left on the disk: what had arrived is removed. A host
    /// this script does not declare fails the call, as with every other request.
    pub fn get_file(&mut self, url: &str, name: &str, types: &'static [&'static str], max_bytes: i64) -> Result<File, String> {
        if max_bytes <= 0 {
            self.refused.get_or_insert_with(|| DbError("cx.http.get_file: max_bytes is at least 1".to_string()));
            return Err("max_bytes is at least 1".to_string());
        }
        let (answer, saved) = self.wait_for("GET", url, "", String::new(), None, Some(max_bytes as u64));
        if !answer.ok() {
            return Err(match answer.status {
                0 if self.why.is_empty() => "no answer came".to_string(),
                0 => format!("no file: {}", self.why),
                n => format!("the host answered {n}"),
            });
        }
        let Some(saved) = saved else { return Err("no answer came".to_string()) };
        let mut file = File::of(&saved, &Rule { max_bytes, accept: types }).map_err(|why| format!("the file {why}"))?;
        file.name = crate::files::display_name(name);
        Ok(file)
    }

    /// `POST url` with the bytes of `file` as the body, under its content type, waited for:
    /// a kept file or an upload sent on to another server. The host's `max_bytes` bounds it
    /// as it bounds every request body (1 MiB unless the host says more).
    pub fn post_file(&mut self, url: &str, file: &File) -> HttpAnswer {
        self.wait_for("POST", url, FILE_BODY, String::new(), Some(file), None).0
    }

    /// `PUT url` with the bytes of `file` as the body, under its content type, waited for.
    pub fn put_file(&mut self, url: &str, file: &File) -> HttpAnswer {
        self.wait_for("PUT", url, FILE_BODY, String::new(), Some(file), None).0
    }

    /// `POST url` with a JSON body, stored with this call's transaction and sent after it
    /// commits: again after a failure, with the same `Idempotency-Key` each time. Nothing is
    /// sent when the script returns an error.
    pub fn post_json_later(&mut self, url: &str, body: &str) {
        if self.refused.is_some() {
            return;
        }
        if self.pending_retries.take().is_some() {
            self.refused =
                Some(DbError("cx.http: cx.http.retries cannot be used with post_json_later (stored requests already retry automatically)".to_string()));
            return;
        }
        match self.out("POST", url, "application/json", body.to_string(), None, true) {
            Ok(out) => self.sent.push(out),
            Err(why) => self.refused = Some(DbError(why)),
        }
    }

    fn out(&mut self, method: &'static str, url: &str, ctype: &str, body: String, file: Option<&File>, later: bool) -> Result<HttpOut, String> {
        // Whatever becomes of this request, the headers set for it are used up.
        let mut headers = std::mem::take(&mut self.pending);
        let token = self.token.take();
        let raw_auth = self.raw_auth.take();
        let own_key = self.own_key.take();
        if let Some(key) = &own_key
            && (key.is_empty() || key.len() > 255 || !key.bytes().all(|b| b.is_ascii_graphic()))
        {
            return Err("cx.http: a key for cx.http.key is 1 to 255 printable characters without a space".to_string());
        }
        if own_key.is_some() && ctype.is_empty() {
            return Err("cx.http: cx.http.key is for a request with a body (post_form, post_json, post_text, post_json_later): a GET changes nothing and carries no key"
                .to_string());
        }
        // Under `{ host = "*", upgrade_http = true }`, rewrite pasted plain `http://` URLs to
        // `https://` (except loopback hosts which already allow `http://`) before host/SSRF checks.
        let upgraded;
        let url = if let Some(rest) = url.strip_prefix("http://")
            && self.hosts.iter().any(|h| h.host == ANY_HOST && h.upgrade_http)
            && !rest.starts_with("127.0.0.1")
            && !rest.starts_with("localhost")
        {
            upgraded = format!("https://{rest}");
            upgraded.as_str()
        } else {
            url
        };
        let host = match host_of(url) {
            Ok(h) => h,
            Err(e) => match host_of_allowing_http(url) {
                Ok(h)
                    if self.hosts.iter().any(|decl| {
                        (decl.allow_private && decl.matches(&h, self.test)) || (decl.host == ANY_HOST && decl.allow_http && method == "GET" && !later)
                    }) =>
                {
                    h
                }
                _ => return Err(e),
            },
        };
        // A host declared by name (literal or `host_env`), or else the entry for any host (`"*"`).
        let Some(declared) = find_declared_host(self.hosts, &host, self.test) else {
            let names: Vec<&str> = self.hosts.iter().map(|h| h.host).collect();
            return Err(format!(
                "cx.http: `{host}` is not a host this script declares (declared: {}). Add it to http under [effects] in spec.toml, or call a declared host",
                names.join(", ")
            ));
        };
        if declared.public_list() && (!url.starts_with("https://") || inside(&host)) {
            return Err("cx.http: env: host lists require HTTPS and a public address".into());
        }
        // A stored request has no answer to be without: under "*" one that leads inside fails the call.
        if later && declared.host == ANY_HOST && inside(&host) && !self.test && !dev_allowed(&host) {
            return Err(format!("cx.http: `{host}` names this machine or a private network, and a request under \"*\" may not go there"));
        }
        let max_body = declared.max_bytes.unwrap_or(MAX_BODY);
        if body.contains('\0') || body.len() > max_body {
            return Err(format!("cx.http: a request body holds no zero byte and is at most {max_body} bytes"));
        }
        if let Some(file) = file
            && file.size.max(0) as u64 > max_body as u64
        {
            return Err(format!(
                "cx.http: the file is {} bytes, and a request body to `{host}` is at most {max_body}. Raise max_bytes of that host under [effects] http in spec.toml",
                file.size
            ));
        }
        for (name, value) in &headers {
            if !declared.headers.contains(&name.as_str()) {
                return Err(format!(
                    "cx.http: the header `{name}` is not one this script declares for `{host}` (declared: {}). Add it to `headers` of that host under [effects] http in spec.toml",
                    if declared.headers.is_empty() { "none".to_string() } else { declared.headers.join(", ") }
                ));
            }
            if value.len() > MAX_HEADER || value.chars().any(|c| c.is_control()) {
                return Err(format!("cx.http: the value of the header `{name}` is one line of at most {MAX_HEADER} bytes"));
            }
        }
        if token.is_some() && raw_auth.is_some() {
            return Err("cx.http: cannot combine cx.http.bearer and cx.http.authorization on the same request".to_string());
        }
        let has_bearer = token.is_some();
        if let Some(token) = token {
            if !declared.bearer || declared.host == ANY_HOST {
                return Err(format!(
                    "cx.http: `{host}` is not a host this script may send a token to with cx.http.bearer. Add bearer = true to that host under [effects] http in spec.toml"
                ));
            }
            if later {
                return Err("cx.http: a request with cx.http.bearer cannot be stored for later: a token is not kept in the database".to_string());
            }
            if token.is_empty() || token.len() > MAX_HEADER || token.chars().any(|c| c.is_control() || c == ' ') {
                return Err(format!("cx.http: a token for cx.http.bearer is one word of at most {MAX_HEADER} bytes"));
            }
            headers.push(("authorization".to_string(), format!("Bearer {token}")));
        }
        let has_raw_auth = raw_auth.is_some();
        if let Some(val) = raw_auth {
            if !declared.raw_authorization || declared.host == ANY_HOST {
                return Err(format!(
                    "cx.http: `{host}` is not a host this script may send a raw Authorization header to. Add raw_authorization = true to that host under [effects] http in spec.toml"
                ));
            }
            if later {
                return Err("cx.http: a request with cx.http.authorization cannot be stored for later: a credential is not kept in the database".to_string());
            }
            if val.is_empty() || val.len() > MAX_HEADER || val.chars().any(|c| c.is_control()) {
                return Err(format!("cx.http: a value for cx.http.authorization is one line of at most {MAX_HEADER} bytes"));
            }
            headers.push(("authorization".to_string(), val));
        }
        if declared.header == Some(URL_SECRET) && !url.contains("{secret}") {
            return Err(format!(
                "cx.http: `{host}` declares `url_secret = true`, so the address must contain `{{secret}}` where the secret is placed (for example `https://{host}/e/{{secret}}`)"
            ));
        }
        if !declared.json_secrets.is_empty() {
            if later {
                return Err(format!(
                    "cx.http: `{host}` declares `json_secrets`, which cannot be queued with post_json_later; call post_json/put_json/patch_json directly (or inside a job)"
                ));
            }
            if ctype == JSON {
                // Validate that the body is a JSON object compatible with every `json_secrets` path
                // up front so malformed payloads fail in tests too.
                let _ = inject_json_secrets(&body, declared.json_secrets, |name| Ok(format!("<{name}>")))?;
            }
        }
        let has_secret_header_override = declared.header.is_some_and(|h| headers.iter().any(|(k, _)| k.eq_ignore_ascii_case(h)));
        if !headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("user-agent"))
            && let Some(ua) = declared.user_agent.or_else(|| DEFAULT_UA.get().copied())
        {
            headers.push(("user-agent".to_string(), ua.to_string()));
        }
        Ok(HttpOut {
            script: self.script,
            method,
            url: url.to_string(),
            ctype: ctype.to_string(),
            body,
            // The call's own key is drawn either way, so that a body that sets a key for one
            // request does not shift the keys of the requests after it.
            key: {
                let of_the_call = self.rng.token();
                own_key.clone().unwrap_or(of_the_call)
            },
            own_key: own_key.is_some(),
            later,
            // A secret that is a form field goes with form posts that are waited for, and
            // with nothing else to that host. A per-call `cx.http.bearer` / `cx.http.authorization`
            // overrides a default authorization-header host secret on that request; similarly,
            // passing `.header(<secret_header>, ...)` overrides that custom header's host secret.
            secret: declared.secret.filter(|_| {
                let field_ok = declared.field.is_none() || (ctype == FORM && !later);
                let auth_override = (has_bearer || has_raw_auth) && declared.header.is_none() && declared.field.is_none() && !declared.basic;
                field_ok && !auth_override && !has_secret_header_override
            }),
            // Under "*" there is no secret and so no header for one: the place says instead
            // that the address was a user's, for whoever sends it (now, or later from the table).
            header: if declared.public_list() {
                Some(declared.host)
            } else if declared.host == ANY_HOST {
                if declared.allow_http && method == "GET" && !later { Some(ANY_HOST_HTTP) } else { Some(ANY_HOST) }
            } else if declared.basic {
                Some(BASIC_AUTH)
            } else {
                declared.header
            },
            field: declared.field,
            headers,
            file: file.cloned(),
            json_secrets: if ctype == JSON && !later { declared.json_secrets } else { &[] },
        })
    }

    fn wait(&mut self, method: &'static str, url: &str, ctype: &str, body: String) -> HttpAnswer {
        self.wait_for(method, url, ctype, body, None, None).0
    }

    fn stream_wait<F>(&mut self, method: &'static str, url: &str, ctype: &str, body: String, mut on_line: F) -> HttpAnswer
    where
        F: FnMut(&str) -> bool,
    {
        self.why.clear();
        let _ = self.pending_retries.take();
        if self.refused.is_some() {
            return HttpAnswer::none();
        }
        let out = match self.out(method, url, ctype, body, None, false) {
            Ok(out) => out,
            Err(why) => {
                self.refused = Some(DbError(why));
                return HttpAnswer::none();
            }
        };
        let host = host_of_allowing_http(&out.url).unwrap_or_default();
        if !self.test && !self.hosts.iter().any(|h| h.host != ANY_HOST && h.matches(&host, self.test)) && inside(&host) && !dev_allowed(&host) {
            crate::log::script_error(
                "http",
                self.script,
                &format!("{} {host}: not sent: an address under \"*\" may not name this machine or a private network", out.method),
            );
            self.sent.push(out);
            return HttpAnswer::failed("private_address");
        }
        if let Err(e) = self.tx.borrow_mut().close_for_network() {
            self.refused = Some(e);
            return HttpAnswer::none();
        }
        let declared = find_declared_host(self.hosts, &host, self.test);
        // As a request waited for: `KUMI_HTTP` and a replay keep this one in as well.
        let answer = if self.test || host_off(&host) || crate::replay::running() {
            let mut ans = test_answer(declared.map_or((200, ""), |h| h.answer));
            ans.final_url = out.url.clone();
            if ans.ok() {
                for line in ans.body.split('\n') {
                    let line = line.strip_suffix('\r').unwrap_or(line);
                    if !on_line(line) {
                        break;
                    }
                }
            }
            ans
        } else {
            let route_limit = crate::server::route_timeout_secs(self.script).map(Duration::from_secs).unwrap_or_else(run_timeout);
            let call_left = if self.job { JOB_WAIT.saturating_sub(self.started.elapsed()) } else { route_limit.saturating_sub(self.started.elapsed()) };
            let per_try_cap = declared.and_then(|h| h.timeout_secs).map(Duration::from_secs);
            let left = match per_try_cap {
                Some(secs) => secs,
                None => timeout().min(call_left),
            };
            // Default streaming response cap: 16 MiB unless the host specifies a larger/smaller limit.
            let max_bytes = declared.and_then(|h| h.max_bytes).map_or(16 << 20, |n| n as u64);
            if left.is_zero() {
                self.why = "the call's own deadline had passed".to_string();
                HttpAnswer::failed("timeout")
            } else {
                WENT_OUT.with(|w| w.set(true));
                let t0 = Instant::now();
                let mut sink = LineStreamSink::new(&mut on_line);
                match send_with_max(&out, left, true, max_bytes, Some(&mut sink)) {
                    Ok(mut ans) => {
                        if ans.ok() {
                            sink.finish();
                        }
                        ans.ms = t0.elapsed().as_millis() as i64;
                        ans.final_url = out.url.clone();
                        ans
                    }
                    Err(why) => {
                        let kind = classify_error_kind(&why);
                        crate::log::script_error(
                            "http",
                            self.script,
                            &format!("{} {}: {why}", out.method, host_of_allowing_http(&out.url).unwrap_or_default()),
                        );
                        self.why = why;
                        HttpAnswer::failed(kind)
                    }
                }
            }
        };
        self.sent.push(out);
        answer
    }

    /// A request waited for. `file`: sent as the body. `save`: the answer's body is saved
    /// to a file of at most that many bytes, returned with the answer, instead of read.
    fn wait_for(
        &mut self,
        method: &'static str,
        url: &str,
        ctype: &str,
        body: String,
        file: Option<&File>,
        save: Option<u64>,
    ) -> (HttpAnswer, Option<Arc<Upload>>) {
        self.why.clear();
        let max_retries = match self.pending_retries.take() {
            None => 0u8,
            Some(n) if (0..=5).contains(&n) => n as u8,
            Some(n) => {
                self.pending.clear();
                self.token = None;
                self.raw_auth = None;
                self.own_key = None;
                self.refused.get_or_insert_with(|| DbError(format!("cx.http: retries({n}) is out of range (must be 0 to 5)")));
                return (HttpAnswer::none(), None);
            }
        };
        if self.refused.is_some() {
            return (HttpAnswer::none(), None);
        }
        let out = match self.out(method, url, ctype, body, file, false) {
            Ok(out) => out,
            Err(why) => {
                // Under `{ host = "*" }` (user-supplied/crawler URLs), a malformed or plain `http://`
                // address yields `status == 0` instead of crashing the job with `internal` — matching
                // the private-IP guard below so the script handles bad URLs cleanly.
                if self.hosts.iter().any(|h| h.host == ANY_HOST) && host_of(url).is_err() {
                    if !self.test {
                        crate::log::script_error("http", self.script, &format!("{method}: not sent: {why}"));
                    }
                    let kind = classify_error_kind(&why);
                    self.why = why;
                    return (HttpAnswer::failed(kind), None);
                }
                self.refused = Some(DbError(why));
                return (HttpAnswer::none(), None);
            }
        };
        // An address a user registered must not lead back inside: one that names this
        // machine or a private network gets no answer, and nothing is sent to it.
        let host = host_of_allowing_http(&out.url).unwrap_or_default();
        if !self.test && !self.hosts.iter().any(|h| h.host != ANY_HOST && h.matches(&host, self.test)) && inside(&host) && !dev_allowed(&host) {
            crate::log::script_error(
                "http",
                self.script,
                &format!("{} {host}: not sent: an address under \"*\" may not name this machine or a private network", out.method),
            );
            self.sent.push(out);
            return (HttpAnswer::failed("private_address"), None);
        }
        if let Err(e) = self.tx.borrow_mut().close_for_network() {
            self.refused = Some(e);
            return (HttpAnswer::none(), None);
        }
        let (at, print) = (self.made, fingerprint(&out) ^ save.unwrap_or(0));
        self.made += 1;
        // A run of the same call that already got this answer does not ask again.
        match self.memo.0.get(at) {
            Some((p, answer, saved)) if *p == print => {
                self.sent.push(out);
                return (answer.clone(), saved.clone());
            }
            _ => self.memo.0.truncate(at),
        }
        let mut saved = None;
        // A call that is being run again sends nothing either: its request is answered as
        // the host declares for tests.
        let declared = find_declared_host(self.hosts, &host, self.test);
        let answer = if self.test || host_off(&host) || crate::replay::running() {
            let follow = declared.is_some_and(|h| h.follow_redirects) && save.is_none() && out.method == "GET";
            let mut attempt = 0u8;
            let mut answer = loop {
                let mut cur_url = out.url.clone();
                let mut hops = 0u8;
                let ans = loop {
                    let cur_host = host_of_allowing_http(&cur_url).unwrap_or_default();
                    let exact = find_declared_host(self.hosts, &cur_host, self.test);
                    let mut ans = test_answer(exact.map_or((200, "{}"), |h| h.answer));
                    ans.final_url = cur_url.clone();
                    if follow && hops < 5 && matches!(ans.status, 301 | 302 | 303 | 307 | 308) {
                        let Some(loc) = ans.header("location").map(str::trim).filter(|l| !l.is_empty()) else {
                            break ans;
                        };
                        let Some(next_url) = resolve_redirect_url(&cur_url, loc) else {
                            self.why = "redirect target is not a valid address".into();
                            break HttpAnswer::failed("redirect");
                        };
                        let allow_http_redir = self.hosts.iter().any(|h| (h.host == ANY_HOST && h.allow_http) || h.allow_private);
                        let next_host = match if allow_http_redir { host_of_allowing_http(&next_url) } else { host_of(&next_url) } {
                            Ok(h) => h,
                            Err(e) => {
                                let kind = classify_error_kind(&e);
                                self.why = e;
                                break HttpAnswer::failed(kind);
                            }
                        };
                        let next_decl = find_declared_host(self.hosts, &next_host, self.test);
                        let Some(next_decl) = next_decl else {
                            self.why = format!("redirect to undeclared host `{next_host}` refused");
                            break HttpAnswer::failed("redirect");
                        };
                        if next_decl.public_list() {
                            self.why = "redirect into an env: host list refused".into();
                            break HttpAnswer::failed("redirect");
                        }
                        if next_url.starts_with("http://")
                            && !loopback(&next_host)
                            && !next_decl.allow_private
                            && !(next_decl.host == ANY_HOST && next_decl.allow_http)
                        {
                            self.why = format!("cx.http: cannot use this address: {ADDRESS_RULE}");
                            break HttpAnswer::failed("invalid_url");
                        }
                        cur_url = next_url;
                        hops += 1;
                        continue;
                    }
                    break ans;
                };
                if attempt < max_retries
                    && test_answers_remaining() > 0
                    && (is_retryable_status(ans.status) || (ans.status == 0 && is_retryable_error_kind(&ans.error)))
                {
                    attempt += 1;
                    continue;
                }
                break ans;
            };
            // In a test the declared answer's body is the file, held to the same size.
            if let Some(max) = save
                && answer.ok()
            {
                if answer.body.len() as u64 > max {
                    answer = HttpAnswer::failed("too_large");
                } else {
                    let ctype = answer.header("content-type").unwrap_or("").to_string();
                    saved = Some(Arc::new(Upload::from_bytes("", "", &ctype, std::mem::take(&mut answer.body).into_bytes())));
                }
            }
            answer
        } else {
            let route_limit = crate::server::route_timeout_secs(self.script).map(Duration::from_secs).unwrap_or_else(run_timeout);
            let call_left = if self.job { JOB_WAIT.saturating_sub(self.started.elapsed()) } else { route_limit.saturating_sub(self.started.elapsed()) };
            let per_try_cap = declared.and_then(|h| h.timeout_secs).map(Duration::from_secs);
            let left = match per_try_cap {
                Some(secs) => secs,
                None => timeout().min(call_left),
            };
            let total_budget = if max_retries > 0 { call_left.max(left) } else { left };
            let max_bytes = save.unwrap_or_else(|| declared.and_then(|h| h.max_bytes).map_or(MAX_ANSWER, |n| n as u64));
            let overall_t0 = Instant::now();
            let mut attempt = 0u8;
            loop {
                let budget_left = total_budget.saturating_sub(overall_t0.elapsed());
                let try_left = left.min(budget_left);
                let mut saving = None;
                let ready = match save {
                    Some(_) => Saving::new().map(|s| saving = Some(s)),
                    None => Ok(()),
                };
                let outcome = if try_left.is_zero() {
                    Err("the call's own deadline had passed".to_string())
                } else if let Err(e) = ready {
                    Err(e)
                } else {
                    // From here on the other server may have the request, whatever comes back.
                    WENT_OUT.with(|w| w.set(true));
                    let t0 = Instant::now();
                    let follow = declared.is_some_and(|h| h.follow_redirects) && save.is_none() && out.method == "GET";
                    let mut cur = out.clone();
                    let mut cur_decl = declared;
                    let mut hops = 0u8;
                    loop {
                        let hop_left = try_left.saturating_sub(t0.elapsed());
                        if hop_left.is_zero() {
                            break Err("the host did not answer in time".into());
                        }
                        let res = send_with_max(&cur, hop_left, true, max_bytes, saving.as_mut().map(|s| s as &mut dyn Write));
                        match res {
                            Ok(ans) if follow && hops < 5 && matches!(ans.status, 301 | 302 | 303 | 307 | 308) => {
                                let Some(loc) = ans.header("location").map(str::trim).filter(|l| !l.is_empty()) else {
                                    let mut ans = ans;
                                    ans.ms = t0.elapsed().as_millis() as i64;
                                    break Ok(ans);
                                };
                                let Some(next_url) = resolve_redirect_url(&cur.url, loc) else {
                                    break Err("redirect target is not a valid address".into());
                                };
                                let allow_http_redir = self.hosts.iter().any(|h| (h.host == ANY_HOST && h.allow_http) || h.allow_private);
                                let next_host = match if allow_http_redir { host_of_allowing_http(&next_url) } else { host_of(&next_url) } {
                                    Ok(h) => h,
                                    Err(e) => break Err(e),
                                };
                                let next_decl = find_declared_host(self.hosts, &next_host, false);
                                let Some(next_decl) = next_decl else {
                                    break Err(format!("redirect to undeclared host `{next_host}` refused"));
                                };
                                if next_decl.public_list() {
                                    break Err("redirect into an env: host list refused".into());
                                }
                                if host_off(&next_host) {
                                    break Err(format!("redirect to host `{next_host}` blocked by KUMI_HTTP"));
                                }
                                if next_url.starts_with("http://")
                                    && !loopback(&next_host)
                                    && !next_decl.allow_private
                                    && !(next_decl.host == ANY_HOST && next_decl.allow_http)
                                {
                                    break Err(format!("cx.http: cannot use this address: {ADDRESS_RULE}"));
                                }
                                if next_decl.host == ANY_HOST && inside(&next_host) && !dev_allowed(&next_host) {
                                    break Err(format!("redirect to private address `{next_host}` refused"));
                                }
                                let prev_host = host_of_allowing_http(&cur.url).unwrap_or_default();
                                let cross_host = !prev_host.eq_ignore_ascii_case(&next_host) || !same_port(&cur.url, &next_url);
                                let downgraded = cur.url.starts_with("https://") && next_url.starts_with("http://");
                                if cross_host || downgraded {
                                    // Never leak credentials or host-specific headers across host boundaries or scheme downgrades.
                                    let prev_secret_hdr = cur_decl.and_then(|d| d.header);
                                    cur.secret = None;
                                    cur.field = None;
                                    cur.json_secrets = &[];
                                    cur.headers.retain(|(k, _)| {
                                        if k.eq_ignore_ascii_case("authorization")
                                            || k.eq_ignore_ascii_case("proxy-authorization")
                                            || k.eq_ignore_ascii_case("cookie")
                                            || prev_secret_hdr.is_some_and(|sh| k.eq_ignore_ascii_case(sh))
                                        {
                                            return false;
                                        }
                                        if cross_host {
                                            k.eq_ignore_ascii_case("user-agent") || next_decl.headers.iter().any(|allowed| allowed.eq_ignore_ascii_case(k))
                                        } else {
                                            true
                                        }
                                    });
                                }
                                // Enforce DNS pinning and private-IP checks whenever a redirect lands on `{ host = "*" }`.
                                if next_decl.host == ANY_HOST {
                                    cur.header = Some(if next_decl.allow_http { ANY_HOST_HTTP } else { ANY_HOST });
                                } else if cross_host || downgraded {
                                    cur.header = None;
                                }
                                cur.url = next_url;
                                cur_decl = Some(next_decl);
                                hops += 1;
                            }
                            Ok(mut ans) => {
                                ans.ms = t0.elapsed().as_millis() as i64;
                                break Ok(ans);
                            }
                            Err(e) => break Err(e),
                        }
                    }
                };
                match outcome {
                    Ok(mut answer) => {
                        if attempt < max_retries && is_retryable_status(answer.status) {
                            let delay = retry_delay(attempt, answer.header("retry-after"));
                            let rem = total_budget.saturating_sub(overall_t0.elapsed());
                            if delay + Duration::from_millis(50) < rem {
                                std::thread::sleep(delay);
                                attempt += 1;
                                continue;
                            }
                        }
                        if let Some(s) = saving
                            && answer.ok()
                        {
                            let ctype = answer.header("content-type").unwrap_or("").to_string();
                            answer.body.clear();
                            match s.done(&ctype) {
                                Ok(upload) => saved = Some(Arc::new(upload)),
                                Err(why) => {
                                    crate::log::script_error(
                                        "http",
                                        self.script,
                                        &format!("{} {}: not saved: {why}", out.method, host_of(&out.url).unwrap_or_default()),
                                    );
                                    self.why = why;
                                    answer = HttpAnswer::failed("network");
                                }
                            }
                        }
                        break answer;
                    }
                    Err(why) => {
                        let kind = classify_error_kind(&why);
                        if attempt < max_retries && is_retryable_error_kind(kind) {
                            let delay = retry_delay(attempt, None);
                            let rem = total_budget.saturating_sub(overall_t0.elapsed());
                            if delay + Duration::from_millis(50) < rem {
                                std::thread::sleep(delay);
                                attempt += 1;
                                continue;
                            }
                        }
                        crate::log::script_error("http", self.script, &format!("{} {}: no answer: {why}", out.method, host_of(&out.url).unwrap_or_default()));
                        self.why = why;
                        break HttpAnswer::failed(kind);
                    }
                }
            }
        };
        self.memo.0.push((print, answer.clone(), saved.clone()));
        self.sent.push(out);
        (answer, saved)
    }

    /// The end of the body: every request of the call in order, the reason one of them was
    /// refused (the call then fails, whatever the body returned), and the answers it got.
    pub fn finish(self) -> (Vec<HttpOut>, Option<DbError>, Memo) {
        (self.sent, self.refused, self.memo)
    }
}

thread_local! {
    /// A request a script waited for left this thread for another server since the last ask.
    static WENT_OUT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether a call on this thread sent a request it waited for since this was last asked.
///
/// The server asks before it runs a call a second time. A call whose connection was dead
/// before the database acknowledged anything did nothing in the database, and is run again
/// from the start; what it sent to another server is not undone by that, and the second run
/// would send it again. (A run the database stopped for a collision is another matter: it is
/// handed the answers of the run before, `Memo`, and asks nobody twice.)
pub fn took_a_request_out() -> bool {
    WENT_OUT.with(|w| w.replace(false))
}

/// An answer's body on its way into a file: written as it arrives, never held whole. The
/// file is removed when this is dropped before `done` (a failure, a refusal, a cap), and
/// when the file made of it is let go.
struct Saving {
    file: std::fs::File,
    temp: TempFile,
    hash: crate::sha::Sha256,
    size: u64,
    /// Bytes written since the free space was last looked at.
    unchecked: u64,
}

impl Saving {
    fn new() -> Result<Saving, String> {
        if !crate::files::room(0) {
            return Err(NO_ROOM.to_string());
        }
        // On the store's own disk where it has a folder for that, which is made when first needed.
        let dir = crate::files::temp_dir();
        let (file, temp) =
            std::fs::create_dir_all(&dir).and_then(|()| crate::multipart::temp_file(&dir)).map_err(|_| "no temporary file could be made".to_string())?;
        Ok(Saving { file, temp, hash: crate::sha::Sha256::new(), size: 0, unchecked: 0 })
    }

    /// The bytes as an upload is held: `declared` is the content type the host gave.
    fn done(self, declared: &str) -> Result<Upload, String> {
        self.file.sync_all().map_err(|_| "the file could not be written".to_string())?;
        Ok(Upload {
            field: String::new(),
            name: String::new(),
            declared: declared.to_string(),
            size: self.size,
            sha256: crate::sha::hex(&self.hash.finish()),
            bytes: Bytes::Temp(self.temp),
            raw: false,
        })
    }
}

impl Write for Saving {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.unchecked >= ROOM_EVERY {
            if !crate::files::room(ROOM_EVERY) {
                return Err(io::Error::other(NO_ROOM));
            }
            self.unchecked = 0;
        }
        let n = self.file.write(buf)?;
        self.hash.update(&buf[..n]);
        self.size += n as u64;
        self.unchecked += n as u64;
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

/// The free space is looked at again after this many bytes of a file that arrives.
const ROOM_EVERY: u64 = 1 << 20;
const NO_ROOM: &str = "the disk has less free space than KUMI_FILES_MIN_FREE leaves alone";
/// What `out` is told a file body's type is; the file's own type goes on the wire.
const FILE_BODY: &str = "application/octet-stream";

fn valid_content_type(raw: &str) -> bool {
    let ct = raw.trim();
    if ct.is_empty() || ct.len() > 256 || !ct.bytes().all(|b| (0x20..=0x7e).contains(&b)) {
        return false;
    }
    let media = ct.split(';').next().unwrap_or("").trim();
    let Some((ty, sub)) = media.split_once('/') else {
        return false;
    };
    let is_tchar = |b: u8| {
        b.is_ascii_alphanumeric() || matches!(b, b'!' | b'#' | b'$' | b'%' | b'&' | b'\'' | b'*' | b'+' | b'-' | b'.' | b'^' | b'_' | b'`' | b'|' | b'~')
    };
    !ty.is_empty() && !sub.is_empty() && ty.bytes().all(is_tchar) && sub.bytes().all(is_tchar)
}

fn bad_content_type_err(raw: &str) -> String {
    format!("cx.http: invalid content type `{raw}` (expected `type/subtype` with optional parameters, one printable ASCII line of at most 256 bytes)")
}

fn fingerprint(out: &HttpOut) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    let headers = out.header_lines().unwrap_or_default();
    let file = out.file.as_ref().map(|f| f.sha256.as_str()).unwrap_or("");
    for part in [out.method, out.url.as_str(), out.ctype.as_str(), out.body.as_str(), headers.as_str(), if out.own_key { out.key.as_str() } else { "" }, file] {
        for b in part.bytes().chain([0xff]) {
            h = (h ^ b as u64).wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    h
}

const FORM: &str = "application/x-www-form-urlencoded";
const JSON: &str = "application/json";
const MAX_URL: usize = 8192;
const MAX_BODY: usize = 1 << 20;
const MAX_HEADER: usize = 4096;
/// The most of an answer's body a script is given.
const MAX_ANSWER: u64 = 1 << 20;
/// The longest a job waits for one answer: a job's claim is renewed before the request and
/// must not look abandoned before the answer is in (`worker`: 15 seconds).
const JOB_WAIT: Duration = Duration::from_secs(10);

/// The longest the worker waits for the answer to a stored request: well inside the minute
/// its claim on the row lasts.
const CLAIM_WAIT: Duration = Duration::from_secs(45);

/// What an address must look like.
pub const ADDRESS_RULE: &str =
    "an address is https://<host>/<path> (http:// only for 127.0.0.1 and localhost), with no user name in it, no spaces, and at most 8,192 characters";

/// The entry of `http` that stands for any host: `{ host = "*" }`.
pub const ANY_HOST: &str = "*";
/// Internal header marker for `{ host = "*", allow_http = true }` GET requests: keeps DNS pinning
/// and the private-IP SSRF guard active while permitting plain `http://`.
pub const ANY_HOST_HTTP: &str = "*:http";

/// Prefix on `Host.host` indicating an environment-configured host (`host_env = "VAR"`).
pub const ENV_HOST_PREFIX: &str = "$";

/// Validate and normalize an environment-configured host value (`host_env = "VAR"`).
/// Accepts a bare `host`, `host:port`, or an `http://` / `https://` endpoint URL (extracting
/// the host and validating any port), rejecting other schemes, wildcards, spaces, credentials,
/// and control characters.
pub fn normalize_env_host(raw: &str) -> Option<String> {
    let s = raw.trim();
    if s.is_empty() || s.contains([' ', '\t', '\r', '\n', '\0']) {
        return None;
    }
    let authority = if let Some(rest) = s
        .get(..8)
        .filter(|p| p.eq_ignore_ascii_case("https://"))
        .map(|_| &s[8..])
        .or_else(|| s.get(..7).filter(|p| p.eq_ignore_ascii_case("http://")).map(|_| &s[7..]))
    {
        let auth = rest.split(['/', '?', '#']).next().unwrap_or("");
        if auth.is_empty() || auth.contains('@') {
            return None;
        }
        auth
    } else {
        if s.contains("://") || s.contains(['/', '?', '#', '@']) {
            return None;
        }
        s
    };
    let host = match authority.rsplit_once(':') {
        Some((h, port)) if !port.is_empty() && port.chars().all(|c| c.is_ascii_digit()) => h,
        Some(_) => return None,
        None => authority,
    };
    let lower = host.to_ascii_lowercase();
    if lower.is_empty()
        || lower == "*"
        || lower.starts_with('.')
        || lower.ends_with('.')
        || lower.contains("..")
        || !lower.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '.' || c == '-')
    {
        return None;
    }
    Some(lower)
}

fn is_retryable_status(status: i64) -> bool {
    matches!(status, 408 | 409 | 429 | 500 | 502 | 503 | 504)
}

fn is_retryable_error_kind(kind: &str) -> bool {
    !matches!(kind, "private_address" | "invalid_url" | "too_large" | "redirect")
}

fn retry_delay(attempt: u8, retry_after: Option<&str>) -> Duration {
    if let Some(secs) = retry_after.and_then(|v| v.trim().parse::<u64>().ok()) {
        return Duration::from_secs(secs.min(15));
    }
    Duration::from_millis(500u64 << attempt.min(4))
}

/// `KUMI_DEV=1`: a development server may send to itself.
fn dev() -> bool {
    static DEV: OnceLock<bool> = OnceLock::new();
    *DEV.get_or_init(|| std::env::var("KUMI_DEV").is_ok_and(|v| v == "1"))
}

fn is_private_v4(a: std::net::Ipv4Addr) -> bool {
    let [a, b, c, last] = a.octets();
    matches!((a, b), (0, _) | (10, _) | (127, _) | (169, 254) | (192, 168) | (100, 64..=127) | (172, 16..=31) | (198, 18..=19))
        || (a, b, c) == (192, 0, 0)
        || (a, b, c, last) == (168, 63, 129, 16) // cloud platform virtual IP
        || a >= 224
}

/// Whether a host name, as written, names this machine or a private network: `localhost`
/// and names under `.localhost`, `.local`, `.internal`, a name without a dot, and an IPv4
/// address in a loopback, private, link-local or carrier range (also written as one number
/// or in hex/octal/mixed forms, which is why anything whose dot-separated labels are all
/// decimal or `0x`-hex counts unless it is four plain decimal octets outside those ranges).
/// A public name that *resolves* to such an address is not seen here.
pub fn inside(host: &str) -> bool {
    let h = host.to_ascii_lowercase();
    // A name with a dot at its end is the same name to a resolver (`localhost.` is this
    // machine) and another text to every rule below: it is not taken at all.
    if h.ends_with('.') {
        return true;
    }
    const ENDINGS: [&str; 12] =
        [".localhost", ".local", ".internal", ".lan", ".home.arpa", ".svc", ".corp", ".home", ".intranet", ".private", ".localdomain", ".test"];
    if h == "localhost" || !h.contains('.') || ENDINGS.iter().any(|s| h.ends_with(s)) {
        return true;
    }
    let numeric_label = |p: &str| {
        !p.is_empty() && (p.bytes().all(|b| b.is_ascii_digit()) || (p.len() > 2 && p.starts_with("0x") && p[2..].bytes().all(|b| b.is_ascii_hexdigit())))
    };
    if !h.split('.').all(numeric_label) {
        return false;
    }
    let parts: Vec<Option<u8>> = h.split('.').map(|p| if p.len() > 1 && p.starts_with('0') { None } else { p.parse().ok() }).collect();
    match parts.as_slice() {
        [Some(a), Some(b), Some(c), Some(d)] => is_private_v4(std::net::Ipv4Addr::new(*a, *b, *c, *d)),
        // Not four plain decimal parts: another spelling of an address. Not taken.
        _ => true,
    }
}

/// Whether an address a name resolved to is this machine or a private network: what
/// `inside` says of a name as written, said of where the name leads. IPv6 too: loopback,
/// unspecified, unique local, link-local, deprecated site-local, discard, multicast, and
/// every form that carries an IPv4 address inside it (mapped, compatible, translated, NAT64,
/// 6to4), judged by that address.
pub fn inside_address(ip: std::net::IpAddr) -> bool {
    use std::net::{IpAddr, Ipv4Addr};
    match ip {
        IpAddr::V4(a) => is_private_v4(a),
        IpAddr::V6(a) => {
            let s = a.segments();
            let embedded = |hi: u16, lo: u16| is_private_v4(Ipv4Addr::new((hi >> 8) as u8, hi as u8, (lo >> 8) as u8, lo as u8));
            a.is_loopback()
                || a.is_unspecified()
                || s[0] & 0xfe00 == 0xfc00
                || s[0] & 0xffc0 == 0xfe80
                || s[0] & 0xffc0 == 0xfec0
                || s[0] & 0xff00 == 0xff00
                // 100::/64 (RFC 6666 discard-only)
                || s[..4] == [0x0100, 0, 0, 0]
                // ::ffff:a.b.c.d and ::a.b.c.d
                || (s[..5] == [0; 5] && (s[5] == 0xffff || s[5] == 0) && embedded(s[6], s[7]))
                // ::ffff:0:a.b.c.d (RFC 2765 IPv4-translated)
                || (s[..4] == [0; 4] && s[4] == 0xffff && s[5] == 0 && embedded(s[6], s[7]))
                // 64:ff9b::/96 (NAT64 well-known) and 64:ff9b:1::/48 (RFC 8215 local-use NAT64)
                || (s[0] == 0x0064 && s[1] == 0xff9b && s[2] == 0x0001)
                || (s[..6] == [0x0064, 0xff9b, 0, 0, 0, 0] && embedded(s[6], s[7]))
                // 2002::/16 (6to4)
                || (s[0] == 0x2002 && embedded(s[1], s[2]))
        }
    }
}

/// Check the entire answer before pinning the first IP. In particular a public
/// first record does not make a mixed public/private DNS answer safe.
fn public_answer(found: impl Iterator<Item = std::net::IpAddr>, strict: bool) -> Result<std::net::IpAddr, String> {
    let mut first = None;
    for ip in found {
        if inside_address(ip) || (strict && matches!(ip, std::net::IpAddr::V6(v6) if v6.to_ipv4_mapped().is_some())) {
            return Err("the host resolves to a private address or a prohibited network".into());
        }
        first.get_or_insert(ip);
    }
    first.ok_or_else(|| "the host's name could not be resolved".into())
}

/// Connect to the checked address without a second DNS lookup.
fn checked_address(host: &str, port: u16, strict: bool) -> Result<std::net::IpAddr, String> {
    use std::net::ToSocketAddrs;
    if inside(host) {
        return Err(if strict { "the host names a private address" } else { r#"the address is not one a request under "*" may go to"# }.into());
    }
    let found = (host, port).to_socket_addrs().map_err(|_| "the host's name could not be resolved".to_string())?;
    public_answer(found.map(|a| a.ip()), strict)
}

/// The port an address names, or its scheme's.
fn port_of(url: &str) -> u16 {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    authority.rsplit_once(':').and_then(|(_, p)| p.parse().ok()).unwrap_or(if url.starts_with("http://") { 80 } else { 443 })
}

/// Whether two addresses of one host lead to the same server there: another port is another
/// program, and may be another owner's. Going from `http` to `https` as such is no such change.
fn same_port(a: &str, b: &str) -> bool {
    let usual = |url: &str| port_of(url) == if url.starts_with("http://") { 80 } else { 443 };
    port_of(a) == port_of(b) || (usual(a) && usual(b))
}

fn loopback(host: &str) -> bool {
    host == "127.0.0.1" || host.eq_ignore_ascii_case("localhost")
}

/// True when `host` (with optional `:port`) is a loopback address (`localhost`, `127.0.0.1`, `[::1]`).
pub(crate) fn loopback_host(host: &str) -> bool {
    let bare = if let Some(rest) = host.strip_prefix('[') { rest.split(']').next().unwrap_or("") } else { host.split(':').next().unwrap_or(host) };
    loopback(bare)
}

/// The host an address names, in lower case, when the address is one a script may use.
pub fn host_of(url: &str) -> Result<String, String> {
    host_of_inner(url, false)
}

/// Like [`host_of`], also permitting plain `http://` (used only for named hosts with
/// `allow_private = true`).
pub fn host_of_allowing_http(url: &str) -> Result<String, String> {
    host_of_inner(url, true)
}

fn host_of_inner(url: &str, allow_plain_http: bool) -> Result<String, String> {
    let bad = || format!("cx.http: cannot use this address: {ADDRESS_RULE}");
    let (tls, rest) = match (url.strip_prefix("https://"), url.strip_prefix("http://")) {
        (Some(r), _) => (true, r),
        (_, Some(r)) => (false, r),
        _ => return Err(bad()),
    };
    if url.len() > MAX_URL || url.chars().any(|c| c.is_control() || c == ' ' || c == '\\' || c == '"') {
        return Err(bad());
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) => (h, Some(p)),
        None => (authority, None),
    };
    let host_ok = !host.is_empty() && !host.starts_with(['-', '.']) && host.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.');
    let port_ok = port.is_none_or(|p| !p.is_empty() && p.len() <= 5 && p.chars().all(|c| c.is_ascii_digit()));
    if !host_ok || !port_ok || (!tls && !allow_plain_http && !loopback(host)) {
        return Err(bad());
    }
    Ok(host.to_ascii_lowercase())
}

fn seconds(var: &str, default: u64, max: u64) -> Duration {
    Duration::from_secs(std::env::var(var).ok().and_then(|v| v.parse::<u64>().ok()).filter(|n| (1..=max).contains(n)).unwrap_or(default))
}

/// `KUMI_HTTP_TIMEOUT`: how long one request may take, in seconds. 10 unless set.
pub fn timeout() -> Duration {
    static T: OnceLock<Duration> = OnceLock::new();
    *T.get_or_init(|| seconds("KUMI_HTTP_TIMEOUT", 10, 120))
}

fn run_timeout() -> Duration {
    static T: OnceLock<Duration> = OnceLock::new();
    *T.get_or_init(|| seconds("KUMI_RUN_TIMEOUT", 30, u64::MAX))
}

/// Parsed `KUMI_HTTP` policy: all hosts (`send`), none (`off`), or a specific allowlist (`send:a,b`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HttpMode {
    All,
    Off,
    Allow(Vec<String>),
}

/// Parse a `KUMI_HTTP` value: `send` (default), `off`, or `send:host1,host2`.
pub fn parse_http_mode(raw: Option<&str>) -> Result<HttpMode, String> {
    match raw.map(str::trim) {
        None | Some("") | Some("send") => Ok(HttpMode::All),
        Some("off") => Ok(HttpMode::Off),
        Some(other) => {
            if let Some(rest) = other.strip_prefix("send:") {
                let mut hosts = Vec::new();
                for part in rest.split(',') {
                    let h = part.trim().to_ascii_lowercase();
                    if h.is_empty() || h.contains(['/', '\\', ' ', '\t', '\r', '\n', '\0', '@', '?', '#']) {
                        return Err(format!(
                            "KUMI_HTTP={other} has an invalid host entry `{part}`. Use comma-separated hostnames, e.g. `KUMI_HTTP=send:api.clerk.com,typesense.internal`."
                        ));
                    }
                    if !hosts.contains(&h) {
                        hosts.push(h);
                    }
                }
                if hosts.is_empty() {
                    return Err("KUMI_HTTP=send: requires at least one host (e.g. `KUMI_HTTP=send:api.clerk.com`), or use `KUMI_HTTP=off`.".into());
                }
                Ok(HttpMode::Allow(hosts))
            } else {
                Err(format!(
                    "KUMI_HTTP={other} is not a setting this server knows. Use `send` (the default), `send:host1,host2` (only those hosts), or `off` (nothing goes out)."
                ))
            }
        }
    }
}

impl HttpMode {
    /// True when outbound requests to `host` are suppressed by this policy.
    pub fn blocks(&self, host: &str) -> bool {
        match self {
            HttpMode::All => false,
            HttpMode::Off => true,
            HttpMode::Allow(allowed) => {
                let h = host.trim().to_ascii_lowercase();
                let bare = h.split(':').next().unwrap_or(&h);
                !allowed.iter().any(|a| a == &h || a == bare)
            }
        }
    }
}

fn http_mode() -> &'static HttpMode {
    static MODE: OnceLock<HttpMode> = OnceLock::new();
    MODE.get_or_init(|| parse_http_mode(crate::run::env_kumi("KUMI_HTTP").as_deref()).unwrap_or(HttpMode::All))
}

/// `KUMI_HTTP=off`: nothing goes out. A stored request is printed (method and host) and
/// counted as sent; a request a script waits for gets the answer its host declares for tests.
pub fn off() -> bool {
    matches!(http_mode(), HttpMode::Off)
}

/// True when `KUMI_HTTP=off` or `KUMI_HTTP=send:<allowlist>` excludes `host`.
pub fn host_off(host: &str) -> bool {
    http_mode().blocks(host)
}

/// The secrets the app's scripts declared, read once at start: `(name, value)`.
static SECRETS: OnceLock<Vec<(&'static str, String)>> = OnceLock::new();

/// Environment-configured outbound hosts (`host_env = "VAR"`), validated once at start: `(env_name, host)`.
static ENV_HOSTS: OnceLock<Vec<(&'static str, String)>> = OnceLock::new();

/// Called by a generated `main` before the server starts, with every `(script, host,
/// secret)` the app's scripts declare. Refuses to start when a named secret is not set or
/// when `KUMI_HTTP` is not a value this server knows.
pub fn declare(declared: &[(&'static str, &'static str, Option<&'static str>)]) -> Result<(), String> {
    let entries: Vec<_> = declared.iter().map(|&(s, h, sec)| (s, h, sec, false)).collect();
    declare_optional(&entries)
}

/// Like [`declare`], where entries marked `optional = true` allow the server to start even when
/// their secret or `host_env` env var is unset (requests to that host fail cleanly with status 0 until configured).
pub fn declare_optional(declared: &[(&'static str, &'static str, Option<&'static str>, bool)]) -> Result<(), String> {
    check_routes()?;
    let mode = parse_http_mode(crate::run::env_kumi("KUMI_HTTP").as_deref())?;
    let mut secrets: Vec<(&'static str, String)> = Vec::new();
    let mut env_hosts: Vec<(&'static str, String)> = Vec::new();
    let mut missing: Vec<String> = Vec::new();
    let mut missing_names: Vec<&'static str> = Vec::new();
    let mut missing_hosts: Vec<&'static str> = Vec::new();
    for &(script, host, secret, optional) in declared {
        let mut resolved_host: Option<String> = None;
        if let Some(env_name) = host.strip_prefix(ENV_HOST_PREFIX) {
            if let Some((_, existing)) = env_hosts.iter().find(|(n, _)| *n == env_name) {
                resolved_host = Some(existing.clone());
            } else if !missing_hosts.contains(&env_name) {
                match std::env::var(env_name) {
                    Ok(v) if normalize_env_host(&v).is_some() => {
                        if let Some(norm) = normalize_env_host(&v) {
                            resolved_host = Some(norm.clone());
                            env_hosts.push((env_name, norm));
                        }
                    }
                    _ if matches!(mode, HttpMode::Off) || optional => {}
                    Ok(v) if !v.trim().is_empty() => {
                        missing_hosts.push(env_name);
                        missing.push(format!(
                            "{env_name} is not a valid host name (got `{}`): script {script} uses it as `host_env = \"{env_name}\"` under [effects] http. Set a bare host, host:port, or http(s):// URL (e.g. `search.internal`, `127.0.0.1:8108`, or `https://api.example.com/v1`).",
                            v.trim()
                        ));
                    }
                    _ => {
                        missing_hosts.push(env_name);
                        missing.push(format!(
                            "set {env_name}: script {script} uses it as an outbound HTTP host (`host_env = \"{env_name}\"` under [effects] http in its spec.toml). Set a bare host, host:port, or http(s):// URL (or mark `optional = true` on that host; with KUMI_HTTP=off nothing is sent)."
                        ));
                    }
                }
            }
        }
        let host_blocked = match resolved_host.as_deref() {
            Some(h) => mode.blocks(h),
            None if host == ANY_HOST || host.starts_with(ENV_HOST_PREFIX) => matches!(mode, HttpMode::Off),
            None => mode.blocks(host),
        };
        let Some(name) = secret else { continue };
        if secrets.iter().any(|(n, _)| *n == name) || missing_names.contains(&name) {
            continue;
        }
        match std::env::var(name) {
            Ok(v) if !v.trim().is_empty() && !v.contains(['\r', '\n', '\0']) => secrets.push((name, v)),
            _ if host_blocked || optional => {}
            _ => {
                missing_names.push(name);
                missing.push(format!(
                    "set {name}: script {script} sends it to {host} with every request (http under [effects] in its spec.toml). It must be one line and not empty. With KUMI_HTTP=off nothing is sent and it is not needed (or mark `optional = true` on that host)."
                ));
            }
        }
    }
    if !missing.is_empty() {
        return Err(missing.join("\n"));
    }
    let _ = SECRETS.set(secrets);
    let _ = ENV_HOSTS.set(env_hosts);
    Ok(())
}

/// Validate dev-only `KUMI_HTTP_ROUTE` (`host=http://127.0.0.1:PORT,...`) at startup.
/// Refused outside `KUMI_DEV=1` or for any non-loopback target so production never redirects traffic.
pub fn check_routes() -> Result<(), String> {
    let Some(raw) = crate::run::env_kumi("KUMI_HTTP_ROUTE") else {
        return Ok(());
    };
    let raw = raw.trim();
    if raw.is_empty() {
        return Ok(());
    }
    if !dev() {
        return Err("KUMI_HTTP_ROUTE is only allowed with KUMI_DEV=1 on loopback targets (e.g. api.example.com=http://127.0.0.1:8792)".into());
    }
    parse_dev_routes(raw).map(|_| ())
}

fn parse_dev_routes(raw: &str) -> Result<Vec<(String, String, u16)>, String> {
    let mut out = Vec::new();
    for entry in raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        let Some((src, dst)) = entry.split_once('=') else {
            return Err(format!("KUMI_HTTP_ROUTE entry `{entry}` must be `host=http://127.0.0.1:PORT`"));
        };
        let src = src.trim().to_ascii_lowercase();
        let Some(rest) = dst.trim().strip_prefix("http://") else {
            return Err(format!("KUMI_HTTP_ROUTE target `{dst}` must start with `http://127.0.0.1:` or `http://localhost:`"));
        };
        let authority = rest.split('/').next().unwrap_or("");
        let Some((host, port_s)) = authority.rsplit_once(':') else {
            return Err(format!("KUMI_HTTP_ROUTE target `{dst}` must include an explicit loopback port"));
        };
        let host = host.to_ascii_lowercase();
        let Ok(port) = port_s.parse::<u16>().and_then(|p| if p > 0 { Ok(p) } else { Err("0".parse::<u16>().unwrap_err()) }) else {
            return Err(format!("KUMI_HTTP_ROUTE target `{dst}` has an invalid port"));
        };
        if host != "127.0.0.1" && host != "localhost" {
            return Err(format!("KUMI_HTTP_ROUTE target `{dst}` must point to loopback (`127.0.0.1` or `localhost`)"));
        }
        if src.is_empty() {
            return Err(format!("KUMI_HTTP_ROUTE entry `{entry}` has an empty source host"));
        }
        out.push((src, host, port));
    }
    Ok(out)
}

fn lookup_dev_route(routes: &[(String, String, u16)], host: &str) -> Option<(String, u16)> {
    if let Some((_, h, p)) = routes.iter().find(|(src, _, _)| src.eq_ignore_ascii_case(host)) {
        return Some((h.clone(), *p));
    }
    if !inside(host)
        && let Some((_, h, p)) = routes.iter().find(|(src, _, _)| src == ANY_HOST)
    {
        return Some((h.clone(), *p));
    }
    None
}

fn dev_route(host: &str) -> Option<(String, u16)> {
    if !dev() {
        return None;
    }
    let raw = crate::run::env_kumi("KUMI_HTTP_ROUTE")?;
    let routes = parse_dev_routes(raw.trim()).ok()?;
    lookup_dev_route(&routes, host)
}

/// In development (`KUMI_DEV=1`), allow literal loopback (`127.0.0.1`/`localhost`) or hosts
/// explicitly mapped in `KUMI_HTTP_ROUTE`, while STILL enforcing DNS SSRF checks on arbitrary
/// public-looking hostnames that resolve to private/loopback addresses.
fn dev_allowed(host: &str) -> bool {
    dev() && (loopback(host) || dev_route(host).is_some())
}

/// The value of a declared secret. A name no script declared has none, whatever the
/// environment holds: a stored request cannot ask for another variable.
fn secret(name: &str) -> Option<&'static str> {
    SECRETS.get()?.iter().find(|(n, _)| *n == name).map(|(_, v)| v.as_str())
}

const MAX_IDLE_PER_HOST: usize = 8;
const MAX_IDLE_TOTAL: usize = 64;
const IDLE_TTL: Duration = Duration::from_secs(30);
const MAX_RESPONSE_HEADERS: usize = 64 * 1024;
const MAX_HEADER_COUNT: usize = 256;
const BUF_SIZE: usize = 8 * 1024;

struct ParsedUrl {
    tls: bool,
    host: String,
    port: u16,
    host_header: String,
    target: String,
}

#[cfg(test)]
fn parse_url(url: &str) -> Result<ParsedUrl, String> {
    parse_url_with(url, false)
}

fn parse_url_with(url: &str, allow_plain_http: bool) -> Result<ParsedUrl, String> {
    let host = if allow_plain_http {
        host_of_allowing_http(url).map_err(|_| "the stored address is not one a script may use".to_string())?
    } else {
        host_of(url).map_err(|_| "the stored address is not one a script may use".to_string())?
    };
    let tls = url.starts_with("https://");
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    // Strip fragment: never sent on the request line.
    let no_frag = rest.split('#').next().unwrap_or(rest);
    let (authority, path_and_query) = match no_frag.find(['/', '?']) {
        Some(i) => (&no_frag[..i], &no_frag[i..]),
        None => (no_frag, ""),
    };
    let default_port = if tls { 443 } else { 80 };
    let port = authority.rsplit_once(':').and_then(|(_, p)| p.parse::<u16>().ok()).unwrap_or(default_port);
    if port == 0 {
        return Err("the stored address is not one a script may use".into());
    }
    let host_header = if port == default_port { host.clone() } else { format!("{host}:{port}") };
    let target = if path_and_query.is_empty() {
        "/".to_string()
    } else if path_and_query.starts_with('?') {
        format!("/{path_and_query}")
    } else {
        path_and_query.to_string()
    };
    Ok(ParsedUrl { tls, host, port, host_header, target })
}

enum HttpStream {
    Plain(TcpStream),
    Tls(Box<crate::tls::TlsStream>),
}

impl HttpStream {
    fn raw(&self) -> &TcpStream {
        match self {
            HttpStream::Plain(s) => s,
            HttpStream::Tls(t) => t.get_ref(),
        }
    }

    fn set_timeouts(&self, dur: Duration) -> io::Result<()> {
        let dur = dur.max(Duration::from_millis(1));
        self.raw().set_read_timeout(Some(dur))?;
        self.raw().set_write_timeout(Some(dur))
    }

    /// True if the other side neither closed this idle connection nor said something on it.
    /// Under TLS that is asked of what the bytes decrypt to: a session ticket is no answer.
    fn is_alive_idle(&mut self) -> bool {
        let raw = match self {
            HttpStream::Plain(raw) => raw,
            HttpStream::Tls(tls) => return crate::tls::idle_and_open(tls),
        };
        if raw.set_nonblocking(true).is_err() {
            return false;
        }
        let alive = matches!(raw.peek(&mut [0u8; 1]), Err(e) if e.kind() == ErrorKind::WouldBlock);
        let restored = raw.set_nonblocking(false).is_ok();
        alive && restored
    }
}

impl Read for HttpStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            let res = match self {
                HttpStream::Plain(s) => s.read(buf),
                HttpStream::Tls(t) => t.read(buf),
            };
            match res {
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                other => return other,
            }
        }
    }
}

impl Write for HttpStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            HttpStream::Plain(s) => s.write(buf),
            HttpStream::Tls(t) => t.write(buf),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            HttpStream::Plain(s) => s.flush(),
            HttpStream::Tls(t) => t.flush(),
        }
    }
}

struct BufStream {
    stream: HttpStream,
    buf: Vec<u8>,
    start: usize,
    end: usize,
}

impl BufStream {
    fn new(stream: HttpStream) -> BufStream {
        BufStream { stream, buf: vec![0; BUF_SIZE], start: 0, end: 0 }
    }

    fn is_clean(&self) -> bool {
        self.start == self.end
    }

    fn remaining(deadline: Instant) -> io::Result<Duration> {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() { Err(io::Error::new(ErrorKind::TimedOut, "timed out")) } else { Ok(left) }
    }

    fn write_request(&mut self, bytes: &[u8], deadline: Instant) -> io::Result<()> {
        for chunk in bytes.chunks(16 * 1024) {
            self.stream.set_timeouts(Self::remaining(deadline)?)?;
            self.stream.write_all(chunk)?;
        }
        self.stream.set_timeouts(Self::remaining(deadline)?)?;
        self.stream.flush()
    }

    /// The bytes of a streamed body, exactly `len` of them: a file that changed its length
    /// on the way is not sent as something else.
    fn write_body(&mut self, body: &Streamed, deadline: Instant) -> io::Result<()> {
        let mut from = (body.open)()?;
        let mut piece = vec![0u8; 16 * 1024];
        let mut sent = 0u64;
        loop {
            let n = match from.read(&mut piece) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            };
            sent += n as u64;
            if sent > body.len {
                break;
            }
            self.stream.set_timeouts(Self::remaining(deadline)?)?;
            self.stream.write_all(&piece[..n])?;
        }
        if sent != body.len {
            return Err(io::Error::new(ErrorKind::InvalidData, "the file changed while it was sent"));
        }
        self.stream.set_timeouts(Self::remaining(deadline)?)?;
        self.stream.flush()
    }

    fn fill(&mut self, deadline: Instant) -> io::Result<usize> {
        self.start = 0;
        self.end = 0;
        self.stream.set_timeouts(Self::remaining(deadline)?)?;
        let n = self.stream.read(&mut self.buf)?;
        self.end = n;
        Ok(n)
    }

    /// Read a line ending in `\n` (up to `max` bytes). Returns `Ok(None)` on clean EOF at byte 0.
    fn read_line(&mut self, max: usize, deadline: Instant) -> io::Result<Option<Vec<u8>>> {
        let mut out = Vec::new();
        loop {
            if self.start == self.end && self.fill(deadline)? == 0 {
                return if out.is_empty() { Ok(None) } else { Err(io::Error::new(ErrorKind::UnexpectedEof, "eof")) };
            }
            let avail = &self.buf[self.start..self.end];
            if let Some(pos) = avail.iter().position(|&b| b == b'\n') {
                let take = pos + 1;
                if out.len() + take > max {
                    return Err(io::Error::new(ErrorKind::InvalidData, "header line too long"));
                }
                out.extend_from_slice(&avail[..take]);
                self.start += take;
                return Ok(Some(out));
            }
            if out.len() + avail.len() > max {
                return Err(io::Error::new(ErrorKind::InvalidData, "header line too long"));
            }
            out.extend_from_slice(avail);
            self.start = self.end;
        }
    }

    fn read_exact_body(&mut self, mut n: usize, mut dst: Option<&mut dyn Write>, deadline: Instant) -> io::Result<()> {
        while n > 0 {
            if self.start == self.end && self.fill(deadline)? == 0 {
                return Err(io::Error::new(ErrorKind::UnexpectedEof, "eof"));
            }
            let avail = self.end - self.start;
            let take = avail.min(n);
            if let Some(out) = dst.as_deref_mut() {
                out.write_all(&self.buf[self.start..self.start + take])?;
            }
            self.start += take;
            n -= take;
        }
        Ok(())
    }

    /// Read until EOF, capping at `max` bytes. Returns `Ok(false)` if more than `max` bytes arrive.
    fn read_to_eof_capped(&mut self, max: usize, mut dst: Option<&mut dyn Write>, deadline: Instant) -> io::Result<bool> {
        let mut total = 0usize;
        loop {
            if self.start == self.end && self.fill(deadline)? == 0 {
                return Ok(true);
            }
            let avail = &self.buf[self.start..self.end];
            if total + avail.len() > max {
                return Ok(false);
            }
            total += avail.len();
            if let Some(out) = dst.as_deref_mut() {
                out.write_all(avail)?;
            }
            self.start = self.end;
        }
    }
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct PoolKey {
    tls: bool,
    host: String,
    port: u16,
    pinned: Option<IpAddr>,
}

struct PooledConn {
    conn: BufStream,
    idle_since: Instant,
}

#[derive(Default)]
struct ConnPool {
    entries: HashMap<PoolKey, VecDeque<PooledConn>>,
    total: usize,
}

impl ConnPool {
    fn evict_expired(&mut self) {
        let now = Instant::now();
        let mut removed = 0usize;
        self.entries.retain(|_, q| {
            let before = q.len();
            q.retain(|p| now.duration_since(p.idle_since) < IDLE_TTL);
            removed += before - q.len();
            !q.is_empty()
        });
        self.total = self.total.saturating_sub(removed);
    }

    fn take(&mut self, key: &PoolKey) -> Option<BufStream> {
        self.evict_expired();
        let q = self.entries.get_mut(key)?;
        while let Some(mut p) = q.pop_back() {
            self.total = self.total.saturating_sub(1);
            if p.conn.is_clean() && p.conn.stream.is_alive_idle() {
                if q.is_empty() {
                    self.entries.remove(key);
                }
                return Some(p.conn);
            }
        }
        self.entries.remove(key);
        None
    }

    fn put(&mut self, key: PoolKey, conn: BufStream) {
        if !conn.is_clean() {
            return;
        }
        self.evict_expired();
        if self.total >= MAX_IDLE_TOTAL {
            // Evict the oldest idle connection across all hosts.
            if let Some(oldest_key) =
                self.entries.iter().filter_map(|(k, q)| q.front().map(|p| (k.clone(), p.idle_since))).min_by_key(|(_, ts)| *ts).map(|(k, _)| k)
                && let Some(q) = self.entries.get_mut(&oldest_key)
                && q.pop_front().is_some()
            {
                self.total = self.total.saturating_sub(1);
                if q.is_empty() {
                    self.entries.remove(&oldest_key);
                }
            }
        }
        let q = self.entries.entry(key).or_default();
        while q.len() >= MAX_IDLE_PER_HOST {
            q.pop_front();
            self.total = self.total.saturating_sub(1);
        }
        q.push_back(PooledConn { conn, idle_since: Instant::now() });
        self.total += 1;
    }
}

fn global_pool() -> &'static Mutex<ConnPool> {
    static POOL: OnceLock<Mutex<ConnPool>> = OnceLock::new();
    POOL.get_or_init(|| Mutex::new(ConnPool::default()))
}

/// A request body sent after the head, piece by piece and never whole in memory: a file.
/// `open` gives its bytes from the start, again for a second try on a fresh connection.
struct Streamed<'a> {
    len: u64,
    open: &'a dyn Fn() -> io::Result<Box<dyn Read + 'a>>,
}

/// Resolve an HTTP `Location` redirect target against the current URL (absolute or origin/relative).
fn resolve_redirect_url(current: &str, location: &str) -> Option<String> {
    let loc = location.trim();
    if loc.is_empty() || loc.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return None;
    }
    if loc.starts_with("https://") || loc.starts_with("http://") {
        return Some(loc.to_string());
    }
    let (scheme, rest) = current.split_once("://")?;
    let (authority, path_and_q) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    if let Some(after) = loc.strip_prefix("//") {
        return Some(format!("{scheme}://{after}"));
    }
    if loc.starts_with('/') {
        return Some(format!("{scheme}://{authority}{loc}"));
    }
    let base_path = path_and_q.split(['?', '#']).next().unwrap_or("/");
    let dir = match base_path.rfind('/') {
        Some(i) => &base_path[..=i],
        None => "/",
    };
    Some(format!("{scheme}://{authority}{dir}{loc}"))
}

#[allow(clippy::too_many_arguments)]
fn format_request(
    method: &str,
    parsed: &ParsedUrl,
    ctype: &str,
    body: &str,
    key: &str,
    auth: Option<(&str, &str)>,
    own: &[(String, String)],
    streamed: Option<u64>,
) -> Result<Vec<u8>, String> {
    let length = streamed.unwrap_or(body.len() as u64);
    let header_ok = |s: &str| !s.contains(['\r', '\n', '\0']);
    let mut req = Vec::with_capacity(256 + body.len());
    let has_ua = own.iter().any(|(k, _)| k.eq_ignore_ascii_case("user-agent"));
    if has_ua {
        let _ = write!(req, "{method} {} HTTP/1.1\r\nhost: {}\r\nconnection: keep-alive\r\n", parsed.target, parsed.host_header);
    } else {
        let _ = write!(req, "{method} {} HTTP/1.1\r\nhost: {}\r\nuser-agent: kumi\r\nconnection: keep-alive\r\n", parsed.target, parsed.host_header);
    }
    if !ctype.is_empty() {
        if !header_ok(ctype) || !header_ok(key) {
            return Err("invalid request header".into());
        }
        let _ = write!(req, "content-type: {ctype}\r\n");
        if !key.is_empty() {
            let _ = write!(req, "idempotency-key: {key}\r\n");
        }
        let _ = write!(req, "content-length: {length}\r\n");
    } else if matches!(method, "POST" | "PUT" | "PATCH") || length > 0 {
        let _ = write!(req, "content-length: {length}\r\n");
    }
    for (name, value) in own {
        if !header_ok(name) || !header_ok(value) {
            return Err("invalid request header".into());
        }
        let _ = write!(req, "{name}: {value}\r\n");
    }
    if let Some((h, v)) = auth {
        if !header_ok(h) || !header_ok(v) {
            return Err("invalid request header".into());
        }
        let _ = write!(req, "{h}: {v}\r\n");
    }
    req.extend_from_slice(b"\r\n");
    req.extend_from_slice(body.as_bytes());
    Ok(req)
}

fn connect_fresh(parsed: &ParsedUrl, pinned: Option<IpAddr>, deadline: Instant, ca_override: Option<&Path>) -> Result<BufStream, String> {
    let connect_left = || {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() { Err("timed out".to_string()) } else { Ok(left.min(Duration::from_secs(5))) }
    };
    let addrs: Vec<SocketAddr> = match pinned {
        Some(ip) => vec![SocketAddr::new(ip, parsed.port)],
        None => (parsed.host.as_str(), parsed.port).to_socket_addrs().map_err(|_| "the host's name could not be resolved".to_string())?.collect(),
    };
    if addrs.is_empty() {
        return Err("the host's name could not be resolved".into());
    }
    let mut last_err = None;
    let mut tcp = None;
    for addr in addrs {
        let t = connect_left()?;
        match TcpStream::connect_timeout(&addr, t) {
            Ok(s) => {
                tcp = Some(s);
                break;
            }
            Err(e) => last_err = Some(e),
        }
    }
    let tcp = match tcp {
        Some(s) => s,
        None => return Err(classify_connect_error(last_err.as_ref())),
    };
    let _ = tcp.set_nodelay(true);
    let left = deadline.saturating_duration_since(Instant::now());
    if left.is_zero() {
        return Err("timed out".into());
    }
    let _ = tcp.set_read_timeout(Some(left));
    let _ = tcp.set_write_timeout(Some(left));
    let stream = if parsed.tls {
        let tls = match ca_override {
            Some(ca) => crate::tls::connect_verified_with_ca(tcp, &parsed.host, Some(ca)),
            None => crate::tls::connect_verified(tcp, &parsed.host),
        }
        .map_err(|e| {
            if e.contains("timed out") || e.contains("TimedOut") || e.contains("WouldBlock") {
                "timed out".to_string()
            } else {
                "the TLS connection could not be set up or its certificate was not accepted".to_string()
            }
        })?;
        HttpStream::Tls(Box::new(tls))
    } else {
        HttpStream::Plain(tcp)
    };
    Ok(BufStream::new(stream))
}

fn classify_connect_error(err: Option<&io::Error>) -> String {
    match err.map(io::Error::kind) {
        Some(ErrorKind::ConnectionRefused) => "the host refused the connection".into(),
        Some(ErrorKind::TimedOut | ErrorKind::WouldBlock) => "timed out".into(),
        _ => "the connection could not be opened".into(),
    }
}

fn classify_io_error(err: &io::Error) -> String {
    if err.to_string() == NO_ROOM {
        return NO_ROOM.into();
    }
    match err.kind() {
        ErrorKind::TimedOut | ErrorKind::WouldBlock => "timed out".into(),
        ErrorKind::ConnectionRefused => "the host refused the connection".into(),
        _ => "the connection ended before an answer".into(),
    }
}

fn is_retryable_stale(err: &io::Error) -> bool {
    matches!(err.kind(), ErrorKind::UnexpectedEof | ErrorKind::BrokenPipe | ErrorKind::ConnectionReset | ErrorKind::ConnectionAborted)
}

enum RoundTripErr {
    Stale,
    Fatal(String),
}

fn too_large(max_bytes: u64) -> RoundTripErr {
    if max_bytes == MAX_ANSWER {
        RoundTripErr::Fatal("the answer was larger than 1 MiB".into())
    } else {
        RoundTripErr::Fatal(format!("the answer was larger than {max_bytes} bytes"))
    }
}

/// The same place to write to, for one more use.
fn again<'s>(w: &'s mut Option<&mut dyn Write>) -> Option<&'s mut dyn Write> {
    match w {
        Some(w) => Some(&mut **w),
        None => None,
    }
}

#[allow(clippy::too_many_arguments)]
const STREAM_STOP_MSG: &str = "__kumi_stream_stop__";

/// Incremental line-splitting `Write` sink for `cx.http.stream_post_json` / `stream_post_json_sse`.
struct LineStreamSink<'a, F: FnMut(&str) -> bool> {
    buf: Vec<u8>,
    on_line: &'a mut F,
    stopped: bool,
}

impl<'a, F: FnMut(&str) -> bool> LineStreamSink<'a, F> {
    fn new(on_line: &'a mut F) -> Self {
        Self { buf: Vec::with_capacity(512), on_line, stopped: false }
    }

    fn finish(&mut self) {
        if self.stopped || self.buf.is_empty() {
            return;
        }
        let line = String::from_utf8_lossy(&self.buf);
        let line = line.strip_suffix('\r').unwrap_or(&line);
        if !(self.on_line)(line) {
            self.stopped = true;
        }
        self.buf.clear();
    }
}

impl<F: FnMut(&str) -> bool> Write for LineStreamSink<'_, F> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if self.stopped {
            return Err(io::Error::other(STREAM_STOP_MSG));
        }
        let mut start = 0;
        for (i, &b) in data.iter().enumerate() {
            if b == b'\n' {
                self.buf.extend_from_slice(&data[start..i]);
                if self.buf.last() == Some(&b'\r') {
                    self.buf.pop();
                }
                let line = String::from_utf8_lossy(&self.buf);
                let cont = (self.on_line)(&line);
                self.buf.clear();
                start = i + 1;
                if !cont {
                    self.stopped = true;
                    return Err(io::Error::other(STREAM_STOP_MSG));
                }
            }
        }
        if start < data.len() {
            self.buf.extend_from_slice(&data[start..]);
        }
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn is_stream_stop(e: &io::Error) -> bool {
    e.kind() == io::ErrorKind::Other && e.to_string() == STREAM_STOP_MSG
}

#[allow(clippy::too_many_arguments)]
fn round_trip(
    conn: &mut BufStream,
    req_bytes: &[u8],
    streamed: Option<&Streamed>,
    sink: Option<&mut dyn Write>,
    method: &str,
    keep_body: bool,
    max_bytes: u64,
    deadline: Instant,
    from_pool: bool,
) -> Result<(HttpAnswer, bool), RoundTripErr> {
    if let Err(e) = conn.write_request(req_bytes, deadline).and_then(|()| streamed.map_or(Ok(()), |b| conn.write_body(b, deadline))) {
        return Err(if from_pool && is_retryable_stale(&e) { RoundTripErr::Stale } else { RoundTripErr::Fatal(classify_io_error(&e)) });
    }

    // Read status line (skipping 1xx interim responses except 101).
    let (status, http11, mut content_length, chunked, conn_close, conn_keep_alive, resp_headers) = loop {
        let status_line = match conn.read_line(MAX_RESPONSE_HEADERS, deadline) {
            Ok(Some(line)) => line,
            Ok(None) => return Err(if from_pool { RoundTripErr::Stale } else { RoundTripErr::Fatal("the connection ended before an answer".into()) }),
            Err(e) => return Err(if from_pool && is_retryable_stale(&e) { RoundTripErr::Stale } else { RoundTripErr::Fatal(classify_io_error(&e)) }),
        };
        let status_str = std::str::from_utf8(&status_line).map_err(|_| RoundTripErr::Fatal("the host sent a malformed HTTP response".into()))?;
        let trimmed = status_str.trim_end_matches(['\r', '\n']);
        let mut parts = trimmed.splitn(3, ' ');
        let version = parts.next().unwrap_or("");
        let http11 = match version {
            "HTTP/1.1" => true,
            "HTTP/1.0" => false,
            _ => return Err(RoundTripErr::Fatal("the host sent a malformed HTTP response".into())),
        };
        let status: i64 = parts
            .next()
            .filter(|s| s.len() == 3 && s.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|s| s.parse().ok())
            .ok_or_else(|| RoundTripErr::Fatal("the host sent a malformed HTTP response".into()))?;

        let mut header_bytes = status_line.len();
        let mut content_length: Option<u64> = None;
        let mut chunked = false;
        let mut conn_close = false;
        let mut conn_keep_alive = false;
        let mut resp_headers = Vec::new();
        let mut count = 0usize;
        loop {
            let line = conn.read_line(MAX_RESPONSE_HEADERS, deadline).map_err(|e| RoundTripErr::Fatal(classify_io_error(&e)))?;
            let Some(line) = line else {
                return Err(RoundTripErr::Fatal("the connection ended before an answer".into()));
            };
            header_bytes += line.len();
            if header_bytes > MAX_RESPONSE_HEADERS || count >= MAX_HEADER_COUNT {
                return Err(RoundTripErr::Fatal("the host sent too many response headers".into()));
            }
            if line == b"\r\n" || line == b"\n" {
                break;
            }
            count += 1;
            let text = std::str::from_utf8(&line).map_err(|_| RoundTripErr::Fatal("the host sent a malformed HTTP response".into()))?;
            let text = text.trim_end_matches(['\r', '\n']);
            if let Some((name, val)) = text.split_once(':') {
                let name = name.trim();
                let val = val.trim();
                if keep_body {
                    resp_headers.push((name.to_ascii_lowercase(), val.to_string()));
                }
                if name.eq_ignore_ascii_case("content-length") {
                    let parsed: u64 = val.parse().map_err(|_| RoundTripErr::Fatal("the host sent a malformed Content-Length".into()))?;
                    if let Some(prev) = content_length
                        && prev != parsed
                    {
                        return Err(RoundTripErr::Fatal("the host sent conflicting Content-Length headers".into()));
                    }
                    content_length = Some(parsed);
                } else if name.eq_ignore_ascii_case("transfer-encoding") {
                    if val.split(',').any(|t| t.trim().eq_ignore_ascii_case("chunked")) {
                        chunked = true;
                    }
                } else if name.eq_ignore_ascii_case("connection") {
                    for tok in val.split(',') {
                        let tok = tok.trim();
                        if tok.eq_ignore_ascii_case("close") {
                            conn_close = true;
                        } else if tok.eq_ignore_ascii_case("keep-alive") {
                            conn_keep_alive = true;
                        }
                    }
                }
            }
        }
        if (100..200).contains(&status) && status != 101 {
            continue;
        }
        break (status, http11, content_length, chunked, conn_close, conn_keep_alive, resp_headers);
    };

    // RFC 9112: Transfer-Encoding takes precedence over Content-Length.
    if chunked {
        content_length = None;
    }

    let mut body_bytes = Vec::new();
    // Where the body goes: the sink on 2xx when there is one (a file or live line stream),
    // else the answer body (so non-2xx upstream error bodies reach `HttpAnswer.body`).
    let mut dst: Option<&mut dyn Write> = match sink {
        Some(w) if (200..300).contains(&status) => Some(w),
        _ if keep_body => Some(&mut body_bytes),
        _ => None,
    };
    let mut reusable = if http11 { !conn_close } else { conn_keep_alive && !conn_close };

    if method == "HEAD" || status == 204 || status == 304 || status == 101 {
        // No message body.
        if status == 101 {
            reusable = false;
        }
    } else if chunked {
        let mut total = 0u64;
        loop {
            let line = conn.read_line(4096, deadline).map_err(|e| RoundTripErr::Fatal(classify_io_error(&e)))?;
            let Some(line) = line else {
                return Err(RoundTripErr::Fatal("the connection ended before an answer".into()));
            };
            let s = std::str::from_utf8(&line).map_err(|_| RoundTripErr::Fatal("the host sent a malformed chunked response".into()))?;
            let size_hex = s.trim_end_matches(['\r', '\n']).split(';').next().unwrap_or("").trim();
            let size = usize::from_str_radix(size_hex, 16).map_err(|_| RoundTripErr::Fatal("the host sent a malformed chunked response".into()))?;
            if size == 0 {
                // Consume trailer headers until empty line, bounded by response header caps.
                let (mut trailer_bytes, mut trailer_count) = (0usize, 0usize);
                loop {
                    let tr = conn.read_line(MAX_RESPONSE_HEADERS, deadline).map_err(|e| RoundTripErr::Fatal(classify_io_error(&e)))?;
                    let Some(tr) = tr else {
                        return Err(RoundTripErr::Fatal("the connection ended before an answer".into()));
                    };
                    if tr == b"\r\n" || tr == b"\n" {
                        break;
                    }
                    trailer_bytes += tr.len();
                    trailer_count += 1;
                    if trailer_bytes > MAX_RESPONSE_HEADERS || trailer_count > MAX_HEADER_COUNT {
                        return Err(RoundTripErr::Fatal("the host sent too many response headers".into()));
                    }
                }
                break;
            }
            total = total.saturating_add(size as u64);
            if total > max_bytes {
                return Err(too_large(max_bytes));
            }
            if let Err(e) = conn.read_exact_body(size, again(&mut dst), deadline) {
                if is_stream_stop(&e) {
                    return Ok((
                        HttpAnswer { status, body: String::new(), headers: resp_headers, final_url: String::new(), ms: 0, error: String::new() },
                        false,
                    ));
                }
                return Err(RoundTripErr::Fatal(classify_io_error(&e)));
            }
            // Consume chunk terminating CRLF.
            let mut crlf = Vec::with_capacity(2);
            conn.read_exact_body(2, Some(&mut crlf), deadline).map_err(|e| RoundTripErr::Fatal(classify_io_error(&e)))?;
            if crlf != b"\r\n" {
                return Err(RoundTripErr::Fatal("the host sent a malformed chunked response".into()));
            }
        }
    } else if let Some(len) = content_length {
        if len > max_bytes {
            return Err(too_large(max_bytes));
        }
        if let Err(e) = conn.read_exact_body(len as usize, again(&mut dst), deadline) {
            if is_stream_stop(&e) {
                return Ok((HttpAnswer { status, body: String::new(), headers: resp_headers, final_url: String::new(), ms: 0, error: String::new() }, false));
            }
            return Err(RoundTripErr::Fatal(classify_io_error(&e)));
        }
    } else {
        reusable = false;
        match conn.read_to_eof_capped(max_bytes as usize, again(&mut dst), deadline) {
            Ok(true) => {}
            Ok(false) => return Err(too_large(max_bytes)),
            Err(e) if is_stream_stop(&e) => {
                return Ok((HttpAnswer { status, body: String::new(), headers: resp_headers, final_url: String::new(), ms: 0, error: String::new() }, false));
            }
            Err(e) => return Err(RoundTripErr::Fatal(classify_io_error(&e))),
        }
    }

    let body = if keep_body { String::from_utf8_lossy(&body_bytes).into_owned() } else { String::new() };
    Ok((HttpAnswer { status, body, headers: resp_headers, final_url: String::new(), ms: 0, error: String::new() }, reusable))
}

#[allow(clippy::too_many_arguments)]
fn send_with_pool_max(
    pool: &Mutex<ConnPool>,
    method: &str,
    url: &str,
    ctype: &str,
    body: &str,
    key: &str,
    auth: Option<(&str, &str)>,
    own: &[(String, String)],
    pinned: Option<IpAddr>,
    limit: Duration,
    keep_body: bool,
    max_bytes: u64,
    ca_override: Option<&Path>,
    streamed: Option<&Streamed>,
    mut sink: Option<&mut dyn Write>,
    allow_plain_http: bool,
) -> Result<HttpAnswer, String> {
    let mut parsed = parse_url_with(url, allow_plain_http)?;
    if pinned.is_none()
        && let Some((dst_host, dst_port)) = dev_route(&parsed.host)
    {
        // Keep `parsed.host_header` as the original host so a single local mock server
        // can route requests for many faked hosts by inspecting the `Host` header.
        parsed.tls = false;
        parsed.host = dst_host;
        parsed.port = dst_port;
    }
    let req_bytes = format_request(method, &parsed, ctype, body, key, auth, own, streamed.map(|b| b.len))?;
    let pool_key = PoolKey { tls: parsed.tls, host: parsed.host.clone(), port: parsed.port, pinned };
    let deadline = Instant::now() + limit.max(Duration::from_millis(1));

    let pooled = pool.lock().ok().and_then(|mut p| p.take(&pool_key));
    if let Some(mut conn) = pooled {
        match round_trip(&mut conn, &req_bytes, streamed, again(&mut sink), method, keep_body, max_bytes, deadline, true) {
            Ok((mut answer, reusable)) => {
                if reusable && let Ok(mut p) = pool.lock() {
                    p.put(pool_key, conn);
                }
                answer.final_url = url.to_string();
                return Ok(answer);
            }
            Err(RoundTripErr::Stale) => {
                // Pooled keep-alive socket was closed by the server before answering: retry once on a fresh socket.
            }
            Err(RoundTripErr::Fatal(e)) => return Err(e),
        }
    }

    let mut conn = connect_fresh(&parsed, pinned, deadline, ca_override)?;
    match round_trip(&mut conn, &req_bytes, streamed, sink, method, keep_body, max_bytes, deadline, false) {
        Ok((mut answer, reusable)) => {
            if reusable && let Ok(mut p) = pool.lock() {
                p.put(pool_key, conn);
            }
            answer.final_url = url.to_string();
            Ok(answer)
        }
        Err(RoundTripErr::Stale) => Err("the connection ended before an answer".into()),
        Err(RoundTripErr::Fatal(e)) => Err(e),
    }
}

#[allow(clippy::too_many_arguments)]
fn send_with_pool(
    pool: &Mutex<ConnPool>,
    method: &str,
    url: &str,
    ctype: &str,
    body: &str,
    key: &str,
    auth: Option<(&str, &str)>,
    own: &[(String, String)],
    pinned: Option<IpAddr>,
    limit: Duration,
    keep_body: bool,
    ca_override: Option<&Path>,
) -> Result<HttpAnswer, String> {
    send_with_pool_max(pool, method, url, ctype, body, key, auth, own, pinned, limit, keep_body, MAX_ANSWER, ca_override, None, None, false)
}

/// Send one request over the in-process HTTP/1.1 + TLS client and wait for the answer, for
/// `limit` at the most. An error says why no answer came, in words that hold nothing of the
/// request.
pub fn send(out: &HttpOut, limit: Duration, keep_body: bool) -> Result<HttpAnswer, String> {
    send_with_max(out, limit, keep_body, MAX_ANSWER, None)
}

/// `sink`: where the answer's body goes instead of into the answer (`get_file`).
fn send_with_max(out: &HttpOut, limit: Duration, keep_body: bool, max_bytes: u64, sink: Option<&mut dyn Write>) -> Result<HttpAnswer, String> {
    let method = out.method;
    if let Some(file) = &out.file {
        let len = u64::try_from(file.size).map_err(|_| "the file could not be read".to_string())?;
        let open = || file.open_reader();
        let body = Streamed { len, open: &open };
        return send_parts_with_max(
            method,
            &out.url,
            &file.content_type,
            "",
            &out.key,
            out.secret,
            out.header,
            &out.headers,
            limit,
            keep_body,
            max_bytes,
            Some(&body),
            sink,
        );
    }
    if let (Some(field), Some(name)) = (out.field, out.secret) {
        let Some(value) = secret(name) else { return Err(format!("the secret {name} is not one this server was started with")) };
        let body = format!("{}{}{}={}", out.body, if out.body.is_empty() { "" } else { "&" }, crate::fmt::url(field), crate::fmt::url(value));
        return send_parts_with_max(method, &out.url, &out.ctype, &body, &out.key, None, None, &out.headers, limit, keep_body, max_bytes, None, sink);
    }
    if !out.json_secrets.is_empty() {
        let body = inject_json_secrets(&out.body, out.json_secrets, |name| {
            secret(name).map(str::to_string).ok_or_else(|| format!("the secret {name} is not one this server was started with"))
        })?;
        return send_parts_with_max(
            method,
            &out.url,
            &out.ctype,
            &body,
            &out.key,
            out.secret,
            out.header,
            &out.headers,
            limit,
            keep_body,
            max_bytes,
            None,
            sink,
        );
    }
    send_parts_with_max(method, &out.url, &out.ctype, &out.body, &out.key, out.secret, out.header, &out.headers, limit, keep_body, max_bytes, None, sink)
}

/// Send a raw JSON POST over the shared pooled HTTP/1.1 + TLS client (used by `KUMI_MAIL=webhook` and `KUMI_MAIL=resend`).
pub(crate) fn post_json_raw(
    url: &str,
    body: &str,
    auth: Option<(&str, &str)>,
    extra_headers: &[(String, String)],
    limit: Duration,
) -> Result<HttpAnswer, String> {
    send_with_pool(global_pool(), "POST", url, "application/json", body, "", auth, extra_headers, None, limit, true, None)
}

/// Send a raw GET over the shared pooled HTTP/1.1 + TLS client with a strict byte cap (used by `[jwt]` JWKS).
pub(crate) fn get_raw(url: &str, limit: Duration, max_bytes: u64) -> Result<HttpAnswer, String> {
    let hdrs = [("accept".to_string(), "application/json".to_string())];
    send_with_pool_max(global_pool(), "GET", url, "", "", "", None, &hdrs, None, limit, true, max_bytes, None, None, None, false)
}

#[allow(clippy::too_many_arguments)]
pub fn send_parts(
    method: &str,
    url: &str,
    ctype: &str,
    body: &str,
    key: &str,
    secret_name: Option<&str>,
    header: Option<&str>,
    own: &[(String, String)],
    limit: Duration,
    keep_body: bool,
) -> Result<HttpAnswer, String> {
    send_parts_with_max(method, url, ctype, body, key, secret_name, header, own, limit, keep_body, MAX_ANSWER, None, None)
}

#[allow(clippy::too_many_arguments)]
fn send_parts_with_max(
    method: &str,
    url: &str,
    ctype: &str,
    body: &str,
    key: &str,
    secret_name: Option<&str>,
    header: Option<&str>,
    own: &[(String, String)],
    limit: Duration,
    keep_body: bool,
    max_bytes: u64,
    streamed: Option<&Streamed>,
    sink: Option<&mut dyn Write>,
) -> Result<HttpAnswer, String> {
    let list = header.and_then(|h| h.strip_prefix(HOST_LIST_PREFIX));
    let any = list.is_some() || matches!(header, Some(ANY_HOST | ANY_HOST_HTTP));
    let allow_plain_http = header == Some(ANY_HOST_HTTP) || !any;
    let host = if allow_plain_http {
        host_of_allowing_http(url).map_err(|_| "the stored address is not one a script may use".to_string())?
    } else {
        host_of(url).map_err(|_| "the stored address is not one a script may use".to_string())?
    };
    // An address a user chose (a request under "*"): resolved once, refused when it leads
    // inside, and connected to as it was checked.
    let header = header.filter(|_| !any);
    if let Some(name) = list
        && (!url.starts_with("https://") || !listed(name, &host, false))
    {
        return Err("env: host lists require an allowed HTTPS host".into());
    }
    let pinned = match list.is_some() || (any && !dev_allowed(&host)) {
        true => {
            let port = port_of(url);
            Some(checked_address(&host, port, list.is_some())?)
        }
        false => None,
    };
    let value;
    let expanded_url;
    let mut wire_url = url;
    let auth = match secret_name {
        None => None,
        Some(name) => {
            let Some(v) = secret(name) else { return Err(format!("the secret {name} is not one this server was started with")) };
            match header {
                Some(URL_SECRET) => {
                    expanded_url = url.replace("{secret}", &crate::fmt::url(v));
                    wire_url = expanded_url.as_str();
                    None
                }
                Some(BASIC_AUTH) => {
                    value = format!("Basic {}", crate::files::base64_encode(v.as_bytes()));
                    Some(("authorization", value.as_str()))
                }
                Some(h) => Some((h, v)),
                None => {
                    value = format!("Bearer {v}");
                    Some(("authorization", value.as_str()))
                }
            }
        }
    };
    let mut res = send_with_pool_max(
        global_pool(),
        method,
        wire_url,
        ctype,
        body,
        key,
        auth,
        own,
        pinned,
        limit,
        keep_body,
        max_bytes,
        None,
        streamed,
        sink,
        allow_plain_http,
    );
    if header == Some(URL_SECRET)
        && let Ok(ans) = &mut res
    {
        ans.final_url = url.to_string();
    }
    res
}

/// What became of a stored request the worker tried to deliver.
pub enum Delivery {
    /// Answered with a status from 200 to 299.
    Sent(i64),
    /// Not delivered, and worth trying again later: no answer, a 5xx, 408, 425 or 429.
    Again(String),
    /// Refused in a way that sending it again would not change: any other status.
    Never(String),
}

/// A stored request, as the worker read it from `kumi_http`.
pub struct Stored {
    pub id: i64,
    pub method: String,
    pub url: String,
    pub ctype: String,
    pub body: String,
    pub key: String,
    pub secret: Option<String>,
    pub header: Option<String>,
    /// The body's own headers, one `name: value` line each.
    pub own_headers: Option<String>,
    pub attempts: i64,
}

/// Deliver one stored request. With `KUMI_HTTP=off` (or a host excluded by `KUMI_HTTP=send:...`)
/// it is printed and counted as sent.
pub fn deliver(r: &Stored) -> Delivery {
    deliver_by(http_mode(), r)
}

fn deliver_by(mode: &HttpMode, r: &Stored) -> Delivery {
    let target_host = host_of_allowing_http(&r.url).unwrap_or_default();
    if mode.blocks(&target_host) {
        let mut line = String::from("{\"http\":{\"method\":");
        json::str_into(&mut line, &r.method);
        line.push_str(",\"host\":");
        json::str_into(&mut line, &target_host);
        line.push_str(&format!(",\"bytes\":{}}}}}", r.body.len()));
        // Not println!: a closed stdout must not take the worker down.
        let _ = writeln!(std::io::stdout(), "{line}");
        return Delivery::Sent(0);
    }
    let own = headers_of(r.own_headers.as_deref());
    match send_parts(&r.method, &r.url, &r.ctype, &r.body, &r.key, r.secret.as_deref(), r.header.as_deref(), &own, timeout().min(CLAIM_WAIT), false) {
        Ok(a) if a.ok() => Delivery::Sent(a.status),
        Ok(a) if a.status >= 500 || [408, 425, 429].contains(&a.status) => Delivery::Again(format!("status {}", a.status)),
        Ok(a) => Delivery::Never(format!("status {}", a.status)),
        Err(why) => Delivery::Again(format!("no answer: {why}")),
    }
}

/// Store the requests of a call that are to be sent after its commit, inside its transaction.
pub fn store(conn: &mut dyn Conn, now_ms: i64, requests: &[HttpOut]) -> Result<(), DbError> {
    let opt = |v: Option<&str>| v.map_or(Val::Null, Val::from);
    for r in requests.iter().filter(|r| r.later) {
        conn.exec(
            "INSERT INTO kumi_http (script, method, url, ctype, body, idem_key, secret, header, created_ms, own_headers) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            &[
                Val::from(r.script),
                Val::from(r.method),
                Val::from(&r.url),
                Val::from(r.ctype.as_str()),
                Val::from(&r.body),
                Val::from(&r.key),
                opt(r.secret),
                opt(r.header),
                Val::Int(now_ms),
                r.header_lines().map_or(Val::Null, Val::from),
            ],
        )?;
    }
    Ok(())
}

thread_local! {
    /// In a test: the answers the next requests get, and what a request gets when they run out.
    static TEST: RefCell<(VecDeque<HttpAnswer>, u8)> = const { RefCell::new((VecDeque::new(), 0)) };
}

/// For a generated example: the answers this thread's next waited-for requests get, in order.
/// When they run out, a request gets what its host declares (`answer`), or `200` and `{}`.
pub fn test_answers(answers: &[(i64, &str)]) {
    TEST.with(|t| {
        *t.borrow_mut() = (
            answers
                .iter()
                .map(|(status, body)| HttpAnswer {
                    status: *status,
                    body: body.to_string(),
                    headers: Vec::new(),
                    final_url: String::new(),
                    ms: 0,
                    error: if *status == 0 { "network".to_string() } else { String::new() },
                })
                .collect(),
            0,
        )
    });
}

/// Staged test answer with status, body, response headers, and optional error kind (when status == 0).
pub type TestAnswer<'a> = (i64, &'a str, &'a [(&'a str, &'a str)], &'a str);

/// Like [`test_answers`], with response headers and error kind per staged answer (e.g. `location`, `etag`, `error = "timeout"`).
pub fn test_answers_full(answers: &[TestAnswer<'_>]) {
    TEST.with(|t| {
        *t.borrow_mut() = (
            answers
                .iter()
                .map(|(status, body, headers, err)| HttpAnswer {
                    status: *status,
                    body: body.to_string(),
                    headers: headers.iter().map(|(k, v)| (k.to_ascii_lowercase(), (*v).to_string())).collect(),
                    final_url: String::new(),
                    ms: 0,
                    error: if !err.is_empty() {
                        (*err).to_string()
                    } else if *status == 0 {
                        "network".to_string()
                    } else {
                        String::new()
                    },
                })
                .collect(),
            0,
        )
    });
}

/// For a generated property test: what the call numbered `n` is answered. A third of the
/// calls get each host's declared answer, a third `500` with an empty body, a third no
/// answer at all, so a body that only handles the good case is found.
pub fn test_mode(n: u64) {
    TEST.with(|t| *t.borrow_mut() = (VecDeque::new(), (n % 3) as u8));
}

fn test_answers_remaining() -> usize {
    TEST.with(|t| t.borrow().0.len())
}

fn test_answer(declared: (i64, &str)) -> HttpAnswer {
    TEST.with(|t| {
        let (queue, mode) = &mut *t.borrow_mut();
        queue.pop_front().unwrap_or_else(|| match mode {
            0 => HttpAnswer {
                status: declared.0,
                body: declared.1.to_string(),
                headers: Vec::new(),
                final_url: String::new(),
                ms: 0,
                error: if declared.0 == 0 { "network".to_string() } else { String::new() },
            },
            1 => HttpAnswer { status: 500, body: String::new(), headers: Vec::new(), final_url: String::new(), ms: 0, error: String::new() },
            _ => HttpAnswer::failed("network"),
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_under_any_host_may_not_lead_inside() {
        for host in [
            "localhost",
            "LOCALHOST",
            "db",
            "printer.local",
            "api.internal",
            "x.localhost",
            "127.0.0.1",
            "10.1.2.3",
            "192.168.0.9",
            "172.16.0.1",
            "172.31.255.255",
            "169.254.169.254",
            "100.64.0.1",
            "0.0.0.0",
            "224.0.0.1",
            "2130706433.1",
            "0x7f.0.0.1",
            "017.0.0.1",
            "127.1",
        ] {
            assert!(inside(host), "{host}");
        }
        for host in ["example.com", "hooks.example.org", "8.8.8.8", "172.32.0.1", "100.128.0.1", "192.169.0.1", "a1b2.example.com", "deadbeef.example.com"] {
            assert!(!inside(host), "{host}");
        }
    }

    /// The third review's P2: a dot at the end, other endings of inside names, and where a
    /// name leads once it is resolved.
    #[test]
    fn a_name_with_a_dot_at_its_end_and_an_address_a_name_resolves_to_are_judged_too() {
        for host in [
            "localhost.",
            "LOCALHOST.",
            "printer.local.",
            "api.internal.",
            "metadata.google.internal.",
            "example.com.",
            "127.0.0.1.",
            "db.corp",
            "kubernetes.default.svc",
            "nas.home",
            "wiki.intranet",
            "x.private",
            "host.localdomain",
            "169.254.0xa9.0xfe",
            "127.0.0.0x01",
            "10.0.0.0x0a",
            "0xa9.0xfe.0xa9.0xfe",
            "198.18.0.1",
            "192.0.0.1",
        ] {
            assert!(inside(host), "{host}");
        }
        for host in ["example.com", "93.184.216.34", "cafe.babe", "0x.example.com"] {
            assert!(!inside(host), "{host}");
        }
        for ip in [
            "127.0.0.1",
            "127.8.9.1",
            "10.0.0.5",
            "192.168.1.1",
            "172.20.0.1",
            "169.254.169.254",
            "100.64.0.1",
            "0.0.0.0",
            "198.18.0.1",
            "192.0.0.8",
            "224.0.0.1",
            "255.255.255.255",
            "::1",
            "::",
            "fc00::1",
            "fd12:3456::1",
            "fe80::1",
            "ff02::1",
            "::ffff:127.0.0.1",
            "::ffff:10.0.0.1",
            "::127.0.0.1",
            "64:ff9b::a00:1",
            "64:ff9b:1::808:808",
            "fec0::1",
            "100::1",
            "::ffff:0:127.0.0.1",
            "::ffff:0:169.254.169.254",
            "2002:7f00:1::1",
            "2002:c0a8:101::1",
        ] {
            assert!(inside_address(ip.parse().unwrap()), "{ip}");
        }
        for ip in ["8.8.8.8", "93.184.216.34", "172.32.0.1", "2606:4700::1111", "2001:4860:4860::8888", "::ffff:8.8.8.8", "64:ff9b::808:808", "2002:808:808::1"]
        {
            assert!(!inside_address(ip.parse().unwrap()), "{ip}");
        }
        let public = "8.8.8.8".parse().unwrap();
        for other in ["::ffff:8.8.8.8", "::ffff:10.1.1.1", "fd00:ec2::254", "169.254.169.254"] {
            assert!(public_answer([public, other.parse().unwrap()].into_iter(), true).is_err());
        }
        assert_eq!(public_answer([public, "1.1.1.1".parse().unwrap()].into_iter(), true).unwrap(), public);
        // Resolved once, and refused where it leads inside: `localhost` is in every hosts file.
        assert!(checked_address("localhost", 443, false).unwrap_err().contains("not one a request under"));
        assert!(checked_address("127.0.0.1", 443, false).is_err() && checked_address("10.1.2.3", 443, false).is_err());
        // An address that is outside is itself: nothing is asked of a resolver.
        assert_eq!(checked_address("93.184.216.34", 8443, false).unwrap().to_string(), "93.184.216.34");
        assert_eq!((port_of("https://a.example/x"), port_of("https://a.example:8443/x?y=1:2"), port_of("http://127.0.0.1/x")), (443, 8443, 80));
    }
    use crate::sqlite::Sqlite;
    use crate::tx::Tx;

    static HOSTS: &[Host] = &[
        Host {
            host: "api.example.com",
            secret: Some("EXAMPLE_KEY"),
            header: None,
            answer: (201, "{\"id\":\"made\"}"),
            headers: &["x-request-id", "api-version"],
            bearer: false,
            field: None,
            timeout_secs: None,
            max_bytes: None,
            user_agent: None,
            follow_redirects: false,
            basic: false,
            raw_authorization: false,
            upgrade_http: false,
            allow_http: false,
            allow_private: false,
            json_secrets: &[],
        },
        Host {
            host: "hooks.example.org",
            secret: None,
            header: None,
            answer: (200, "{}"),
            headers: &[],
            bearer: false,
            field: None,
            timeout_secs: None,
            max_bytes: None,
            user_agent: None,
            follow_redirects: false,
            basic: false,
            raw_authorization: false,
            upgrade_http: false,
            allow_http: false,
            allow_private: false,
            json_secrets: &[],
        },
    ];
    /// The hosts of a sign-in with an outside account: one takes a token back, one takes
    /// the client's secret as a form field.
    static SIGN_IN: &[Host] = &[
        Host {
            host: "hooks.example.org",
            secret: None,
            header: None,
            answer: (200, "{}"),
            headers: &[],
            bearer: false,
            field: None,
            timeout_secs: None,
            max_bytes: None,
            user_agent: None,
            follow_redirects: false,
            basic: false,
            raw_authorization: false,
            upgrade_http: false,
            allow_http: false,
            allow_private: false,
            json_secrets: &[],
        },
        Host {
            host: "api.example.com",
            secret: Some("EXAMPLE_KEY"),
            header: None,
            answer: (200, "{}"),
            headers: &[],
            bearer: false,
            field: None,
            timeout_secs: None,
            max_bytes: None,
            user_agent: None,
            follow_redirects: false,
            basic: false,
            raw_authorization: false,
            upgrade_http: false,
            allow_http: false,
            allow_private: false,
            json_secrets: &[],
        },
        Host {
            host: "id.example.net",
            secret: None,
            header: None,
            answer: (200, "{}"),
            headers: &[],
            bearer: true,
            field: None,
            timeout_secs: None,
            max_bytes: None,
            user_agent: None,
            follow_redirects: false,
            basic: false,
            raw_authorization: false,
            upgrade_http: false,
            allow_http: false,
            allow_private: false,
            json_secrets: &[],
        },
        Host {
            host: "token.example.net",
            secret: Some("CLIENT_SECRET"),
            header: None,
            answer: (200, "{}"),
            headers: &[],
            bearer: false,
            field: Some("client_secret"),
            timeout_secs: None,
            max_bytes: None,
            user_agent: None,
            follow_redirects: false,
            basic: false,
            raw_authorization: false,
            upgrade_http: false,
            allow_http: false,
            allow_private: false,
            json_secrets: &[],
        },
    ];

    #[test]
    fn only_addresses_a_script_may_use_name_a_host() {
        for (url, host) in [
            ("https://api.example.com/v1/x?y=1", "api.example.com"),
            ("https://API.Example.com", "api.example.com"),
            ("https://api.example.com:8443/x", "api.example.com"),
            ("http://127.0.0.1:9000/hook", "127.0.0.1"),
            ("http://localhost/hook", "localhost"),
        ] {
            assert_eq!(host_of(url).as_deref(), Ok(host), "{url}");
        }
        for url in [
            "http://api.example.com/x",
            "ftp://api.example.com/x",
            "api.example.com/x",
            "https://user@api.example.com/x",
            "https://api.example.com@evil.example/x",
            "https://api.example.com\\@evil.example/x",
            "https://api.example.com /x",
            "https://api.example.com/x y",
            "https://api.example.com/\nx",
            "https:///x",
            "https://api.example.com:port/x",
            "https://[::1]/x",
            "file:///etc/passwd",
            "https://-api.example.com/x",
        ] {
            assert!(host_of(url).is_err(), "{url}");
        }
        assert!(host_of(&format!("https://api.example.com/{}", "a".repeat(9000))).is_err());
    }

    #[test]
    fn a_request_to_a_host_that_is_not_declared_fails_the_call_and_reaches_nothing() {
        let mut c = Sqlite::memory();
        let tx = Tx::share(&mut c, true, false);
        let mut http = Http::new("a/b", HOSTS, tx.clone(), 1, false, true, Memo::default());
        assert_eq!(http.get("https://evil.example/x").status, 0);
        // Nothing after it is made either.
        http.post_json_later("https://hooks.example.org/x", "{}");
        let (sent, refused, _) = http.finish();
        assert!(sent.is_empty());
        let why = refused.unwrap().0;
        assert!(why.contains("`evil.example` is not a host this script declares (declared: api.example.com, hooks.example.org)"), "{why}");
    }

    #[test]
    fn requests_are_recorded_in_order_and_answered_from_what_the_test_declares() {
        let mut c = Sqlite::memory();
        c.batch(&crate::sysschema::system_schema(crate::db::Dialect::Sqlite)).unwrap();
        let tx = Tx::share(&mut c, true, false);
        test_answers(&[(402, "{\"error\":{\"code\":\"card_declined\"},\"tries\":[{\"n\":3}],\"live\":false}")]);
        let mut http = Http::new("shop/pay", HOSTS, tx.clone(), 7, false, true, Memo::default());
        let a = http.post_form("https://api.example.com/v1/charges", &[("amount", "500"), ("note", "a b&c")]);
        assert_eq!((a.status, a.ok()), (402, false));
        assert_eq!(a.text("error.code").as_deref(), Some("card_declined"));
        assert_eq!((a.int("tries.0.n"), a.flag("live"), a.text("nope"), a.int("error.code")), (Some(3), Some(false), None, None));
        // The example's answers ran out: the host's own declared answer.
        let b = http.get("https://api.example.com/v1/charges/1");
        assert_eq!((b.status, b.text("id").as_deref()), (201, Some("made")));
        http.post_json_later("https://hooks.example.org/in", &format!("{{\"text\":{}}}", json_text("say \"hi\"\n")));
        let (sent, refused, _) = http.finish();
        assert!(refused.is_none());
        let shown: Vec<String> = sent.iter().map(HttpOut::shown).collect();
        assert_eq!(
            shown,
            [
                "POST https://api.example.com/v1/charges\nauthorization: Bearer <EXAMPLE_KEY>\namount=500&note=a%20b%26c",
                "GET https://api.example.com/v1/charges/1\nauthorization: Bearer <EXAMPLE_KEY>\n",
                "POST https://hooks.example.org/in\n{\"text\":\"say \\\"hi\\\"\\n\"}"
            ]
        );
        assert_eq!((sent[0].later, sent[2].later, sent[0].secret, sent[2].secret), (false, true, Some("EXAMPLE_KEY"), None));
        // The same call (the same seed) gives the same keys; each request has its own.
        assert!(sent[0].key.len() == 32 && sent[0].key != sent[2].key);
        // Only the stored one is written to the database.
        tx.borrow_mut().ensure_open().unwrap();
        drop(tx);
        store(&mut c, 5, &sent).unwrap();
        c.commit().unwrap();
        let rows = c.query("SELECT script, method, url, body, idem_key, secret, sent_ms, attempts FROM kumi_http", &[]).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(
            rows[0][..4],
            [Val::from("shop/pay"), Val::from("POST"), Val::from("https://hooks.example.org/in"), Val::from("{\"text\":\"say \\\"hi\\\"\\n\"}")]
        );
        assert_eq!(rows[0][4..], [Val::from(&sent[2].key), Val::Null, Val::Null, Val::Int(0)]);
    }

    #[test]
    fn a_waited_for_request_after_a_write_fails_the_call() {
        let mut c = Sqlite::memory();
        c.batch("CREATE TABLE t (n INTEGER NOT NULL)").unwrap();
        let tx = Tx::share(&mut c, true, false);
        let mut http = Http::new("a/b", HOSTS, tx.clone(), 1, false, true, Memo::default());
        // After a read: fine.
        tx.borrow_mut().conn(false).unwrap().query("SELECT n FROM t", &[]).unwrap();
        assert_eq!(http.get("https://api.example.com/x").status, 201);
        // After a write: refused. Storing one for later is still fine before that.
        tx.borrow_mut().conn(true).unwrap().exec("INSERT INTO t VALUES (1)", &[]).unwrap();
        http.post_json_later("https://hooks.example.org/x", "{}");
        assert_eq!(http.post_json("https://api.example.com/x", "{}").status, 0);
        let (sent, refused, _) = http.finish();
        assert_eq!(sent.len(), 2);
        assert!(refused.unwrap().0.contains("after the script had already written"));
    }

    #[test]
    fn a_body_sets_only_the_headers_its_host_declares_and_only_on_the_next_request() {
        let mut c = Sqlite::memory();
        c.batch(&crate::sysschema::system_schema(crate::db::Dialect::Sqlite)).unwrap();
        {
            let tx = Tx::share(&mut c, true, false);
            let mut http = Http::new("a/b", HOSTS, tx.clone(), 1, false, true, Memo::default());
            http.header("X-Request-Id", "r-1").header("api-version", "2026-01-01").get("https://api.example.com/a");
            http.get("https://api.example.com/b");
            http.header("x-request-id", "r-2").post_json_later("https://api.example.com/c", "{}");
            let (sent, refused, _) = http.finish();
            assert!(refused.is_none());
            assert_eq!(sent[0].shown(), "GET https://api.example.com/a\nauthorization: Bearer <EXAMPLE_KEY>\nx-request-id: r-1\napi-version: 2026-01-01\n");
            // The next request has none: a header is for one request.
            assert!(sent[1].headers.is_empty() && sent[1].shown() == "GET https://api.example.com/b\nauthorization: Bearer <EXAMPLE_KEY>\n");
            // A stored request keeps its headers with it.
            store(tx.borrow_mut().conn(true).unwrap(), 5, &sent).unwrap();
        }
        c.commit().unwrap();
        let rows = c.query("SELECT own_headers FROM kumi_http", &[]).unwrap();
        assert_eq!(rows, vec![vec![Val::from("x-request-id: r-2\n")]]);
        assert_eq!(
            headers_of(Some("x-request-id: r-2\napi-version: a: b\n")),
            [("x-request-id".to_string(), "r-2".to_string()), ("api-version".to_string(), "a: b".to_string())]
        );
        // A header the host does not declare, or a value of more than a line, fails the call.
        for (name, value, why) in
            [("authorization", "Bearer x", "`authorization` is not one this script declares"), ("x-request-id", "a\r\nx-evil: 1", "is one line")]
        {
            let tx = Tx::share(&mut c, true, false);
            let mut http = Http::new("a/b", HOSTS, tx, 1, false, true, Memo::default());
            assert_eq!(http.header(name, value).get("https://api.example.com/a").status, 0);
            let (sent, refused, _) = http.finish();
            assert!(sent.is_empty() && refused.unwrap().0.contains(why), "{name}");
        }
        let tx = Tx::share(&mut c, true, false);
        let mut http = Http::new("a/b", HOSTS, tx, 1, false, true, Memo::default());
        http.header("x-request-id", "r").post_json_later("https://hooks.example.org/x", "{}");
        assert!(http.finish().1.unwrap().0.contains("declares for `hooks.example.org` (declared: none)"));
    }

    #[test]
    fn a_token_goes_back_to_the_host_that_says_so_on_one_request_and_is_never_stored() {
        let mut c = Sqlite::memory();
        c.batch(&crate::sysschema::system_schema(crate::db::Dialect::Sqlite)).unwrap();
        let tx = Tx::share(&mut c, true, false);
        let mut http = Http::new("a/b", SIGN_IN, tx.clone(), 1, false, true, Memo::default());
        http.bearer("tok_1").get("https://id.example.net/user");
        http.get("https://id.example.net/user");
        let (sent, refused, _) = http.finish();
        assert!(refused.is_none());
        assert_eq!(sent[0].shown(), "GET https://id.example.net/user\nauthorization: Bearer tok_1\n");
        assert!(sent[1].headers.is_empty(), "a token is for one request");
        // A host that does not say so, a stored request, and a token of more than a word.
        for (url, token, later, why) in [
            ("https://hooks.example.org/x", "tok_1", false, "is not a host this script may send a token to"),
            ("https://api.example.com/x", "tok_1", false, "is not a host this script may send a token to"),
            ("https://id.example.net/x", "tok_1", true, "cannot be stored for later"),
            ("https://id.example.net/x", "tok 1", false, "is one word"),
            ("https://id.example.net/x", "tok\r\nx-evil: 1", false, "is one word"),
            ("https://id.example.net/x", "", false, "is one word"),
        ] {
            let mut http = Http::new("a/b", SIGN_IN, tx.clone(), 1, false, true, Memo::default());
            match later {
                true => http.bearer(token).post_json_later(url, "{}"),
                false => drop(http.bearer(token).get(url)),
            }
            let (sent, refused, _) = http.finish();
            assert!(sent.is_empty() && refused.unwrap().0.contains(why), "{url} {token:?}");
        }
    }

    #[test]
    fn a_secret_that_is_a_form_field_goes_with_form_posts_and_with_nothing_else() {
        let mut c = Sqlite::memory();
        c.batch(&crate::sysschema::system_schema(crate::db::Dialect::Sqlite)).unwrap();
        let tx = Tx::share(&mut c, true, false);
        let mut http = Http::new("a/b", SIGN_IN, tx, 1, false, true, Memo::default());
        http.post_form("https://token.example.net/token", &[("code", "c 1")]);
        http.get("https://token.example.net/keys");
        http.post_json("https://token.example.net/x", "{}");
        http.post_json_later("https://token.example.net/y", "{}");
        let (sent, refused, _) = http.finish();
        assert!(refused.is_none());
        assert_eq!((sent[0].secret, sent[0].field), (Some("CLIENT_SECRET"), Some("client_secret")));
        // The real secret is added only on the wire; what a test or a log sees is the placeholder.
        assert_eq!(sent[0].shown(), "POST https://token.example.net/token\nclient_secret=<CLIENT_SECRET>\ncode=c%201");
        assert!(sent[1..].iter().all(|r| r.secret.is_none()), "a GET, a JSON post and a stored request carry no secret of a form field");
    }

    #[test]
    fn a_key_of_the_scripts_own_is_sent_as_written_on_one_request_and_shifts_no_other() {
        let mut c = Sqlite::memory();
        c.batch(&crate::sysschema::system_schema(crate::db::Dialect::Sqlite)).unwrap();
        let tx = Tx::share(&mut c, true, false);
        let keys = |own: Option<&str>| {
            let mut http = Http::new("a/b", HOSTS, tx.clone(), 7, false, true, Memo::default());
            match own {
                Some(key) => drop(http.key(key).post_form("https://api.example.com/a", &[("n", "1")])),
                None => drop(http.post_form("https://api.example.com/a", &[("n", "1")])),
            }
            http.post_json("https://api.example.com/b", "{}");
            let (sent, refused, _) = http.finish();
            assert!(refused.is_none());
            sent
        };
        let (plain, with) = (keys(None), keys(Some("checkout-17")));
        assert_eq!((with[0].key.as_str(), with[0].own_key), ("checkout-17", true));
        // An example sees a key the script chose, and no other.
        assert_eq!(with[0].shown(), "POST https://api.example.com/a\nidempotency-key: checkout-17\nauthorization: Bearer <EXAMPLE_KEY>\nn=1");
        assert_eq!(plain[0].shown(), "POST https://api.example.com/a\nauthorization: Bearer <EXAMPLE_KEY>\nn=1");
        // The request after it has the call's own key, the one it would have had anyway.
        assert!(!with[1].own_key && with[1].key == plain[1].key && plain[0].key != plain[1].key);
        // What goes on the wire is the key as written.
        let parsed = parse_url(&with[0].url).unwrap();
        let wire = String::from_utf8(format_request("POST", &parsed, &with[0].ctype, &with[0].body, &with[0].key, None, &[], None).unwrap()).unwrap();
        assert!(wire.contains("idempotency-key: checkout-17\r\n"), "{wire}");
        // No key that is not one line of printable characters, and none on a request without a body.
        for bad in ["", "two words", "line\r\nx-evil: 1", "caf\u{e9}", &"k".repeat(256)] {
            let mut http = Http::new("a/b", HOSTS, tx.clone(), 7, false, true, Memo::default());
            assert_eq!(http.key(bad).post_form("https://api.example.com/a", &[]).status, 0, "{bad:?}");
            let (sent, refused, _) = http.finish();
            assert!(sent.is_empty() && refused.unwrap().0.contains("1 to 255 printable characters"), "{bad:?}");
        }
        let mut http = Http::new("a/b", HOSTS, tx.clone(), 7, false, true, Memo::default());
        http.key("k-1").get("https://api.example.com/a");
        assert!(http.finish().1.unwrap().0.contains("for a request with a body"));
    }

    #[test]
    fn post_text_and_put_text_send_jsonl_and_refuse_bad_content_types() {
        let mut c = Sqlite::memory();
        c.batch(&crate::sysschema::system_schema(crate::db::Dialect::Sqlite)).unwrap();
        let tx = Tx::share(&mut c, true, false);
        let jsonl = "{\"id\":\"1\",\"name\":\"A\"}\n{\"id\":\"2\",\"name\":\"B\"}";
        let mut http = Http::new("a/b", HOSTS, tx.clone(), 1, false, true, Memo::default());
        http.key("bulk-1").post_text("https://api.example.com/collections/items/documents/import?action=upsert", "text/plain; charset=utf-8", jsonl);
        http.put_text("https://api.example.com/raw/doc", "application/x-ndjson", jsonl);
        let (sent, refused, _) = http.finish();
        assert!(refused.is_none(), "{refused:?}");
        assert_eq!(sent.len(), 2);
        assert_eq!(sent[0].method, "POST");
        assert_eq!(sent[0].ctype, "text/plain; charset=utf-8");
        assert_eq!(sent[0].secret, Some("EXAMPLE_KEY"));
        assert_eq!(
            sent[0].shown(),
            format!(
                "POST https://api.example.com/collections/items/documents/import?action=upsert\nidempotency-key: bulk-1\nauthorization: Bearer <EXAMPLE_KEY>\ncontent-type: text/plain; charset=utf-8\n{jsonl}"
            )
        );
        let parsed = parse_url(&sent[0].url).unwrap();
        let wire = String::from_utf8(format_request("POST", &parsed, &sent[0].ctype, &sent[0].body, &sent[0].key, None, &[], None).unwrap()).unwrap();
        assert!(wire.contains("content-type: text/plain; charset=utf-8\r\n") && wire.ends_with(jsonl), "{wire}");
        assert_eq!(sent[1].method, "PUT");
        assert_eq!(sent[1].ctype, "application/x-ndjson");
        assert!(sent[1].shown().contains("content-type: application/x-ndjson\n"));

        for bad in ["", "   ", "plain", "text/", "/plain", "text/plain\r\nx-evil: 1", "text/plain\0", &"a/".repeat(200)] {
            let mut http = Http::new("a/b", HOSTS, tx.clone(), 1, false, true, Memo::default());
            assert_eq!(http.post_text("https://api.example.com/import", bad, jsonl).status, 0, "{bad:?}");
            let (sent, refused, _) = http.finish();
            assert!(sent.is_empty() && refused.unwrap().0.contains("invalid content type"), "{bad:?}");
        }
    }

    #[test]
    fn a_call_that_runs_again_gets_the_answers_it_already_has() {
        let mut c = Sqlite::memory();
        test_answers(&[(200, "{\"n\":1}"), (200, "{\"n\":2}"), (200, "{\"n\":3}")]);
        let tx = Tx::share(&mut c, true, false);
        let mut http = Http::new("a/b", HOSTS, tx.clone(), 1, false, true, Memo::default());
        assert_eq!(http.get("https://api.example.com/a").int("n"), Some(1));
        assert_eq!(http.get("https://api.example.com/b").int("n"), Some(2));
        let (_, _, memo) = http.finish();
        // The second run asks for the same first thing and another second thing.
        let mut http = Http::new("a/b", HOSTS, tx.clone(), 1, false, true, memo);
        assert_eq!(http.get("https://api.example.com/a").int("n"), Some(1));
        assert_eq!(http.get("https://api.example.com/other").int("n"), Some(3));
    }

    #[test]
    fn the_property_test_answers_in_three_ways() {
        let mut c = Sqlite::memory();
        let tx = Tx::share(&mut c, false, false);
        let mut got = Vec::new();
        for n in 0..3 {
            test_mode(n);
            let mut http = Http::new("a/b", HOSTS, tx.clone(), 1, false, true, Memo::default());
            got.push(http.get("https://api.example.com/a").status);
        }
        assert_eq!(got, [201, 500, 0]);
    }

    #[test]
    fn formatted_http_request_holds_headers_and_body_safely() {
        let parsed = parse_url("https://api.example.com/v1/x?a={b}#frag").unwrap();
        assert_eq!(
            (parsed.tls, parsed.host.as_str(), parsed.port, parsed.host_header.as_str(), parsed.target.as_str()),
            (true, "api.example.com", 443, "api.example.com", "/v1/x?a={b}")
        );
        let raw = format_request(
            "POST",
            &parsed,
            "application/json",
            "@/etc/passwd \"quoted\"\\ line\nnext",
            "k1",
            Some(("authorization", "Bearer s3cr3t\"x")),
            &[("x-request-id".to_string(), "r 1".to_string())],
            None,
        )
        .unwrap();
        let text = String::from_utf8(raw).unwrap();
        assert!(text.starts_with("POST /v1/x?a={b} HTTP/1.1\r\nhost: api.example.com\r\nuser-agent: kumi\r\nconnection: keep-alive\r\n"), "{text}");
        assert!(text.contains("content-type: application/json\r\nidempotency-key: k1\r\ncontent-length: 32\r\n"), "{text}");
        assert!(text.contains("x-request-id: r 1\r\nauthorization: Bearer s3cr3t\"x\r\n\r\n@/etc/passwd \"quoted\"\\ line\nnext"), "{text}");
        // Control chars in headers are refused.
        assert!(format_request("GET", &parsed, "", "", "", Some(("x-a", "bad\r\nx-b: 1")), &[], None).is_err());
        // A GET request has no content-type, idempotency-key, or body.
        let get_parsed = parse_url("http://127.0.0.1:9/x").unwrap();
        let get = String::from_utf8(format_request("GET", &get_parsed, "", "", "k", None, &[], None).unwrap()).unwrap();
        assert!(get.starts_with("GET /x HTTP/1.1\r\nhost: 127.0.0.1:9\r\n") && !get.contains("content-type") && !get.contains("idempotency-key"), "{get}");
    }

    fn read_http_req<S: Read>(s: &mut S) -> Option<String> {
        let mut buf = Vec::new();
        let mut b = [0u8; 1];
        while !buf.ends_with(b"\r\n\r\n") {
            match s.read(&mut b) {
                Ok(0) | Err(_) => return None,
                Ok(_) => buf.push(b[0]),
            }
        }
        let head = String::from_utf8_lossy(&buf).into_owned();
        let cl = head
            .lines()
            .find_map(|l| l.split_once(':').filter(|(k, _)| k.eq_ignore_ascii_case("content-length")).and_then(|(_, v)| v.trim().parse::<usize>().ok()))
            .unwrap_or(0);
        if cl > 0 {
            let mut body = vec![0u8; cl];
            s.read_exact(&mut body).ok()?;
            buf.extend_from_slice(&body);
        }
        Some(String::from_utf8_lossy(&buf).into_owned())
    }

    #[test]
    fn http_keep_alive_reuses_connection_and_decodes_chunked() {
        use std::net::TcpListener;
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let accepts = Arc::new(AtomicUsize::new(0));
        let acc = accepts.clone();
        let handle = std::thread::spawn(move || {
            let (mut sock, _) = listener.accept().unwrap();
            acc.fetch_add(1, Ordering::SeqCst);
            // Request 1: Content-Length over keep-alive.
            let r1 = read_http_req(&mut sock).unwrap();
            assert!(r1.starts_with("GET /one HTTP/1.1\r\n"), "{r1}");
            let _ = sock.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello");
            let _ = sock.flush();
            // Request 2: Transfer-Encoding: chunked over the SAME TCP connection.
            let r2 = read_http_req(&mut sock).unwrap();
            assert!(r2.starts_with("POST /two HTTP/1.1\r\n") && r2.ends_with("\r\n\r\n{\"a\":1}"), "{r2}");
            let _ = sock.write_all(b"HTTP/1.1 201 Created\r\nTransfer-Encoding: chunked\r\n\r\n5;ext=1\r\nchunk\r\n6\r\n-world\r\n0\r\nX-Trailer: ok\r\n\r\n");
            let _ = sock.flush();
        });

        let pool = Mutex::new(ConnPool::default());
        let a1 =
            send_with_pool(&pool, "GET", &format!("http://127.0.0.1:{port}/one"), "", "", "", None, &[], None, Duration::from_secs(5), true, None).unwrap();
        assert_eq!((a1.status, a1.body.as_str()), (200, "hello"));
        let a2 = send_with_pool(
            &pool,
            "POST",
            &format!("http://127.0.0.1:{port}/two"),
            "application/json",
            "{\"a\":1}",
            "idem-1",
            None,
            &[],
            None,
            Duration::from_secs(5),
            true,
            None,
        )
        .unwrap();
        assert_eq!((a2.status, a2.body.as_str()), (201, "chunk-world"));
        assert_eq!(accepts.load(Ordering::SeqCst), 1, "expected second request to reuse keep-alive socket");
        handle.join().unwrap();
    }

    #[test]
    fn https_keep_alive_and_stale_retry_work() {
        use std::net::TcpListener;
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let cfg = crate::tls::test_support::server_config();
        let accepts = Arc::new(AtomicUsize::new(0));
        let acc = accepts.clone();
        let handle = std::thread::spawn(move || {
            // Connection 1: serves two requests over TLS, then drops the socket without Connection: close.
            let (sock, _) = listener.accept().unwrap();
            acc.fetch_add(1, Ordering::SeqCst);
            let mut tls = rustls::StreamOwned::new(rustls::ServerConnection::new(cfg.clone()).unwrap(), sock);
            for path in ["/a", "/b"] {
                let req = read_http_req(&mut tls).unwrap();
                assert!(req.starts_with(&format!("GET {path} HTTP/1.1\r\n")), "{req}");
                let body = format!("ok:{path}");
                let _ = tls.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}", body.len()).as_bytes());
                let _ = tls.flush();
            }
            drop(tls);
            // Connection 2: serves request 3 after the client automatically retries the closed pooled socket.
            let (sock, _) = listener.accept().unwrap();
            acc.fetch_add(1, Ordering::SeqCst);
            let mut tls = rustls::StreamOwned::new(rustls::ServerConnection::new(cfg).unwrap(), sock);
            let req = read_http_req(&mut tls).unwrap();
            assert!(req.starts_with("GET /c HTTP/1.1\r\n"), "{req}");
            let _ = tls.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: close\r\n\r\nok:c");
            let _ = tls.flush();
        });

        let ca = crate::tls::test_support::ca_file();
        let pool = Mutex::new(ConnPool::default());
        let a =
            send_with_pool(&pool, "GET", &format!("https://localhost:{port}/a"), "", "", "", None, &[], None, Duration::from_secs(5), true, Some(&ca)).unwrap();
        let b =
            send_with_pool(&pool, "GET", &format!("https://localhost:{port}/b"), "", "", "", None, &[], None, Duration::from_secs(5), true, Some(&ca)).unwrap();
        assert_eq!((a.body.as_str(), b.body.as_str()), ("ok:/a", "ok:/b"));
        assert_eq!(accepts.load(Ordering::SeqCst), 1, "HTTPS keep-alive should reuse one TLS session");
        // Give the server thread a moment to drop connection 1, then verify automatic retry on stale pooled socket.
        std::thread::sleep(Duration::from_millis(30));
        let c =
            send_with_pool(&pool, "GET", &format!("https://localhost:{port}/c"), "", "", "", None, &[], None, Duration::from_secs(5), true, Some(&ca)).unwrap();
        assert_eq!((c.status, c.body.as_str()), (200, "ok:c"));
        assert_eq!(accepts.load(Ordering::SeqCst), 2);
        handle.join().unwrap();
    }

    #[test]
    fn http_timeout_size_cap_and_refused_errors() {
        use std::net::TcpListener;

        // Timeout against a silent server.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = std::thread::spawn(move || {
            let (_sock, _) = listener.accept().unwrap();
            std::thread::sleep(Duration::from_millis(400));
        });
        let pool = Mutex::new(ConnPool::default());
        let err = send_with_pool(&pool, "GET", &format!("http://127.0.0.1:{port}/slow"), "", "", "", None, &[], None, Duration::from_millis(100), true, None)
            .unwrap_err();
        assert_eq!(err, "timed out");
        handle.join().unwrap();

        // Response size cap (> 1 MiB).
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = std::thread::spawn(move || {
            let (mut sock, _) = listener.accept().unwrap();
            let _ = read_http_req(&mut sock);
            let _ = sock.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", MAX_ANSWER + 1).as_bytes());
        });
        let err =
            send_with_pool(&pool, "GET", &format!("http://127.0.0.1:{port}/big"), "", "", "", None, &[], None, Duration::from_secs(5), true, None).unwrap_err();
        assert_eq!(err, "the answer was larger than 1 MiB");
        handle.join().unwrap();

        // Connection refused on a closed port.
        let closed_port = {
            let l = TcpListener::bind("127.0.0.1:0").unwrap();
            l.local_addr().unwrap().port()
        };
        let err = send_with_pool(&pool, "GET", &format!("http://127.0.0.1:{closed_port}/x"), "", "", "", None, &[], None, Duration::from_secs(5), true, None)
            .unwrap_err();
        assert_eq!(err, "the host refused the connection");
    }

    #[test]
    fn put_patch_delete_headers_and_custom_max_bytes() {
        use std::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = std::thread::spawn(move || {
            for _ in 0..4 {
                let (mut sock, _) = listener.accept().unwrap();
                let req = read_http_req(&mut sock).unwrap_or_default();
                let first = req.lines().next().unwrap_or("");
                let resp = if first.starts_with("PUT /item") {
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nX-Custom-Trace: put-42\r\nContent-Length: 14\r\nConnection: close\r\n\r\n{\"m\":\"put_ok\"}"
                } else if first.starts_with("PATCH /item") {
                    "HTTP/1.1 200 OK\r\nX-Custom-Trace: patch-99\r\nContent-Length: 16\r\nConnection: close\r\n\r\n{\"m\":\"patch_ok\"}"
                } else if first.starts_with("DELETE /item") {
                    "HTTP/1.1 204 No Content\r\nX-Deleted: yes\r\nConnection: close\r\n\r\n"
                } else {
                    "HTTP/1.1 200 OK\r\nContent-Length: 2048\r\nConnection: close\r\n\r\n"
                };
                let _ = sock.write_all(resp.as_bytes());
                if first.starts_with("GET /big") {
                    let _ = sock.write_all(&vec![b'x'; 2048]);
                }
            }
        });
        let pool = Mutex::new(ConnPool::default());
        let r_put = send_with_pool_max(
            &pool,
            "PUT",
            &format!("http://127.0.0.1:{port}/item"),
            "application/json",
            "{\"a\":1}",
            "k1",
            None,
            &[],
            None,
            Duration::from_secs(5),
            true,
            MAX_ANSWER,
            None,
            None,
            None,
            false,
        )
        .unwrap();
        assert_eq!(r_put.status, 200);
        assert_eq!(r_put.text("m").as_deref(), Some("put_ok"));
        assert_eq!(r_put.header("x-custom-trace"), Some("put-42"));
        assert_eq!(r_put.header("X-CUSTOM-TRACE"), Some("put-42"));

        let r_patch = send_with_pool_max(
            &pool,
            "PATCH",
            &format!("http://127.0.0.1:{port}/item"),
            "application/json",
            "{\"a\":2}",
            "k2",
            None,
            &[],
            None,
            Duration::from_secs(5),
            true,
            MAX_ANSWER,
            None,
            None,
            None,
            false,
        )
        .unwrap();
        assert_eq!(r_patch.status, 200);
        assert_eq!(r_patch.text("m").as_deref(), Some("patch_ok"));
        assert_eq!(r_patch.header("X-Custom-Trace"), Some("patch-99"));

        let r_del = send_with_pool_max(
            &pool,
            "DELETE",
            &format!("http://127.0.0.1:{port}/item"),
            "",
            "",
            "",
            None,
            &[],
            None,
            Duration::from_secs(5),
            true,
            MAX_ANSWER,
            None,
            None,
            None,
            false,
        )
        .unwrap();
        assert_eq!(r_del.status, 204);
        assert_eq!(r_del.header("x-deleted"), Some("yes"));

        // Custom max_bytes cap rejects 2048-byte response when capped to 1024.
        let err = send_with_pool_max(
            &pool,
            "GET",
            &format!("http://127.0.0.1:{port}/big"),
            "",
            "",
            "",
            None,
            &[],
            None,
            Duration::from_secs(5),
            true,
            1024,
            None,
            None,
            None,
            false,
        )
        .unwrap_err();
        assert_eq!(err, "the answer was larger than 1024 bytes");
        handle.join().unwrap();
    }

    #[test]
    fn basic_auth_encodes_secret_and_final_url_tracks_request() {
        use std::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = std::thread::spawn(move || {
            let (mut sock, _) = listener.accept().unwrap();
            let req = read_http_req(&mut sock).unwrap_or_default();
            let _ = sock.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok");
            req
        });
        let encoded = format!("Basic {}", crate::files::base64_encode(b"cid:csec"));
        let pool = Mutex::new(ConnPool::default());
        let url = format!("http://127.0.0.1:{port}/oauth/token");
        let ans = send_with_pool(
            &pool,
            "POST",
            &url,
            FORM,
            "grant_type=client_credentials",
            "",
            Some(("authorization", encoded.as_str())),
            &[],
            None,
            Duration::from_secs(5),
            true,
            None,
        )
        .unwrap();
        assert_eq!(ans.status, 200);
        assert_eq!(ans.final_url, url);
        let req = handle.join().unwrap();
        assert!(req.contains("authorization: Basic Y2lkOmNzZWM=\r\n"), "expected Basic auth header, got:\n{req}");
    }

    #[test]
    fn cross_host_redirect_strips_custom_secret_and_unauthorized_headers() {
        use std::net::TcpListener;
        // Host B ("localhost"): receives the redirected request and captures its headers.
        let listener_b = TcpListener::bind("127.0.0.1:0").unwrap();
        let port_b = listener_b.local_addr().unwrap().port();
        let handle_b = std::thread::spawn(move || {
            let (mut sock, _) = listener_b.accept().unwrap();
            let req = read_http_req(&mut sock).unwrap_or_default();
            let _ = sock.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok");
            req
        });
        // Host A ("127.0.0.1"): redirects to Host B ("localhost").
        let listener_a = TcpListener::bind("127.0.0.1:0").unwrap();
        let port_a = listener_a.local_addr().unwrap().port();
        let handle_a = std::thread::spawn(move || {
            let (mut sock, _) = listener_a.accept().unwrap();
            let req = read_http_req(&mut sock).unwrap_or_default();
            let resp = format!("HTTP/1.1 302 Found\r\nLocation: http://localhost:{port_b}/target\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            let _ = sock.write_all(resp.as_bytes());
            req
        });

        static REDIR_HOSTS: &[Host] = &[
            Host {
                host: "127.0.0.1",
                secret: None,
                header: Some("x-api-key"),
                answer: (200, ""),
                headers: &["x-api-key", "x-internal-trace", "x-shared"],
                bearer: false,
                field: None,
                timeout_secs: Some(5),
                max_bytes: None,
                user_agent: None,
                follow_redirects: true,
                basic: false,
                raw_authorization: false,
                upgrade_http: false,
                allow_http: false,
                allow_private: false,
                json_secrets: &[],
            },
            Host {
                host: "localhost",
                secret: None,
                header: None,
                answer: (200, ""),
                headers: &["x-shared"],
                bearer: false,
                field: None,
                timeout_secs: Some(5),
                max_bytes: None,
                user_agent: None,
                follow_redirects: false,
                basic: false,
                raw_authorization: false,
                upgrade_http: false,
                allow_http: false,
                allow_private: false,
                json_secrets: &[],
            },
        ];

        let mut c = Sqlite::memory();
        let tx = Tx::share(&mut c, true, false);
        let mut http = Http::new("redir/test", REDIR_HOSTS, tx, 55, false, false, Memo::default());
        let ans = http
            .header("x-api-key", "super-secret-key")
            .header("x-internal-trace", "private-trace")
            .header("x-shared", "ok-to-keep")
            .get(&format!("http://127.0.0.1:{port_a}/start"));
        assert_eq!(ans.status, 200);
        let req_a = handle_a.join().unwrap();
        let req_b = handle_b.join().unwrap();
        // Host A got all three headers.
        assert!(req_a.contains("x-api-key: super-secret-key\r\n"), "{req_a}");
        assert!(req_a.contains("x-internal-trace: private-trace\r\n"), "{req_a}");
        assert!(req_a.contains("x-shared: ok-to-keep\r\n"), "{req_a}");
        // Host B must NOT receive host A's custom secret header or undeclared headers, only declared `x-shared`.
        assert!(!req_b.to_ascii_lowercase().contains("x-api-key"), "custom secret leaked across redirect:\n{req_b}");
        assert!(!req_b.to_ascii_lowercase().contains("x-internal-trace"), "undeclared header leaked across redirect:\n{req_b}");
        assert!(req_b.contains("x-shared: ok-to-keep\r\n"), "{req_b}");
    }

    #[test]
    fn normalize_env_host_accepts_bare_hosts_and_http_urls_and_rejects_bad_inputs() {
        assert_eq!(normalize_env_host("search.internal").as_deref(), Some("search.internal"));
        assert_eq!(normalize_env_host("127.0.0.1:8108").as_deref(), Some("127.0.0.1"));
        assert_eq!(normalize_env_host("https://my-res.openai.azure.com/openai/v1?x=1").as_deref(), Some("my-res.openai.azure.com"));
        assert_eq!(normalize_env_host("HTTP://127.0.0.1:8108/collections").as_deref(), Some("127.0.0.1"));
        for bad in [
            "",
            "ftp://evil.example/path",
            "https://user:pass@evil.example/v1",
            "https://",
            "evil.example/path",
            "*.example.com",
            "bad host",
            "https://api.example.com:abc/v1",
        ] {
            assert_eq!(normalize_env_host(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn retries_recovers_in_tests_live_and_rejects_invalid_budgets() {
        let mut c = Sqlite::memory();
        c.batch(&crate::sysschema::system_schema(crate::db::Dialect::Sqlite)).unwrap();
        let tx = Tx::share(&mut c, true, false);

        // 1. In tests: staged 429 -> 503 -> 200 recovers cleanly with retries(3).
        test_answers(&[(429, "slow"), (503, "busy"), (200, r#"{"ok":true}"#)]);
        let mut http = Http::new("ai/ask", HOSTS, tx.clone(), 1, false, true, Memo::default());
        let ans = http.retries(3).post_json("https://api.example.com/v1/chat", "{}");
        assert_eq!((ans.status, ans.body.as_str()), (200, r#"{"ok":true}"#));
        assert!(http.finish().1.is_none());

        // 2. In tests: single staged 500 does NOT fabricate a 200 from the default host answer.
        test_answers(&[(500, "down")]);
        let mut http = Http::new("ai/ask", HOSTS, tx.clone(), 1, false, true, Memo::default());
        let ans = http.retries(3).post_json("https://api.example.com/v1/chat", "{}");
        assert_eq!((ans.status, ans.body.as_str()), (500, "down"));
        assert!(http.finish().1.is_none());

        // 3. Out-of-range retries and retries on post_json_later are refused.
        let mut http = Http::new("ai/ask", HOSTS, tx.clone(), 1, false, true, Memo::default());
        assert_eq!(http.retries(9).get("https://api.example.com/a").status, 0);
        assert!(http.finish().1.unwrap().0.contains("out of range"));

        let mut http = Http::new("ai/ask", HOSTS, tx.clone(), 1, false, true, Memo::default());
        http.retries(2).post_json_later("https://api.example.com/a", "{}");
        assert!(http.finish().1.unwrap().0.contains("post_json_later"));

        // 4. Retry delay honors numeric Retry-After (capped at 15s) and exponential backoff.
        assert_eq!(retry_delay(0, None), Duration::from_millis(500));
        assert_eq!(retry_delay(2, None), Duration::from_millis(2000));
        assert_eq!(retry_delay(0, Some("0")), Duration::from_secs(0));
        assert_eq!(retry_delay(0, Some("99")), Duration::from_secs(15));

        // 5. Live retry against a local server returning 429 (Retry-After: 0) then 200.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let srv = std::thread::spawn(move || {
            for attempt in 0..2 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut buf = [0u8; 2048];
                let _ = stream.read(&mut buf);
                if attempt == 0 {
                    let _ = stream.write_all(b"HTTP/1.1 429 Too Many Requests\r\nRetry-After: 0\r\nContent-Length: 4\r\nConnection: close\r\n\r\nwait");
                } else {
                    let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 11\r\nConnection: close\r\n\r\n{\"ok\":true}");
                }
            }
        });
        static LOCAL_HOSTS: &[Host] = &[Host {
            host: "127.0.0.1",
            secret: None,
            header: None,
            answer: (200, "{}"),
            headers: &[],
            bearer: false,
            field: None,
            timeout_secs: Some(5),
            max_bytes: None,
            user_agent: None,
            follow_redirects: false,
            basic: false,
            raw_authorization: false,
            upgrade_http: false,
            allow_http: false,
            allow_private: true,
            json_secrets: &[],
        }];
        let mut http = Http::new("ai/live", LOCAL_HOSTS, tx, 2, false, false, Memo::default());
        let ans = http.retries(2).post_json(&format!("http://127.0.0.1:{port}/chat"), "{}");
        assert_eq!((ans.status, ans.body.as_str()), (200, r#"{"ok":true}"#));
        srv.join().unwrap();
    }

    #[test]
    fn allow_http_on_wildcard_permits_get_and_redirects_but_refuses_post() {
        static WILD_HTTP: &[Host] = &[Host {
            host: ANY_HOST,
            secret: None,
            header: None,
            answer: (200, "plain-ok"),
            headers: &[],
            bearer: false,
            field: None,
            timeout_secs: None,
            max_bytes: None,
            user_agent: None,
            follow_redirects: true,
            basic: false,
            raw_authorization: false,
            upgrade_http: false,
            allow_http: true,
            allow_private: false,
            json_secrets: &[],
        }];
        let mut c = Sqlite::memory();
        let tx = Tx::share(&mut c, true, false);
        let mut http = Http::new("scrape/page", WILD_HTTP, tx, 1, false, true, Memo::default());
        let ans = http.get("http://legacy.example.org/home");
        assert_eq!((ans.status, ans.body.as_str(), ans.final_url.as_str()), (200, "plain-ok", "http://legacy.example.org/home"));
        assert_eq!(http.sent[0].header, Some(ANY_HOST_HTTP));

        // Redirect from https:// to http:// is also followed cleanly under allow_http = true.
        test_answers_full(&[(301, "", &[("location", "http://www.legacy.example.org/home")], ""), (200, "landed", &[], "")]);
        let redir = http.get("https://legacy.example.org/");
        test_answers(&[]);
        assert_eq!((redir.status, redir.body.as_str(), redir.final_url.as_str()), (200, "landed", "http://www.legacy.example.org/home"));

        // POST over plain http:// is still refused under allow_http = true (GET-only).
        let post = http.post_json("http://legacy.example.org/submit", "{}");
        assert_eq!(post.status, 0);
        assert_eq!(post.error, "invalid_url");

        // `parse_url_with` enforces the flag cleanly.
        assert!(parse_url_with("http://legacy.example.org/x", false).is_err());
        let parsed = parse_url_with("http://legacy.example.org/x", true).unwrap();
        assert_eq!((parsed.tls, parsed.host.as_str(), parsed.port, parsed.host_header.as_str()), (false, "legacy.example.org", 80, "legacy.example.org"));

        // `KUMI_HTTP_ROUTE` wildcard `*` catches unlisted public hosts, lets exact routes win,
        // and never hijacks loopback or private SSRF addresses.
        let routes = parse_dev_routes("api.example.com=http://127.0.0.1:9001,*=http://127.0.0.1:9002").unwrap();
        assert_eq!(lookup_dev_route(&routes, "api.example.com"), Some(("127.0.0.1".to_string(), 9001)));
        assert_eq!(lookup_dev_route(&routes, "any-other.example.org"), Some(("127.0.0.1".to_string(), 9002)));
        assert_eq!(lookup_dev_route(&routes, "10.0.0.1"), None);
        assert_eq!(lookup_dev_route(&routes, "169.254.169.254"), None);
        assert_eq!(lookup_dev_route(&routes, "127.0.0.1"), None);
    }

    #[test]
    fn stream_post_json_sse_streams_chunked_llm_events_incrementally_and_preserves_error_body() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            for i in 0..2 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut buf = [0u8; 2048];
                let _ = stream.read(&mut buf);
                if i == 0 {
                    let c1 = "event: delta\ndata: {\"t\":\"Hello\"}\n\n";
                    let c2 = "data: {\"t\":\" world\"}\n\ndata: [DONE]\n\n";
                    let c3 = "data: {\"t\":\"never-seen\"}\n\n";
                    let head = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n";
                    let _ = stream.write_all(head.as_bytes());
                    let _ = stream.write_all(format!("{:x}\r\n{c1}\r\n", c1.len()).as_bytes());
                    let _ = stream.flush();
                    std::thread::sleep(Duration::from_millis(15));
                    let _ = stream.write_all(format!("{:x}\r\n{c2}\r\n", c2.len()).as_bytes());
                    let _ = stream.flush();
                    let _ = stream.write_all(format!("{:x}\r\n{c3}\r\n0\r\n\r\n", c3.len()).as_bytes());
                    let _ = stream.flush();
                } else {
                    let body = r#"{"error":"rate_limited"}"#;
                    let resp = format!(
                        "HTTP/1.1 429 Too Many Requests\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.write_all(resp.as_bytes());
                    let _ = stream.flush();
                }
            }
        });

        static LOOPBACK: &[Host] = &[Host {
            host: "127.0.0.1",
            secret: None,
            header: None,
            answer: (200, ""),
            headers: &[],
            bearer: false,
            field: None,
            timeout_secs: Some(5),
            max_bytes: None,
            user_agent: None,
            follow_redirects: false,
            basic: false,
            raw_authorization: false,
            upgrade_http: false,
            allow_http: false,
            allow_private: true,
            json_secrets: &[],
        }];

        let mut c = Sqlite::memory();
        let tx = Tx::share(&mut c, true, false);
        let mut http = Http::new("ai/chat", LOOPBACK, tx, 1, false, false, Memo::default());
        let url = format!("http://127.0.0.1:{port}/v1/chat/completions");

        let mut got = Vec::new();
        let ans = http.stream_post_json_sse(&url, r#"{"stream":true}"#, |ev, data| {
            if data == "[DONE]" {
                return false;
            }
            got.push((ev.to_string(), data.to_string()));
            true
        });
        assert_eq!(ans.status, 200);
        assert_eq!(got, vec![("delta".to_string(), r#"{"t":"Hello"}"#.to_string()), ("message".to_string(), r#"{"t":" world"}"#.to_string())]);

        // Non-2xx returns upstream error body and does not invoke callback.
        let mut invoked = false;
        let err_ans = http.stream_post_json_sse(&url, r#"{"stream":true}"#, |_, _| {
            invoked = true;
            true
        });
        assert_eq!(err_ans.status, 429);
        assert!(!invoked);
        assert!(err_ans.body.contains("rate_limited"), "{}", err_ans.body);

        let _ = server.join();
    }

    const fn at(host: &'static str, answer: (i64, &'static str)) -> Host {
        Host {
            host,
            secret: None,
            header: Some("x-api-key"),
            answer,
            headers: &["x-api-key", "x-shared"],
            bearer: false,
            field: None,
            timeout_secs: Some(5),
            max_bytes: None,
            user_agent: None,
            follow_redirects: true,
            basic: false,
            raw_authorization: false,
            upgrade_http: false,
            allow_http: false,
            allow_private: true,
            json_secrets: &[],
        }
    }

    /// A server that answers its first request with `answer` and hands over what it was sent.
    fn answers_once(answer: String) -> (u16, std::thread::JoinHandle<String>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = std::thread::spawn(move || {
            let (mut sock, _) = listener.accept().unwrap();
            let req = read_http_req(&mut sock).unwrap_or_default();
            let _ = sock.write_all(answer.as_bytes());
            req
        });
        (port, handle)
    }

    /// A streamed request asked only whether it was in a test. With `KUMI_HTTP=off`, and when a
    /// recorded call was run again, it left the server, secret included.
    #[test]
    fn a_streamed_request_stays_in_when_a_call_is_replayed() {
        static HOSTS: &[Host] = &[at("127.0.0.1", (200, "data: kept in\n\n"))];
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let url = format!("http://127.0.0.1:{}/v1/chat", listener.local_addr().unwrap().port());
        let mut c = Sqlite::memory();
        let mut http = Http::new("ai/chat", HOSTS, Tx::share(&mut c, true, false), 1, false, false, Memo::default());
        let mut lines = Vec::new();
        let answer = crate::replay::sending_nothing(|| {
            http.stream_post_json(&url, "{}", |line| {
                lines.push(line.to_string());
                true
            })
        });
        assert_eq!(listener.accept().err().map(|e| e.kind()), Some(ErrorKind::WouldBlock), "the request went out");
        assert_eq!((answer.status, lines[0].as_str()), (200, "data: kept in"));
    }

    #[test]
    fn another_port_is_another_server() {
        for (a, b, same) in [
            ("https://a.example/x", "https://a.example:443/y", true),
            ("http://a.example/x", "https://a.example/x", true),
            ("https://a.example/x", "http://a.example/x", true),
            ("http://a.example:8080/x", "http://a.example:8080/y", true),
            ("https://a.example/x", "https://a.example:8443/x", false),
            ("http://a.example:8080/x", "http://a.example:9090/x", false),
            ("http://a.example/x", "https://a.example:8443/x", false),
            ("http://a.example/x", "http://a.example:443/x", false),
        ] {
            assert_eq!(same_port(a, b), same, "{a} -> {b}");
        }
    }

    #[test]
    fn a_redirect_to_another_port_of_the_host_does_not_take_the_key_along() {
        static HOSTS: &[Host] = &[Host { headers: &["x-api-key", "x-shared"], ..at("127.0.0.1", (200, "")) }];
        let (second, got) = answers_once("HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok".into());
        let (first, sent) =
            answers_once(format!("HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:{second}/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"));
        let mut c = Sqlite::memory();
        let mut http = Http::new("redir/port", HOSTS, Tx::share(&mut c, true, false), 1, false, false, Memo::default());
        let answer = http.header("x-api-key", "the-key").header("x-shared", "fine").get(&format!("http://127.0.0.1:{first}/"));
        assert_eq!(answer.status, 200, "{}", answer.error);
        assert!(sent.join().unwrap().contains("x-api-key: the-key\r\n"));
        let got = got.join().unwrap();
        assert!(got.contains("x-shared: fine\r\n") && !got.contains("the-key"), "{got}");
    }

    /// `KUMI_HTTP=send:<host>` names a host inside by name. Its address may be plain `http`,
    /// which the check for the setting could not read: the request was counted as sent and
    /// thrown away.
    #[test]
    fn a_stored_request_to_a_named_host_on_plain_http_goes_out() {
        let (port, sent) = answers_once("HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into());
        let stored = |url: String| Stored {
            id: 1,
            method: "POST".into(),
            url,
            ctype: "application/json".into(),
            body: "{}".into(),
            key: "k".into(),
            secret: None,
            header: None,
            own_headers: None,
            attempts: 0,
        };
        let only = |hosts: &str| parse_http_mode(Some(hosts)).unwrap();
        // A name that is not on the list is kept in, and one that is is tried (`.invalid` leads nowhere).
        let inside = stored("http://billing.invalid/hook".into());
        assert!(matches!(deliver_by(&only("send:other.invalid"), &inside), Delivery::Sent(0)));
        assert!(matches!(deliver_by(&only("send:billing.invalid"), &inside), Delivery::Again(_)));
        assert!(matches!(deliver_by(&only("send:127.0.0.1"), &stored(format!("http://127.0.0.1:{port}/hook"))), Delivery::Sent(200)));
        assert!(sent.join().unwrap().starts_with("POST /hook "));
    }

    /// The pool asked the bare socket whether a connection was still quiet: a session ticket
    /// or new keys made it open another connection every time.
    #[test]
    fn a_kept_tls_connection_survives_what_tls_says_by_itself() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let (said, when) = std::sync::mpsc::channel();
        let (go, next) = std::sync::mpsc::channel::<()>();
        let server = std::thread::spawn(move || {
            let (sock, _) = listener.accept().unwrap();
            let conn = rustls::ServerConnection::new(crate::tls::test_support::server_config()).unwrap();
            let mut tls = rustls::StreamOwned::new(conn, sock);
            tls.read_exact(&mut [0u8; 4]).unwrap();
            tls.write_all(b"pong").unwrap();
            // Once the answer was read, so that the new keys do not come in with it.
            next.recv().unwrap();
            tls.conn.refresh_traffic_keys().unwrap();
            tls.flush().unwrap();
            said.send(()).unwrap();
            next.recv().unwrap();
            tls.write_all(b"unasked").unwrap();
            tls.flush().unwrap();
            said.send(()).unwrap();
            let _ = next.recv();
        });
        let sock = TcpStream::connect(addr).unwrap();
        let mut stream = HttpStream::Tls(Box::new(crate::tls::connect_no_verify(sock, "localhost").unwrap()));
        stream.write_all(b"ping").unwrap();
        stream.read_exact(&mut [0u8; 4]).unwrap();
        go.send(()).unwrap();
        when.recv().unwrap();
        assert!(stream.is_alive_idle());
        go.send(()).unwrap();
        when.recv().unwrap();
        assert!(!stream.is_alive_idle(), "an answer nobody asked for");
        drop(go);
        server.join().unwrap();
    }
}
