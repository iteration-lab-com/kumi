//! What a script call runs with: the environment, the actor, and the buffered effects
//! (mail, jobs, session) that are written in the same transaction as the script's own writes.
use crate::db::{Conn, DbError, Val};

#[derive(Debug, Clone, PartialEq)]
pub struct Actor {
    pub id: i64,
    pub role: String,
    /// Optional text subject identifier (for example a UUID or external IdP subject).
    /// Empty for integer-id sessions created with `Actor::new` / `cx.session.sign_in`.
    pub sub: String,
    /// Which API key made the call: the third column of the `[api_keys]` query, as text.
    /// `None` for a session, a JWT, and a key whose query names no key.
    pub key_id: Option<String>,
    /// An API key made the call, whether or not its query names the key (`actor = "key"`).
    pub by_key: bool,
}

impl Actor {
    pub fn new(id: i64, role: &str) -> Actor {
        Actor { id, role: role.to_string(), sub: String::new(), key_id: None, by_key: false }
    }
    /// The same caller, authenticated by an API key.
    pub fn with_key(mut self, key_id: Option<&str>) -> Actor {
        self.key_id = key_id.filter(|k| !k.is_empty()).map(str::to_string);
        self.by_key = true;
        self
    }
    /// Build an actor identified by a text subject (e.g. UUID or external IdP subject).
    /// Derives a deterministic positive 63-bit `id` from `sub` so rate limits, live stream
    /// caps, session revocation, and call logs work per subject without changing system tables.
    pub fn with_sub(sub: &str, role: &str) -> Actor {
        Actor { sub: sub.to_string(), ..Actor::new(Self::sub_id(sub), role) }
    }
    /// Deterministic positive 63-bit integer key for a text subject (`sub`).
    pub fn sub_id(sub: &str) -> i64 {
        let mut h = crate::sha::Sha256::new();
        h.update(b"kumi-actor-sub:");
        h.update(sub.as_bytes());
        let d = h.finish();
        let n = (u64::from_be_bytes([d[0], d[1], d[2], d[3], d[4], d[5], d[6], d[7]]) & (i64::MAX as u64)) as i64;
        if n == 0 { 1 } else { n }
    }
}

/// Metadata about the API key that authenticated this request (`cx.api_key`), populated from
/// optional 3rd/4th columns of `[api_keys] query` (`id`, `scope`). `None` for session or anonymous requests.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApiKey {
    pub id: i64,
    pub scope: String,
}

impl ApiKey {
    pub fn new(id: i64, scope: &str) -> ApiKey {
        ApiKey { id, scope: scope.to_string() }
    }
}

/// Opt-in metadata about the incoming HTTP request (`[effects] request_meta = true` or
/// `request_meta = { client_ip = true }`).
/// Peer IP is HMAC-SHA-256 hashed with the server's secret so raw IPs never leak into scripts
/// unless a script explicitly opts in with `request_meta = { client_ip = true }`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RequestMeta {
    pub user_agent: String,
    pub referer: String,
    pub origin: String,
    pub ip_hash: String,
    pub client_ip: String,
    pub dnt: bool,
    pub sec_gpc: bool,
    pub accept_language: String,
}

impl RequestMeta {
    pub const fn empty() -> RequestMeta {
        RequestMeta {
            user_agent: String::new(),
            referer: String::new(),
            origin: String::new(),
            ip_hash: String::new(),
            client_ip: String::new(),
            dnt: false,
            sec_gpc: false,
            accept_language: String::new(),
        }
    }
}

/// Shared empty request metadata used when a call has none.
pub static EMPTY_META: RequestMeta = RequestMeta::empty();

/// Everything outside the script that a call depends on. Clock and seed are inputs,
/// so the same request replays to the same result.
pub struct Env<'a> {
    pub conn: &'a mut dyn Conn,
    pub now_ms: i64,
    pub seed: u64,
    /// Set by the worker: the queue row this call is running for.
    pub job: Option<i64>,
    /// The bytes of the request's body, for a script that reads a signed webhook's payload
    /// (`cx.payload`); empty for a job.
    pub body: &'a [u8],
    /// Populated by the server only when a route declares `[effects] request_meta = true`.
    pub meta: Option<&'a RequestMeta>,
    /// Incoming cookies matching the route's declared `[effects] cookies = [...]` list.
    pub cookies: &'a [(String, String)],
    /// Populated by the server when the request was authenticated via `[api_keys]`.
    pub api_key: Option<ApiKey>,
    /// Kind of refused credential when the caller presented an API key (`Some("api_key")`) or
    /// bearer JWT (`Some("jwt")`) that was invalid, expired, or revoked. Always `None` when no
    /// credential was presented, when authentication succeeded, or for ambient session cookies.
    pub auth_refused: Option<&'static str>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Mail {
    pub to: String,
    pub subject: String,
    pub text: String,
    pub html: Option<String>,
    pub reply_to: Option<String>,
    pub list_unsubscribe: Option<String>,
    pub from: Option<String>,
    pub tags: Vec<(String, String)>,
    pub idempotency_key: Option<String>,
}

impl Mail {
    /// Start building an outbound email with optional HTML, `From`, `Reply-To`, `List-Unsubscribe`, tags, and idempotency key.
    pub fn new(to: &str, subject: &str, text: &str) -> Mail {
        Mail {
            to: to.to_string(),
            subject: subject.to_string(),
            text: text.to_string(),
            html: None,
            reply_to: None,
            list_unsubscribe: None,
            from: None,
            tags: Vec::new(),
            idempotency_key: None,
        }
    }
    /// Set the HTML alternative body.
    pub fn html(mut self, html: &str) -> Self {
        self.html = Some(html.to_string());
        self
    }
    /// Override the sender address/display name (e.g. `"Alerts <alerts@example.com>"`).
    /// At delivery time, its `@domain` must match `KUMI_MAIL_FROM`'s domain.
    pub fn from(mut self, from: &str) -> Self {
        self.from = Some(from.to_string());
        self
    }
    /// Set the `Reply-To` address.
    pub fn reply_to(mut self, addr: &str) -> Self {
        self.reply_to = Some(addr.to_string());
        self
    }
    /// Set the `List-Unsubscribe` header value (e.g. `"<https://example.com/unsub?t=abc>"`).
    pub fn list_unsubscribe(mut self, value: &str) -> Self {
        self.list_unsubscribe = Some(value.to_string());
        self
    }
    /// Attach a key/value tag (forwarded to Resend `tags` and logged in `KUMI_MAIL=log`).
    pub fn tag(mut self, name: &str, value: &str) -> Self {
        self.tags.push((name.to_string(), value.to_string()));
        self
    }
    /// Set a delivery idempotency key (sent as `Idempotency-Key` header on Resend).
    pub fn idempotency_key(mut self, key: &str) -> Self {
        self.idempotency_key = Some(key.to_string());
        self
    }
    /// True if `needle` appears in any field of this mail (recipient, sender, subject, bodies,
    /// reply-to, list-unsubscribe, tag names/values, or idempotency key).
    pub fn contains(&self, needle: &str) -> bool {
        self.to.contains(needle)
            || self.subject.contains(needle)
            || self.text.contains(needle)
            || self.html.as_deref().is_some_and(|h| h.contains(needle))
            || self.reply_to.as_deref().is_some_and(|r| r.contains(needle))
            || self.list_unsubscribe.as_deref().is_some_and(|u| u.contains(needle))
            || self.from.as_deref().is_some_and(|f| f.contains(needle))
            || self.idempotency_key.as_deref().is_some_and(|k| k.contains(needle))
            || self.tags.iter().any(|(k, v)| k.contains(needle) || v.contains(needle))
    }
}

/// Mail capability. Sending queues the message; it is stored with the transaction
/// and delivered after commit, so a failed script never sends.
#[derive(Default)]
pub struct Mailbox {
    pub sent: Vec<Mail>,
}

impl Mailbox {
    pub fn send(&mut self, to: &str, subject: &str, text: &str) {
        self.sent.push(Mail::new(to, subject, text));
    }
    /// Queue a multipart message with both plain-text fallback and HTML body.
    pub fn send_html(&mut self, to: &str, subject: &str, text: &str, html: &str) {
        self.sent.push(Mail::new(to, subject, text).html(html));
    }
    /// Queue a message with optional HTML body and optional `Reply-To` address.
    pub fn send_with(&mut self, to: &str, subject: &str, text: &str, html: Option<&str>, reply_to: Option<&str>) {
        self.sent.push(Mail {
            to: to.to_string(),
            subject: subject.to_string(),
            text: text.to_string(),
            html: html.map(str::to_string),
            reply_to: reply_to.map(str::to_string),
            list_unsubscribe: None,
            from: None,
            tags: Vec::new(),
            idempotency_key: None,
        });
    }
    /// Queue a message built with [`Mail::new`] (supporting HTML, `Reply-To`, and `List-Unsubscribe`).
    pub fn send_mail(&mut self, mail: Mail) {
        self.sent.push(mail);
    }
    /// True when the server is configured for live mail delivery (`KUMI_MAIL=smtp`, `webhook`, or `resend`),
    /// false when mail is only logged to stdout (default in dev and tests).
    pub fn live(&self) -> bool {
        matches!(env_kumi("KUMI_MAIL").as_deref(), Some("smtp" | "webhook" | "resend"))
    }
}

/// Declared secret-comparison capability (`[effects] secrets = ["NAME"]`).
/// Scripts may compare a candidate string against a declared secret in constant time,
/// but can never read, log, or return the secret value itself.
#[derive(Default, Clone)]
pub struct Secrets {
    values: Vec<(String, String)>,
}

impl Secrets {
    /// Load the declared secret names from process environment variables.
    pub fn from_env(names: &[&str]) -> Secrets {
        let mut values = Vec::with_capacity(names.len());
        for &name in names {
            if let Ok(v) = std::env::var(name)
                && !v.is_empty()
            {
                values.push((name.to_string(), v));
            }
        }
        Secrets { values }
    }
    /// Construct from explicit `(name, value)` pairs (for tests and examples).
    pub fn from_pairs(pairs: &[(&str, &str)]) -> Secrets {
        Secrets { values: pairs.iter().filter(|(_, v)| !v.is_empty()).map(|(k, v)| ((*k).to_string(), (*v).to_string())).collect() }
    }
    /// Constant-time comparison against a declared secret. Returns `false` if the secret is
    /// unset, empty, or undeclared.
    pub fn equals(&self, name: &str, candidate: &str) -> bool {
        let Some((_, secret)) = self.values.iter().find(|(k, _)| k == name) else {
            return false;
        };
        const_time_eq(secret.as_bytes(), candidate.as_bytes())
    }
    /// Returns `true` when the declared secret is set and non-empty (never reveals the value).
    pub fn is_set(&self, name: &str) -> bool {
        self.values.iter().any(|(k, v)| k == name && !v.is_empty())
    }
    /// Compute an HMAC-SHA-256 hex digest of `text` keyed by the declared secret `name`,
    /// without revealing the secret value itself. Returns `None` if the secret is unset or undeclared.
    pub fn hmac_sha256_hex(&self, name: &str, text: &str) -> Option<String> {
        let (_, secret) = self.values.iter().find(|(k, v)| k == name && !v.is_empty())?;
        Some(crate::sha::hmac_sha256_hex(secret, text))
    }
    /// Compute an HMAC-SHA-256 digest of `text` keyed by the raw UTF-8 bytes of the declared
    /// secret `name`, encoded as standard Base64 with `=` padding. Returns `None` if the secret
    /// is unset or undeclared.
    pub fn hmac_sha256_base64(&self, name: &str, text: &str) -> Option<String> {
        let (_, secret) = self.values.iter().find(|(k, v)| k == name && !v.is_empty())?;
        let mac = crate::sha::hmac(secret.as_bytes(), text.as_bytes());
        Some(crate::files::base64_encode(&mac))
    }
    /// Compute an HMAC-SHA-256 digest of `text` keyed by the **Base64-decoded bytes** of the
    /// declared secret `name`, encoded as standard Base64 with `=` padding (e.g. Azure Blob
    /// Storage SAS URLs). Returns `None` if the secret is undeclared, empty, or not valid Base64.
    pub fn hmac_sha256_base64_key(&self, name: &str, text: &str) -> Option<String> {
        let (_, secret) = self.values.iter().find(|(k, v)| k == name && !v.is_empty())?;
        let key = crate::files::base64_decode(secret.trim())?;
        if key.is_empty() {
            return None;
        }
        let mac = crate::sha::hmac(&key, text.as_bytes());
        Some(crate::files::base64_encode(&mac))
    }
    /// Sign a compact RS256 JWT (`header.payload.signature`) using a PEM RSA private key stored in
    /// the declared secret `name` (never exposing the key bytes to the script). Useful for service
    /// account OAuth flows (e.g. Google APIs, GitHub Apps).
    pub fn sign_rs256_jwt(&self, name: &str, claims_json: &str) -> Result<String, String> {
        self.sign_rs256_jwt_with_kid(name, "", claims_json)
    }
    /// Like [`Secrets::sign_rs256_jwt`], including a `kid` header claim when `kid` is non-empty.
    pub fn sign_rs256_jwt_with_kid(&self, name: &str, kid: &str, claims_json: &str) -> Result<String, String> {
        let Some((_, secret)) = self.values.iter().find(|(k, v)| k == name && !v.is_empty()) else {
            return Err(format!("secret `{name}` is not set"));
        };
        crate::jwt::sign_rs256_jwt(secret, (!kid.is_empty()).then_some(kid), claims_json)
    }
    /// Load secrets for a script call: in tests, uses the example's staged secrets (never
    /// host environment variables); in production, reads the declared names from the process env.
    pub fn for_call(names: &[&str], in_test: bool) -> Secrets {
        TEST_SECRETS.with(|s| {
            if let Some(staged) = s.borrow().as_ref() {
                staged.clone()
            } else if in_test {
                Secrets::default()
            } else {
                Secrets::from_env(names)
            }
        })
    }
}

thread_local! {
    static TEST_SECRETS: std::cell::RefCell<Option<Secrets>> = const { std::cell::RefCell::new(None) };
}

/// Stage secrets for the current test call (used by compiled example tests).
pub fn set_test_secrets(pairs: &[(&str, &str)]) {
    TEST_SECRETS.with(|s| *s.borrow_mut() = Some(Secrets::from_pairs(pairs)));
}

/// Clear any staged test secrets after an example runs.
pub fn clear_test_secrets() {
    TEST_SECRETS.with(|s| *s.borrow_mut() = None);
}

/// Non-secret environment configuration capability (`[effects] env = ["ZOOM_CLIENT_ID"]`).
/// Exposes only explicitly declared non-secret environment variables (`cx.env.get("NAME")`).
#[derive(Default, Clone)]
pub struct AppEnv {
    values: Vec<(String, String)>,
}

impl AppEnv {
    /// Load declared env var names from the process environment.
    pub fn from_env(names: &[&str]) -> AppEnv {
        let mut values = Vec::with_capacity(names.len());
        for &name in names {
            if let Ok(v) = std::env::var(name)
                && !v.is_empty()
            {
                values.push((name.to_string(), v));
            }
        }
        AppEnv { values }
    }
    /// Construct from explicit `(name, value)` pairs (for tests and examples).
    pub fn from_pairs(pairs: &[(&str, &str)]) -> AppEnv {
        AppEnv { values: pairs.iter().filter(|(_, v)| !v.is_empty()).map(|(k, v)| ((*k).to_string(), (*v).to_string())).collect() }
    }
    /// Read a declared non-secret environment variable. Returns `None` if unset, empty, or undeclared.
    pub fn get(&self, name: &str) -> Option<&str> {
        self.values.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }
    /// Load for a script call: in tests uses staged example values (never host env); in production reads process env.
    pub fn for_call(names: &[&str], in_test: bool) -> AppEnv {
        TEST_APP_ENV.with(|s| {
            if let Some(staged) = s.borrow().as_ref() {
                staged.clone()
            } else if in_test {
                AppEnv::default()
            } else {
                AppEnv::from_env(names)
            }
        })
    }
}

thread_local! {
    static TEST_APP_ENV: std::cell::RefCell<Option<AppEnv>> = const { std::cell::RefCell::new(None) };
}

/// Stage non-secret env values for the current test call (used by compiled example tests).
pub fn set_test_env(pairs: &[(&str, &str)]) {
    TEST_APP_ENV.with(|s| *s.borrow_mut() = Some(AppEnv::from_pairs(pairs)));
}

/// Clear any staged test env values after an example runs.
pub fn clear_test_env() {
    TEST_APP_ENV.with(|s| *s.borrow_mut() = None);
}

/// Read a staged test env value (if any) for `host_env` matching inside tests.
pub(crate) fn test_env_get(name: &str) -> Option<String> {
    TEST_APP_ENV.with(|s| s.borrow().as_ref().and_then(|env| env.get(name).map(str::to_string)))
}

/// Read a `KUMI_*` environment variable, falling back to the legacy pre-rename name with a
/// one-time deprecation note on stderr during the transition window.
pub fn env_kumi(name: &str) -> Option<String> {
    if let Ok(v) = std::env::var(name) {
        return Some(v);
    }
    let suffix = name.strip_prefix("KUMI_")?;
    let legacy = format!("{}{suffix}", concat!("ERR", "AND_"));
    let v = std::env::var(&legacy).ok()?;
    static WARNED: std::sync::OnceLock<std::sync::Mutex<std::collections::BTreeSet<String>>> = std::sync::OnceLock::new();
    let set = WARNED.get_or_init(|| std::sync::Mutex::new(std::collections::BTreeSet::new()));
    if let Ok(mut guard) = set.lock()
        && guard.insert(legacy.clone())
    {
        crate::log::warn("config", &format!("`{legacy}` is deprecated; rename it to `{name}`"));
    }
    Some(v)
}

fn const_time_eq(a: &[u8], b: &[u8]) -> bool {
    let mut diff = (a.len() ^ b.len()) as u64;
    let n = a.len().min(b.len());
    for i in 0..n {
        diff |= std::hint::black_box((a[i] ^ b[i]) as u64);
    }
    std::hint::black_box(diff) == 0
}

#[derive(Debug, Clone, PartialEq)]
pub struct Job {
    pub script: &'static str,
    pub payload: String,
    pub delay_ms: i64,
    /// Optional idempotency key (`cx.jobs.<name>_once(delay_ms, key, ...)`).
    /// When set, at most one row per `(script, key)` is stored in `kumi_jobs`.
    pub key: Option<String>,
    /// Optional per-job max attempts override (`retry` in job `spec.toml`).
    pub max_attempts: Option<i64>,
    /// Optional concurrency key + limit (`concurrency = { key = ..., limit = ... }`).
    pub conc_key: Option<String>,
    pub conc_limit: Option<i64>,
    /// Optional multi-step job step name (`steps = [...]`).
    pub step: Option<String>,
}

impl Job {
    pub fn simple(script: &'static str, payload: String, delay_ms: i64, key: Option<String>) -> Job {
        Job { script, payload, delay_ms, key, max_attempts: None, conc_key: None, conc_limit: None, step: None }
    }
}

/// Metadata for the job currently executing on this worker thread (used by `cx.steps` to read
/// the current step and carry payload/concurrency/retry metadata into the next step row).
#[derive(Debug, Clone)]
pub struct ActiveJob {
    pub script: &'static str,
    pub payload: String,
    pub step: Option<String>,
    pub dedupe_key: Option<String>,
    pub attempt: i64,
    pub max_attempts: Option<i64>,
    pub conc_key: Option<String>,
    pub conc_limit: Option<i64>,
    /// Monotonic start instant of the active worker attempt (for `cx.job.elapsed_ms()` and `kumi_jobs.duration_ms`).
    pub started: Option<std::time::Instant>,
}

thread_local! {
    static ACTIVE_JOB: std::cell::RefCell<Option<ActiveJob>> = const { std::cell::RefCell::new(None) };
    static TEST_JOB_STEP: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
    static TEST_JOB_ATTEMPT: std::cell::RefCell<Option<i64>> = const { std::cell::RefCell::new(None) };
}

/// Guard that clears `ACTIVE_JOB` when a worker job invocation finishes or unwinds.
pub struct ActiveJobGuard;

impl Drop for ActiveJobGuard {
    fn drop(&mut self) {
        ACTIVE_JOB.with(|j| *j.borrow_mut() = None);
    }
}

/// Bind active job metadata for the current worker thread.
pub fn enter_active_job(job: ActiveJob) -> ActiveJobGuard {
    ACTIVE_JOB.with(|j| *j.borrow_mut() = Some(job));
    ActiveJobGuard
}

/// Snapshot the active job metadata on this thread (if running inside a worker).
pub fn active_job() -> Option<ActiveJob> {
    ACTIVE_JOB.with(|j| j.borrow().clone())
}

/// Stage the active step for a compiled `[[example]]` test of a multi-step job.
pub fn set_test_job_step(step: Option<&str>) {
    TEST_JOB_STEP.with(|s| *s.borrow_mut() = step.map(str::to_string));
}

/// Stage the 1-based attempt number for a compiled `[[example]]` test of a job.
pub fn set_test_job_attempt(attempt: Option<i64>) {
    TEST_JOB_ATTEMPT.with(|a| *a.borrow_mut() = attempt);
}

/// Runtime metadata exposed as `cx.job` on every `kind = "job"` script.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JobInfo {
    attempt: i64,
    max_attempts: i64,
    started: Option<std::time::Instant>,
}

impl JobInfo {
    pub fn for_call(default_max_attempts: i64) -> JobInfo {
        let (active_attempt, active_max, started) = ACTIVE_JOB.with(|j| {
            let b = j.borrow();
            match b.as_ref() {
                Some(a) => (Some(a.attempt), a.max_attempts, a.started),
                None => (None, None, None),
            }
        });
        let max_attempts = active_max.unwrap_or(default_max_attempts).max(1);
        let attempt = TEST_JOB_ATTEMPT.with(|a| *a.borrow()).or(active_attempt).unwrap_or(1).max(1);
        JobInfo { attempt, max_attempts, started }
    }

    /// 1-based attempt number of this job execution (`1` on first run, `max_attempts()` on final retry).
    pub fn attempt(&self) -> i64 {
        self.attempt
    }

    /// Total attempts allowed for this job before it is permanently failed.
    pub fn max_attempts(&self) -> i64 {
        self.max_attempts
    }

    /// `true` when this is the final attempt (`attempt() >= max_attempts()`).
    pub fn is_last_attempt(&self) -> bool {
        self.attempt >= self.max_attempts
    }

    /// Wall-clock milliseconds elapsed since this job attempt began (real monotonic clock in the
    /// worker; deterministic `0` in `[[example]]` / property tests).
    pub fn elapsed_ms(&self) -> i64 {
        self.started.map_or(0, |t| t.elapsed().as_millis() as i64)
    }
}

/// Capability exposed as `cx.steps` on jobs declaring `steps = ["a", "b", ...]`.
#[derive(Debug, Clone)]
pub struct JobSteps {
    current: String,
    declared: &'static [&'static str],
    pub next: Option<(String, i64)>,
}

impl JobSteps {
    pub fn for_call(declared: &'static [&'static str]) -> JobSteps {
        let current = TEST_JOB_STEP
            .with(|s| s.borrow().clone())
            .or_else(|| ACTIVE_JOB.with(|j| j.borrow().as_ref().and_then(|a| a.step.clone())))
            .unwrap_or_else(|| declared.first().copied().unwrap_or_default().to_string());
        JobSteps { current, declared, next: None }
    }

    /// Name of the step currently executing (defaults to the first entry in `steps`).
    pub fn current(&self) -> &str {
        &self.current
    }

    /// Schedule the next declared step after `delay_ms` (commits atomically with this step).
    /// Returns `true` if a next step exists, or `false` when already on the final step.
    pub fn advance(&mut self, delay_ms: i64) -> bool {
        let Some(pos) = self.declared.iter().position(|s| *s == self.current) else {
            return false;
        };
        let Some(&next) = self.declared.get(pos + 1) else {
            return false;
        };
        self.next = Some((next.to_string(), delay_ms.max(0)));
        true
    }

    /// Jump to any declared step `step` after `delay_ms` (commits atomically with this step).
    pub fn goto(&mut self, step: &str, delay_ms: i64) {
        if !self.declared.contains(&step) {
            panic!("cx.steps.goto: `{step}` is not in declared steps {:?}", self.declared);
        }
        self.next = Some((step.to_string(), delay_ms.max(0)));
    }
}

/// Build the continuation `Job` row when a multi-step job calls `cx.steps.advance` / `goto`.
pub fn continuation_job(script: &'static str, next_step: &str, delay_ms: i64) -> Option<Job> {
    let active = active_job()?;
    let base_key = active.dedupe_key.as_deref().map(|k| k.split("#step:").next().unwrap_or(k));
    let key = base_key.map(|k| format!("{k}#step:{next_step}"));
    Some(Job {
        script,
        payload: active.payload,
        delay_ms,
        key,
        max_attempts: active.max_attempts,
        conc_key: active.conc_key,
        conc_limit: active.conc_limit,
        step: Some(next_step.to_string()),
    })
}

/// Job capability. Generated code adds one typed method per job the spec declares.
#[derive(Default)]
pub struct Jobs {
    pub queued: Vec<Job>,
    pub cancelled: Vec<(&'static str, String)>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum SessionChange {
    SignIn { id: i64, role: String, sub: String },
    SignOut,
}

/// Session capability: sign the caller in or out, and end every session of a user.
#[derive(Default)]
pub struct Session {
    pub change: Option<SessionChange>,
    /// The users whose sessions this call ends (`end_all`).
    pub ended: Vec<i64>,
}

/// The system table that holds, per user, the time before which their sessions no longer
/// count. Also the topic its changes are told to a running server under.
pub const SESSION_ENDS: &str = "kumi_session_ends";

impl Session {
    /// Sign the caller in as `id` with `role`. The role is written into the session cookie
    /// as it is, so it is a plain word: one with `;` or a control character in it would make
    /// a cookie that is cut or refused on its way back, and is refused here (the call fails
    /// as a panic does, and nothing it did is kept).
    pub fn sign_in(&mut self, id: i64, role: &str) {
        if !role_ok(role) {
            panic!("{BAD_ROLE}");
        }
        self.change = Some(SessionChange::SignIn { id, role: role.to_string(), sub: String::new() });
    }
    /// Sign the caller in by text subject (`sub`, e.g. a UUID or external IdP subject) with `role`.
    /// Derives a deterministic `actor.id` from `sub` and stores `sub` in the signed session cookie.
    pub fn sign_in_sub(&mut self, sub: &str, role: &str) {
        if !sub_ok(sub) {
            panic!("{BAD_SUB}");
        }
        if !role_ok(role) {
            panic!("{BAD_ROLE}");
        }
        self.change = Some(SessionChange::SignIn { id: Actor::sub_id(sub), role: role.to_string(), sub: sub.to_string() });
    }
    pub fn sign_out(&mut self) {
        self.change = Some(SessionChange::SignOut);
    }
    /// End every session of the user `user_id`, on every device: each cookie that was given
    /// out for them before this call stops counting, when the call commits. It is stored
    /// with the call's own writes, so a call that fails ends nothing. A session begun by
    /// this same call (`sign_in` after `end_all`, as a change of password does) is kept.
    ///
    /// A user is whoever `sign_in` names by that id; nothing is looked up, and ending the
    /// sessions of an id nobody has is not an error.
    pub fn end_all(&mut self, user_id: i64) {
        if !self.ended.contains(&user_id) {
            self.ended.push(user_id);
        }
    }
    /// End every session of the user signed in via `sign_in_sub(sub, ..)`.
    pub fn end_all_sub(&mut self, sub: &str) {
        self.end_all(Actor::sub_id(sub));
    }
}

/// Whether a text subject can be stored in a session cookie: non-empty, at most 256 bytes,
/// no `;` and no control characters.
pub fn sub_ok(sub: &str) -> bool {
    !sub.is_empty() && sub.len() <= 256 && !sub.chars().any(|c| c == ';' || c.is_control())
}

/// What `sign_in_sub` says of an invalid subject.
pub const BAD_SUB: &str = "cx.session.sign_in_sub was given an empty, overlong (>256 bytes), or control-character subject";

/// Whether a role can be written into a session cookie: no `;` and no control character.
pub fn role_ok(role: &str) -> bool {
    !role.chars().any(|c| c == ';' || c.is_control())
}

/// What `sign_in` says of a role that cannot.
pub const BAD_ROLE: &str = "cx.session.sign_in was given a role with `;` or a control character in it; a role is a plain word such as \"admin\", because it is written into the session cookie as it is";

/// A cookie mutation queued by a script that declares `[effects] cookies = [...]`.
/// Emitted as `Set-Cookie` headers only when the call commits (rolled back on error).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CookieChange {
    Set { name: String, value: String, max_age: i64 },
    Clear { name: String },
}

/// Whether a value may safely be written into a `Set-Cookie` header (RFC 6265 cookie-octet,
/// max 4096 bytes, no control characters, whitespace, `;`, `,`, `"`, or `\`).
pub fn cookie_value_ok(value: &str) -> bool {
    value.len() <= 4096 && value.bytes().all(|b| (0x21..=0x7e).contains(&b) && !matches!(b, b'"' | b',' | b';' | b'\\'))
}

/// Declared cookie capability (`[effects] cookies = ["known_browser"]`).
/// Pages receive `&Cookies` (read-only `.get`), while actions receive `Cookies` (`.get`, `.set`, `.clear`).
/// Only cookies declared in `[effects] cookies` may be read, set, or cleared; Kumi's own session
/// and CSRF cookies are rejected at `kumi check`.
#[derive(Default, Clone, Debug)]
pub struct Cookies {
    allowed: Vec<&'static str>,
    incoming: Vec<(String, String)>,
    changes: Vec<CookieChange>,
}

impl Cookies {
    pub fn new(allowed: &[&'static str], incoming: &[(String, String)]) -> Cookies {
        let filtered = incoming.iter().filter(|(k, _)| allowed.contains(&k.as_str())).cloned().collect();
        Cookies { allowed: allowed.to_vec(), incoming: filtered, changes: Vec::new() }
    }
    /// Read a declared incoming cookie from the request, or `None` if absent or undeclared.
    pub fn get(&self, name: &str) -> Option<&str> {
        if !self.allowed.contains(&name) {
            return None;
        }
        self.incoming.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }
    /// Queue a `Set-Cookie` for a declared cookie (`HttpOnly; Path=/; SameSite=Lax`, plus `Secure`
    /// outside dev). `max_age_secs` is clamped to `1..=31536000` (1 second to 1 year).
    pub fn set(&mut self, name: &str, value: &str, max_age_secs: i64) {
        assert!(self.allowed.contains(&name), "cx.cookies.set: `{name}` is not declared under [effects] cookies");
        assert!(
            cookie_value_ok(value),
            "cx.cookies.set: value for `{name}` contains invalid cookie bytes (only printable ASCII without whitespace, `;`, `,`, `\"`, `\\`; max 4096 bytes)"
        );
        let max_age = max_age_secs.clamp(1, 31_536_000);
        self.changes.retain(|c| match c {
            CookieChange::Set { name: n, .. } | CookieChange::Clear { name: n } => n != name,
        });
        self.changes.push(CookieChange::Set { name: name.to_string(), value: value.to_string(), max_age });
    }
    /// Queue a `Set-Cookie` clearing a declared cookie (`Max-Age=0`).
    pub fn clear(&mut self, name: &str) {
        assert!(self.allowed.contains(&name), "cx.cookies.clear: `{name}` is not declared under [effects] cookies");
        self.changes.retain(|c| match c {
            CookieChange::Set { name: n, .. } | CookieChange::Clear { name: n } => n != name,
        });
        self.changes.push(CookieChange::Clear { name: name.to_string() });
    }
    pub fn into_changes(self) -> Vec<CookieChange> {
        self.changes
    }
}

#[derive(Default, Debug)]
pub struct Effects {
    pub mails: Vec<Mail>,
    pub jobs: Vec<Job>,
    /// Pending keyed jobs to cancel (`DELETE FROM kumi_jobs WHERE script = ?1 AND dedupe_key = ?2
    /// AND done_ms IS NULL AND claimed_by IS NULL`) atomically before inserting new `jobs`.
    pub cancelled_jobs: Vec<(&'static str, String)>,
    pub session: Option<SessionChange>,
    /// Declared cookie mutations (`cx.cookies.set` / `.clear`) emitted on commit.
    pub cookies: Vec<CookieChange>,
    /// Every request to another server the call made or stored, in order (`outbound`).
    pub http: Vec<crate::outbound::HttpOut>,
    /// The users whose sessions the call ends (`Session::end_all`).
    pub sessions_ended: Vec<i64>,
    /// The files the call keeps (`Files::keep`) and the ids of those it forgets.
    pub files_kept: Vec<crate::files::Kept>,
    pub files_forgotten: Vec<i64>,
    /// Optional HTTP success status chosen dynamically by an action body (`cx.status(200 | 201 | 202 | 204)`).
    pub status: Option<u16>,
    /// Optional `Retry-After` seconds chosen dynamically by a script body (`cx.retry_after(secs)`),
    /// overriding any static `retry_after` declared on the returned error.
    pub retry_after: Option<u32>,
    /// Optional next step requested by a multi-step job (`cx.steps.advance` / `cx.steps.goto`).
    pub next_step: Option<(String, i64)>,
    /// Serialized JSON output of a completed job (persisted into `kumi_jobs.output`, capped at 64 KB).
    pub job_output: Option<String>,
}

impl Effects {
    /// The call stored something the worker should look at now.
    pub fn queued(&self) -> bool {
        !self.mails.is_empty() || !self.jobs.is_empty() || self.http.iter().any(|h| h.later)
    }

    /// The call left something to be stored with its commit.
    fn stored(&self) -> bool {
        self.queued() || !self.cancelled_jobs.is_empty() || !self.sessions_ended.is_empty() || !self.files_kept.is_empty() || !self.files_forgotten.is_empty()
    }
}

pub struct Outcome<O, E> {
    pub result: Result<O, E>,
    pub effects: Effects,
}

type StoreEffects = fn(&mut dyn Conn, i64, &Effects) -> Result<(), DbError>;

/// How a call's effects are stored (`store_effects`), in an app whose scripts have any.
static STORE: std::sync::OnceLock<StoreEffects> = std::sync::OnceLock::new();

/// Called by a generated `main` before the server starts, for an app whose scripts queue
/// jobs or mail, send requests, keep files or end sessions.
pub fn declare_effects() {
    let _ = STORE.set(store_effects);
}

/// Store what the call queued inside the open transaction. A release carries the code for it
/// when its `main` said that there is something to store (`declare_effects`); effects in one
/// that did not are an error, never dropped.
pub fn flush(conn: &mut dyn Conn, now_ms: i64, fx: &Effects) -> Result<(), DbError> {
    match STORE.get() {
        Some(store) => store(conn, now_ms, fx),
        None if !cfg!(kumi_split_cold) => store_effects(conn, now_ms, fx),
        None if fx.stored() => {
            Err(DbError("the call queued something to be stored, and this build was not told that its scripts do (`run::declare_effects`)".into()))
        }
        None => Ok(()),
    }
}

/// Store queued mail, jobs, files, requests and ended sessions inside the open transaction.
fn store_effects(conn: &mut dyn Conn, now_ms: i64, fx: &Effects) -> Result<(), DbError> {
    for m in &fx.mails {
        let html_arg = match &m.html {
            Some(h) => crate::db::Arg::Text(h),
            None => crate::db::Arg::Null,
        };
        let reply_arg = match &m.reply_to {
            Some(r) => crate::db::Arg::Text(r),
            None => crate::db::Arg::Null,
        };
        let unsub_arg = match &m.list_unsubscribe {
            Some(u) => crate::db::Arg::Text(u),
            None => crate::db::Arg::Null,
        };
        let from_arg = match &m.from {
            Some(f) => crate::db::Arg::Text(f),
            None => crate::db::Arg::Null,
        };
        let tags_json = if m.tags.is_empty() {
            None
        } else {
            let mut s = String::from("[");
            for (i, (k, v)) in m.tags.iter().enumerate() {
                if i > 0 {
                    s.push(',');
                }
                s.push_str("{\"name\":");
                crate::json::str_into(&mut s, k);
                s.push_str(",\"value\":");
                crate::json::str_into(&mut s, v);
                s.push('}');
            }
            s.push(']');
            Some(s)
        };
        let tags_arg = match &tags_json {
            Some(t) => crate::db::Arg::Text(t),
            None => crate::db::Arg::Null,
        };
        let idem_arg = match &m.idempotency_key {
            Some(k) => crate::db::Arg::Text(k),
            None => crate::db::Arg::Null,
        };
        conn.exec_args(
            "INSERT INTO kumi_outbox (to_addr, subject, body, created_ms, html_body, reply_to, list_unsubscribe, from_addr, tags, idem_key) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            &[
                crate::db::Arg::Text(&m.to),
                crate::db::Arg::Text(&m.subject),
                crate::db::Arg::Text(&m.text),
                crate::db::Arg::Int(now_ms),
                html_arg,
                reply_arg,
                unsub_arg,
                from_arg,
                tags_arg,
                idem_arg,
            ],
        )?;
    }
    flush_job_cancellations(conn, &fx.cancelled_jobs)?;
    flush_jobs(conn, now_ms, &fx.jobs)?;
    if !fx.sessions_ended.is_empty() {
        // Sessions end as of now, the end of the call, and not as of its start. A call that
        // ends sessions can take a while (a change of password checks the old one first),
        // and a sign-in that began meanwhile read what this call is about to replace: its
        // cookie carries the time that sign-in began, which must be before the time written
        // here. (In a test the clock is the call's, so that a run is repeatable.)
        // One millisecond more: a session whose time is this very one is the call's own
        // (`take_ended`), and nobody else's sign-in of the same millisecond passes for it.
        let at = if served() { now_ms.max(clock_ms()) + 1 } else { now_ms };
        end_sessions(conn, at, &fx.sessions_ended)?;
        ENDED.with(|e| *e.borrow_mut() = Some((fx.sessions_ended.clone(), at)));
    }
    if !fx.files_kept.is_empty() || !fx.files_forgotten.is_empty() {
        crate::files::flush(conn, now_ms, &fx.files_kept, &fx.files_forgotten)?;
    }
    if !fx.http.is_empty() {
        crate::outbound::store(conn, now_ms, &fx.http)?;
    }
    Ok(())
}

thread_local! {
    /// The users whose sessions the call that last ran on this thread ended, and from when.
    static ENDED: std::cell::RefCell<Option<(Vec<i64>, i64)>> = const { std::cell::RefCell::new(None) };
}

/// The users whose sessions the call on this thread ended, and the time their earlier
/// sessions stop counting from; taken once. A session the same call begins for one of them
/// (`sign_in` after `end_all`) is stamped with that time, so that it is not ended with the rest.
pub fn take_ended() -> Option<(Vec<i64>, i64)> {
    ENDED.with(|e| e.borrow_mut().take())
}

fn clock_ms() -> i64 {
    now_ms()
}

/// True in a process that serves real callers.
fn served() -> bool {
    TOKENS_FROM_THE_SYSTEM.load(std::sync::atomic::Ordering::Relaxed)
}

/// Write down that the sessions of `users` begun before `now_ms` no longer count. Part of
/// the caller's transaction. Rows that no cookie can be older than any more are removed on
/// the way, so the table holds only users whose sessions were ended in the last weeks.
pub fn end_sessions(conn: &mut dyn Conn, now_ms: i64, users: &[i64]) -> Result<(), DbError> {
    if users.is_empty() {
        return Ok(());
    }
    conn.exec(
        &format!("DELETE FROM {SESSION_ENDS} WHERE not_before_ms < ?1"),
        &[Val::Int(now_ms - crate::http::session_ms().max(crate::http::SESSION_MS) - 86_400_000)],
    )?;
    for id in users {
        conn.exec(
            &format!(
                "INSERT INTO {SESSION_ENDS} (user_id, not_before_ms) VALUES (?1, ?2) ON CONFLICT (user_id) DO UPDATE SET not_before_ms = excluded.not_before_ms"
            ),
            &[Val::Int(*id), Val::Int(now_ms)],
        )?;
    }
    Ok(())
}

/// Cancel pending (unclaimed, unfinished) keyed jobs inside the current transaction.
/// Runs before `flush_jobs` so `cancel_<job>(key)` + `<job>_once_at(ts, key, ...)` atomically
/// reschedules or debounces a job under the same key.
fn flush_job_cancellations(conn: &mut dyn Conn, cancelled: &[(&'static str, String)]) -> Result<(), DbError> {
    for (script, key) in cancelled {
        conn.exec_args(
            "DELETE FROM kumi_jobs WHERE script = ?1 AND dedupe_key = ?2 AND done_ms IS NULL AND claimed_by IS NULL",
            &[crate::db::Arg::Text(script), crate::db::Arg::Text(key)],
        )?;
    }
    Ok(())
}

/// Insert queued jobs into `kumi_jobs` inside the current transaction.
fn flush_jobs(conn: &mut dyn Conn, now_ms: i64, jobs: &[Job]) -> Result<(), DbError> {
    for j in jobs {
        let max_arg = j.max_attempts.map_or(crate::db::Arg::Null, crate::db::Arg::Int);
        let ck_arg = j.conc_key.as_deref().map_or(crate::db::Arg::Null, crate::db::Arg::Text);
        let cl_arg = j.conc_limit.map_or(crate::db::Arg::Null, crate::db::Arg::Int);
        let step_arg = j.step.as_deref().map_or(crate::db::Arg::Null, crate::db::Arg::Text);
        match &j.key {
            None => {
                conn.exec_args(
                    "INSERT INTO kumi_jobs (script, payload, run_at_ms, max_attempts, conc_key, conc_limit, step) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    &[
                        crate::db::Arg::Text(j.script),
                        crate::db::Arg::Text(&j.payload),
                        crate::db::Arg::Int(now_ms + j.delay_ms),
                        max_arg,
                        ck_arg,
                        cl_arg,
                        step_arg,
                    ],
                )?;
            }
            Some(key) => {
                conn.exec_args(
                    "INSERT INTO kumi_jobs (script, payload, run_at_ms, dedupe_key, max_attempts, conc_key, conc_limit, step) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8) ON CONFLICT (script, dedupe_key) WHERE dedupe_key IS NOT NULL DO NOTHING",
                    &[
                        crate::db::Arg::Text(j.script),
                        crate::db::Arg::Text(&j.payload),
                        crate::db::Arg::Int(now_ms + j.delay_ms),
                        crate::db::Arg::Text(key),
                        max_arg,
                        ck_arg,
                        cl_arg,
                        step_arg,
                    ],
                )?;
            }
        }
    }
    Ok(())
}

/// Commit ONLY queued jobs in a fresh short write transaction, after a script's own transaction
/// was rolled back on a declared error with `keep_jobs = true`. Never persists table writes,
/// mail, sessions, or files.
#[cold]
#[inline(never)]
pub fn flush_jobs_only(env: &mut Env, jobs: &[Job]) -> Result<(), DbError> {
    if jobs.is_empty() {
        return Ok(());
    }
    let mut attempt = 0u32;
    loop {
        let res = env.conn.begin(true).and_then(|()| flush_jobs(&mut *env.conn, env.now_ms, jobs)).and_then(|()| env.conn.commit());
        match res {
            Ok(()) => return Ok(()),
            Err(e) => {
                let _ = env.conn.rollback();
                if retry(&e, &mut attempt) {
                    continue;
                }
                return Err(e);
            }
        }
    }
}

/// End a successful call: store its queued mail and jobs, mark the job it ran for as done,
/// and commit. All of it is one transaction with the script's own writes, so a job's effects
/// and its completion happen together or not at all, even if the process dies right after.
///
/// The mark must change exactly one row that was still waiting. If it does not (another worker
/// finished the job, or the row was deleted), this returns an error that is not retryable, the
/// caller rolls back, and nothing this run did remains: a job's effects are never committed
/// by a run that did not also complete the job.
#[inline]
pub fn finish(env: &mut Env, fx: &Effects) -> Result<(), DbError> {
    if fx.mails.is_empty()
        && fx.jobs.is_empty()
        && fx.cancelled_jobs.is_empty()
        && fx.sessions_ended.is_empty()
        && fx.files_kept.is_empty()
        && fx.files_forgotten.is_empty()
        && fx.http.is_empty()
        && env.job.is_none()
    {
        return env.conn.commit();
    }
    finish_slow(env, fx)
}

#[cold]
#[inline(never)]
fn finish_slow(env: &mut Env, fx: &Effects) -> Result<(), DbError> {
    const MAX_JOB_OUTPUT: usize = 65_536;
    flush(&mut *env.conn, env.now_ms, fx)?;
    if let Some(id) = env.job {
        let truncated;
        let out_arg = match fx.job_output.as_deref() {
            Some(s) if s.len() <= MAX_JOB_OUTPUT => crate::db::Arg::Text(s),
            Some(s) => {
                truncated = format!("{{\"_truncated\":true,\"bytes\":{}}}", s.len());
                crate::db::Arg::Text(&truncated)
            }
            None => crate::db::Arg::Null,
        };
        let dur_arg = ACTIVE_JOB
            .with(|j| j.borrow().as_ref().and_then(|a| a.started).map(|t| t.elapsed().as_millis() as i64))
            .map_or(crate::db::Arg::Null, crate::db::Arg::Int);
        let marked = env.conn.exec_args(
            "UPDATE kumi_jobs SET done_ms = ?1, error = NULL, claimed_ms = NULL, claimed_by = NULL, output = ?2, duration_ms = ?3 WHERE id = ?4 AND done_ms IS NULL",
            &[crate::db::Arg::Int(env.now_ms), out_arg, dur_arg, crate::db::Arg::Int(id)],
        )?;
        if marked != 1 {
            return Err(DbError(format!(
                "{NOT_WAITING}: job #{id} was finished by another worker or deleted while this run was under way, so this run is rolled back"
            )));
        }
    }
    env.conn.commit()
}

/// How the error of a job run starts when the job turned out not to be this worker's to run.
pub const NOT_WAITING: &str = "job no longer waiting";

/// How often a call is run again after the database stopped it for colliding with another
/// one: `KUMI_RETRIES`, 12 unless set, 0 to switch it off.
fn max_retries() -> u32 {
    static N: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *N.get_or_init(|| std::env::var("KUMI_RETRIES").ok().and_then(|v| v.parse().ok()).unwrap_or(12))
}

/// True when a database error was a transient serialization or deadlock collision (`40001`/`40P01`)
/// that ran out of retries — mapped to HTTP `503 Service Unavailable` (`Retry-After: 1`) instead of `500`.
pub fn is_busy(e: &DbError) -> bool {
    crate::postgres::rerun(e)
}

/// A call failed with database error `e` and was rolled back. True when it should run again
/// from the start: PostgreSQL stopped it only because it collided with another transaction
/// (a serialization failure or a deadlock), or a statement the connection had cached went
/// stale under a migration (see `postgres::rerun`), and it has not been run again too often
/// already. Waits a short, random time first, longer after each attempt, so that calls which
/// collided do not meet again in step. Every other error is final.
pub fn retry(e: &DbError, attempt: &mut u32) -> bool {
    if !crate::postgres::rerun(e) || *attempt >= max_retries() {
        return false;
    }
    *attempt += 1;
    let cap_micros = 2_000u64 << (*attempt).min(7);
    std::thread::sleep(std::time::Duration::from_micros(fresh_seed() % cap_micros));
    true
}

/// `retry` for a call that was rolled back whatever its body returned. `error` is the
/// database error the call ended with, when it ended with one. The connection is asked as
/// well: a body may turn a failed statement into an error of its own (the usual way to report
/// a row that already exists), and when that statement was in truth stopped by a collision,
/// the call must run again instead of telling its caller something that is not so.
pub fn retry_call(conn: &mut dyn Conn, error: Option<&DbError>, attempt: &mut u32) -> bool {
    let stopped = conn.take_stopped();
    match error.filter(|e| crate::postgres::rerun(e)).or(stopped.as_ref()) {
        Some(e) => retry(e, attempt),
        None => false,
    }
}

/// Set once by a process that serves real callers (`server::serve`). From then on a token
/// is taken whole from the operating system; in a test it stays what the call's seed makes
/// it, so that an example can say which token a script made.
static TOKENS_FROM_THE_SYSTEM: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Called by a server before it takes its first request.
pub fn tokens_from_the_system() {
    TOKENS_FROM_THE_SYSTEM.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// Random numbers for one call (SplitMix64, seeded per call): the same seed gives the same
/// numbers, which is what makes a test's run repeatable. **Its numbers are not secrets.**
/// The whole state is 64 bits and every output gives it away: whoever sees one number of a
/// call can work out all the others. `token` is the exception: in a server it does not come
/// from this generator at all.
pub struct Rng(pub u64, bool);

impl Rng {
    #[inline]
    pub fn new(seed: u64) -> Rng {
        Rng(seed, TOKENS_FROM_THE_SYSTEM.load(std::sync::atomic::Ordering::Relaxed))
    }
    /// A generator that makes its tokens as a server does (`true`) or as a test does.
    pub fn with_tokens(seed: u64, from_the_system: bool) -> Rng {
        Rng(seed, from_the_system)
    }
    // A generator that never ends is not an `Iterator` worth the name; bodies call `cx.rng` through its own methods.
    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    /// A value in `lo..=hi`.
    pub fn range(&mut self, lo: i64, hi: i64) -> i64 {
        if hi <= lo {
            return lo;
        }
        let span = (hi as i128 - lo as i128 + 1) as u128;
        (lo as i128 + (self.next() as u128 % span) as i128) as i64
    }
    /// A secret nobody can guess, as 32 hex characters: 128 bits from the operating system,
    /// for an API key, an invitation, a link that resets a password.
    ///
    /// In a server it is read from the system for every token and owes nothing to the call's
    /// seed or to the generator's other numbers. (It used to be two numbers of the generator:
    /// 64 bits in all, and the second half could be worked out from the first.) Where the
    /// system has no source of randomness the call fails: a token that can be guessed is not
    /// handed out. In a test it is two numbers of the generator, the same on every run.
    pub fn token(&mut self) -> String {
        if !self.1 {
            return format!("{:016x}{:016x}", self.next(), self.next());
        }
        let mut bytes = [0u8; 16];
        if !system_random(&mut bytes) {
            panic!("no randomness from the operating system (/dev/urandom cannot be read): cx.rng.token() does not hand out a token that could be guessed");
        }
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }
}

/// Fill `bytes` from the operating system's generator. `false` when it cannot be read.
fn system_random(bytes: &mut [u8]) -> bool {
    use std::io::Read;
    static URANDOM: std::sync::OnceLock<Option<std::fs::File>> = std::sync::OnceLock::new();
    URANDOM.get_or_init(|| std::fs::File::open("/dev/urandom").ok()).as_ref().is_some_and(|mut f| f.read_exact(bytes).is_ok())
}

/// Seed for a live request: OS entropy when available, the clock otherwise.
pub fn fresh_seed() -> u64 {
    use std::io::Read;
    // Opened once: a seed per call is then one read, not open, read, stat and close.
    static URANDOM: std::sync::OnceLock<Option<std::fs::File>> = std::sync::OnceLock::new();
    let mut b = [0u8; 8];
    if let Some(mut f) = URANDOM.get_or_init(|| std::fs::File::open("/dev/urandom").ok()).as_ref()
        && f.read_exact(&mut b).is_ok()
    {
        return u64::from_le_bytes(b);
    }
    now_ms() as u64 ^ 0x5DEE_CE66_D1CE_4E5B
}

pub fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What one number of the generator gives away: the state it came from, and with it
    /// every number after. This is why a token is not made of the generator's numbers.
    fn after(seen: u64) -> u64 {
        // The three steps of `Rng::next`, backwards.
        let mut z = seen;
        z = z ^ (z >> 31) ^ (z >> 62);
        z = z.wrapping_mul(0x319642B2D24D8EC3);
        z = z ^ (z >> 27) ^ (z >> 54);
        z = z.wrapping_mul(0x96DE1B173F119089);
        z = z ^ (z >> 30) ^ (z >> 60);
        Rng::with_tokens(z, false).next()
    }

    #[test]
    fn a_servers_token_is_not_made_of_the_generators_numbers() {
        // In a test a token is the generator's next two numbers, and the second follows from the first.
        let token = Rng::with_tokens(7, false).token();
        assert_eq!(token, Rng::with_tokens(7, false).token());
        let (first, second) = (u64::from_str_radix(&token[..16], 16).unwrap(), u64::from_str_radix(&token[16..], 16).unwrap());
        assert_eq!(after(first), second, "the test of the attack is wrong");
        // In a server: 32 hex characters, another one for the same seed, and no half that
        // follows from the other. Getting one number of the same call tells nothing either.
        for seed in 0..200u64 {
            let mut rng = Rng::with_tokens(seed, true);
            let number = rng.next();
            let (a, b) = (rng.token(), Rng::with_tokens(seed, true).token());
            assert!(a.len() == 32 && a.bytes().all(|c| c.is_ascii_hexdigit()) && a != b, "{a} {b}");
            let (first, second) = (u64::from_str_radix(&a[..16], 16).unwrap(), u64::from_str_radix(&a[16..], 16).unwrap());
            assert!(after(first) != second && after(number) != first, "seed {seed}: {a} follows from what was seen");
            // The numbers themselves are as they were: a test's run does not change.
            assert_eq!(number, Rng::with_tokens(seed, false).next());
        }
    }

    #[test]
    fn a_role_a_cookie_cannot_hold_is_refused_at_sign_in() {
        for role in ["user", "admin", "team lead", "role:x", "é"] {
            assert!(role_ok(role), "{role}");
            let mut s = Session::default();
            s.sign_in(1, role);
            assert!(matches!(s.change, Some(SessionChange::SignIn { id: 1, .. })));
        }
        for role in ["a;b", "admin; Domain=evil.example", "a\nb", "a\rb", "\u{0}", "tab\tbed", "\u{7f}", "\u{85}"] {
            assert!(!role_ok(role), "{role:?}");
            let refused = std::panic::catch_unwind(|| Session::default().sign_in(1, role));
            let said = refused.err().and_then(|p| p.downcast::<String>().ok()).map(|m| *m).unwrap_or_default();
            assert!(said.contains("a role with `;` or a control character"), "{role:?}: {said}");
        }
    }

    #[test]
    fn keyed_jobs_deduplicate_per_script_and_key() {
        let mut conn = crate::sqlite::Sqlite::memory();
        crate::sysschema::install(&mut conn, crate::db::Dialect::Sqlite).unwrap();
        let fx_dup = Effects {
            jobs: vec![
                Job::simple("billing/receipt", r#"{"id":1}"#.into(), 0, Some("order:1".into())),
                Job::simple("billing/receipt", r#"{"id":1}"#.into(), 0, Some("order:1".into())),
                Job::simple("billing/notify", r#"{"id":1}"#.into(), 0, Some("order:1".into())),
                Job::simple("billing/receipt", r#"{"id":2}"#.into(), 0, None),
                Job::simple("billing/receipt", r#"{"id":2}"#.into(), 0, None),
            ],
            ..Default::default()
        };
        flush(&mut conn, 1000, &fx_dup).unwrap();
        // Second transaction with the same (script, key) also inserts nothing.
        let fx_again = Effects { jobs: vec![Job::simple("billing/receipt", r#"{"id":1}"#.into(), 500, Some("order:1".into()))], ..Default::default() };
        flush(&mut conn, 2000, &fx_again).unwrap();
        let rows = conn.query("SELECT script, dedupe_key FROM kumi_jobs ORDER BY id", &[]).unwrap();
        assert_eq!(rows.len(), 4, "expected 1 keyed receipt + 1 keyed notify + 2 unkeyed receipts, got {rows:?}");
        assert_eq!(rows[0], vec![Val::Text("billing/receipt".into()), Val::Text("order:1".into())]);
        assert_eq!(rows[1], vec![Val::Text("billing/notify".into()), Val::Text("order:1".into())]);
        assert_eq!(rows[2], vec![Val::Text("billing/receipt".into()), Val::Null]);
        assert_eq!(rows[3], vec![Val::Text("billing/receipt".into()), Val::Null]);
    }

    #[test]
    fn secrets_constant_time_equals_and_rich_mail_flush() {
        let sec = Secrets::from_pairs(&[("META_VERIFY_TOKEN", "top-secret-42"), ("EMPTY", "")]);
        assert!(sec.equals("META_VERIFY_TOKEN", "top-secret-42"));
        assert!(!sec.equals("META_VERIFY_TOKEN", "top-secret-43"));
        assert!(!sec.equals("META_VERIFY_TOKEN", "top-secret-4"));
        assert!(!sec.equals("EMPTY", ""));
        assert!(!sec.equals("UNDECLARED", "top-secret-42"));

        let mut mb = Mailbox::default();
        mb.send("a@example.com", "Plain", "Hello");
        mb.send_html("b@example.com", "Html", "Hi", "<p>Hi</p>");
        mb.send_with("c@example.com", "Rich", "Text", Some("<b>Text</b>"), Some("reply@example.com"));
        let mut conn = crate::sqlite::Sqlite::memory();
        crate::sysschema::install(&mut conn, crate::db::Dialect::Sqlite).unwrap();
        let fx = Effects { mails: mb.sent, ..Default::default() };
        flush(&mut conn, 5000, &fx).unwrap();
        let rows = conn.query("SELECT to_addr, html_body, reply_to FROM kumi_outbox ORDER BY id", &[]).unwrap();
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0], vec![Val::Text("a@example.com".into()), Val::Null, Val::Null]);
        assert_eq!(rows[1], vec![Val::Text("b@example.com".into()), Val::Text("<p>Hi</p>".into()), Val::Null]);
        assert_eq!(rows[2], vec![Val::Text("c@example.com".into()), Val::Text("<b>Text</b>".into()), Val::Text("reply@example.com".into())]);
    }

    #[test]
    fn flush_jobs_only_commits_jobs_after_rollback_without_keeping_writes() {
        let mut conn = crate::sqlite::Sqlite::memory();
        crate::sysschema::install(&mut conn, crate::db::Dialect::Sqlite).unwrap();
        conn.batch("CREATE TABLE notes (id INTEGER PRIMARY KEY, body TEXT NOT NULL)").unwrap();
        conn.begin(true).unwrap();
        conn.exec("INSERT INTO notes (body) VALUES ('rolled-back')", &[]).unwrap();
        conn.rollback().unwrap();

        let jobs = vec![
            Job::simple("cache/warm", r#"{"key":"abc"}"#.into(), 0, Some("warm:abc".into())),
            Job::simple("cache/warm", r#"{"key":"abc"}"#.into(), 0, Some("warm:abc".into())),
        ];
        let mut env = Env { conn: &mut conn, now_ms: 42_000, seed: 1, job: None, body: &[], meta: None, cookies: &[], api_key: None, auth_refused: None };
        flush_jobs_only(&mut env, &jobs).unwrap();

        let notes = conn.query("SELECT COUNT(*) FROM notes", &[]).unwrap();
        assert_eq!(notes, vec![vec![Val::Int(0)]]);
        let queued = conn.query("SELECT script, dedupe_key FROM kumi_jobs", &[]).unwrap();
        assert_eq!(queued, vec![vec![Val::Text("cache/warm".into()), Val::Text("warm:abc".into())]]);
    }

    #[test]
    fn cancelled_jobs_delete_pending_and_allow_atomic_reschedule_without_touching_claimed() {
        let mut conn = crate::sqlite::Sqlite::memory();
        crate::sysschema::install(&mut conn, crate::db::Dialect::Sqlite).unwrap();

        // Schedule two keyed jobs: one pending, one already claimed by a worker.
        let fx1 = Effects {
            jobs: vec![
                Job::simple("reminders/send", r#"{"v":1}"#.into(), 60_000, Some("deal:1".into())),
                Job::simple("reminders/send", r#"{"v":1}"#.into(), 60_000, Some("deal:claimed".into())),
            ],
            ..Default::default()
        };
        conn.begin(true).unwrap();
        flush(&mut conn, 1_000, &fx1).unwrap();
        conn.commit().unwrap();
        conn.exec("UPDATE kumi_jobs SET claimed_by = 'w1', claimed_ms = 2000 WHERE dedupe_key = 'deal:claimed'", &[]).unwrap();

        // Atomically cancel + reschedule `deal:1` and try cancelling claimed `deal:claimed`.
        let fx2 = Effects {
            cancelled_jobs: vec![("reminders/send", "deal:1".into()), ("reminders/send", "deal:claimed".into())],
            jobs: vec![Job::simple("reminders/send", r#"{"v":2}"#.into(), 120_000, Some("deal:1".into()))],
            ..Default::default()
        };
        conn.begin(true).unwrap();
        flush(&mut conn, 5_000, &fx2).unwrap();
        conn.commit().unwrap();

        let rows = conn.query("SELECT dedupe_key, payload, run_at_ms, claimed_by FROM kumi_jobs ORDER BY dedupe_key", &[]).unwrap();
        assert_eq!(rows.len(), 2);
        // `deal:1` was cancelled and replaced with the rescheduled payload & run_at_ms.
        assert_eq!(rows[0], vec![Val::Text("deal:1".into()), Val::Text(r#"{"v":2}"#.into()), Val::Int(125_000), Val::Null]);
        // `deal:claimed` is in-flight, so cancel left it intact.
        assert_eq!(rows[1], vec![Val::Text("deal:claimed".into()), Val::Text(r#"{"v":1}"#.into()), Val::Int(61_000), Val::Text("w1".into())]);

        // Pure cancel removes `deal:1`.
        let fx3 = Effects { cancelled_jobs: vec![("reminders/send", "deal:1".into())], ..Default::default() };
        conn.begin(true).unwrap();
        let mut env = Env { conn: &mut conn, now_ms: 6_000, seed: 1, job: None, body: &[], meta: None, cookies: &[], api_key: None, auth_refused: None };
        finish(&mut env, &fx3).unwrap();
        let remaining = conn.query("SELECT dedupe_key FROM kumi_jobs", &[]).unwrap();
        assert_eq!(remaining, vec![vec![Val::Text("deal:claimed".into())]]);
    }

    #[test]
    fn secrets_hmac_sha256_base64_and_base64_key() {
        // RFC 4231 test case 2: key = "Jefe" (base64 "SmVmZQ=="), data = "what do ya want for nothing?"
        // HMAC-SHA256 hex = 5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843
        // standard base64 = W9zBRr9gdU5qBCQmCJV1x1oAPwidJzmDnexYuWTsOEM=
        let s = Secrets::from_pairs(&[
            ("RAW_KEY", "Jefe"),
            ("B64_KEY", "SmVmZQ=="),
            ("B64_PADDED_WS", "  SmVmZQ== \n"),
            ("BAD_B64", "not!valid!base64"),
            ("EMPTY", ""),
        ]);
        let msg = "what do ya want for nothing?";
        let want = "W9zBRr9gdU5qBCQmCJV1x1oAPwidJzmDnexYuWTsOEM=";
        assert_eq!(s.hmac_sha256_base64("RAW_KEY", msg).as_deref(), Some(want));
        assert_eq!(s.hmac_sha256_base64_key("B64_KEY", msg).as_deref(), Some(want));
        assert_eq!(s.hmac_sha256_base64_key("B64_PADDED_WS", msg).as_deref(), Some(want));
        assert_eq!(s.hmac_sha256_base64_key("BAD_B64", msg), None);
        assert_eq!(s.hmac_sha256_base64_key("EMPTY", msg), None);
        assert_eq!(s.hmac_sha256_base64_key("MISSING", msg), None);
        assert_eq!(s.hmac_sha256_base64("EMPTY", msg), None);
        assert_eq!(s.hmac_sha256_base64("MISSING", msg), None);
    }
}
