//! The spec: one `spec.toml` per script, plus `kumi.toml` for the app. Parsing and the L0
//! checks live here. L0 needs no database and no compiler, so it runs in milliseconds.
use crate::diag::{Diags, nearest};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use toml::{Table, Value};

pub mod body;
mod caps;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ty {
    Int,
    Float,
    Text,
    Bool,
    /// A calendar day (`kumi_rt::time::Date`): `2026-12-04` as text and in JSON.
    Date,
    /// An instant in UTC (`kumi_rt::time::DateTime`): `2026-12-04T09:30:00.000Z`.
    DateTime,
    /// A canonical lowercase RFC 4122 UUID (`String` in Rust, `TEXT` in SQLite, `UUID` in Postgres).
    Uuid,
    /// Validated JSON text (`String` in Rust, emitted directly as JSON in JSON responses).
    Json,
    /// An uploaded file (`kumi_rt::files::File`). An input of an action, and nothing else:
    /// not an output, a column or a query argument.
    File,
    /// A value of a type the spec declares under `[types.<Name>]`: an object with named
    /// fields. The field that has it names the type (`Field::obj`).
    Nested,
}

impl Ty {
    pub fn name(self) -> &'static str {
        match self {
            Ty::File => "file",
            Ty::Nested => "object",
            Ty::Int => "int",
            Ty::Float => "float",
            Ty::Text => "text",
            Ty::Bool => "bool",
            Ty::Date => "date",
            Ty::DateTime => "datetime",
            Ty::Uuid => "uuid",
            Ty::Json => "json",
        }
    }
    /// True for the two types that are text on the wire and a value type in a body.
    pub fn is_time(self) -> bool {
        matches!(self, Ty::Date | Ty::DateTime)
    }
    /// The owned Rust type.
    pub fn rust(self, optional: bool) -> String {
        let t = match self {
            Ty::Int => "i64",
            Ty::Float => "f64",
            Ty::Text | Ty::Uuid | Ty::Json => "String",
            Ty::Bool => "bool",
            Ty::Date => "Date",
            Ty::DateTime => "DateTime",
            Ty::File => "UploadedFile",
            // Never asked for a field of a declared type: `Field::rust` names the type.
            Ty::Nested => "::kumi_rt::nested::Val",
        };
        if optional { format!("Option<{t}>") } else { t.to_string() }
    }
    /// The Rust type of a query argument (text is borrowed).
    pub fn rust_arg(self, optional: bool) -> String {
        let t = match self {
            Ty::Int => "i64",
            Ty::Float => "f64",
            Ty::Text | Ty::Uuid | Ty::Json => "&str",
            Ty::Bool => "bool",
            Ty::Date => "Date",
            Ty::DateTime => "DateTime",
            Ty::File => "&UploadedFile",
            Ty::Nested => "&::kumi_rt::nested::Val",
        };
        if optional { format!("Option<{t}>") } else { t.to_string() }
    }
}

/// `int`, `float`, `text?`, `bool`, `date`, `datetime`, `uuid`, `json` ...
pub fn parse_ty(s: &str) -> Option<(Ty, bool)> {
    let (base, opt) = match s.strip_suffix('?') {
        Some(b) => (b, true),
        None => (s, false),
    };
    let ty = match base {
        "int" => Ty::Int,
        "float" => Ty::Float,
        "text" => Ty::Text,
        "bool" => Ty::Bool,
        "date" => Ty::Date,
        "datetime" => Ty::DateTime,
        "uuid" => Ty::Uuid,
        "json" => Ty::Json,
        _ => return None,
    };
    Some((ty, opt))
}

/// Canonical JSON text from a TOML example value: either a valid JSON string or a TOML table/array.
pub fn json_example_text(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => kumi_rt::json::parse(s).ok().map(|j| j.to_text()),
        Value::Table(_) | Value::Array(_) => {
            let mut out = String::new();
            crate::codegen::json_value(&mut out, v);
            kumi_rt::json::parse(&out).ok().map(|j| j.to_text())
        }
        _ => None,
    }
}

/// Canonical lowercase UUID text from a TOML example value.
pub fn uuid_text(v: &Value) -> Option<String> {
    v.as_str().and_then(kumi_rt::fmt::parse_uuid)
}

/// Finite `f64` from a TOML example value (integer or float).
pub fn float_val(v: &Value) -> Option<f64> {
    match v {
        Value::Float(f) if f.is_finite() => Some(*f),
        Value::Integer(n) => Some(*n as f64),
        _ => None,
    }
}

/// A date or a time as an example writes it: a string, or TOML's own date and time values.
/// Returned in the one form the runtime prints (`2026-12-04`, `2026-12-04T09:30:00.000Z`).
pub fn time_text(ty: Ty, v: &Value) -> Option<String> {
    let text = match v {
        Value::String(s) => s.clone(),
        Value::Datetime(d) => d.to_string(),
        _ => return None,
    };
    match ty {
        Ty::Date => kumi_rt::time::Date::parse(&text).map(|d| d.to_string()),
        Ty::DateTime => kumi_rt::time::DateTime::parse(&text).map(|t| t.to_string()),
        _ => None,
    }
}

/// True when an example may give `v` for a plain value of type `ty`.
pub fn example_fits(ty: Ty, v: &Value) -> bool {
    match (ty, v) {
        (Ty::Int, Value::Integer(_)) | (Ty::Text, Value::String(_)) | (Ty::Bool, Value::Boolean(_)) => true,
        (Ty::Float, v) => float_val(v).is_some(),
        (Ty::Uuid, v) => uuid_text(v).is_some(),
        (Ty::Json, v) => json_example_text(v).is_some(),
        (Ty::Date | Ty::DateTime, v) => time_text(ty, v).is_some(),
        // What a file's table must hold is checked where the file is read (`plan::file_json`, E063).
        (Ty::File, Value::Table(_)) => true,
        // Its keys are held to its type where the example is checked (E075); its values
        // where it is read, as a caller's are (`nested::check`).
        (Ty::Nested, Value::Table(_)) => true,
        _ => false,
    }
}

/// How an example writes a value of this type, for a fix line.
pub fn example_form(ty: Ty) -> &'static str {
    match ty {
        Ty::Int => "a whole number",
        Ty::Float => "a number, like 1.5",
        Ty::Text => "text in quotes",
        Ty::Bool => "true or false",
        Ty::Date => "a date: \"2026-12-31\"",
        Ty::DateTime => "a time in UTC: \"2026-12-31T09:30:00Z\"",
        Ty::Uuid => "a UUID: \"550e8400-e29b-41d4-a716-446655440000\"",
        Ty::Json => "valid JSON: '{\"k\": 1}' or { k = 1 }",
        Ty::File => "a file: { file = \"fixtures/a.png\" } or { name = \"a.txt\", text = \"...\" }",
        Ty::Nested => "an inline table with the type's fields: { street = \"Main St 1\", zip = \"8000\" }",
    }
}

/// `list:int`, `list:text`, `list:uuid`: the type of a list's items. `Err` says why a `list:` type is not one.
pub fn parse_list(s: &str) -> Option<Result<Ty, String>> {
    let item = s.strip_prefix("list:")?;
    Some(match item {
        "int" => Ok(Ty::Int),
        "text" => Ok(Ty::Text),
        "uuid" => Ok(Ty::Uuid),
        _ if item.ends_with('?') => Err("a list holds values, never an absent one: drop the `?`".to_string()),
        _ => Err(format!("a list holds `int`, `text` or `uuid` values, not `{item}`")),
    })
}

/// The Rust type of a list of `item`s as a script owns it.
pub fn list_rust(item: Ty) -> String {
    format!("Vec<{}>", item.rust(false))
}

/// The Rust type of a list handed to a query or a job: a borrowed slice.
pub fn list_rust_arg(item: Ty) -> String {
    format!("&[{}]", item.rust(false))
}

#[derive(Debug, Clone)]
pub struct Field {
    pub name: String,
    pub ty: Ty,
    pub optional: bool,
    /// `nullable = true` on an optional `[input]` field: tri-state `Option<Option<T>>` so
    /// PATCH-style routes distinguish omitted (`None`) from explicit JSON `null` (`Some(None)`)
    /// from a present value (`Some(Some(v))`).
    pub nullable: bool,
    pub min: Option<i64>,
    pub max: Option<i64>,
    /// Bounds for `Ty::Float` (accepts integer or float in `spec.toml`).
    pub min_f: Option<f64>,
    pub max_f: Option<f64>,
    pub one_of: Vec<String>,
    /// Strip leading and trailing whitespace before the rules are applied.
    pub trim: bool,
    /// A list of `ty` values (`type = "list:int"`). The rules above then hold for each item,
    /// and `min_items` / `max_items` for how many there are. An absent list is an empty one.
    pub list: bool,
    pub min_items: Option<i64>,
    pub max_items: Option<i64>,
    /// For `Ty::Nested`: the name of the declared type (`[types.<Name>]`).
    pub obj: Option<String>,
    /// `secret = true`: a value that is never written down. It is left out of a recorded
    /// call (`KUMI_RECORD`), and a form shown again does not get it back.
    pub secret: bool,
    /// For a file: the most bytes one file may have, and the content types that are taken
    /// (none: any).
    pub max_bytes: Option<i64>,
    pub accept: Vec<String>,
    /// Optional wire/query/form parameter name (e.g. `param = "hub.mode"` for Meta webhooks)
    /// when the external parameter name contains characters like `.` or `-` that are not valid
    /// Rust field identifiers. Defaults to `name`.
    pub param: Option<String>,
}

impl Field {
    /// The external query/form/JSON parameter name (`param` when set, else `name`).
    pub fn wire_name(&self) -> &str {
        self.param.as_deref().unwrap_or(&self.name)
    }
    /// Whether a list with `trim = true` leaves its blank items out. With `min = 1` or more a
    /// blank item breaks a rule the script declared, so it is refused like a blank text is.
    pub fn drops_blank_items(&self) -> bool {
        self.list && self.trim && self.min.is_none_or(|n| n < 1)
    }
    /// The owned Rust type: what `Input` holds.
    pub fn rust(&self) -> String {
        let base = if let Some(name) = &self.obj {
            if self.list {
                return format!("Vec<{name}>");
            } else if self.optional {
                format!("Option<{name}>")
            } else {
                name.clone()
            }
        } else if self.list {
            let list = list_rust(self.ty);
            return if self.optional { format!("Option<{list}>") } else { list };
        } else {
            self.ty.rust(self.optional)
        };
        if self.nullable { format!("Option<{base}>") } else { base }
    }
    /// The Rust type as an argument (a job's input given to `cx.jobs`).
    pub fn rust_arg(&self) -> String {
        if self.list { list_rust_arg(self.ty) } else { self.ty.rust_arg(self.optional) }
    }
    /// True when a caller has to give it: not optional, not a bool (absent is false), not a
    /// list that may be empty.
    pub fn required(&self) -> bool {
        if self.list { self.min_items.is_some_and(|n| n > 0) } else { !self.optional && self.ty != Ty::Bool }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum OutTy {
    Scalar(Ty, bool),
    Row(String),
    OptRow(String),
    Rows(String),
    /// A list of plain values: `tags = "list:text"`.
    List(Ty),
    /// A value of a declared type (`[types.<Name>]`), and whether it may be absent.
    Obj(String, bool),
    /// A list of values of a declared type: `lines = "list:Line"`.
    Objs(String),
}

#[derive(Debug, Clone)]
pub struct OutField {
    pub name: String,
    pub ty: OutTy,
    /// Optional wire JSON key rename (`param = "type"`, `param = "jsonrpc"`). Defaults to `name`.
    pub param: Option<String>,
}

impl OutField {
    pub fn wire_name(&self) -> &str {
        self.param.as_deref().unwrap_or(&self.name)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Returns {
    One,
    OneOpt,
    Many,
    Exec,
    Id,
    Scalar(Ty, bool),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Col {
    pub name: String,
    pub ty: Ty,
    pub nullable: bool,
}

#[derive(Debug, Clone)]
pub struct Query {
    pub row_type: Option<String>,
    pub name: String,
    pub sql: String,
    pub args: Vec<(String, Ty, bool)>,
    /// The arguments that are lists (`ids = "list:int"`); their entry in `args` holds the item type.
    pub lists: BTreeSet<String>,
    pub returns: Returns,
    pub cols_override: BTreeMap<String, (Ty, bool)>,
    pub allow_scan: bool,
    /// When true (`plan = "custom"`), PostgreSQL runs this query through an unnamed one-shot
    /// statement so the planner always uses the actual bound parameter values instead of
    /// switching to a generic plan after 5 executions.
    pub custom_plan: bool,
    /// Source file and query name for app and shard imports.
    pub shared_source: Option<(String, String)>,
    // Filled in by the SQL check (L1):
    pub positional: String,
    pub order: Vec<String>,
    pub cols: Vec<Col>,
    pub reads: BTreeSet<String>,
    pub writes: BTreeSet<String>,
}

impl Query {
    pub fn rust_row(&self) -> String {
        self.row_type.clone().unwrap_or_else(|| crate::codegen::row_name(&self.name))
    }
    /// Diagnostic context naming `[query.<name>]`, plus its shared source file/section when
    /// loaded via `use` or `use_queries`.
    pub fn diag_ctx(&self) -> String {
        match &self.shared_source {
            Some((src, shared)) if src.starts_with("scripts/") => format!("[query.{}] (shared [query.{shared}] in {src})", self.name),
            Some((src, shared)) => format!("[query.{}] (shared [{shared}] in {src})", self.name),
            None => format!("[query.{}]", self.name),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    Action,
    Page,
    Job,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ActorRule {
    Public,
    User,
    /// Whoever holds an API key (`[api_keys]`): never a session or a JWT.
    Key,
    /// Anyone signed in with one of these roles. Never empty; the first is the one examples
    /// are called as when they do not say.
    Roles(Vec<String>),
}

impl ActorRule {
    /// As `kumi routes`, `kumi show` and the dashboard print it: `role:agent|admin`.
    pub fn shown(&self) -> String {
        match self {
            ActorRule::Public => "public".to_string(),
            ActorRule::User => "user".to_string(),
            ActorRule::Key => "key".to_string(),
            ActorRule::Roles(r) => format!("role:{}", r.join("|")),
        }
    }
    /// The role a caller has when nothing says otherwise: the first the script accepts.
    pub fn default_role(&self) -> &str {
        match self {
            ActorRule::Roles(r) => r.first().map_or("user", |x| x.as_str()),
            _ => "user",
        }
    }
}

#[derive(Debug, Clone)]
pub enum Seg {
    Lit(String),
    Param(String),
}

/// Who an example runs as: integer `id` or text `sub` (UUID/external subject), plus optional `role`.
#[derive(Debug, Clone, Default)]
pub struct ExampleActor {
    pub id: Option<i64>,
    pub sub: Option<String>,
    pub role: Option<String>,
    /// Which API key makes the call (`key_id = "mac-1"` or `key_id = 3`); none: a session.
    pub key_id: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Example {
    pub name: String,
    pub seed: Option<String>,
    /// The caller's id/sub and role, each as the example gives it. What it leaves out keeps its
    /// default: id 1, and the (first) role the script requires.
    pub actor: Option<ExampleActor>,
    /// Call without a signed-in actor.
    pub anonymous: bool,
    pub now: Option<i64>,
    pub input: Table,
    /// Input fields sent explicitly as JSON `null` (`nulls = ["hard_filters"]`).
    pub nulls: Vec<String>,
    pub ok: Option<Table>,
    pub err: Option<String>,
    /// Substring that must appear in the returned error's detail message (requires `err`).
    pub err_detail: Option<String>,
    pub mails: Option<i64>,
    pub jobs: Option<i64>,
    pub db: Vec<(String, Value)>,
    /// `db` checks that count rows: the statement, and how many rows it returns.
    pub db_rows: Vec<(String, i64)>,
    /// `db` checks that open a sealed (`enc:v1:...`) column value and assert its plaintext.
    pub db_opens: Vec<(String, String)>,
    pub html_contains: Vec<String>,
    /// Text the rendered HTML must not contain.
    pub html_lacks: Vec<String>,
    /// Optional output fields that must be absent.
    pub absent: Vec<String>,
    pub mail_contains: Vec<String>,
    /// `mail_lacks`: none may appear in any queued mail's to, subject, text, html, reply-to or list-unsubscribe.
    pub mail_lacks: Vec<String>,
    /// Per-mail assertions (`mail = [{ to = "...", subject = "...", contains = [...], lacks = [...] }]`).
    pub mail: Vec<MailCheck>,
    /// For a cached page (`cache = true` / `cache = { ... }`): assert whether the response cache hits
    /// (true = second call hits cache with identical bytes to fresh render; false = signed-in bypass).
    pub cache_hit: Option<bool>,
    /// "signed_in", "signed_out" or "unchanged".
    pub session: Option<String>,
    /// Names of fixtures from kumi.toml, loaded before `seed`.
    pub fixtures: Vec<String>,
    /// `http`: the answers this example's waited-for requests get, in order (status, body, headers).
    pub http: Vec<ExampleHttpAnswer>,
    /// `http_sent`: how many requests the call made or stored.
    pub http_sent: Option<i64>,
    /// `http_contains`: each must appear in the method, address or body of one request.
    pub http_contains: Vec<String>,
    /// `http_lacks`: none may appear in the method, address, headers or body of any request.
    pub http_lacks: Vec<String>,
    /// `signed = false`, for a script with `[webhook]`: the request carries a wrong signature.
    pub signed: bool,
    /// `payload`, for a script with `[webhook]`: the request's body as its sender posts it
    /// (a JSON object, written as text). It takes the place of `input`.
    pub payload: Option<String>,
    /// Live pages the call must push, or must leave alone.
    pub pushes: Vec<Push>,
    /// What a script that answers a file must have answered (`file_name`, `file_type`,
    /// `file_text_contains`, `file_bytes`, `file_kept`).
    pub file: FileWant,
    /// Optional request metadata (`user_agent`, `referer`, `ip_hash`) for scripts with
    /// `[effects] request_meta = true`.
    pub meta: Option<kumi_rt::run::RequestMeta>,
    /// Staged secret values (`secrets = { NAME = "value" }`) for scripts with `[effects] secrets`.
    pub secrets: BTreeMap<String, String>,
    /// Staged non-secret config env values (`env = { NAME = "value" }`) for scripts with `[effects] env`.
    pub env_vars: BTreeMap<String, String>,
    /// Substrings that must appear in the route's HTTP response headers.
    pub headers_contain: Vec<String>,
    /// Optional API key metadata staged for this example (`api_key = { id = 1, scope = "write" }`).
    pub api_key: Option<kumi_rt::run::ApiKey>,
    /// Kind of refused credential staged by this example (`auth_refused = true | "api_key" | "jwt"`).
    /// After `load_app` resolution, holds `Some("api_key")`, `Some("jwt")`, or `None`.
    pub auth_refused: Option<&'static str>,
    /// Substrings that must appear in the serialized JSON output (`to_json(&output)`).
    pub json_contains: Vec<String>,
    /// Substrings that must NOT appear in the serialized JSON output (`to_json(&output)`).
    pub json_lacks: Vec<String>,
    /// Per-job assertions (`jobs_queued = [{ script = "...", contains = [...], lacks = [...], key = "..." }]`).
    pub jobs_queued: Vec<JobCheck>,
    /// Optional signing timestamp in Unix seconds for `[webhook]` examples (tests stale-signature rejection).
    pub signed_at: Option<i64>,
    /// Optional expected HTTP success status for action examples (`status = 200 | 201 | 202 | 204`).
    pub status: Option<u16>,
    /// Optional active step name staged for multi-step job examples (`step = "enrich"`).
    pub step: Option<String>,
    /// Optional expected next step asserted on multi-step job examples (`next_step = "finalize"` or `next_step = false`).
    pub next_step: Option<Option<String>>,
    /// Optional 1-based attempt number staged for job examples (`attempt = 3`).
    pub attempt: Option<i64>,
    /// Staged incoming request cookies (`cookies = { known_browser = "tok" }`).
    pub cookies: Vec<(String, String)>,
    /// Expected cookie values set by an action (`cookies_set = { known_browser = "tok" }`).
    pub cookies_set: Vec<(String, String)>,
    /// Expected cookie names cleared by an action (`cookies_cleared = ["known_browser"]`).
    pub cookies_cleared: Vec<String>,
}

/// One per-job assertion in an `[[example]]`'s `jobs_queued = [{ script = "...", input = { ... }, contains = [...], lacks = [...], key = "..." }]`.
#[derive(Debug, Clone, PartialEq)]
pub struct JobCheck {
    pub script: Option<String>,
    pub input: Option<String>,
    pub contains: Vec<String>,
    pub lacks: Vec<String>,
    pub key: Option<String>,
}

/// One per-mail assertion in an `[[example]]`'s `mail = [{ to = "...", contains = [...], lacks = [...] }]`.
#[derive(Debug, Clone, PartialEq)]
pub struct MailCheck {
    pub to: Option<String>,
    pub subject: Option<String>,
    pub contains: Vec<String>,
    pub lacks: Vec<String>,
}

/// One staged outbound HTTP answer in an `[[example]]`'s `http = [...]`.
#[derive(Debug, Clone, PartialEq)]
pub struct ExampleHttpAnswer {
    pub status: i64,
    pub body: String,
    pub headers: Vec<(String, String)>,
    pub error: String,
}

/// What an example says about the file its script answers. Everything is optional.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FileWant {
    pub name: Option<String>,
    pub content_type: Option<String>,
    pub text_contains: Vec<String>,
    pub text_lacks: Vec<String>,
    pub bytes: Option<i64>,
    pub kept: Option<i64>,
}

impl FileWant {
    pub const KEYS: [&'static str; 6] = ["file_name", "file_type", "file_text_contains", "file_text_lacks", "file_bytes", "file_kept"];
}

/// `[output] file = { types = ["text/csv"], max_bytes = 5000000 }`: the script answers a
/// file and nothing else. The content types it may be, and the most bytes of one the body
/// builds (a kept file is sent from the store and is not held to it).
#[derive(Debug, Clone, PartialEq)]
pub struct FileOut {
    pub types: Vec<String>,
    pub max_bytes: i64,
}

/// The most `max_bytes` may say: a file the body builds is held in memory whole, once per
/// call that answers one. Larger files are made by a job that keeps them.
pub const FILE_OUT_MOST: i64 = 100_000_000;

/// One entry of an example's `pushes`: a live page as someone has it open.
#[derive(Debug, Clone)]
pub struct Push {
    /// The page's script, `shard/name`.
    pub page: String,
    /// The input the page is open with.
    pub input: Table,
    /// The id of who has it open, for a page that watches by `actor.id`. Default 1.
    pub actor_id: Option<i64>,
    /// The text subject of who has it open, for a page that watches by `actor.sub`.
    pub actor_sub: Option<String>,
    /// `not = true`: the call must not push this page.
    pub not: bool,
}

/// A host under `[effects] http`.
#[derive(Debug, Clone)]
pub struct HttpHost {
    pub host: String,
    /// The environment variable whose value is sent to the host with every request.
    pub secret: Option<String>,
    /// The header it is sent in (`authorization: Bearer ...` when none).
    pub header: Option<String>,
    /// What a request to the host is answered with in tests when the example says nothing.
    pub answer: (i64, String),
    /// The headers a body may set on requests to the host, in lower case.
    pub headers: Vec<String>,
    /// Whether a body may send the host a token it gave out (`cx.http.bearer`).
    pub bearer: bool,
    /// The form field the secret is sent as, with form posts only.
    pub field: Option<String>,
    /// Optional per-host request timeout in seconds (`1..=300`); default 10.
    pub timeout_secs: Option<u64>,
    /// Optional per-host max body size in bytes (`1024..=50_000_000`); default 1 MiB.
    pub max_bytes: Option<usize>,
    /// When true, an unset `secret` env var does not stop the server from starting.
    pub optional: bool,
    /// Optional per-host `User-Agent` header overriding `"kumi"`.
    pub user_agent: Option<String>,
    /// Follow HTTP 301/302/303/307/308 redirects (up to 5 hops on GET) with allowlist & SSRF checks.
    pub follow_redirects: bool,
    /// Send the host secret as HTTP Basic auth (`Authorization: Basic <base64(secret)>`).
    pub basic: bool,
    /// Allow `cx.http.authorization(&value)` to send a raw `Authorization` header (without `Bearer `).
    pub raw_authorization: bool,
    /// Under `host = "*"`: upgrade plain `http://` URLs to `https://` before SSRF check and fetch.
    pub upgrade_http: bool,
    /// Under `host = "*"`: permit plain `http://` on read-only GETs and redirects (SSRF guard stays active).
    pub allow_http: bool,
    /// On a named host only: allow private/Tailscale addresses and plain `http://`.
    pub allow_private: bool,
    /// Secrets injected into a JSON request body at dot-separated paths on the wire
    /// (`(dot_path, env_name)`), sorted by path.
    pub json_secrets: Vec<(String, String)>,
}

/// `redirect = "/path/{id}"` (status 303), `redirect = { to = "{url}", status = 302 }`,
/// or `redirect = { back = "/fallback" }` (same-origin Referer, falling back to `to`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RedirectSpec {
    pub to: String,
    pub status: u16,
    pub back: bool,
}

/// Parse optional `-- requires: a, b` header lines from a SQL fixture.
pub fn fixture_requires(sql: &str) -> Vec<String> {
    let mut deps = Vec::new();
    for line in sql.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(comment) = trimmed.strip_prefix("--") {
            if let Some(rest) = comment.trim().strip_prefix("requires:") {
                for item in rest.split([',', ' ']).map(str::trim).filter(|s| !s.is_empty()) {
                    if !deps.iter().any(|x| x == item) {
                        deps.push(item.to_string());
                    }
                }
            }
        } else {
            break;
        }
    }
    deps
}

/// Topologically expand fixture names (dependencies first, deduplicated).
pub fn expand_fixtures(names: &[String], fixtures: &BTreeMap<String, String>) -> Vec<String> {
    fn visit(name: &str, fixtures: &BTreeMap<String, String>, visiting: &mut BTreeSet<String>, seen: &mut BTreeSet<String>, out: &mut Vec<String>) {
        if seen.contains(name) || !visiting.insert(name.to_string()) {
            return;
        }
        if let Some(sql) = fixtures.get(name) {
            for dep in fixture_requires(sql) {
                visit(&dep, fixtures, visiting, seen, out);
            }
        }
        visiting.remove(name);
        if seen.insert(name.to_string()) {
            out.push(name.to_string());
        }
    }
    let mut visiting = BTreeSet::new();
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for name in names {
        visit(name, fixtures, &mut visiting, &mut seen, &mut out);
    }
    out
}

/// `[webhook]`: how the requests a script is sent are signed (`kumi_rt::webhook`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WebhookScheme {
    Stripe,
    Svix,
    Hmac,
    Token,
    None,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WebhookSpec {
    /// The environment variable that holds the signing secret.
    pub secret: String,
    /// `stripe`, `svix` (Clerk / Standard Webhooks), `hmac-sha256`, `token`, or `none`.
    pub scheme: WebhookScheme,
    /// The header that carries the signature, in lower case.
    pub header: String,
    /// The signature is base64 (hex otherwise).
    pub base64: bool,
    pub prefix: String,
    /// The header that carries the time of signing, in Unix seconds.
    pub timestamp: Option<String>,
    /// Seconds a signed time may lie from now; 0 when no time is signed.
    pub tolerance: i64,
    /// When true, an unset webhook `secret` env var does not stop the server from starting
    /// (incoming requests to this webhook are refused with 401 until configured).
    pub optional: bool,
}

impl WebhookSpec {
    /// As the Rust value generated code hands the runtime.
    pub fn rust(&self, script: &str) -> String {
        format!(
            "::kumi_rt::webhook::Webhook {{ script: {script:?}, secret: {:?}, scheme: ::kumi_rt::webhook::Scheme::{}, header: {:?}, encoding: ::kumi_rt::webhook::Encoding::{}, prefix: {:?}, timestamp: {}, tolerance: {} }}",
            self.secret,
            match self.scheme {
                WebhookScheme::Stripe => "Stripe",
                WebhookScheme::Svix => "Svix",
                WebhookScheme::Hmac => "Hmac",
                WebhookScheme::Token => "Token",
                WebhookScheme::None => "None",
            },
            self.header,
            if self.base64 { "Base64" } else { "Hex" },
            self.prefix,
            self.timestamp.as_ref().map_or("None".to_string(), |t| format!("Some({t:?})")),
            self.tolerance
        )
    }
}

#[derive(Debug, Clone)]
pub struct Invariant {
    pub name: String,
    pub sql: String,
    pub is: i64,
}

#[derive(Debug, Clone)]
pub enum WatchKey {
    ActorId,
    ActorSub,
    Input(String),
}

#[derive(Debug, Clone)]
pub struct Watch {
    pub table: String,
    pub key: Option<(String, WatchKey)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CacheMode {
    /// Public anonymous-only cache (`cache = true` or `cache = { until = "..." }`).
    Public,
    /// Shared across all authorized signed-in callers (`cache = { ..., shared = true }`).
    Shared,
    /// Isolated per signed-in actor (`cache = { ..., per = "actor" }`).
    PerActor,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageCache {
    /// Time bucket in seconds (`0` = invalidate on table writes only; `60` = minute; `3600` = hour; `86400` = day/midnight).
    pub bucket_secs: u64,
    /// Optional IANA timezone for `day`/`midnight` rollover (`None` = UTC).
    pub tz: Option<String>,
    pub mode: CacheMode,
    /// When `true` (default), table writes invalidate cached entries; `false` is TTL-only (`until` required, zero DB triggers).
    pub watch: bool,
}

/// How a declared `[errors]` variant carries its payload.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorPayload {
    /// Unit variant `Error::Foo` with a static message.
    Static,
    /// Tuple variant `Error::Foo(String)` whose string is the dynamic error message (`detail = true`).
    Detail,
    /// Tuple variant `Error::Foo(String)` whose string is a raw JSON object body sent verbatim (`json = true`).
    Json,
}

/// Retry policy on a `kind = "job"` script (`retry = 10` or `retry = { max = 10, backoff = "2s", max_backoff = "15m" }`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobRetry {
    pub max_attempts: i64,
    pub backoff_ms: i64,
    pub max_backoff_ms: i64,
}

/// Concurrency cap on a `kind = "job"` script (`concurrency = 2` or `concurrency = { key = "input.team_id", limit = 2 }`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobConcurrency {
    /// Optional scalar input field name whose value partitions concurrency (`key = "input.<field>"`).
    pub key_field: Option<String>,
    pub limit: i64,
}

#[derive(Debug, Clone)]
pub struct Spec {
    /// `shard/name`
    pub id: String,
    pub shard: String,
    pub name: String,
    pub dir: PathBuf,
    /// Path of spec.toml relative to the app root, for diagnostics.
    pub file: String,
    pub kind: Kind,
    pub method: String,
    pub path: Vec<Seg>,
    pub actor: ActorRule,
    pub doc: String,
    pub input: Vec<Field>,
    pub output: Vec<OutField>,
    /// `[types.<Name>]`: the objects input and output fields may hold.
    pub types: Vec<TypeDef>,
    pub errors: Vec<(String, u16)>,
    /// What a person is shown for an error, when the spec gives a sentence.
    pub error_msgs: BTreeMap<String, String>,
    /// Payload mode (`Static`, `Detail`, or `Json`) for each declared error.
    pub error_payloads: BTreeMap<String, ErrorPayload>,
    /// Optional `Retry-After` seconds header declared on an error (`retry_after = 30`).
    pub error_retry_after: BTreeMap<String, u32>,
    /// Declared error names that commit queued `[effects] jobs` in a separate transaction after rolling back table writes (`keep_jobs = true`).
    pub error_keep_jobs: BTreeSet<String>,
    pub reads: BTreeSet<String>,
    pub writes: BTreeSet<String>,
    pub mail: bool,
    pub session: bool,
    /// `[effects] files = true`: the script may keep files (`cx.files`).
    pub files: bool,
    /// The script answers a file (`[output] file = { .. }`), and then `output` is empty.
    pub file_out: Option<FileOut>,
    /// `password = true` under [effects]: the script may hash and verify passwords.
    pub password: bool,
    /// `http = [...]` under [effects]: the hosts the script may send requests to.
    pub http: Vec<HttpHost>,
    /// The body stores requests for sending after the commit (`post_json_later`).
    pub http_later: bool,
    /// `limit = "10/minute per actor"`: the script's rate limit, as written.
    pub limit: Option<String>,
    /// Optional caller roles exempt from `limit` (`limit_unless_role = "legacy"` or `["legacy", "internal"]`).
    pub limit_unless_role: Vec<String>,
    /// Optional shared rate-limit bucket name (`limit_bucket = "api"`).
    pub limit_bucket: Option<String>,
    /// `[headers]`: extra or overriding HTTP response headers for this script.
    pub headers: Vec<(String, String)>,
    /// `record = false`: the script's calls are never recorded, whatever `KUMI_RECORD`
    /// says. `record = true`, for a script with `[webhook]`: the request's body may be.
    pub record: Option<bool>,
    /// `[webhook]`: the requests it is sent are signed, and checked before it runs.
    pub webhook: Option<WebhookSpec>,
    /// `flags = "<table>"` under [effects]: the script asks feature flags (`cx.flags`), which
    /// are rows of that table.
    pub flags: Option<String>,
    /// `request_meta = true` or `request_meta = { client_ip = true }` under [effects]: the script reads `cx.meta`.
    pub request_meta: bool,
    /// `request_meta = { client_ip = true }` under [effects]: additionally populates raw `cx.meta.client_ip`.
    pub request_meta_ip: bool,
    /// `cookies = ["known_browser"]` under [effects]: declared cookie names readable via
    /// `cx.cookies.get` (and writable via `.set`/`.clear` on actions).
    pub cookies: Vec<String>,
    /// `secrets = ["NAME"]` under [effects]: the script may compare values in constant time
    /// against these declared env secrets via `cx.secrets.equals("NAME", value)` or `.is_set("NAME")`.
    /// Also auto-includes secret names declared on `[effects] http` hosts and `[webhook]`.
    pub secrets: Vec<String>,
    /// `env = ["NAME"]` under [effects]: non-secret configuration environment variables
    /// readable via `cx.env.get("NAME")`. Cannot overlap with declared secrets or `KUMI_*`.
    pub env_vars: Vec<String>,
    /// `crypto = true` under [effects]: authenticated encryption at rest (`cx.crypto.seal`/`open`).
    pub crypto: bool,
    /// Optional per-page `frame_ancestors` (e.g. `["*"]` or `["'self'", "https://partner.example"]`),
    /// relaxing `X-Frame-Options: DENY` and setting CSP `frame-ancestors` for embeddable widgets.
    pub frame_ancestors: Option<Vec<String>>,
    /// `sandbox = true`: the page shows what somebody else wrote. It has no origin and no
    /// network (`sandbox_headers`), and none of kumi's own scripts or styles are put into it.
    pub sandbox: bool,
    /// Optional per-page CSP directive additions (`[security]` in a page's `spec.toml`).
    pub security_dirs: [Vec<String>; 8],
    /// Optional named vendor bundles (`vendors = ["clerk"]`) declared under `[vendors.<name>]` in `kumi.toml`.
    pub vendors: Vec<String>,
    /// Optional per-page localized/static words (`[words]` in a page's `spec.toml`), embedded as
    /// `<script type="application/json" id="kumi-words">...</script>` for static scripts and islands.
    pub words: BTreeMap<String, String>,
    /// Declarative CORS origin allowlist (`cors = "*"`, `cors = ["https://app.example"]`, or
    /// `cors = { origins = ..., origins_env = "CORS_ORIGINS", headers = [...], max_age = ... }`).
    pub cors: Vec<String>,
    /// Optional env var naming comma-separated allowed CORS origins/patterns at runtime.
    pub cors_origins_env: Option<String>,
    /// Extra lowercase request headers allowed on CORS preflight (merged with defaults).
    pub cors_headers: Vec<String>,
    /// CORS preflight `Access-Control-Max-Age` in seconds (default `600`).
    pub cors_max_age: u32,
    /// `format = "json"` on `kind = "page"`: serves JSON by default (no `view.html` required).
    pub json_page: bool,
    /// `format = "sse"` on `kind = "action"`: streams Server-Sent Events (`cx.stream`) over a
    /// chunked HTTP/1.1 `text/event-stream` response, ending with `event: done` (or `event: error`).
    pub sse_action: bool,
    /// Optional HTTP success status code on an action (`200`, `201`, `202`, or `204`; default `200`).
    pub success_status: u16,
    /// `omit_none = true`: omit `None` optional fields from serialized JSON instead of emitting `null`.
    pub omit_none: bool,
    /// `isolation = "read committed"`: run this script's PostgreSQL transaction at `READ COMMITTED`
    /// instead of the default `SERIALIZABLE` (write) / `REPEATABLE READ` (read).
    pub read_committed: bool,
    /// `jwt_skip_query = true`: cryptographically verify the `[jwt]` Bearer token (JWKS signature,
    /// `iss`, `aud`, `exp`/`nbf`, `sub`) and populate `cx.actor.sub` without running `[jwt].query`.
    pub jwt_skip_query: bool,
    pub jobs: Vec<String>,
    /// For a job that runs on a schedule: the schedule as written.
    pub schedule: Option<String>,
    /// Optional retry & backoff policy on `kind = "job"`.
    pub job_retry: Option<JobRetry>,
    /// Optional claim timeout in seconds on `kind = "job"` (default 120s).
    pub job_timeout_secs: Option<u64>,
    /// Optional concurrency limit (global or per input key) on `kind = "job"`.
    pub job_concurrency: Option<JobConcurrency>,
    /// Optional ordered step names for multi-step durable jobs (`steps = ["fetch", "enrich", "finalize"]`).
    pub steps: Vec<String>,
    pub queries: Vec<Query>,
    pub examples: Vec<Example>,
    pub invariants: Vec<Invariant>,
    pub redirect: Option<RedirectSpec>,
    /// For an action: the page (a script id of the same shard) that holds its form. A form
    /// post that fails renders that page again with what was typed.
    pub form: Option<String>,
    /// Optional HTML element id (`form_anchor = "signup"`) to scroll into view when a failed
    /// form post re-renders the `form` page (without putting `#anchor` in the form's `action`).
    pub form_anchor: Option<String>,
    pub title: String,
    pub layout: Option<String>,
    pub live: bool,
    pub watch: Vec<Watch>,
    /// Zero-staleness response caching for statically verified public GET pages.
    pub cache: Option<PageCache>,
    pub body: String,
    pub view: Option<String>,
    /// Optional per-page `<head>` template (`head.html` next to `spec.toml`) for SEO metadata / JSON-LD.
    pub head: Option<String>,
    /// Optional per-page client island source (`island.ts` or `island.tsx`) next to `spec.toml`.
    pub island: Option<PathBuf>,
    /// Public URL of the bundled island module (`/_kumi/islands/<shard>_<page>.<hash>.js`),
    /// filled in by `islands::prepare`.
    pub island_href: Option<String>,
    /// Bundled standalone `*.worklet.ts` / `*.worker.ts` modules beside `island.ts`,
    /// mapped from asset key (`"pcm.worklet"`) to public URL (`"/_kumi/islands/..."`).
    pub island_assets: Vec<(String, String)>,
    /// spec.toml as it was read, key for key: what the interpreter checks against the list
    /// of keys and types it has been taught (`interp/known.rs`).
    pub written: Table,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Database {
    Sqlite,
    Postgres,
}

impl Database {
    pub fn name(self) -> &'static str {
        match self {
            Database::Sqlite => "sqlite",
            Database::Postgres => "postgres",
        }
    }
}

/// `[jwt]` in `kumi.toml`: declarative RS256 Bearer-JWT / JWKS verification.
#[derive(Debug, Clone)]
pub struct JwtConfig {
    pub jwks_url: Option<String>,
    pub jwks_url_env: Option<String>,
    pub issuer: Option<String>,
    pub issuer_env: Option<String>,
    pub audience: Option<String>,
    pub audience_env: Option<String>,
    pub role: String,
    pub role_claim: Option<String>,
    pub query: Option<String>,
    pub resource_metadata: Option<String>,
    pub optional: bool,
}

/// App-wide default CORS policy from `[cors]` in `kumi.toml`.
#[derive(Debug, Clone)]
pub struct AppCors {
    pub origins: Vec<String>,
    pub origins_env: Option<String>,
    pub headers: Vec<String>,
    pub max_age: u32,
}

#[derive(Debug, Clone)]
pub struct App {
    pub root: PathBuf,
    pub name: String,
    pub database: Database,
    pub schema: String,
    /// Quoted schema and seed literals reused when generating compiled tests.
    pub test_sql_literals: std::sync::OnceLock<(String, String)>,
    pub seed: Option<String>,
    /// The seed file's name as kumi.toml gives it (or the first `seed/*.sql` drop-in), for diagnostics.
    pub seed_file: Option<String>,
    /// Individual seed files loaded in order (`seed.sql` if configured, then `seed/*.sql`), as `(rel_path, sql)`.
    pub seed_parts: Vec<(String, String)>,
    /// Ids the seed gives its rows (the lowest few of each table), filled in by the seed
    /// check: what a property test's inputs name.
    pub seed_ids: Vec<i64>,
    /// `[api_keys]` in kumi.toml: `(query, used, headers)` where `headers` defaults to `["authorization"]`.
    pub api_keys: Option<(String, Option<String>, Vec<String>)>,
    /// `[jwt]` or `[[jwt]]` in kumi.toml: declarative Bearer-JWT / JWKS authentication (RS256 & ES256).
    pub jwt: Vec<JwtConfig>,
    pub login: Option<String>,
    pub invariants: Vec<Invariant>,
    /// Source file for each app-level invariant (`kumi.toml` or `invariants/<file>.toml`), by invariant name.
    pub invariant_files: BTreeMap<String, String>,
    pub layouts: BTreeMap<String, String>,
    /// `partials/*.html` by file name (`card.html`): pieces of HTML that views and layouts include.
    pub partials: BTreeMap<String, String>,
    /// `helpers/*.rs` by module stem (`format` for `helpers/format.rs`): shared pure Rust helpers
    /// checked by the same body rules as `body.rs` and exposed as `helpers::<stem>::*`.
    pub helpers: Vec<(String, String)>,
    /// Immutable after loading. All shard and script generators share one graph per app.
    pub helper_groups: std::sync::OnceLock<Vec<crate::codegen::HelperGroup>>,
    /// `helpers/*_test.rs`: standalone unit-test modules for `helpers/*.rs`, compiled and run by
    /// `kumi test` only (never included in production `kumi build` binaries).
    /// Entries are `(stem, src, test_fn_names)`.
    pub helper_tests: Vec<(String, String, Vec<String>)>,
    /// Named seed SQL from `[fixtures]` in kumi.toml, for examples to reuse.
    pub fixtures: BTreeMap<String, String>,
    /// App-level shared types from `types.toml` (usable from scripts and `helpers/*.rs`).
    pub shared_types: Vec<TypeDef>,
    /// `layouts/error.html`: the page a browser gets when a script returns an error.
    pub error_page: Option<String>,
    pub error_partials: BTreeSet<String>,
    /// (url path, file path, content type)
    pub statics: Vec<(String, PathBuf, &'static str)>,
    /// True when `[ui]` in kumi.toml enables utility CSS (`tailwind = true` or `css = true`).
    pub ui_css: bool,
    /// True (default) when `[ui]` emits the built-in CSS preflight/reset (`preflight = false` omits it).
    pub ui_preflight: bool,
    /// True when `[ui] nav = true` enables app-wide soft navigation and hover prefetch via `/_kumi/ui.js`.
    pub ui_nav: bool,
    /// What `GET /_kumi/app-info` answers: set when kumi.toml has `[desktop]` or `[mobile]`.
    pub app_info: Option<String>,
    /// Optional app-wide `<html lang="...">` tag from `[ui] lang = "da"` (defaults to `"en"`).
    pub ui_lang: Option<String>,
    /// Public URL of the compiled utility CSS (`/_kumi/app.<hash>.css`), filled in by `css::prepare`.
    pub ui_css_href: Option<String>,
    /// Merged HTML `Content-Security-Policy` built from `[security]` in `kumi.toml`, if set.
    pub security_csp: Option<String>,
    /// Merged HTML `Content-Security-Policy` including `[security.dev]` (debug/dev builds only).
    pub security_dev_csp: Option<String>,
    /// Raw app-level `[security]` CSP directive lists (for merging with per-page `[security]`/`vendors`).
    pub security_dirs: [Vec<String>; 8],
    /// Named vendor CSP bundles from `[vendors.<name>]` in `kumi.toml`.
    pub vendors: BTreeMap<String, [Vec<String>; 8]>,
    /// App-wide response headers from `[headers]` in `kumi.toml`.
    pub headers: Vec<(String, String)>,
    /// Optional app-wide default CORS policy from `[cors]` in `kumi.toml`.
    pub cors: Option<AppCors>,
    /// Custom built-in HTTP error message overrides from `[messages]` in `kumi.toml`.
    pub messages: Vec<(String, String)>,
    /// True when `[messages] envelope = "message-as-error"` puts the message in JSON `"error"`.
    pub error_envelope_message: bool,
    /// Optional app-wide default `User-Agent` for outbound HTTP requests (`[http] user_agent` in `kumi.toml`).
    pub default_user_agent: Option<String>,
    /// Optional app-wide formatting locale (`[locale]` in `kumi.toml`).
    pub locale: Option<kumi_rt::fmt::Locale>,
    /// Optional session cookie lifetime in seconds (`[sessions] max_age` in `kumi.toml`; default 2_592_000 = 30 days).
    pub session_max_age: Option<i64>,
    /// Optional sliding session idle timeout in seconds (`[sessions] idle_timeout` in `kumi.toml`).
    pub session_idle_timeout: Option<i64>,
    /// `[ops]` in `kumi.toml`: the operator's parts of the runtime a release of this app carries.
    pub ops: Ops,
    /// True when `[db] migrations = "external"` in `kumi.toml` (external tool owns schema DDL).
    pub external_migrations: bool,
    /// Optional dedicated PostgreSQL schema for Kumi's own `kumi_*` tables (`[db] runtime_schema`).
    pub runtime_schema: Option<String>,
    /// Whether PostgreSQL live triggers (`kumi_live*`) may be installed (defaults to `!external_migrations`).
    pub live_triggers: bool,
    /// Optional minimum PostgreSQL major version required for query checks (`[db] server_version`).
    pub db_server_version: Option<u32>,
    /// True when `[jobs] schedules_default = "off"` in `kumi.toml` (schedules stay off unless `KUMI_SCHEDULES` overrides).
    pub schedules_default_off: bool,
    pub specs: Vec<Spec>,
    /// kumi.toml as it was read, key for key (see `Spec::written`).
    pub written: Table,
}

impl App {
    /// True when this app requires `KUMI_SECRET` in production: any script using sessions or
    /// non-public actors, kept files (`[effects] files = true`, signed download URLs), or
    /// `request_meta = true` (HMAC `ip_hash`).
    pub fn needs_secret(&self) -> bool {
        self.specs.iter().any(|s| s.session || s.actor != ActorRule::Public || s.files || s.request_meta)
    }
}

const KEYWORDS: &[&str] = &[
    "as", "break", "const", "continue", "crate", "else", "enum", "extern", "false", "fn", "for", "if", "impl", "in", "let", "loop", "match", "mod", "move",
    "mut", "pub", "ref", "return", "self", "Self", "static", "struct", "super", "trait", "true", "type", "unsafe", "use", "where", "while", "async", "await",
    "dyn", "abstract", "become", "box", "do", "final", "macro", "override", "priv", "typeof", "unsized", "virtual", "yield", "try", "gen",
];

pub fn is_ident(s: &str) -> bool {
    !s.is_empty()
        && s.chars().next().is_some_and(|c| c.is_ascii_lowercase())
        && s.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        && !KEYWORDS.contains(&s)
}

/// `open_invoices` → `OpenInvoices`: how a query, error or script name becomes a Rust type name.
pub fn camel(s: &str) -> String {
    s.split('_')
        .map(|p| {
            let mut c = p.chars();
            match c.next() {
                Some(f) => f.to_ascii_uppercase().to_string() + c.as_str(),
                None => String::new(),
            }
        })
        .collect()
}

fn type_synonym_hint(raw: &str) -> Option<&'static str> {
    let base = raw.trim_end_matches('?').to_ascii_lowercase();
    match base.as_str() {
        "string" | "str" | "varchar" | "char" => Some("use `text` instead (add `?` for optional)"),
        "integer" | "i64" | "i32" | "bigint" | "smallint" => Some("use `int` instead (add `?` for optional)"),
        "number" | "double" | "f64" | "f32" | "decimal" | "real" | "numeric" => Some("use `int` (for cents/counts) or `float` instead"),
        "boolean" => Some("use `bool` instead"),
        "timestamp" | "timestamptz" | "instant" => Some("use `datetime` instead"),
        "object" | "any" | "map" | "jsonb" => Some("use `json` instead"),
        _ => None,
    }
}

fn known(t: &Table, allowed: &[&str], what: &str, file: &str, d: &mut Diags) {
    for k in t.keys() {
        if !allowed.contains(&k.as_str()) {
            let alias = match k.as_str() {
                "http_not_contains" => Some("http_lacks"),
                "html_not_contains" => Some("html_lacks"),
                "mail_not_contains" => Some("mail_lacks"),
                "file_contains" => Some("file_text_contains"),
                "auth" => Some("actor"),
                "method" | "path" => Some("route"),
                "params" => Some("input"),
                "returns" => Some("output"),
                "table" | "tables" => Some("effects"),
                _ => None,
            }
            .filter(|a| allowed.contains(a));
            match alias.or_else(|| nearest(k, allowed)) {
                Some(n) => d.fix("E002", file, format!("unknown key `{k}` in {what}"), format!("did you mean `{n}`?")),
                None => d.fix("E002", file, format!("unknown key `{k}` in {what}"), format!("allowed keys: {}", allowed.join(", "))),
            }
        }
    }
}

fn str_of<'a>(t: &'a Table, k: &str, what: &str, file: &str, d: &mut Diags) -> Option<&'a str> {
    match t.get(k) {
        None => None,
        Some(Value::String(s)) => Some(s),
        Some(_) => {
            d.fix("E004", file, format!("`{k}` in {what} must be a string"), format!("write `{k} = \"...\"`: a text in double quotes"));
            None
        }
    }
}

fn now_of(t: &Table, ctx: &str, file: &str, d: &mut Diags) -> Option<i64> {
    match t.get("now") {
        None => None,
        Some(Value::Integer(n)) => Some(*n),
        Some(Value::String(s)) => {
            kumi_rt::time::DateTime::parse(s).map(|dt| dt.ms()).or_else(|| kumi_rt::time::Date::parse(s).map(|day| day.start().ms())).or_else(|| {
                d.fix(
                    "E013",
                    file,
                    format!("{ctx}: `now` must be Unix milliseconds or an ISO-8601 date/datetime, got `{s}`"),
                    "for example: now = 1797270000000 or now = \"2026-12-14T12:00:00Z\" or now = \"2026-12-14\"",
                );
                None
            })
        }
        Some(_) => {
            d.fix(
                "E013",
                file,
                format!("{ctx}: `now` must be an integer (Unix ms) or an ISO-8601 string"),
                "for example: now = 1797270000000 or now = \"2026-12-14T12:00:00Z\"",
            );
            None
        }
    }
}

fn int_of(t: &Table, k: &str, what: &str, file: &str, d: &mut Diags) -> Option<i64> {
    match t.get(k) {
        None => None,
        Some(Value::Integer(n)) => Some(*n),
        Some(_) => {
            d.fix("E004", file, format!("`{k}` in {what} must be an integer"), format!("write `{k} = 5`: a whole number, without quotes"));
            None
        }
    }
}

fn bool_of(t: &Table, k: &str, what: &str, file: &str, d: &mut Diags) -> bool {
    match t.get(k) {
        None => false,
        Some(Value::Boolean(b)) => *b,
        Some(_) => {
            d.fix("E004", file, format!("`{k}` in {what} must be true or false"), format!("write `{k} = true` or `{k} = false`, without quotes"));
            false
        }
    }
}

fn strings_of(t: &Table, k: &str, what: &str, file: &str, d: &mut Diags) -> Vec<String> {
    match t.get(k) {
        None => Vec::new(),
        Some(Value::Array(a)) if a.iter().all(|v| v.is_str()) => a.iter().map(|v| v.as_str().unwrap().to_string()).collect(),
        Some(_) => {
            d.fix(
                "E004",
                file,
                format!("`{k}` in {what} must be a list of strings"),
                format!("write `{k} = [\"a\", \"b\"]`: a list of texts in double quotes"),
            );
            Vec::new()
        }
    }
}

fn name_ok(name: &str, what: &str, file: &str, d: &mut Diags) -> bool {
    if is_ident(name) {
        return true;
    }
    let fix = if name == "type" {
        "rename it to `kind` (or use `param = \"type\"` on an input field if callers send `type`): `type` is a Rust keyword".to_string()
    } else if what == "input field" && KEYWORDS.contains(&name) {
        format!(
            "`{name}` is a Rust keyword; rename the field and keep the wire name with `param`: `{name}_val = {{ type = \"text\", max = 200, param = \"{name}\" }}`"
        )
    } else if what == "input field" && (name.contains('.') || name.chars().any(|c| c.is_ascii_uppercase()) || name.contains('-')) {
        let snake: String = name
            .chars()
            .enumerate()
            .flat_map(|(i, c)| {
                if c.is_ascii_uppercase() && i > 0 {
                    vec!['_', c.to_ascii_lowercase()]
                } else if c.is_ascii_alphanumeric() {
                    vec![c.to_ascii_lowercase()]
                } else {
                    vec!['_']
                }
            })
            .collect();
        format!("use a lower_snake_case field name and map the wire name with `param`: `{snake} = {{ type = \"text\", max = 200, param = \"{name}\" }}`")
    } else {
        "use lower-case letters, digits and underscores, starting with a letter, and not a Rust keyword".to_string()
    };
    d.fix("E008", file, format!("{what} `{name}` is not a valid name"), fix);
    false
}

/// The largest `max_bytes` a file input may declare: 16 GiB.
pub const MAX_FILE_BYTES: i64 = 1 << 34;

/// A type a spec declares under `[types.<Name>]`: an object with named, typed fields.
#[derive(Debug, Clone)]
pub struct TypeDef {
    pub name: String,
    pub fields: Vec<Field>,
    /// True when defined in app-level `types.toml` (shared across scripts and `helpers/*.rs`).
    pub shared: bool,
}

/// Names a declared type may not have: the generated module has them already.
const TYPE_NAMES_TAKEN: &[&str] = &[
    "Input",
    "Output",
    "Error",
    "Cx",
    "Db",
    "Actor",
    "Date",
    "DateTime",
    "UploadedFile",
    "FileAnswer",
    "Csv",
    "String",
    "Vec",
    "Option",
    "Result",
    "Some",
    "None",
    "Ok",
    "Err",
    "Self",
    "Box",
    "Fields",
    "Req",
    "Resp",
    "Env",
    "Json",
    "Jobs",
    "Mail",
    "Session",
    "Files",
    "Http",
    "Payload",
    "Rng",
    "HashMap",
    "HashSet",
    "BTreeMap",
    "BTreeSet",
];

/// True for a name a declared type can have: `Line`, `ShipTo`.
pub fn is_type_name(s: &str) -> bool {
    s.len() <= 40
        && s.chars().next().is_some_and(|c| c.is_ascii_uppercase())
        && s.chars().all(|c| c.is_ascii_alphanumeric())
        && !TYPE_NAMES_TAKEN.contains(&s)
        && !s.ends_with("Row")
}

/// `Line`, `Line?`, `list:Line` as (name, list, optional) when the text names a declared
/// type by its form: a capital letter first.
pub fn type_ref(s: &str) -> Option<(&str, bool, bool)> {
    let (base, list, opt) = match (s.strip_prefix("list:"), s.strip_suffix('?')) {
        (Some(item), _) => (item, true, false),
        (None, Some(base)) => (base, false, true),
        (None, None) => (s, false, false),
    };
    base.chars().next().is_some_and(|c| c.is_ascii_uppercase()).then_some((base, list, opt))
}

/// What a caller may send for `f`, as the runtime's reader holds it (`nested::read`).
pub fn field_shape(types: &[TypeDef], f: &Field) -> kumi_rt::nested::Shape {
    shape_at(types, f, 0)
}

fn shape_at(types: &[TypeDef], f: &Field, depth: usize) -> kumi_rt::nested::Shape {
    use kumi_rt::nested::{Member, Shape};
    let one = match f.ty {
        Ty::Int => Shape::Int { min: f.min, max: f.max },
        Ty::Float => Shape::Float { min: f.min_f, max: f.max_f },
        Ty::Text | Ty::File => Shape::Text { min: f.min, max: f.max, one_of: f.one_of.clone(), trim: f.trim },
        Ty::Bool => Shape::Bool,
        Ty::Date => Shape::Date,
        Ty::DateTime => Shape::DateTime,
        Ty::Uuid => Shape::Uuid,
        Ty::Json => Shape::Json,
        // A spec that passed its checks has no type inside itself; one that did not stops here.
        Ty::Nested => Shape::Obj(match types.iter().find(|t| Some(&t.name) == f.obj.as_ref()) {
            Some(t) if depth <= kumi_rt::nested::MAX_DEPTH => {
                t.fields.iter().map(|m| Member::new(m.wire_name(), shape_at(types, m, depth + 1), m.optional)).collect()
            }
            _ => Vec::new(),
        }),
    };
    if f.list { Shape::List { item: Box::new(one), min_items: f.min_items.unwrap_or(0), max_items: f.max_items.unwrap_or(i64::MAX) } } else { one }
}

/// Report every key of an example's nested value that its type does not have (E075), by
/// its place: `lines[1].quantitty`.
fn stray_keys(types: &[TypeDef], ty: &str, v: &Value, at: &str, ctx: &str, file: &str, d: &mut Diags) {
    let Some(def) = types.iter().find(|t| t.name == ty) else { return };
    match v {
        Value::Array(items) => items.iter().enumerate().for_each(|(i, item)| stray_keys(types, ty, item, &format!("{at}[{i}]"), ctx, file, d)),
        Value::Table(fields) => {
            for (k, inner) in fields {
                match def.fields.iter().find(|f| &f.name == k || f.wire_name() == k) {
                    None => d.fix(
                        "E075",
                        file,
                        format!("{ctx}: `{at}.{k}` is not a field of type `{ty}`"),
                        format!("fields of `{ty}`: {}", def.fields.iter().map(|f| f.name.as_str()).collect::<Vec<_>>().join(", ")),
                    ),
                    Some(f) => {
                        if let Some(inner_ty) = &f.obj {
                            stray_keys(types, inner_ty, inner, &format!("{at}.{k}"), ctx, file, d);
                        }
                    }
                }
            }
        }
        _ => {}
    }
}

/// The declared types of a spec: `[types.<Name>]`, each a table of fields written as input
/// fields are. A type may hold values of another, to `nested::MAX_DEPTH` objects deep.
fn parse_types(t: &Table, shared: &[TypeDef], file: &str, d: &mut Diags) -> Vec<TypeDef> {
    let Some(v) = t.get("types") else { return Vec::new() };
    let Value::Table(tt) = v else {
        d.fix("E070", file, "`types` must be a table of types", "write each type as its own table: [types.Line] with its fields below, as [input] has them");
        return Vec::new();
    };
    parse_types_table(tt, shared, file, d)
}

fn parse_types_table(tt: &Table, shared: &[TypeDef], file: &str, d: &mut Diags) -> Vec<TypeDef> {
    let mut names: Vec<String> = tt.keys().cloned().collect();
    for st in shared {
        if !names.iter().any(|n| n == &st.name) {
            names.push(st.name.clone());
        }
    }
    let mut types = Vec::new();
    for (name, v) in tt {
        if !is_type_name(name) {
            d.fix(
                "E070",
                file,
                format!("`{name}` is not a name a type can have"),
                "a type's name begins with a capital letter and has only letters and digits (Line, ShipTo); Input, Output, Error and names ending in Row are taken",
            );
            continue;
        }
        let Value::Table(ft) = v else {
            d.fix(
                "E070",
                file,
                format!("type `{name}` must be a table of fields"),
                format!("write [types.{name}] and its fields below it: quantity = {{ type = \"int\", min = 1, max = 1000 }}"),
            );
            continue;
        };
        if ft.is_empty() {
            d.fix("E070", file, format!("type `{name}` has no fields"), format!("give [types.{name}] at least one field, or remove it"));
            continue;
        }
        let what = format!("field of type `{name}`");
        let mut fields = Vec::new();
        let mut wire_seen: BTreeMap<String, String> = BTreeMap::new();
        for (k, v) in ft {
            let Some(f) = parse_field_in(k, v, &what, file, d, &names) else { continue };
            if f.ty == Ty::File {
                d.fix(
                    "E074",
                    file,
                    format!("{what} `{k}` is a file: a type holds no files"),
                    "take the file as an input field of its own, beside the nested value",
                );
                continue;
            }
            if f.secret {
                d.fix(
                    "E080",
                    file,
                    format!("{what} `{k}` is marked secret: only an input field of the script itself can be"),
                    "take the secret as an input field of its own under [input], beside the nested value: a recorded call leaves out whole fields, not parts of one",
                );
            }
            if let Some(prev) = wire_seen.insert(f.wire_name().to_string(), f.name.clone()) {
                d.fix(
                    "E004",
                    file,
                    format!("type `{name}` fields `{prev}` and `{}` both use wire key `{}`", f.name, f.wire_name()),
                    "give each field a distinct wire name (`param` or field name)",
                );
            }
            fields.push(f);
        }
        types.push(TypeDef { name: name.clone(), fields, shared: false });
    }
    let mut all_for_depth = types.clone();
    all_for_depth.extend(shared.iter().cloned());
    // No type inside itself, and no more than `MAX_DEPTH` objects inside one another.
    fn deepest(types: &[TypeDef], name: &str, seen: &mut Vec<String>) -> Result<usize, String> {
        if seen.iter().any(|s| s == name) {
            seen.push(name.to_string());
            return Err(seen.join(" holds "));
        }
        seen.push(name.to_string());
        let mut most = 0;
        if let Some(t) = types.iter().find(|t| t.name == name) {
            for inner in t.fields.iter().filter_map(|f| f.obj.as_deref()) {
                most = most.max(deepest(types, inner, seen)?);
            }
        }
        seen.pop();
        Ok(most + 1)
    }
    let mut sound = true;
    for t in &types {
        match deepest(&all_for_depth, &t.name, &mut Vec::new()) {
            Err(chain) => {
                d.fix("E073", file, format!("type `{}` holds itself: {chain}", t.name), "a type may hold other types, never itself, directly or through another: give the inner value a type of its own, or pass ids and read the rest in a query");
                sound = false;
            }
            Ok(n) if n > kumi_rt::nested::MAX_DEPTH => {
                d.fix(
                    "E073",
                    file,
                    format!("type `{}` is {n} objects deep, and {} is the most", t.name, kumi_rt::nested::MAX_DEPTH),
                    "flatten the innermost type into its parent's fields (for deep dashboard/table views, use a flat list of panels/cells laid out by CSS grid), or send inner values in a call of their own",
                );
                sound = false;
            }
            Ok(_) => {}
        }
    }
    if sound { types } else { Vec::new() }
}

/// `types`: the names of the spec's declared types, which a field may have.
fn parse_field_in(name: &str, v: &Value, what: &str, file: &str, d: &mut Diags, types: &[String]) -> Option<Field> {
    name_ok(name, what, file, d);
    let mut f = Field {
        name: name.to_string(),
        ty: Ty::Int,
        optional: false,
        nullable: false,
        min: None,
        max: None,
        min_f: None,
        max_f: None,
        one_of: Vec::new(),
        trim: false,
        list: false,
        min_items: None,
        max_items: None,
        max_bytes: None,
        accept: Vec::new(),
        obj: None,
        secret: false,
        param: None,
    };
    let ty_text = match v {
        Value::String(s) => s.clone(),
        Value::Table(t) => {
            let ctx = format!("{what} `{name}`");
            known(
                t,
                &["type", "optional", "nullable", "min", "max", "one_of", "trim", "min_items", "max_items", "max_bytes", "accept", "secret", "param"],
                &ctx,
                file,
                d,
            );
            f.secret = bool_of(t, "secret", &ctx, file, d);
            f.max_bytes = int_of(t, "max_bytes", &ctx, file, d);
            f.accept = strings_of(t, "accept", &ctx, file, d);
            f.min_items = int_of(t, "min_items", &ctx, file, d);
            f.max_items = int_of(t, "max_items", &ctx, file, d);
            f.trim = bool_of(t, "trim", &ctx, file, d);
            f.one_of = strings_of(t, "one_of", &ctx, file, d);
            f.optional = bool_of(t, "optional", &ctx, file, d);
            f.nullable = bool_of(t, "nullable", &ctx, file, d);
            if let Some(p) = str_of(t, "param", &ctx, file, d) {
                let ok = !p.is_empty() && p.len() <= 64 && p.chars().all(|c| c.is_ascii_graphic() && !matches!(c, '=' | '&' | '?' | '#' | '/'));
                if ok {
                    f.param = Some(p.to_string());
                } else {
                    d.fix(
                        "E004",
                        file,
                        format!("{ctx}: invalid `param` `{p}`"),
                        "param must be 1..=64 printable ASCII characters without spaces or = & ? # / (for example: param = \"hub.mode\" or param = \"type\")",
                    );
                }
            }
            match str_of(t, "type", &ctx, file, d) {
                Some(s) => {
                    if matches!(s, "float" | "float?" | "list:float" | "list:float?") {
                        for (k, slot) in [("min", &mut f.min_f), ("max", &mut f.max_f)] {
                            if let Some(v) = t.get(k) {
                                match float_val(v) {
                                    Some(x) => *slot = Some(x),
                                    None => d.err("E004", file, format!("{ctx}: `{k}` must be a finite number")),
                                }
                            }
                        }
                    } else {
                        f.min = int_of(t, "min", &ctx, file, d);
                        f.max = int_of(t, "max", &ctx, file, d);
                    }
                    s.to_string()
                }
                None => {
                    d.fix(
                        "E003",
                        file,
                        format!("{ctx} has no `type`"),
                        "add type = \"int\", \"float\", \"text\", \"bool\", \"date\", \"datetime\", \"uuid\" or \"json\"",
                    );
                    return None;
                }
            }
        }
        _ => {
            d.fix(
                "E004",
                file,
                format!("{what} `{name}` must be a type name or a table"),
                "for example: name = \"text\" or name = { type = \"text\", max = 80 }",
            );
            return None;
        }
    };
    // A value of a declared type, or a list of them.
    if let Some((base, list, opt)) = type_ref(&ty_text) {
        if !types.iter().any(|t| t == base) {
            d.fix(
                "E071",
                file,
                format!("{what} `{name}` has type `{ty_text}`, and the spec declares no type `{base}`"),
                format!(
                    "declare it: [types.{base}] with its fields below, written as input fields are. Types this spec has: {}",
                    if types.is_empty() { "none".to_string() } else { types.join(", ") }
                ),
            );
            return None;
        }
        f.ty = Ty::Nested;
        f.obj = Some(base.to_string());
        f.list = list;
        f.optional |= opt;
        if f.min.is_some() || f.max.is_some() || !f.one_of.is_empty() || f.trim || f.max_bytes.is_some() || !f.accept.is_empty() {
            d.fix(
                "E071",
                file,
                format!("{what} `{name}`: min, max, one_of, trim, max_bytes and accept do not apply to a value of type `{base}`"),
                format!("write the rules on the fields of [types.{base}]; a list of them has min_items and max_items"),
            );
        }
        if list && f.optional {
            d.fix(
                "E030",
                file,
                format!("{what} `{name}`: a list is never optional"),
                "remove `optional`: a list that is not given is an empty list; write min_items = 1 to require at least one item",
            );
            f.optional = false;
        }
        if !list && (f.min_items.is_some() || f.max_items.is_some()) {
            d.fix(
                "E030",
                file,
                format!("{what} `{name}`: min_items and max_items only apply to a list"),
                format!("write type = \"list:{base}\", or remove them"),
            );
        }
        if list
            && (f.min_items.is_some_and(|n| n < 0)
                || f.max_items.is_some_and(|n| !(1..=10_000).contains(&n))
                || matches!((f.min_items, f.max_items), (Some(lo), Some(hi)) if lo > hi))
        {
            d.fix(
                "E030",
                file,
                format!("{what} `{name}`: min_items is at least 0, max_items from 1 to 10000, and min_items not above max_items"),
                "write the fewest and the most items the list may have",
            );
        }
        if f.nullable {
            if what != "input field" {
                d.fix(
                    "E004",
                    file,
                    format!("{what} `{name}`: `nullable = true` only applies to top-level `[input]` fields"),
                    "remove `nullable = true` inside `[types.*]`",
                );
                f.nullable = false;
            } else if !f.optional || f.list {
                d.fix(
                    "E004",
                    file,
                    format!("{what} `{name}`: `nullable = true` only applies to optional (`?`) non-list input fields"),
                    format!("write type = \"{base}?\", nullable = true so omitted is `None`, JSON `null` is `Some(None)`, and a value is `Some(Some(v))`"),
                );
                f.nullable = false;
            }
        }
        return Some(f);
    }
    // A file, or a list of files: its own rules, and none of the others'.
    if let Some(list) = match ty_text.as_str() {
        "file" => Some(false),
        "file?" => {
            f.optional = true;
            Some(false)
        }
        "list:file" => Some(true),
        _ => None,
    } {
        f.ty = Ty::File;
        f.list = list;
        if list && f.optional {
            d.fix("E030", file, format!("{what} `{name}`: a list is never optional"), "remove `optional`: a list that is not given is an empty list");
            f.optional = false;
        }
        match f.max_bytes {
            Some(n) if (1..=MAX_FILE_BYTES).contains(&n) => {}
            Some(n) => d.fix(
                "E060",
                file,
                format!("{what} `{name}`: max_bytes = {n} is not a size a file can be held to"),
                format!("write the most bytes one file may have, from 1 to {MAX_FILE_BYTES}: max_bytes = 5000000 is five megabytes"),
            ),
            None => d.fix(
                "E060",
                file,
                format!("{what} `{name}` is a file with no `max_bytes`"),
                format!(
                    "say the most bytes one file may have: {name} = {{ type = \"{ty_text}\", max_bytes = 5000000 }}. A server reads no more of a file than that"
                ),
            ),
        }
        for a in &f.accept {
            let token = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"!#$&^_.+-".contains(&b));
            if !a.split_once('/').is_some_and(|(kind, sub)| token(kind) && token(sub)) {
                d.fix(
                    "E061",
                    file,
                    format!("{what} `{name}`: `{a}` in `accept` is not a content type"),
                    "a content type is written like \"image/png\", \"application/pdf\" or \"text/csv\": lower case, one slash, no `*`. Leave `accept` out to take any file",
                );
            }
        }
        if f.min.is_some() || f.max.is_some() || !f.one_of.is_empty() || f.trim {
            d.fix(
                "E060",
                file,
                format!("{what} `{name}`: min, max, one_of and trim do not apply to a file"),
                "a file has `max_bytes` for its size and `accept` for its content types; remove the others",
            );
        }
        if !list && (f.min_items.is_some() || f.max_items.is_some()) {
            d.fix("E030", file, format!("{what} `{name}`: min_items and max_items only apply to a list"), "write type = \"list:file\", or remove them");
        }
        if f.nullable {
            d.fix("E004", file, format!("{what} `{name}`: `nullable = true` does not apply to a file input"), "remove `nullable = true` on file inputs");
            f.nullable = false;
        }
        return Some(f);
    }
    if f.max_bytes.is_some() || !f.accept.is_empty() {
        d.fix(
            "E060",
            file,
            format!("{what} `{name}`: max_bytes and accept only apply to a file"),
            "write type = \"file\" (or \"list:file\"), or remove them; a text has `max` for its length",
        );
    }
    let input_list = what == "input field" && ty_text.starts_with("list:");
    let list_type = if input_list { ty_text.strip_suffix('?').unwrap_or(&ty_text) } else { &ty_text };
    let list = match list_type {
        "list:float" if input_list => Some(Ok(Ty::Float)),
        "list:bool" if input_list => Some(Ok(Ty::Bool)),
        _ => parse_list(list_type),
    };
    match (list, parse_ty(&ty_text)) {
        (Some(Ok(item)), _) => {
            f.ty = item;
            f.list = true;
            f.optional |= ty_text.ends_with('?');
            if f.optional && !input_list {
                d.fix(
                    "E030",
                    file,
                    format!("{what} `{name}`: a list is never optional"),
                    "remove `optional`: a list that is not given is an empty list; write min_items = 1 to require at least one item",
                );
                f.optional = false;
            }
        }
        (Some(Err(why)), _) => {
            if input_list {
                d.fix(
                    "E030",
                    file,
                    format!("{what} `{name}` has unsupported type `{ty_text}`"),
                    "use list:int, list:text, list:uuid, list:float or list:bool, with a trailing ? for an optional list",
                );
            } else {
                d.fix("E030", file, format!("{what} `{name}` has type `{ty_text}`: {why}"), "a list is \"list:int\", \"list:text\" or \"list:uuid\"");
            }
            return None;
        }
        (None, Some((ty, opt))) => {
            f.ty = ty;
            f.optional |= opt;
        }
        (None, None) => {
            let fix = match type_synonym_hint(&ty_text) {
                Some(h) => format!("{h}; types are int, float, text, bool, date, datetime, uuid, json, list:*, file"),
                None => "types are int, float, text, bool, date, datetime, uuid and json (add ? for optional), list:int, list:text and list:uuid for a list, and file (list:file) for an upload".to_string(),
            };
            d.fix("E004", file, format!("{what} `{name}` has unknown type `{ty_text}`"), fix);
            return None;
        }
    }
    if !f.list && (f.min_items.is_some() || f.max_items.is_some()) {
        d.fix(
            "E030",
            file,
            format!("{what} `{name}`: min_items and max_items only apply to a list"),
            format!("write type = \"list:{}\", or remove them", f.ty.name()),
        );
    }
    if f.list {
        if let (Some(lo), Some(hi)) = (f.min_items, f.max_items)
            && lo > hi
        {
            d.fix(
                "E030",
                file,
                format!("{what} `{name}`: min_items is greater than max_items"),
                "swap them: `min_items` is the fewest items allowed and `max_items` the most",
            );
        }
        if f.min_items.is_some_and(|n| n < 0) || f.max_items.is_some_and(|n| n < 1) {
            d.fix(
                "E030",
                file,
                format!("{what} `{name}`: min_items is at least 0 and max_items at least 1"),
                "write `min_items = 0` or more and `max_items = 1` or more; a list needs a `max_items`",
            );
        }
    }
    if f.ty != Ty::Text && f.trim {
        d.fix("E004", file, format!("{what} `{name}`: trim only applies to text"), "remove `trim`, or give the field the type \"text\"");
    }
    if f.ty != Ty::Text && !f.one_of.is_empty() {
        d.fix("E004", file, format!("{what} `{name}`: one_of only applies to text"), "remove `one_of`, or give the field the type \"text\"");
    }
    if matches!(f.ty, Ty::Bool | Ty::Date | Ty::DateTime | Ty::Uuid | Ty::Json) && (f.min.is_some() || f.max.is_some()) {
        let how = if f.ty.is_time() { "; compare it in body.rs (input.x < Date::from_ms(cx.now)) and return a declared error" } else { "" };
        d.fix(
            "E004",
            file,
            format!("{what} `{name}`: min and max do not apply to {}{how}", f.ty.name()),
            "remove `min` and `max` here: they bound the value of an int or float and the length of a text; a list is bounded by min_items and max_items",
        );
    }
    if let (Some(lo), Some(hi)) = (f.min, f.max)
        && lo > hi
    {
        d.fix(
            "E004",
            file,
            format!("{what} `{name}`: min is greater than max"),
            "swap them: `min` is the smallest value (or length) allowed and `max` the largest",
        );
    }
    if let (Some(lo), Some(hi)) = (f.min_f, f.max_f)
        && lo > hi
    {
        d.fix("E004", file, format!("{what} `{name}`: min is greater than max"), "swap them: `min` is the smallest value allowed and `max` the largest");
    }
    if f.nullable {
        if what != "input field" {
            d.fix(
                "E004",
                file,
                format!("{what} `{name}`: `nullable = true` only applies to top-level `[input]` fields"),
                "remove `nullable = true` inside `[types.*]`",
            );
            f.nullable = false;
        } else if !f.optional || f.list {
            d.fix(
                "E004",
                file,
                format!("{what} `{name}`: `nullable = true` only applies to optional (`?`) non-list input fields"),
                format!("write type = \"{}?\", nullable = true so omitted is `None`, JSON `null` is `Some(None)`, and a value is `Some(Some(v))`", f.ty.name()),
            );
            f.nullable = false;
        }
    }
    Some(f)
}

fn parse_route(route: &str, file: &str, d: &mut Diags) -> Option<(String, Vec<Seg>)> {
    let Some((method, path)) = route.split_once(' ') else {
        d.fix("E003", file, format!("route `{route}` is not `METHOD /path`"), "for example: route = \"POST /invoices/:id/send\"");
        return None;
    };
    if !["GET", "POST", "PUT", "PATCH", "DELETE"].contains(&method) {
        d.fix(
            "E003",
            file,
            format!("route method `{method}` is not one of GET, POST, PUT, PATCH, DELETE"),
            "write the route as a method and a path: `route = \"GET /notes\"`, with GET, POST, PUT, PATCH or DELETE",
        );
        return None;
    }
    let path = path.trim();
    if !path.starts_with('/') {
        d.fix(
            "E003",
            file,
            format!("route path `{path}` must start with /"),
            "write the route as a method and a path that starts with a slash: `route = \"GET /notes\"`",
        );
        return None;
    }
    let mut segs = Vec::new();
    for part in path.split('/').filter(|p| !p.is_empty()) {
        if let Some(p) = part.strip_prefix(':') {
            segs.push(Seg::Param(p.to_string()));
        } else if part.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.') {
            segs.push(Seg::Lit(part.to_string()));
        } else {
            d.fix(
                "E003",
                file,
                format!("route segment `{part}` may only contain letters, digits, - _ and ."),
                "use letters, digits, `-`, `_` and `.` in each part of the path, and `:name` for a part that is an input: `/invoices/:id`",
            );
            return None;
        }
    }
    if segs.first().is_some_and(|s| matches!(s, Seg::Lit(l) if l == "_kumi" || l == "static")) {
        d.fix(
            "E003",
            file,
            "routes under /_kumi and /static are reserved",
            "choose another path: /_kumi is kumi's own (the dashboard and live pages) and /static serves the files of static/",
        );
        return None;
    }
    Some((method.to_string(), segs))
}

fn parse_invariants(t: &Table, file: &str, d: &mut Diags) -> Vec<Invariant> {
    let mut out = Vec::new();
    let Some(v) = t.get("invariant") else { return out };
    let Value::Array(list) = v else {
        d.fix("E004", file, "`invariant` must be a list of tables", "write each one as [[invariant]]");
        return out;
    };
    for item in list {
        let Value::Table(it) = item else { continue };
        known(it, &["name", "sql", "is"], "[[invariant]]", file, d);
        match (str_of(it, "name", "[[invariant]]", file, d), str_of(it, "sql", "[[invariant]]", file, d), int_of(it, "is", "[[invariant]]", file, d)) {
            (Some(name), Some(sql), Some(is)) => out.push(Invariant { name: name.to_string(), sql: sql.to_string(), is }),
            _ => d.fix(
                "E003",
                file,
                "an [[invariant]] needs name, sql and is",
                "for example: name = \"no negative totals\", sql = \"SELECT COUNT(*) FROM invoices WHERE total < 0\", is = 0",
            ),
        }
    }
    out
}

fn read_toml(path: &Path, file: &str, d: &mut Diags) -> Option<Table> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) => {
            d.fix(
                "E001",
                file,
                format!("cannot read: {e}"),
                if file.starts_with("scripts/") {
                    "every folder under scripts/<shard>/ is a script and needs a spec.toml: `kumi new <shard>/<name> --kind action` writes one; remove the folder if it is not a script"
                } else {
                    "create the file (`kumi init <name>` writes an app's kumi.toml), or run kumi in the app's folder (`--dir <app folder>`)"
                },
            );
            return None;
        }
    };
    parse_toml_text(&text, file, d)
}

fn parse_toml_text(text: &str, file: &str, d: &mut Diags) -> Option<Table> {
    match text.parse::<Table>() {
        Ok(t) => Some(t),
        Err(e) => {
            let msg = e.to_string();
            let lower = msg.to_ascii_lowercase();
            let fix = if lower.contains("duplicate") {
                "a key or a table is written twice: keep one. Each [query.<name>] has a name of its own, each key appears once under its header, and a second example starts with a new [[example]] line"
            } else if lower.contains("string") || lower.contains("newline") || lower.contains("escape") {
                "write text in double quotes on one line, or between \"\"\" and \"\"\" when it spans lines (SQL usually does); a backslash inside double quotes must be doubled, or use single quotes: 'a\\b'"
            } else {
                "correct the line it names: a key is `name = value`, text is in double quotes, a table on one line is `{ a = 1, b = \"x\" }`, and every key after a [header] or [[example]] line belongs to it"
            };
            d.fix("E001", file, format!("not valid TOML: {}", msg.trim().replace('\n', " | ")), fix);
            None
        }
    }
}

fn parse_query_plan(q: &Table, ctx: &str, file: &str, d: &mut Diags) -> bool {
    match str_of(q, "plan", ctx, file, d) {
        None | Some("auto") => false,
        Some("custom") => true,
        Some(other) => {
            d.fix(
                "E003",
                file,
                format!("{ctx}: unknown plan `{other}`"),
                "plan is \"auto\" (default cached prepared plan) or \"custom\" (always plan with bound parameter values on PostgreSQL)",
            );
            false
        }
    }
}

fn parse_query_table(qname: &str, q: &Table, ctx: &str, file: &str, d: &mut Diags) -> Option<Query> {
    known(q, &["sql", "args", "returns", "cols", "allow_scan", "plan", "row_type"], ctx, file, d);
    let Some(sql) = str_of(q, "sql", ctx, file, d) else {
        d.fix("E003", file, format!("{ctx} has no `sql`"), "add `sql = \"SELECT ...\"` to it");
        return None;
    };
    let mut args = Vec::new();
    let mut lists = BTreeSet::new();
    if let Some(Value::Table(at)) = q.get("args") {
        for (an, av) in at {
            name_ok(an, "query argument", file, d);
            match (av.as_str().and_then(parse_list), av.as_str().and_then(parse_ty)) {
                (Some(Ok(item)), _) => {
                    args.push((an.clone(), item, false));
                    lists.insert(an.clone());
                }
                (Some(Err(why)), _) => d.fix("E030", file, format!("{ctx}: argument `{an}`: {why}"), "a list argument is \"list:int\", \"list:text\" or \"list:uuid\""),
                (None, Some((ty, opt))) => args.push((an.clone(), ty, opt)),
                (None, None) => d.fix(
                    "E004",
                    file,
                    format!("{ctx}: argument `{an}` needs a type"),
                    "types are \"int\", \"float\", \"text\", \"bool\", \"date\", \"datetime\", \"uuid\", \"json\" (add ? for optional), and \"list:int\", \"list:text\", \"list:uuid\" for a list used as IN (:name)",
                ),
            }
        }
    }
    let returns = match str_of(q, "returns", ctx, file, d) {
        Some("one") => Returns::One,
        Some("one?") => Returns::OneOpt,
        Some("many") => Returns::Many,
        Some("exec") => Returns::Exec,
        Some("id") => Returns::Id,
        Some(s) if s.starts_with("scalar:") && parse_ty(&s[7..]).is_some() => {
            let (ty, opt) = parse_ty(&s[7..]).unwrap();
            Returns::Scalar(ty, opt)
        }
        other => {
            let what = other.map(|o| format!("unknown returns `{o}`")).unwrap_or("missing `returns`".into());
            d.fix(
                "E003",
                file,
                format!("{ctx}: {what}"),
                "returns is \"one\" (exactly one row), \"one?\" (a row or none), \"many\", \"exec\" (rows affected), \"id\" (new row id) or \"scalar:int\" / \"scalar:text\" / \"scalar:bool\"",
            );
            return None;
        }
    };
    let mut cols_override = BTreeMap::new();
    if let Some(Value::Table(ct)) = q.get("cols") {
        for (cn, cv) in ct {
            match cv.as_str().and_then(parse_ty) {
                Some(x) => {
                    cols_override.insert(cn.clone(), x);
                }
                None => d.fix("E004", file, format!("{ctx}: column `{cn}` needs a type"), "for example: cols = { n = \"int\", note = \"text?\" }"),
            }
        }
    }
    Some(Query {
        row_type: str_of(q, "row_type", ctx, file, d).map(str::to_string),
        name: qname.to_string(),
        sql: sql.to_string(),
        args,
        lists,
        returns,
        cols_override,
        allow_scan: bool_of(q, "allow_scan", ctx, file, d),
        custom_plan: parse_query_plan(q, ctx, file, d),
        shared_source: None,
        positional: String::new(),
        order: Vec::new(),
        cols: Vec::new(),
        reads: BTreeSet::new(),
        writes: BTreeSet::new(),
    })
}

enum SpecLoad {
    Loaded(Box<Spec>),
    EmptyDir,
    Failed,
}

#[derive(Default)]
struct SharedQueries {
    app: BTreeMap<String, Query>,
    shards: BTreeMap<String, BTreeMap<String, Query>>,
}

impl SharedQueries {
    fn load_shard(&mut self, root: &Path, shard: &str, d: &mut Diags) {
        let file = format!("scripts/{shard}/queries.toml");
        let Some(t) = read_toml(&root.join(&file), &file, d) else { return };
        known(&t, &["query"], "queries.toml", &file, d);
        let Some(value) = t.get("query") else { return };
        let Some(table) = value.as_table() else {
            d.fix("E004", &file, "query must be a table", "write [query.<name>] with sql and returns");
            return;
        };
        let queries = self.shards.entry(shard.to_string()).or_default();
        for (name, value) in table {
            let ctx = format!("[query.{name}]");
            name_ok(name, "shared query", &file, d);
            let Some(q) = value.as_table() else {
                d.fix("E004", &file, format!("{ctx} must be a table"), "write [query.<name>] with sql and returns");
                continue;
            };
            if let Some(mut parsed) = parse_query_table(name, q, &ctx, &file, d) {
                parsed.shared_source = Some((file.clone(), name.clone()));
                queries.insert(name.clone(), parsed);
            }
        }
    }
}

fn load_spec(root: &Path, shard: &str, name: &str, shared_types: &[TypeDef], shared_queries: &SharedQueries, d: &mut Diags) -> SpecLoad {
    let dir = root.join("scripts").join(shard).join(name);
    let file = format!("scripts/{shard}/{name}/spec.toml");
    // Skip truly empty directories (e.g. a work-in-progress folder created before writing
    // spec.toml) without calling `read_dir` on every populated script folder up front.
    let spec_path = dir.join("spec.toml");
    let text = match std::fs::read_to_string(&spec_path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && std::fs::read_dir(&dir).is_ok_and(|mut it| it.next().is_none()) => {
            return SpecLoad::EmptyDir;
        }
        Err(e) => {
            name_ok(shard, "shard folder", &file, d);
            name_ok(name, "script folder", &file, d);
            d.fix(
                "E001",
                &file,
                format!("cannot read: {e}"),
                "every folder under scripts/<shard>/ is a script and needs a spec.toml: `kumi new <shard>/<name> --kind action` writes one; remove the folder if it is not a script",
            );
            return SpecLoad::Failed;
        }
    };
    let before = d.list.len();
    name_ok(shard, "shard folder", &file, d);
    name_ok(name, "script folder", &file, d);
    let Some(t) = parse_toml_text(&text, &file, d) else {
        return SpecLoad::Failed;
    };
    load_spec_table(dir, shard, name, file, before, t, shared_types, shared_queries, d).map_or(SpecLoad::Failed, |s| SpecLoad::Loaded(Box::new(s)))
}

#[allow(clippy::too_many_arguments)]
fn load_spec_table(
    dir: PathBuf,
    shard: &str,
    name: &str,
    file: String,
    before: usize,
    t: Table,
    shared_types: &[TypeDef],
    shared_queries: &SharedQueries,
    d: &mut Diags,
) -> Option<Spec> {
    known(
        &t,
        &[
            "kind",
            "route",
            "actor",
            "doc",
            "format",
            "status",
            "omit_none",
            "cors",
            "record",
            "types",
            "input",
            "output",
            "errors",
            "effects",
            "query",
            "use_queries",
            "examples",
            "example",
            "invariant",
            "redirect",
            "form",
            "form_anchor",
            "title",
            "layout",
            "live",
            "watch",
            "cache",
            "schedule",
            "retry",
            "timeout",
            "concurrency",
            "steps",
            "limit",
            "limit_unless_role",
            "limit_bucket",
            "headers",
            "frame_ancestors",
            "sandbox",
            "security",
            "vendors",
            "words",
            "isolation",
            "jwt_skip_query",
            "webhook",
        ],
        "spec.toml",
        &file,
        d,
    );
    let kind = match str_of(&t, "kind", "spec.toml", &file, d) {
        Some("action") => Kind::Action,
        Some("page") => Kind::Page,
        Some("job") => Kind::Job,
        Some(other) => {
            d.fix(
                "E003",
                &file,
                format!("unknown kind `{other}`"),
                "kind is \"action\" (changes data), \"page\" (GET, renders view.html) or \"job\" (runs from the queue)",
            );
            return None;
        }
        None => {
            d.fix("E003", &file, "missing `kind`", "add kind = \"action\", \"page\" or \"job\"");
            return None;
        }
    };
    let (mut method, mut path) = (String::new(), Vec::new());
    match (kind, str_of(&t, "route", "spec.toml", &file, d)) {
        (Kind::Job, Some(_)) => d.fix(
            "E003",
            &file,
            "a job has no route; it runs from the queue",
            "remove `route`: a job is started by another script with `cx.jobs.<name>(...)`, or by its `schedule`",
        ),
        (Kind::Job, None) => {}
        (_, None) => d.fix("E003", &file, "missing `route`", "for example: route = \"POST /invoices/:id/send\""),
        (_, Some(r)) => {
            if let Some((m, p)) = parse_route(r, &file, d) {
                if kind == Kind::Page && m != "GET" {
                    d.fix("E015", &file, "a page must use GET", "change the method to GET, or make this an action");
                }
                if kind == Kind::Action && m == "GET" {
                    d.fix("E015", &file, "an action must not use GET", "use POST, PUT, PATCH or DELETE; GET is for pages");
                }
                (method, path) = (m, p);
            }
        }
    }
    let actor_forms =
        "actor is \"public\", \"user\" (anyone signed in), \"key\" (an API key), \"role:<name>\", or a list of roles: actor = [\"role:agent\", \"role:admin\"]";
    let actor = match (kind, t.get("actor")) {
        (Kind::Job, None) => ActorRule::Public,
        (Kind::Job, Some(_)) => {
            d.fix(
                "E003",
                &file,
                "a job has no actor; it runs as the system",
                "remove `actor`: a job has no caller. Pass the id of whoever it works for as an input",
            );
            ActorRule::Public
        }
        (_, None) => {
            d.fix("E003", &file, "missing `actor`: say who may call this", format!("add an actor: {actor_forms}"));
            ActorRule::Public
        }
        (_, Some(Value::String(a))) => match a.as_str() {
            "public" => ActorRule::Public,
            "user" => ActorRule::User,
            "key" => ActorRule::Key,
            r if r.strip_prefix("role:").is_some_and(is_ident) => ActorRule::Roles(vec![r[5..].to_string()]),
            // Several roles written into one string, as some settings take them.
            r if r.starts_with("role:") && r[5..].split([',', '|', ' ']).filter(|x| !x.is_empty()).count() > 1 => {
                let roles: Vec<String> =
                    r[5..].split([',', '|', ' ']).filter(|x| !x.is_empty()).map(|x| format!("\"role:{}\"", x.trim_start_matches("role:"))).collect();
                d.fix("E003", &file, format!("actor `{r}` names several roles in one string"), format!("write them as a list: actor = [{}]", roles.join(", ")));
                ActorRule::Public
            }
            other => {
                let fix = if is_ident(other) { format!("for a role, write `actor = \"role:{other}\"`; or {actor_forms}") } else { actor_forms.to_string() };
                d.fix("E003", &file, format!("unknown actor `{other}`"), fix);
                ActorRule::Public
            }
        },
        (_, Some(Value::Array(list))) => {
            let mut roles: Vec<String> = Vec::new();
            let mut wrong = None;
            for v in list {
                match v.as_str().and_then(|x| x.strip_prefix("role:")).filter(|r| is_ident(r)) {
                    Some(r) if roles.iter().any(|x| x == r) => wrong = wrong.or(Some(format!("the actor list names `role:{r}` twice"))),
                    Some(r) => roles.push(r.to_string()),
                    None => {
                        let shown = v.as_str().map_or_else(|| "an entry that is not text".to_string(), |x| format!("\"{x}\""));
                        wrong = wrong.or(Some(format!("the actor list holds {shown}, which is not a role")));
                    }
                }
            }
            if wrong.is_none() && roles.len() < 2 {
                wrong = Some(format!("the actor list names {} role{}; a list is for two or more", roles.len(), if roles.len() == 1 { "" } else { "s" }));
            }
            match wrong {
                None => ActorRule::Roles(roles),
                Some(msg) => {
                    d.fix(
                        "E003",
                        &file,
                        msg,
                        "a list holds two or more different \"role:<name>\" entries, for example actor = [\"role:agent\", \"role:admin\"]; for one role write actor = \"role:agent\"; \"public\" and \"user\" stand alone, not in a list",
                    );
                    ActorRule::Public
                }
            }
        }
        (_, Some(_)) => {
            d.fix("E004", &file, "`actor` in spec.toml must be a string or a list of strings", actor_forms);
            ActorRule::Public
        }
    };

    let (json_page, sse_action) = match str_of(&t, "format", "spec.toml", &file, d) {
        None | Some("html") => (false, false),
        Some("json") if kind == Kind::Page => (true, false),
        Some("json") => {
            d.fix(
                "E004",
                &file,
                "`format = \"json\"` is only for pages (`kind = \"page\"`)",
                "actions already answer JSON when callers do not send Accept: text/html; remove `format`",
            );
            (false, false)
        }
        Some("sse") if kind == Kind::Action => (false, true),
        Some("sse") => {
            d.fix(
                "E004",
                &file,
                "`format = \"sse\"` is only for actions (`kind = \"action\"`)",
                "use `live = true` on a page for live HTML updates, or `kind = \"action\"` with `format = \"sse\"` for streaming responses",
            );
            (false, false)
        }
        Some(other) => {
            d.fix("E004", &file, format!("unknown format `{other}`"), "write `format = \"json\"` on a page, `format = \"sse\"` on an action, or omit `format`");
            (false, false)
        }
    };
    let omit_none = bool_of(&t, "omit_none", "spec.toml", &file, d);
    let mut cors: Vec<String> = Vec::new();
    let mut cors_origins_env: Option<String> = None;
    let mut cors_headers: Vec<String> = Vec::new();
    let mut cors_max_age: u32 = 600;
    match t.get("cors") {
        None => {}
        Some(_) if kind == Kind::Job => {
            d.fix("E047", &file, "a job has no HTTP response, so it cannot declare `cors`", "remove `cors`: only pages and actions answer HTTP requests");
        }
        Some(v) => {
            let parsed = parse_cors_value(v, "cors", &file, d);
            cors = parsed.origins;
            cors_origins_env = parsed.origins_env;
            cors_headers = parsed.headers;
            cors_max_age = parsed.max_age;
        }
    }

    let local_types = parse_types(&t, shared_types, &file, d);
    let mut all_types: Vec<TypeDef> = local_types.clone();
    for st in shared_types {
        if !all_types.iter().any(|lt| lt.name == st.name) {
            all_types.push(st.clone());
        }
    }
    let type_names: Vec<String> = all_types.iter().map(|t| t.name.clone()).collect();
    let mut input = Vec::new();
    let mut bad_inputs: BTreeSet<String> = BTreeSet::new();
    if let Some(Value::Table(it)) = t.get("input") {
        for (k, v) in it {
            if let Some(mut f) = parse_field_in(k, v, "input field", &file, d, &type_names) {
                if kind == Kind::Job && f.list && (f.optional || matches!(f.ty, Ty::Bool | Ty::Float)) {
                    d.fix("E030", &file, format!("job input `{k}` needs a supported list"), "use a required list:int, list:text or list:uuid for a queued job");
                }
                if kind == Kind::Job && f.nullable {
                    d.fix(
                        "E004",
                        &file,
                        format!("input field `{k}`: `nullable = true` is for HTTP route `[input]` fields, not jobs"),
                        "remove `nullable = true` on job inputs",
                    );
                    f.nullable = false;
                }
                if f.ty == Ty::Text && f.max.is_none() && f.one_of.is_empty() {
                    let (what, ty) = if f.list { ("the texts of list input", "list:text\", max_items = 20") } else { ("text input", "text\"") };
                    d.fix(
                        "E005",
                        &file,
                        format!("{what} `{k}` {} no maximum length", if f.list { "have" } else { "has" }),
                        format!("write {k} = {{ type = \"{ty}, max = 200 }} with the real limit"),
                    );
                }
                if f.list && f.max_items.is_none() {
                    d.fix(
                        "E030",
                        &file,
                        format!("list input `{k}` has no maximum number of items"),
                        format!(
                            "write {k} = {{ type = \"list:{}\", max_items = 100{} }} with the real limit",
                            f.obj.as_deref().unwrap_or(f.ty.name()),
                            if f.ty == Ty::Text { ", max = 200" } else { "" }
                        ),
                    );
                }
                input.push(f);
            } else {
                bad_inputs.insert(k.clone());
            }
        }
    } else if t.contains_key("input") {
        d.fix("E004", &file, "`input` must be a table", "write `[input]` with one line per field: `name = { type = \"text\", max = 80 }`");
    }
    let mut wire_seen: BTreeMap<&str, &str> = BTreeMap::new();
    for f in &input {
        if let Some(prev) = wire_seen.insert(f.wire_name(), &f.name) {
            d.fix(
                "E004",
                &file,
                format!("input fields `{prev}` and `{}` both read parameter `{}`", f.name, f.wire_name()),
                "give each input field a distinct wire name (`param` or field name)",
            );
        }
    }
    // Types reachable from [input] must bound every text and list field (nothing a caller sends
    // is unbounded). Output-only [types.*] structs do not require input caps.
    let mut input_types: BTreeSet<String> = BTreeSet::new();
    let mut queue: Vec<String> = input.iter().filter_map(|f| f.obj.clone()).collect();
    while let Some(name) = queue.pop() {
        if input_types.insert(name.clone())
            && let Some(td) = all_types.iter().find(|t| t.name == name)
        {
            for f in &td.fields {
                if let Some(inner) = &f.obj {
                    queue.push(inner.clone());
                }
            }
        }
    }
    for td in all_types.iter().filter(|t| input_types.contains(&t.name)) {
        let what = format!("[types.{}] field", td.name);
        for f in &td.fields {
            let k = &f.name;
            if f.ty == Ty::Text && f.max.is_none() && f.one_of.is_empty() {
                d.fix(
                    "E072",
                    &file,
                    format!("{what} `{k}` is text with no maximum length"),
                    format!(
                        "write {k} = {{ type = \"{}text\", max = 200 }} with the real limit: nothing a caller sends is unbounded",
                        if f.list { "list:" } else { "" }
                    ),
                );
            }
            if f.list && f.max_items.is_none() {
                d.fix(
                    "E072",
                    &file,
                    format!("{what} `{k}` is a list with no maximum number of items"),
                    format!("write max_items for it: {k} = {{ type = \"list:{}\", max_items = 20 }}", f.obj.as_deref().unwrap_or(f.ty.name())),
                );
            }
        }
    }

    for seg in &path {
        if let Seg::Param(p) = seg {
            match input.iter().find(|f| &f.name == p) {
                None => d.fix("E006", &file, format!("route parameter `:{p}` is not an input field"), format!("add {p} = \"int\" under [input]")),
                Some(f) if f.param.is_some() => d.fix(
                    "E006",
                    &file,
                    format!("route parameter `:{p}` cannot also set `param`"),
                    "remove `param` here: a route parameter is read from `:name` in the URL path, not a query or form name",
                ),
                Some(f) if f.optional || f.ty == Ty::Bool || f.ty == Ty::File || f.list => d.fix(
                    "E006",
                    &file,
                    format!("route parameter `:{p}` must be a required int or text input"),
                    format!("add `{p} = \"int\"` (or a text with a `max`) under [input]: not optional and not a list, because it is part of the address"),
                ),
                Some(_) => {}
            }
        }
    }

    let mut queries: Vec<Query> = Vec::new();
    let mut bad_queries: Vec<String> = Vec::new();
    for qname in strings_of(&t, "use_queries", "spec.toml", &file, d) {
        if t.get("query").and_then(Value::as_table).is_some_and(|qt| qt.contains_key(&qname)) || queries.iter().any(|q| q.name == qname) {
            d.fix("E002", &file, format!("use_queries defines query `{qname}` twice"), format!("keep one import or the local [query.{qname}]"));
        } else if let Some(q) = shared_queries.shards.get(shard).and_then(|qs| qs.get(&qname)) {
            queries.push(q.clone());
        } else {
            d.fix(
                "E003",
                &file,
                format!("use_queries names unknown query `{qname}`"),
                format!("define [query.{qname}] in scripts/{shard}/queries.toml or remove the import"),
            );
            bad_queries.push(qname);
        }
    }
    if let Some(Value::Table(qt)) = t.get("query") {
        for (qname, qv) in qt {
            let ctx = format!("[query.{qname}]");
            name_ok(qname, "query", &file, d);
            let Value::Table(q) = qv else {
                d.fix(
                    "E004",
                    &file,
                    format!("{ctx} must be a table"),
                    "write it as a table of its own: `[query.<name>]` with `sql = \"...\"` and `returns = \"...\"` (or `use = \"<shared>\"` from queries.toml)",
                );
                continue;
            };
            if let Some(shared_name) = str_of(q, "use", &ctx, &file, d) {
                known(q, &["use", "allow_scan", "plan", "row_type"], &ctx, &file, d);
                match shared_queries.app.get(shared_name) {
                    Some(sq) => {
                        let mut cloned = sq.clone();
                        cloned.name = qname.clone();
                        if let Some(row) = str_of(q, "row_type", &ctx, &file, d) {
                            cloned.row_type = Some(row.to_string());
                        }
                        if q.contains_key("allow_scan") {
                            cloned.allow_scan = bool_of(q, "allow_scan", &ctx, &file, d);
                        }
                        if q.contains_key("plan") {
                            cloned.custom_plan = parse_query_plan(q, &ctx, &file, d);
                        }
                        queries.push(cloned);
                    }
                    None => {
                        let avail: Vec<&str> = shared_queries.app.keys().map(String::as_str).collect();
                        let fix = match nearest(shared_name, &avail) {
                            Some(n) => format!("did you mean `use = \"{n}\"`? Shared queries live in queries.toml or queries/*.toml"),
                            None if avail.is_empty() => {
                                format!("create queries.toml with `[{shared_name}]` (sql, args, returns), or write `sql` and `returns` directly here")
                            }
                            None => format!("shared queries available: {}", avail.join(", ")),
                        };
                        d.fix("E003", &file, format!("{ctx}: unknown shared query `{shared_name}`"), fix);
                        bad_queries.push(qname.to_string());
                    }
                }
                continue;
            }
            if q.contains_key("use") {
                bad_queries.push(qname.to_string());
                continue;
            }
            match parse_query_table(qname, q, &ctx, &file, d) {
                Some(parsed) => queries.push(parsed),
                None => bad_queries.push(qname.to_string()),
            }
        }
    }

    let mut output = Vec::new();
    let mut file_out: Option<FileOut> = None;
    if let Some(Value::Table(ot)) = t.get("output") {
        for (k, v) in ot {
            name_ok(k, "output field", &file, d);
            // A table: either `file = { types, max_bytes }`, or `{ type = "...", param = "..." }` for wire key renames.
            let (ty_str, out_param): (&str, Option<String>) = if let Value::Table(ft) = v {
                const SHAPE: &str = "write `file = { types = [\"text/csv\"], max_bytes = 5000000 }` as the only line under [output]: the content types the answer may be, and the most bytes of a file the body builds. The body ends in `Ok(Output { file: FileAnswer::text(name, type, text) })`, `FileAnswer::bytes(..)`, `FileAnswer::csv(name, csv)` or `FileAnswer::kept(id)`";
                if k == "file" && (ft.contains_key("types") || ft.contains_key("max_bytes")) {
                    if let Some(other) = ft.keys().find(|key| !["types", "max_bytes"].contains(&key.as_str())) {
                        d.fix("E090", &file, format!("[output] file has the key `{other}`; it takes `types` and `max_bytes`"), SHAPE);
                    }
                    let types: Vec<String> = match ft.get("types") {
                        Some(Value::Array(a)) if !a.is_empty() && a.iter().all(|x| x.is_str()) => {
                            a.iter().filter_map(|x| x.as_str()).map(str::to_string).collect()
                        }
                        _ => {
                            d.fix(
                                "E090",
                                &file,
                                "[output] file needs `types`: the content types the answer may be, as a list of texts with at least one",
                                SHAPE,
                            );
                            Vec::new()
                        }
                    };
                    for ty in &types {
                        if !kumi_rt::files::is_content_type(ty) {
                            d.fix(
                                "E091",
                                &file,
                                format!("[output] file: `{ty}` is not a content type as this list takes one"),
                                "write it as `type/subtype` in lower case with no parameters: \"text/csv\", \"application/pdf\", \"text/calendar\", \"application/zip\". The charset of a text type is added for you",
                            );
                        } else if kumi_rt::files::NEVER_ANSWERED.contains(&ty.as_str()) {
                            d.fix(
                                "E091",
                                &file,
                                format!("[output] file: no script answers a file as `{ty}`: a browser runs it, or what is in it, as part of this app"),
                                "a page is `kind = \"page\"` with a view.html. To hand out such a file as a download, keep it (`cx.files.keep`) and link to it with {{ id | file_url }} in a view: there it is sent as application/octet-stream",
                            );
                        }
                    }
                    let max_bytes = match ft.get("max_bytes") {
                        Some(Value::Integer(n)) if (1..=FILE_OUT_MOST).contains(n) => *n,
                        _ => {
                            d.fix(
                                "E090",
                                &file,
                                format!("[output] file needs `max_bytes`: a whole number from 1 to {FILE_OUT_MOST}, the most bytes of a file the body builds"),
                                "for example max_bytes = 5000000. A file the body builds is held in memory whole; a larger one is made by a job that keeps it (`cx.files.keep_text` or `keep_bytes`), and answered with FileAnswer::kept(id), which is sent from the store and not held to this number",
                            );
                            1
                        }
                    };
                    file_out = Some(FileOut { types, max_bytes });
                    continue;
                }
                if ft.keys().all(|key| key == "type" || key == "param") && ft.contains_key("type") && ft.contains_key("param") {
                    let ctx = format!("output field `{k}`");
                    let Some(ts) = str_of(ft, "type", &ctx, &file, d) else { continue };
                    let Some(p) = str_of(ft, "param", &ctx, &file, d) else { continue };
                    let ok = !p.is_empty() && p.len() <= 64 && p.chars().all(|c| c.is_ascii_graphic() && !matches!(c, '=' | '&' | '?' | '#' | '/'));
                    if !ok {
                        d.fix(
                            "E004",
                            &file,
                            format!("{ctx}: invalid `param` `{p}`"),
                            "param must be 1..=64 printable ASCII characters without spaces or = & ? # / (for example: param = \"type\")",
                        );
                        continue;
                    }
                    (ts, Some(p.to_string()))
                } else {
                    let fix = if let Some(ty) = ft.get("type").and_then(|x| x.as_str()) {
                        format!(
                            "write `{k} = \"{ty}\"` as a plain string under [output] (constraints like `max` and `max_items` belong on [input], not [output]). A table under [output] is only for `file = {{ types = [...], max_bytes = ... }}` or wire-name renaming `{{ type = \"{ty}\", param = \"wire_name\" }}`"
                        )
                    } else {
                        SHAPE.to_string()
                    };
                    d.fix("E090", &file, format!("output field `{k}` is a table: only `file` or `{{ type, param }}` is allowed under [output]"), fix);
                    continue;
                }
            } else {
                let Some(s) = v.as_str() else {
                    d.fix("E004", &file, format!("output field `{k}` must be a type name"), format!("write `{k} = \"int\"`, \"text\", \"bool\", \"date\" or \"datetime\" (with `?` after it when it may be absent), \"list:int\", \"list:text\", or the rows of a query: \"row:<query>\", \"row?:<query>\", \"rows:<query>\""));
                    continue;
                };
                (s, None)
            };
            let s = ty_str;
            let ty = if let Some((base, list, opt)) = type_ref(s) {
                if !type_names.iter().any(|t| t == base) {
                    d.fix(
                        "E071",
                        &file,
                        format!("output field `{k}` has type `{s}`, and the spec declares no type `{base}`"),
                        format!(
                            "declare it: [types.{base}] with its fields below (or in types.toml). Types available: {}",
                            if type_names.is_empty() { "none".to_string() } else { type_names.join(", ") }
                        ),
                    );
                    continue;
                }
                if list { OutTy::Objs(base.to_string()) } else { OutTy::Obj(base.to_string(), opt) }
            } else if let Some(q) = s.strip_prefix("rows:") {
                OutTy::Rows(q.to_string())
            } else if let Some(q) = s.strip_prefix("row?:") {
                OutTy::OptRow(q.to_string())
            } else if let Some(q) = s.strip_prefix("row:") {
                OutTy::Row(q.to_string())
            } else if let Some(item) = parse_list(s) {
                match item {
                    Ok(item) => OutTy::List(item),
                    Err(why) => {
                        d.fix(
                            "E030",
                            &file,
                            format!("output field `{k}` has type `{s}`: {why}"),
                            "a list is \"list:int\" or \"list:text\"; a list of rows is rows:<query>",
                        );
                        continue;
                    }
                }
            } else if let Some((ty, opt)) = parse_ty(s) {
                OutTy::Scalar(ty, opt)
            } else {
                let fix = match type_synonym_hint(s) {
                    Some(h) => format!("{h}; output types are int, float, text, bool, date, datetime, uuid, json (add ? for optional), list:*, or row:<query>, row?:<query>, rows:<query>"),
                    None => "use int, float, text, bool, date, datetime, uuid, json (add ? for optional), list:int, list:text, or row:<query>, row?:<query>, rows:<query>".to_string(),
                };
                d.fix("E004", &file, format!("output field `{k}` has unknown type `{s}`"), fix);
                continue;
            };
            if let OutTy::Row(q) | OutTy::OptRow(q) | OutTy::Rows(q) = &ty {
                match queries.iter().find(|x| &x.name == q) {
                    None if bad_queries.contains(q) => {}
                    None => {
                        let names: Vec<&str> = queries.iter().map(|x| x.name.as_str()).collect();
                        d.fix(
                            "E019",
                            &file,
                            format!("output field `{k}` refers to unknown query `{q}`"),
                            format!("queries in this spec: {}", names.join(", ")),
                        );
                    }
                    Some(x) if !matches!(x.returns, Returns::One | Returns::OneOpt | Returns::Many) => {
                        d.fix(
                            "E019",
                            &file,
                            format!("output field `{k}` refers to query `{q}`, which returns no rows"),
                            format!("give query `{q}` `returns = \"one\"`, \"one?\" or \"many\", or declare `{k}` as a plain type and set it in the body"),
                        );
                    }
                    Some(_) => {}
                }
            }
            output.push(OutField { name: k.clone(), ty, param: out_param });
        }
    }
    let mut out_wire_seen: BTreeMap<&str, &str> = BTreeMap::new();
    for f in &output {
        if let Some(prev) = out_wire_seen.insert(f.wire_name(), &f.name) {
            d.fix(
                "E004",
                &file,
                format!("output fields `{prev}` and `{}` both emit JSON key `{}`", f.name, f.wire_name()),
                "give each output field a distinct wire name (`param` or field name)",
            );
        }
    }
    // Keep only local types plus shared types transitively referenced by this script's
    // [input], [output], or local [types.*], so generated code has zero unused structs.
    let mut used_types: BTreeSet<String> = local_types.iter().map(|t| t.name.clone()).collect();
    let mut tqueue: Vec<String> = local_types
        .iter()
        .flat_map(|t| t.fields.iter().filter_map(|f| f.obj.clone()))
        .chain(input.iter().filter_map(|f| f.obj.clone()))
        .chain(output.iter().filter_map(|f| match &f.ty {
            OutTy::Obj(n, _) | OutTy::Objs(n) => Some(n.clone()),
            _ => None,
        }))
        .collect();
    while let Some(name) = tqueue.pop() {
        if used_types.insert(name.clone())
            && let Some(td) = all_types.iter().find(|t| t.name == name)
        {
            for f in &td.fields {
                if let Some(inner) = &f.obj {
                    tqueue.push(inner.clone());
                }
            }
        }
    }
    let types: Vec<TypeDef> = all_types.into_iter().filter(|t| used_types.contains(&t.name)).collect();

    let mut errors = Vec::new();
    let mut error_msgs = BTreeMap::new();
    let mut error_payloads = BTreeMap::new();
    let mut error_retry_after = BTreeMap::new();
    let mut error_keep_jobs = BTreeSet::new();
    if let Some(Value::Table(et)) = t.get("errors") {
        for (k, v) in et {
            name_ok(k, "error", &file, d);
            if ["invalid", "internal", "db"].contains(&k.as_str()) || (k == "redirect" && kind != Kind::Job) {
                let fix = match k.as_str() {
                    "invalid" => {
                        "do not declare it. Return `Err(Error::Invalid(\"field: what is wrong\".to_string()))` from body.rs; the answer is `422 invalid`. An example expects it with err = \"invalid\""
                    }
                    "redirect" => {
                        "do not declare it. Any HTML page may return `Err(Error::Redirect(\"/target\".to_string()))` from body.rs to redirect conditionally with 303; an example expects it with err = \"redirect\""
                    }
                    _ => "it is the framework's own answer to a failure inside the app; give yours another name",
                };
                d.fix("E018", &file, format!("error name `{k}` is reserved by the framework"), fix);
                continue;
            }
            let mut payload = ErrorPayload::Static;
            let status = match v {
                Value::Table(et) => {
                    known(et, &["status", "message", "detail", "json", "retry_after", "keep_jobs"], &format!("error `{k}`"), &file, d);
                    if let Some(m) = str_of(et, "message", &format!("error `{k}`"), &file, d) {
                        error_msgs.insert(k.to_string(), m.to_string());
                    }
                    if let Some(ra) = et.get("retry_after") {
                        match ra.as_integer() {
                            Some(n) if (1..=86_400).contains(&n) => {
                                error_retry_after.insert(k.to_string(), n as u32);
                            }
                            _ => d.fix(
                                "E018",
                                &file,
                                format!("error `{k}`: `retry_after` must be a whole number of seconds from 1 to 86400"),
                                "write e.g. `retry_after = 30`",
                            ),
                        }
                    }
                    if bool_of(et, "keep_jobs", &format!("error `{k}`"), &file, d) {
                        error_keep_jobs.insert(k.to_string());
                    }
                    let want_detail = bool_of(et, "detail", &format!("error `{k}`"), &file, d);
                    let want_json = bool_of(et, "json", &format!("error `{k}`"), &file, d);
                    if want_detail && want_json {
                        d.fix(
                            "E018",
                            &file,
                            format!("error `{k}` cannot set both `detail = true` and `json = true`"),
                            "use `detail = true` for a dynamic message string, or `json = true` for a caller-built raw JSON object body",
                        );
                    } else if want_json {
                        payload = ErrorPayload::Json;
                    } else if want_detail {
                        payload = ErrorPayload::Detail;
                    }
                    et.get("status").and_then(|x| x.as_integer())
                }
                other => other.as_integer(),
            };
            match status {
                // One status, one name: what a client is told for "sign in" and for "not yours
                // to do" is the framework's, in every script of every app.
                Some(401) if kind != Kind::Job && k != "unauthorized" => d.fix(
                    "E025",
                    &file,
                    format!("error `{k}` has status 401, which is the built-in error `unauthorized`"),
                    format!(
                        "remove `{k}` from [errors] and return `Err(Error::Unauthorized)` from body.rs (or declare `unauthorized = {{ status = 401, message = \"...\" }}` / `detail = true` / `json = true`); an example expects it with err = \"unauthorized\". If `{k}` means something else than \"sign in first\", give it another status (400, 404, 409, 422)"
                    ),
                ),
                Some(401) if kind != Kind::Job && k == "unauthorized" && payload != ErrorPayload::Static && actor != ActorRule::Public => d.fix(
                    "E018",
                    &file,
                    "error `unauthorized` with `detail = true` or `json = true` requires `actor = \"public\"`",
                    "set `actor = \"public\"` and check `cx.actor` in body.rs to return `Err(Error::Unauthorized(...))`, or use a static `message = \"...\"`",
                ),
                Some(n) if kind != Kind::Job && k == "unauthorized" && n != 401 => d.fix(
                    "E018",
                    &file,
                    format!("error `unauthorized` must have status 401 (got {n})"),
                    "write `unauthorized = { status = 401, message = \"...\" }` (or `detail = true` / `json = true`), or give a non-401 error another name",
                ),
                Some(403) if kind != Kind::Job && k != "forbidden" => d.fix(
                    "E025",
                    &file,
                    format!("error `{k}` has status 403, which is the built-in error `forbidden`"),
                    format!(
                        "remove `{k}` from [errors] and return `Err(Error::Forbidden)` from body.rs (or declare `forbidden = {{ status = 403, message = \"...\" }}` / `forbidden = {{ status = 403, detail = true }}` for custom or dynamic 403 text); an example expects it with err = \"forbidden\". If `{k}` means something else than \"this caller may not do this\", give it another status (404, 409, 422)"
                    ),
                ),
                Some(n) if (400..=499).contains(&n) || matches!(n, 500 | 502 | 503 | 504) => {
                    errors.push((k.to_string(), n as u16));
                    if payload != ErrorPayload::Static {
                        error_payloads.insert(k.to_string(), payload);
                    }
                }
                _ => d.fix(
                    "E018",
                    &file,
                    format!("error `{k}` needs an HTTP status from 400 to 499 (or 500, 502, 503, 504)"),
                    format!("for example: {k} = 404, or {k} = {{ status = 502, message = \"Upstream unavailable.\" }}"),
                ),
            }
        }
    }

    let (mut reads, mut writes, mut mail, mut session, mut jobs) = (BTreeSet::new(), BTreeSet::new(), false, false, Vec::new());
    // Capabilities beyond the core, each off unless the script declares it.
    let mut password = false;
    let mut files = false;
    let mut http = Vec::new();
    let mut flags = None;
    let mut request_meta = false;
    let mut request_meta_ip = false;
    let mut cookies: Vec<String> = Vec::new();
    let mut secrets: Vec<String> = Vec::new();
    let mut env_vars: Vec<String> = Vec::new();
    let mut crypto = false;
    if let Some(Value::Table(et)) = t.get("effects") {
        known(
            et,
            &["read", "write", "mail", "session", "jobs", "password", "http", "flags", "files", "request_meta", "cookies", "secrets", "env", "crypto"],
            "[effects]",
            &file,
            d,
        );
        files = bool_of(et, "files", "[effects]", &file, d);
        password = bool_of(et, "password", "[effects]", &file, d);
        flags = str_of(et, "flags", "[effects]", &file, d).map(str::to_string);
        match et.get("request_meta") {
            None => {}
            Some(Value::Boolean(b)) => request_meta = *b,
            Some(Value::Table(mt)) => {
                known(mt, &["client_ip"], "[effects] request_meta", &file, d);
                request_meta = true;
                request_meta_ip = bool_of(mt, "client_ip", "[effects] request_meta", &file, d);
            }
            Some(_) => d.fix(
                "E003",
                &file,
                "[effects] request_meta must be true, false, or `{ client_ip = true }`",
                "write `request_meta = true` or `request_meta = { client_ip = true }`",
            ),
        }
        cookies = strings_of(et, "cookies", "[effects]", &file, d);
        for name in &cookies {
            let lower = name.to_ascii_lowercase();
            let reserved = lower.starts_with("kumi_") || lower.starts_with("__host-kumi_") || lower.starts_with("__kumi_");
            let valid = !name.is_empty() && name.len() <= 64 && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
            if reserved {
                d.fix(
                    "E018",
                    &file,
                    format!("[effects] cookies: `{name}` is a reserved Kumi cookie name"),
                    "use an app-specific cookie name (not starting with `kumi_`, `__Host-kumi_`, or `__kumi_`); manage sessions through `[effects] session = true`",
                );
            } else if !valid {
                d.fix(
                    "E018",
                    &file,
                    format!("[effects] cookies: `{name}` is not a valid cookie name"),
                    "use 1–64 ASCII letters, digits, underscores, or hyphens (for example `cookies = [\"known_browser\"]`)",
                );
            }
        }
        crypto = bool_of(et, "crypto", "[effects]", &file, d);
        secrets = strings_of(et, "secrets", "[effects]", &file, d);
        for name in &secrets {
            let ok = !name.is_empty()
                && name.bytes().next().is_some_and(|b| b.is_ascii_uppercase())
                && name.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_');
            if !ok {
                d.fix(
                    "E003",
                    &file,
                    format!("[effects] secrets: `{name}` is not a valid environment variable name"),
                    "use UPPER_SNAKE_CASE secret names (for example `secrets = [\"META_VERIFY_TOKEN\"]`)",
                );
            }
        }
        env_vars = strings_of(et, "env", "[effects]", &file, d);
        for name in &env_vars {
            let ok = !name.is_empty()
                && name.bytes().next().is_some_and(|b| b.is_ascii_uppercase())
                && name.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
                && !name.starts_with("KUMI_");
            if !ok {
                d.fix(
                    "E003",
                    &file,
                    format!("[effects] env: `{name}` is not a valid non-secret config environment variable name"),
                    "use UPPER_SNAKE_CASE names not starting with `KUMI_` (for example `env = [\"ZOOM_CLIENT_ID\", \"APP_BASE_URL\"]`)",
                );
            }
        }
        http = caps::http_hosts(et, &file, d);
        reads = strings_of(et, "read", "[effects]", &file, d).into_iter().collect();
        writes = strings_of(et, "write", "[effects]", &file, d).into_iter().collect();
        mail = bool_of(et, "mail", "[effects]", &file, d);
        session = bool_of(et, "session", "[effects]", &file, d);
        jobs = strings_of(et, "jobs", "[effects]", &file, d);
    }
    if jobs.is_empty() && !error_keep_jobs.is_empty() {
        for err_name in &error_keep_jobs {
            d.fix(
                "E018",
                &file,
                format!("error `{err_name}` sets `keep_jobs = true`, but this script declares no [effects] jobs"),
                "declare `jobs = [...]` under [effects], or remove `keep_jobs = true`",
            );
        }
    }
    let has_redirect = t.get("redirect").is_some();
    let is_json = t.get("format").and_then(|v| v.as_str()) == Some("json");
    let is_live = t.get("live").and_then(|v| v.as_bool()).unwrap_or(false);
    let has_cache = t.get("cache").is_some();
    let api_meter_ok = (is_json || file_out.is_some()) && !is_live && !has_cache;
    if kind == Kind::Page && (mail || session || (!writes.is_empty() && !api_meter_ok) || (!jobs.is_empty() && !has_redirect && !api_meter_ok)) {
        d.fix(
            "E015",
            &file,
            "a page only reads: HTML, live, and cached pages may not declare write, mail, session or jobs effects (except `jobs` on a redirecting page)",
            "move the change into an action (`POST`/`PUT`/`PATCH`/`DELETE`), add `redirect` for a click-counting job, or use `format = \"json\"` / `[output] file` (without `live`/`cache`) for a metered API GET with INSERT-only writes or `jobs`",
        );
    }
    if kind != Kind::Action && input.iter().any(|f| f.ty == Ty::File) {
        d.fix(
            "E062",
            &file,
            format!("a {} takes no file: only an action does", if kind == Kind::Page { "page" } else { "job" }),
            "give the file to an action (`kind = \"action\"`, a POST): it keeps it with cx.files.keep and stores the id in a row, which a page shows and a job reads",
        );
    }
    if kind != Kind::Action && input.iter().any(|f| f.ty == Ty::Nested) {
        d.fix(
            "E074",
            &file,
            format!("a {} takes no nested input: only an action does", if kind == Kind::Page { "page" } else { "job" }),
            if kind == Kind::Page {
                "a page is asked for by its address, which holds plain values: take ids or plain fields, and return the nested value in [output]"
            } else {
                "queue the job with ids (list:int) and let it read the rest in a query: a job's input is stored and run again, and stays plain"
            },
        );
    }
    if kind == Kind::Page && files {
        d.fix(
            "E062",
            &file,
            "a page only reads: it may not declare `files`",
            "remove `files = true` from [effects]. A page needs no effect to show a kept file: use file_url(id) in body.rs or {{ id | file_url }} in view.html",
        );
    }
    if kind == Kind::Job && session {
        d.fix("E015", &file, "a job has no session", "remove `session` from [effects]: a job has no caller to sign in or out");
    }
    if kind == Kind::Page && password {
        d.fix(
            "E040",
            &file,
            "a page may not declare the password effect: a page is a GET, and what a GET is given ends up in addresses, logs and browser history",
            "take the password in an action (a POST) and remove password = true from this page",
        );
    }
    let ttl_only_cache = matches!(
        t.get("cache"),
        Some(Value::Table(ct)) if ct.get("watch") == Some(&Value::Boolean(false)) && ct.get("until").is_some()
    );
    if kind == Kind::Page && !http.is_empty() {
        if !is_json {
            d.fix(
                "E040",
                &file,
                "a page may not declare the http effect: HTML pages must be cheap to render, and live pages render again for every change",
                "set `format = \"json\"` for a read-only API/proxy GET endpoint (without `live`; TTL-only `cache = { until = \"hour\", watch = false }` is allowed), or make the request in an action/job and store what an HTML page needs in a table",
            );
        } else if is_live || (has_cache && !ttl_only_cache) {
            d.fix(
                "E040",
                &file,
                "a JSON page with `[effects] http` cannot declare `live` or table-watched `cache`",
                "remove `live`, and either remove `cache` or use TTL-only `cache = { until = \"hour\", watch = false }`",
            );
        }
    }
    if kind == Kind::Job && request_meta {
        d.fix(
            "E040",
            &file,
            "a job may not declare the request_meta effect: a job runs from the queue and has no HTTP request",
            "remove request_meta = true from this job, or pass any needed fields into the job's [input] when queueing it",
        );
    }
    if kind == Kind::Job && !cookies.is_empty() {
        d.fix(
            "E040",
            &file,
            "a job may not declare the cookies effect: a job runs from the queue and has no HTTP request",
            "remove `cookies` from this job's [effects]",
        );
    }
    // `record`: whether the calls of this script may be recorded at all.
    if t.get("record").is_some_and(|v| !v.is_bool()) {
        d.fix(
            "E081",
            &file,
            "`record` in spec.toml must be true or false",
            "record = false keeps this script's calls out of the recorded input whatever KUMI_RECORD says; record = true lets a script with [webhook] have its request's body recorded. Leave it out for the default: recorded when the server is told to",
        );
    }
    // A secret is one plain text of the script's own input.
    for f in input.iter().filter(|f| f.secret) {
        if f.ty != Ty::Text || f.list {
            d.fix(
                "E080",
                &file,
                format!("input field `{}` is marked secret, and is not a plain text", f.name),
                "`secret = true` is for a text a caller types and nobody may read again: a password, a token, a card number. Remove it from this field",
            );
        }
        if kind == Kind::Job {
            d.fix(
                "E080",
                &file,
                format!("input field `{}` of a job is marked secret", f.name),
                "a job's input is stored in the queue as it is: pass the id of what holds the secret instead, and remove `secret`",
            );
        }
    }
    let limit = str_of(&t, "limit", "spec.toml", &file, d).map(str::to_string);
    if let Some(text) = &limit {
        match kumi_rt::ratelimit::parse(text) {
            _ if kind == Kind::Job => d.fix(
                "E043",
                &file,
                "a job cannot have a limit: nobody calls it, the queue runs it",
                "remove `limit`, or put it on the script that queues the job",
            ),
            Err(why) => d.fix("E043", &file, format!("cannot read limit `{text}`: {why}"), format!("write {}", kumi_rt::ratelimit::FORMS)),
            Ok(l) if l.per == kumi_rt::ratelimit::Per::Actor && actor == ActorRule::Public => d.fix(
                "E043",
                &file,
                format!("limit `{text}` counts per actor, but this script is public: its callers need not be signed in"),
                format!("count by where the request comes from: limit = \"{}\"", text.replace("per actor", "per address")),
            ),
            Ok(l) => {
                if let kumi_rt::ratelimit::Per::Input(field) = &l.per {
                    match input.iter().find(|f| f.wire_name() == field || &f.name == field) {
                        Some(f) if !f.list && matches!(f.ty, Ty::Text | Ty::Int | Ty::Uuid) => {}
                        Some(f) => d.fix(
                            "E043",
                            &file,
                            format!("limit `{text}` counts per `input.{field}`, which is a {} (not a scalar text, int or uuid input)", f.ty.name()),
                            "count per a scalar text, int or uuid input field (for example `per input.email`), or use `per address` / `per actor`",
                        ),
                        None => {
                            let avail: Vec<&str> = input.iter().map(|f| f.name.as_str()).collect();
                            d.fix(
                                "E043",
                                &file,
                                format!("limit `{text}` names `input.{field}`, which is not an input field of this script"),
                                format!("input fields: {}", if avail.is_empty() { "none".to_string() } else { avail.join(", ") }),
                            );
                        }
                    }
                }
            }
        }
    }
    let mut limit_unless_role: Vec<String> = Vec::new();
    match t.get("limit_unless_role") {
        None => {}
        Some(_) if limit.is_none() => {
            d.fix("E043", &file, "`limit_unless_role` requires a `limit` on this script", "add `limit = \"10/second per key\"` (or remove `limit_unless_role`)")
        }
        Some(Value::String(role)) if is_ident(role) => limit_unless_role.push(role.clone()),
        Some(Value::Array(items)) if !items.is_empty() && items.iter().all(|v| v.as_str().is_some_and(is_ident)) => {
            limit_unless_role.extend(items.iter().filter_map(|v| v.as_str().map(str::to_string)));
        }
        Some(_) => d.fix(
            "E043",
            &file,
            "`limit_unless_role` must be a role name or non-empty list of role names",
            "write e.g. `limit_unless_role = \"legacy\"` or `limit_unless_role = [\"legacy\", \"internal\"]`",
        ),
    }
    let mut limit_bucket: Option<String> = None;
    match t.get("limit_bucket") {
        None => {}
        Some(_) if limit.is_none() => {
            d.fix("E043", &file, "`limit_bucket` requires a `limit` on this script", "add `limit = \"60/minute per key\"` (or remove `limit_bucket`)")
        }
        Some(Value::String(b)) if is_ident(b) => limit_bucket = Some(b.clone()),
        Some(_) => d.fix(
            "E043",
            &file,
            "`limit_bucket` must be an identifier (letters, digits, underscores)",
            "write e.g. `limit_bucket = \"api\"` so multiple scripts share one rate-limit counter per caller",
        ),
    }
    let mut headers: Vec<(String, String)> = Vec::new();
    match t.get("headers") {
        None => {}
        Some(_) if kind == Kind::Job => {
            d.fix("E047", &file, "a job has no HTTP response, so it cannot declare [headers]", "remove [headers]: only pages and actions answer HTTP requests")
        }
        Some(v) => headers = parse_headers_value(v, &file, d),
    }
    let mut frame_ancestors: Option<Vec<String>> = None;
    match t.get("frame_ancestors") {
        None => {}
        Some(_) if kind != Kind::Page => {
            d.fix(
                "E047",
                &file,
                "`frame_ancestors` is only for HTML pages (embeddable widgets)",
                "remove `frame_ancestors` from this action/job, or put it on the `kind = \"page\"` script that renders the iframe",
            );
        }
        Some(v) => {
            let raw: Option<Vec<String>> = match v {
                Value::String(s) => Some(vec![s.clone()]),
                Value::Array(arr) if !arr.is_empty() && arr.iter().all(|x| x.is_str()) => {
                    Some(arr.iter().filter_map(|x| x.as_str()).map(str::to_string).collect())
                }
                _ => None,
            };
            match raw {
                Some(list) => {
                    let mut clean = Vec::with_capacity(list.len());
                    for entry in list {
                        let s = entry.trim();
                        let ok = !s.is_empty()
                            && !s.bytes().any(|b| b <= 0x20 || b == 0x7f || b == b';' || b == b',')
                            && (s == "*"
                                || s == "'self'"
                                || s == "'none'"
                                || s == "https:"
                                || s.starts_with("https://")
                                || s.starts_with("http://localhost")
                                || s.starts_with("http://127.0.0.1"));
                        if !ok {
                            d.fix(
                                "E047",
                                &file,
                                format!("`frame_ancestors`: `{entry}` is not a valid CSP frame-ancestors source"),
                                "use \"*\", \"'self'\", \"'none'\", \"https:\", or an origin like \"https://partner.example\"",
                            );
                        } else {
                            clean.push(s.to_string());
                        }
                    }
                    if !clean.is_empty() {
                        frame_ancestors = Some(clean);
                    }
                }
                None => d.fix(
                    "E047",
                    &file,
                    "`frame_ancestors` must be a string or a non-empty list of CSP sources",
                    "for example: frame_ancestors = \"*\" or frame_ancestors = [\"'self'\", \"https://partner.example\"]",
                ),
            }
        }
    }
    let sandbox = bool_of(&t, "sandbox", "spec.toml", &file, d);
    if sandbox {
        if kind != Kind::Page {
            d.fix(
                "E047",
                &file,
                "`sandbox = true` is only for HTML pages",
                "remove `sandbox`, or put it on the `kind = \"page\"` script that renders the framed document",
            );
        }
        if t.contains_key("live") || t.contains_key("watch") {
            d.fix(
                "E047",
                &file,
                "a sandboxed page cannot be live: it has no origin and no network to be updated over",
                "remove `live` and `watch`, and make the page around the iframe live instead",
            );
        }
        // Whoever writes the policy by hand keeps the seal: without `sandbox` the document
        // runs as the app, and with `allow-same-origin` it can take the sandbox off itself.
        if let Some((_, csp)) = headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("content-security-policy")) {
            let sealed = csp.split(';').map(|part| part.trim().to_ascii_lowercase()).find(|part| part.split_ascii_whitespace().next() == Some("sandbox"));
            if sealed.is_none_or(|part| part.contains("allow-same-origin")) {
                d.fix(
                    "E047",
                    &file,
                    "the `Content-Security-Policy` in [headers] takes the seal off this `sandbox = true` page",
                    "remove that header (add sources under [security] instead), or keep `sandbox allow-scripts` in it without `allow-same-origin`",
                );
            }
        }
    }
    let read_committed = match t.get("isolation") {
        None => false,
        Some(Value::String(s)) if s == "serializable" => false,
        Some(Value::String(s)) if s == "read committed" => true,
        Some(Value::String(other)) => {
            d.fix(
                "E003",
                &file,
                format!("unknown isolation `{other}`"),
                "isolation is \"serializable\" (the default) or \"read committed\" (for high-contention PostgreSQL scripts)",
            );
            false
        }
        Some(_) => {
            d.fix("E003", &file, "`isolation` must be text", "write isolation = \"read committed\" or omit it for the default serializable isolation");
            false
        }
    };
    let jwt_skip_query = bool_of(&t, "jwt_skip_query", "", &file, d);
    if jwt_skip_query && kind == Kind::Job {
        d.fix("E003", &file, "`jwt_skip_query` applies only to HTTP pages and actions, not jobs", "remove `jwt_skip_query` from this job");
    }
    let webhook = caps::webhook(&t, kind == Kind::Action, actor == ActorRule::Public, &file, d);
    // Auto-expose secret names declared on `[effects] http` hosts and `[webhook]` via `cx.secrets`
    // so `cx.secrets.is_set("NAME")` works without duplicating the name under `[effects] secrets`.
    for h in &http {
        if let Some(sec) = &h.secret
            && !secrets.iter().any(|s| s == sec)
        {
            secrets.push(sec.clone());
        }
        for (_, sec) in &h.json_secrets {
            if !secrets.iter().any(|s| s == sec) {
                secrets.push(sec.clone());
            }
        }
    }
    if let Some(w) = &webhook
        && !w.secret.is_empty()
        && !secrets.iter().any(|s| s == &w.secret)
    {
        secrets.push(w.secret.clone());
    }
    for name in &env_vars {
        if secrets.iter().any(|s| s == name) {
            d.fix(
                "E003",
                &file,
                format!("[effects] env: `{name}` is also declared as a secret on this script"),
                "secrets cannot be read as plain text via `cx.env.get`: remove it from `[effects] env` and use `[effects] http`, `[webhook]`, or `cx.secrets.equals`/`is_set` instead",
            );
        }
    }
    // A `[webhook]` that could not be read is reported once, not again by every example.
    let has_webhook = t.contains_key("webhook");
    let schedule = str_of(&t, "schedule", "spec.toml", &file, d).map(str::to_string);
    if let Some(text) = &schedule {
        if kind != Kind::Job {
            d.fix("E022", &file, "only a job can have a schedule", "move the work into a script with kind = \"job\" and put the schedule there");
        } else if let Err(why) = kumi_rt::sched::Schedule::parse(text) {
            d.fix("E022", &file, format!("cannot read schedule `{text}`: {why}"), format!("write {}", kumi_rt::sched::FORMS));
        }
        for f in input.iter().filter(|f| kind == Kind::Job && f.required()) {
            let how = if f.list { "drop its min_items".to_string() } else { format!("make it optional ({} = \"{}?\")", f.name, f.ty.name()) };
            d.fix(
                "E022",
                &file,
                format!("a scheduled job runs with no input, but `{}` is required", f.name),
                format!("{how}, or drop the schedule and queue the job from another script"),
            );
        }
    }

    let job_retry = match t.get("retry") {
        None => None,
        Some(_) if kind != Kind::Job => {
            d.fix("E047", &file, "only a job can declare `retry`", "remove `retry`, or move the background work into a script with `kind = \"job\"`");
            None
        }
        Some(Value::Integer(n)) => {
            if !(1..=100).contains(n) {
                d.fix(
                    "E047",
                    &file,
                    format!("`retry` must be between 1 and 100 attempts (got {n})"),
                    "write e.g. `retry = 8` or `retry = { max = 8, backoff = \"2s\", max_backoff = \"15m\" }`",
                );
                None
            } else {
                Some(JobRetry { max_attempts: *n, backoff_ms: 5_000, max_backoff_ms: 3_600_000 })
            }
        }
        Some(Value::Table(rt)) => {
            known(rt, &["max", "backoff", "max_backoff"], "retry", &file, d);
            let max_attempts = match rt.get("max") {
                None => 5,
                Some(Value::Integer(n)) if (1..=100).contains(n) => *n,
                Some(_) => {
                    d.fix(
                        "E047",
                        &file,
                        "`retry.max` must be a whole number from 1 to 100",
                        "write e.g. `retry = { max = 10, backoff = \"2s\", max_backoff = \"15m\" }`",
                    );
                    5
                }
            };
            let backoff_ms = match rt.get("backoff") {
                None => 5_000,
                Some(Value::String(s)) => match parse_duration_ms(s) {
                    Some(ms) if (100..=86_400_000).contains(&ms) => ms,
                    _ => {
                        d.fix(
                            "E047",
                            &file,
                            format!("`retry.backoff` `{s}` must be a duration from 100ms to 24h"),
                            "write e.g. `backoff = \"2s\"` (units: ms, s, m, h, d)",
                        );
                        5_000
                    }
                },
                Some(_) => {
                    d.fix("E047", &file, "`retry.backoff` must be a duration string", "write e.g. `backoff = \"2s\"` (units: ms, s, m, h, d)");
                    5_000
                }
            };
            let default_max_backoff = backoff_ms.max(3_600_000);
            let max_backoff_ms = match rt.get("max_backoff") {
                None => default_max_backoff,
                Some(Value::String(s)) => match parse_duration_ms(s) {
                    Some(ms) if ms >= backoff_ms && ms <= 7 * 86_400_000 => ms,
                    Some(ms) if ms < backoff_ms => {
                        d.fix(
                            "E047",
                            &file,
                            format!("`retry.max_backoff` (`{s}`) cannot be shorter than `retry.backoff`"),
                            "set `max_backoff` to at least `backoff`, e.g. `max_backoff = \"15m\"`",
                        );
                        backoff_ms
                    }
                    _ => {
                        d.fix(
                            "E047",
                            &file,
                            format!("`retry.max_backoff` `{s}` must be a duration up to 7d"),
                            "write e.g. `max_backoff = \"15m\"` (units: ms, s, m, h, d)",
                        );
                        default_max_backoff
                    }
                },
                Some(_) => {
                    d.fix("E047", &file, "`retry.max_backoff` must be a duration string", "write e.g. `max_backoff = \"15m\"` (units: ms, s, m, h, d)");
                    default_max_backoff
                }
            };
            Some(JobRetry { max_attempts, backoff_ms, max_backoff_ms })
        }
        Some(_) => {
            d.fix(
                "E047",
                &file,
                "`retry` must be an integer or a table",
                "write `retry = 8` or `retry = { max = 8, backoff = \"2s\", max_backoff = \"15m\" }`",
            );
            None
        }
    };

    let job_timeout_secs = match t.get("timeout") {
        None => None,
        Some(Value::String(s)) => {
            let max_ms = if kind == Kind::Job { 3_600_000 } else { 600_000 };
            let range_label = if kind == Kind::Job { "1s to 1h" } else { "1s to 10m" };
            match parse_duration_ms(s) {
                Some(ms) if (1_000..=max_ms).contains(&ms) && ms % 1_000 == 0 => Some((ms / 1_000) as u64),
                _ => {
                    d.fix(
                        "E047",
                        &file,
                        format!("`timeout` `{s}` must be a whole-second duration from {range_label}"),
                        "write e.g. `timeout = \"90s\"` or `timeout = \"5m\"`",
                    );
                    None
                }
            }
        }
        Some(_) => {
            d.fix("E047", &file, "`timeout` must be a duration string", "write e.g. `timeout = \"90s\"` or `timeout = \"5m\"`");
            None
        }
    };

    let job_concurrency = match t.get("concurrency") {
        None => None,
        Some(_) if kind != Kind::Job => {
            d.fix("E047", &file, "only a job can declare `concurrency`", "remove `concurrency`, or move the work into a `kind = \"job\"` script");
            None
        }
        Some(Value::Integer(n)) => {
            if !(1..=1_000).contains(n) {
                d.fix(
                    "E047",
                    &file,
                    format!("`concurrency` must be between 1 and 1000 (got {n})"),
                    "write `concurrency = 2` or `concurrency = { key = \"input.team_id\", limit = 2 }`",
                );
                None
            } else {
                Some(JobConcurrency { key_field: None, limit: *n })
            }
        }
        Some(Value::Table(ct)) => {
            known(ct, &["key", "limit"], "concurrency", &file, d);
            let limit = match ct.get("limit") {
                Some(Value::Integer(n)) if (1..=1_000).contains(n) => Some(*n),
                _ => {
                    d.fix(
                        "E047",
                        &file,
                        "`concurrency.limit` must be a whole number from 1 to 1000",
                        "write e.g. `concurrency = { key = \"input.team_id\", limit = 2 }`",
                    );
                    None
                }
            };
            let key_field = match ct.get("key") {
                None => None,
                Some(Value::String(k)) => {
                    if let Some(fname) = k.strip_prefix("input.") {
                        match input.iter().find(|f| f.name == fname) {
                            Some(f) if !f.list && !matches!(f.ty, Ty::File | Ty::Nested) => Some(fname.to_string()),
                            Some(_) => {
                                d.fix(
                                    "E047",
                                    &file,
                                    format!("`concurrency.key` `{k}` must name a scalar input field (not a list, object, or file)"),
                                    "pick a scalar input field like `int`, `text`, or `uuid`",
                                );
                                None
                            }
                            None => {
                                d.fix(
                                    "E047",
                                    &file,
                                    format!("`concurrency.key` references `{fname}`, which is not in [input]"),
                                    "name a field declared in [input], e.g. `key = \"input.team_id\"`",
                                );
                                None
                            }
                        }
                    } else {
                        d.fix(
                            "E047",
                            &file,
                            format!("`concurrency.key` `{k}` must start with `input.`"),
                            "write `key = \"input.<field>\"` referencing a scalar field in [input]",
                        );
                        None
                    }
                }
                Some(_) => {
                    d.fix("E047", &file, "`concurrency.key` must be a string", "write `key = \"input.<field>\"`");
                    None
                }
            };
            limit.map(|l| JobConcurrency { key_field, limit: l })
        }
        Some(_) => {
            d.fix(
                "E047",
                &file,
                "`concurrency` must be an integer or a table",
                "write `concurrency = 2` or `concurrency = { key = \"input.team_id\", limit = 2 }`",
            );
            None
        }
    };

    let mut steps: Vec<String> = Vec::new();
    match t.get("steps") {
        None => {}
        Some(_) if kind != Kind::Job => {
            d.fix("E047", &file, "only a job can declare `steps`", "remove `steps`, or move the work into a `kind = \"job\"` script");
        }
        Some(Value::Array(list)) => {
            if list.is_empty() || list.len() > 32 {
                d.fix("E047", &file, "`steps` must list between 1 and 32 step names", "write e.g. `steps = [\"fetch\", \"enrich\", \"finalize\"]`");
            }
            let mut seen = BTreeSet::new();
            for item in list {
                match item.as_str() {
                    Some(name) if is_ident(name) => {
                        if !seen.insert(name.to_string()) {
                            d.fix("E047", &file, format!("duplicate step `{name}` in `steps`"), "each step name in `steps` must be unique");
                        } else {
                            steps.push(name.to_string());
                        }
                    }
                    _ => d.fix(
                        "E047",
                        &file,
                        "every entry in `steps` must be a snake_case identifier string",
                        "write e.g. `steps = [\"fetch\", \"enrich\", \"finalize\"]`",
                    ),
                }
            }
        }
        Some(_) => {
            d.fix("E047", &file, "`steps` must be a list of step names", "write e.g. `steps = [\"fetch\", \"enrich\", \"finalize\"]`");
        }
    }

    // Optional script-level defaults inherited by every `[[example]]` in this spec.
    let mut default_ex_seed: Option<String> = None;
    let mut default_ex_fixtures: Vec<String> = Vec::new();
    let mut default_ex_actor: Option<ExampleActor> = None;
    let mut default_ex_anonymous = false;
    let mut default_ex_now: Option<i64> = None;
    let mut default_ex_secrets: BTreeMap<String, String> = BTreeMap::new();
    let example_env_allowed = |name: &str| {
        env_vars.iter().any(|declared| declared == name) || http.iter().any(|h| h.host.strip_prefix(kumi_rt::outbound::HOST_LIST_PREFIX) == Some(name))
    };
    let mut default_ex_env: BTreeMap<String, String> = BTreeMap::new();
    if let Some(v) = t.get("examples") {
        match v {
            Value::Table(dt) => {
                known(dt, &["seed", "fixtures", "actor", "anonymous", "now", "secrets", "env"], "[examples]", &file, d);
                default_ex_anonymous = bool_of(dt, "anonymous", "[examples]", &file, d);
                default_ex_seed = str_of(dt, "seed", "[examples]", &file, d).map(str::to_string);
                default_ex_fixtures = strings_of(dt, "fixtures", "[examples]", &file, d);
                default_ex_now = now_of(dt, "[examples]", &file, d);
                default_ex_actor = match dt.get("actor") {
                    None => None,
                    Some(Value::Table(a)) => {
                        known(a, &["id", "sub", "role", "key_id"], "[examples] actor", &file, d);
                        let id = int_of(a, "id", "[examples]", &file, d);
                        let sub = str_of(a, "sub", "[examples]", &file, d).map(str::to_string);
                        if id.is_some() && sub.is_some() {
                            d.fix(
                                "E013",
                                &file,
                                "[examples]: actor cannot set both `id` and `sub`",
                                "set either `id = 7` (integer actor) or `sub = \"...\"` (UUID/text subject)",
                            );
                        }
                        if let Some(s) = &sub
                            && !kumi_rt::run::sub_ok(s)
                        {
                            d.fix(
                                "E013",
                                &file,
                                "[examples]: actor `sub` must be non-empty text (<= 256 bytes, no `;` or control chars)",
                                "write e.g. `sub = \"550e8400-e29b-41d4-a716-446655440000\"`",
                            );
                        }
                        Some(ExampleActor {
                            id,
                            sub,
                            role: str_of(a, "role", "[examples]", &file, d).map(str::to_string),
                            key_id: key_id_of(a, "[examples]", &file, d),
                        })
                    }
                    Some(_) => {
                        d.fix("E013", &file, "[examples]: actor must be a table", "for example: actor = { id = 7, role = \"user\" }");
                        None
                    }
                };
                if default_ex_anonymous && default_ex_actor.is_some() {
                    d.fix(
                        "E013",
                        &file,
                        "[examples]: `anonymous = true` and `actor` say two different things about the caller",
                        "keep the one most examples need, and write the other in the examples that differ",
                    );
                }
                match dt.get("secrets") {
                    None => {}
                    Some(_) if secrets.is_empty() => {
                        d.fix(
                            "E013",
                            &file,
                            "[examples]: `secrets` is for a script that declares `secrets = [...]` under [effects], and this one does not",
                            "add `secrets = [\"MY_SECRET\"]` under [effects], or remove `secrets` from [examples]",
                        );
                    }
                    Some(Value::Table(dt_sec)) => {
                        for (k, v) in dt_sec {
                            if !secrets.iter().any(|declared| declared == k) {
                                d.fix(
                                    "E013",
                                    &file,
                                    format!("[examples]: secret `{k}` is not declared under [effects] secrets"),
                                    format!("add `{k}` to `[effects] secrets`, or use one of: {}", secrets.join(", ")),
                                );
                            }
                            match v.as_str() {
                                Some(val) => {
                                    default_ex_secrets.insert(k.clone(), val.to_string());
                                }
                                None => d.fix(
                                    "E013",
                                    &file,
                                    format!("[examples]: secret `{k}` must be a string"),
                                    format!("write `secrets = {{ {k} = \"test-value\" }}`"),
                                ),
                            }
                        }
                    }
                    Some(_) => {
                        d.fix("E013", &file, "[examples]: `secrets` must be a table", "for example: secrets = { API_KEY = \"test-key\" }");
                    }
                }
                match dt.get("env") {
                    None => {}
                    Some(_) if env_vars.is_empty() => {
                        d.fix(
                            "E013",
                            &file,
                            "[examples]: `env` is for a script that declares `env = [...]` under [effects], and this one does not",
                            "add `env = [\"MY_CLIENT_ID\"]` under [effects], or remove `env` from [examples]",
                        );
                    }
                    Some(Value::Table(dt_env)) => {
                        for (k, v) in dt_env {
                            if !example_env_allowed(k) {
                                d.fix(
                                    "E013",
                                    &file,
                                    format!("[examples]: env var `{k}` is not declared under [effects] env"),
                                    format!("add `{k}` to `[effects] env`, or use one of: {}", env_vars.join(", ")),
                                );
                            }
                            match v.as_str() {
                                Some(val) => {
                                    default_ex_env.insert(k.clone(), val.to_string());
                                }
                                None => d.fix(
                                    "E013",
                                    &file,
                                    format!("[examples]: env var `{k}` must be a string"),
                                    format!("write `env = {{ {k} = \"test-value\" }}`"),
                                ),
                            }
                        }
                    }
                    Some(_) => {
                        d.fix("E013", &file, "[examples]: `env` must be a table", "for example: env = { SITE_URL = \"https://example.com\" }");
                    }
                }
            }
            _ => {
                d.fix("E013", &file, "`examples` must be a table", "write [examples] with default seed, fixtures, actor, now or env for all [[example]] blocks")
            }
        }
    }

    let script_is_public = actor == ActorRule::Public;
    let mut examples = Vec::new();
    match t.get("example") {
        Some(Value::Array(list)) => {
            for item in list {
                let Value::Table(et) = item else { continue };
                known(
                    et,
                    &[
                        "name",
                        "seed",
                        "actor",
                        "anonymous",
                        "now",
                        "input",
                        "nulls",
                        "ok",
                        "err",
                        "err_detail",
                        "mails",
                        "jobs",
                        "db",
                        "html_contains",
                        "html_lacks",
                        "absent",
                        "mail_contains",
                        "mail_lacks",
                        "mail",
                        "cache_hit",
                        "session",
                        "fixtures",
                        "http",
                        "http_sent",
                        "http_contains",
                        "http_lacks",
                        "pushes",
                        "signed",
                        "payload",
                        "file_name",
                        "file_type",
                        "file_text_contains",
                        "file_text_lacks",
                        "file_bytes",
                        "file_kept",
                        "meta",
                        "secrets",
                        "env",
                        "headers_contain",
                        "api_key",
                        "auth_refused",
                        "json_contains",
                        "json_lacks",
                        "jobs_queued",
                        "signed_at",
                        "status",
                        "step",
                        "next_step",
                        "attempt",
                        "cookies",
                        "cookies_set",
                        "cookies_cleared",
                    ],
                    "[[example]]",
                    &file,
                    d,
                );
                let ename = str_of(et, "name", "[[example]]", &file, d).unwrap_or("").to_string();
                if ename.is_empty() {
                    d.fix("E013", &file, "an [[example]] has no name", "add name = \"what this case shows\"");
                }
                let ctx = format!("example `{ename}`");
                let actor = match et.get("actor") {
                    None => None,
                    Some(Value::Table(a)) => {
                        known(a, &["id", "sub", "role", "key_id"], &format!("{ctx} actor"), &file, d);
                        let id = int_of(a, "id", &ctx, &file, d);
                        let sub = str_of(a, "sub", &ctx, &file, d).map(str::to_string);
                        if id.is_some() && sub.is_some() {
                            d.fix(
                                "E013",
                                &file,
                                format!("{ctx}: actor cannot set both `id` and `sub`"),
                                "set either `id = 7` (integer actor) or `sub = \"...\"` (UUID/text subject)",
                            );
                        }
                        if let Some(s) = &sub
                            && !kumi_rt::run::sub_ok(s)
                        {
                            d.fix(
                                "E013",
                                &file,
                                format!("{ctx}: actor `sub` must be non-empty text (<= 256 bytes, no `;` or control chars)"),
                                "write e.g. `sub = \"550e8400-e29b-41d4-a716-446655440000\"`",
                            );
                        }
                        Some(ExampleActor { id, sub, role: str_of(a, "role", &ctx, &file, d).map(str::to_string), key_id: key_id_of(a, &ctx, &file, d) })
                    }
                    Some(_) => {
                        d.fix(
                            "E013",
                            &file,
                            format!("{ctx}: actor must be a table"),
                            "for example: actor = { id = 7, role = \"admin\" } or actor = { sub = \"550e8400-...\", role = \"admin\" }; a field left out keeps its default",
                        );
                        None
                    }
                };
                let input_t = match et.get("input") {
                    Some(Value::Table(i)) => i.clone(),
                    None => Table::new(),
                    Some(_) => {
                        d.fix(
                            "E013",
                            &file,
                            format!("{ctx}: input must be a table"),
                            "write the example's input as a table: `input = { name = \"Ada\", n = 3 }`",
                        );
                        Table::new()
                    }
                };
                // `payload`: the body a webhook's sender posts, as text. The example's input is then
                // what the script's parser reads out of it, with any `input = { ... }` fields (such
                // as route parameters or query params) merged on top, as for a live request.
                let payload = match et.get("payload") {
                    None => None,
                    Some(_) if !has_webhook => {
                        d.fix(
                            "E013",
                            &file,
                            format!("{ctx}: `payload` is for a script with [webhook], and this one has none"),
                            "write the example's input as a table (`input = { ... }`), or say how the script's requests are signed: [webhook] with secret and scheme",
                        );
                        None
                    }
                    Some(Value::String(text)) => match kumi_rt::json::parse(text) {
                        Ok(kumi_rt::json::Json::Obj(pairs)) => {
                            for k in input_t.keys() {
                                let is_path_param = path.iter().any(|seg| matches!(seg, Seg::Param(p) if p == k));
                                let wire = input.iter().find(|f| &f.name == k).map_or(k.as_str(), Field::wire_name);
                                if !is_path_param && pairs.iter().any(|(pk, _)| pk == wire) {
                                    d.fix(
                                        "E013",
                                        &file,
                                        format!("{ctx}: `{k}` appears in both `input` and `payload`"),
                                        "keep body fields in `payload`, and use `input` alongside `payload` only for route parameters or query fields",
                                    );
                                }
                            }
                            Some(text.clone())
                        }
                        _ => {
                            d.fix(
                                "E013",
                                &file,
                                format!("{ctx}: `payload` must be the text of a JSON object"),
                                "write the body the sender posts between single quotes: payload = '{\"id\": \"evt_1\", \"type\": \"invoice.paid\", \"data\": {\"object\": {\"customer\": \"cus_1\"}}}'",
                            );
                            None
                        }
                    },
                    Some(_) => {
                        d.fix(
                            "E013",
                            &file,
                            format!("{ctx}: `payload` must be the text of a JSON object"),
                            "write the body the sender posts between single quotes: payload = '{\"id\": \"evt_1\", \"type\": \"invoice.paid\", \"data\": {\"object\": {\"customer\": \"cus_1\"}}}'",
                        );
                        None
                    }
                };
                // An example that expects `invalid` may leave a required input out or give a value
                // of another type, to show what the caller is told: it is sent as written.
                let shows_invalid = et.get("err").and_then(|v| v.as_str()) == Some("invalid");
                for (k, v) in &input_t {
                    match input.iter().find(|f| &f.name == k) {
                        None if bad_inputs.contains(k) => {}
                        None => {
                            let names: Vec<&str> = input.iter().map(|f| f.name.as_str()).collect();
                            d.fix("E013", &file, format!("{ctx}: `{k}` is not an input field"), format!("input fields: {}", names.join(", ")));
                        }
                        Some(f) => {
                            // A key the type does not have is a slip of the pen: a server
                            // would pass over it, and the example would show something else
                            // than it says.
                            if let Some(ty) = &f.obj {
                                stray_keys(&types, ty, v, k, &ctx, &file, d);
                            }
                            let fits = |v: &Value| example_fits(f.ty, v);
                            match v {
                                Value::Array(items) if f.list && (items.iter().all(fits) || shows_invalid) => {}
                                Value::Integer(_) | Value::Float(_) | Value::String(_) | Value::Boolean(_) if f.list && shows_invalid => {}
                                _ if f.list => d.fix(
                                    "E013",
                                    &file,
                                    format!("{ctx}: input `{k}` must be a list of {}", f.ty.name()),
                                    format!(
                                        "for example: {k} = [{}]; or, to show what a caller who sends another type is told, expect err = \"invalid\"",
                                        if f.ty == Ty::Int { "1, 2" } else { "\"a\", \"b\"" }
                                    ),
                                ),
                                // An example that expects `invalid` may give a value of another
                                // type: it is sent as written, and the parser refuses it.
                                Value::Integer(_) | Value::Float(_) | Value::String(_) | Value::Boolean(_) if !fits(v) && shows_invalid => {}
                                v if !fits(v) => d.fix(
                                    "E013",
                                    &file,
                                    format!("{ctx}: input `{k}` must be {}", f.ty.name()),
                                    format!("write {}; or, to show what a caller who sends another type is told, expect err = \"invalid\"", example_form(f.ty)),
                                ),
                                _ => {}
                            }
                        }
                    }
                }
                // An example may leave a required input out to show what the script answers
                // then, which is always `invalid`.
                let nulls = strings_of(et, "nulls", &ctx, &file, d);
                if !nulls.is_empty() && payload.is_some() {
                    d.fix(
                        "E013",
                        &file,
                        format!("{ctx}: an example has `nulls` or `payload`, not both"),
                        "put explicit nulls directly in `payload`, or use `input` + `nulls`",
                    );
                }
                for k in &nulls {
                    if input_t.contains_key(k) {
                        d.fix(
                            "E013",
                            &file,
                            format!("{ctx}: `{k}` appears in both `input` and `nulls`"),
                            format!("remove `{k}` from `input` when listing it in `nulls`"),
                        );
                    } else if !bad_inputs.contains(k) && !input.iter().any(|f| &f.name == k) {
                        let names: Vec<&str> = input.iter().map(|f| f.name.as_str()).collect();
                        d.fix("E013", &file, format!("{ctx}: `nulls` names `{k}`, which is not an input field"), format!("input fields: {}", names.join(", ")));
                    }
                }
                for f in &input {
                    if !f.optional && !f.list && f.ty != Ty::Bool && !input_t.contains_key(&f.name) && !shows_invalid && payload.is_none() {
                        d.fix(
                            "E013",
                            &file,
                            format!("{ctx}: required input `{}` is missing", f.name),
                            format!("add {} to the example's input; or, to show what a caller who leaves it out is told, expect err = \"invalid\"", f.name),
                        );
                    }
                }
                let ok = match et.get("ok") {
                    Some(Value::Table(o)) => Some(o.clone()),
                    None => None,
                    Some(_) => {
                        d.fix("E013", &file, format!("{ctx}: ok must be a table"), "for example: ok = { status = \"sent\" }, or ok = {} to accept any success");
                        None
                    }
                };
                if let Some(o) = &ok {
                    for (k, v) in o {
                        match output.iter().find(|f| &f.name == k) {
                            None => {
                                let names: Vec<&str> = output.iter().map(|f| f.name.as_str()).collect();
                                d.fix("E013", &file, format!("{ctx}: `{k}` is not an output field"), format!("output fields: {}", names.join(", ")));
                            }
                            Some(OutField { ty: OutTy::Obj(ty, _) | OutTy::Objs(ty), .. }) => stray_keys(&types, ty, v, k, &ctx, &file, d),
                            Some(_) => {}
                        }
                    }
                }
                let err = str_of(et, "err", &ctx, &file, d).map(str::to_string);
                if let Some(e) = &err {
                    // `internal` is what a caller is told when a statement fails: an example
                    // may expect it, to show that nothing the call did before was kept.
                    let auto = ["invalid", "unauthorized", "forbidden", "internal"];
                    let is_redirect = kind != Kind::Job && e == "redirect";
                    if !errors.iter().any(|(n, _)| n == e) && !auto.contains(&e.as_str()) && !is_redirect {
                        let names: Vec<&str> = errors.iter().map(|(n, _)| n.as_str()).collect();
                        d.fix(
                            "E013",
                            &file,
                            format!("{ctx}: expects error `{e}`, which the spec does not declare"),
                            format!("declared errors: {}; built in: invalid, unauthorized, forbidden, internal (a statement failed)", names.join(", ")),
                        );
                    }
                }
                if ok.is_some() == err.is_some() {
                    d.fix(
                        "E013",
                        &file,
                        format!("{ctx}: needs exactly one of `ok` or `err`"),
                        "ok = { field = value } for a success, err = \"name\" for a declared error",
                    );
                }
                let mut db = Vec::new();
                let mut db_rows = Vec::new();
                let mut db_opens = Vec::new();
                if let Some(Value::Array(list)) = et.get("db") {
                    for c in list {
                        match c {
                            Value::Table(ct)
                                if ct.len() == 2
                                    && ct.get("sql").is_some_and(|s| s.is_str())
                                    && ct.get("is").is_some_and(|v| v.is_integer() || v.as_float().is_some_and(f64::is_finite) || v.is_str() || v.is_bool()) =>
                            {
                                db.push((ct["sql"].as_str().unwrap().to_string(), ct["is"].clone()));
                            }
                            Value::Table(ct) if ct.len() == 2 && ct.get("sql").is_some_and(|s| s.is_str()) && ct.get("rows").is_some_and(|v| v.as_integer().is_some_and(|n| n >= 0)) => {
                                db_rows.push((ct["sql"].as_str().unwrap().to_string(), ct["rows"].as_integer().unwrap_or(0)));
                            }
                            Value::Table(ct) if ct.len() == 2 && ct.get("sql").is_some_and(|s| s.is_str()) && ct.get("opens").is_some_and(|v| v.is_str()) => {
                                db_opens.push((ct["sql"].as_str().unwrap().to_string(), ct["opens"].as_str().unwrap().to_string()));
                            }
                            _ => d.fix(
                                "E013",
                                &file,
                                format!("{ctx}: each db check needs `sql` (text) and one of `is` (a whole number, text, or true/false), `rows` (row count), or `opens` (plaintext of a sealed enc:v1: column)"),
                                "for example: db = [{ sql = \"SELECT status FROM invoices WHERE id = 1\", is = \"sent\" }, { sql = \"SELECT token_enc FROM accounts WHERE id = 1\", opens = \"tok_live_1\" }]",
                            ),
                        }
                    }
                }
                let mut pushes = Vec::new();
                match et.get("pushes") {
                    None => {}
                    Some(Value::Array(list)) => {
                        for p in list {
                            let entry = match p {
                                Value::Table(pt) if pt.get("page").is_some_and(|v| v.is_str()) && pt.get("input").is_none_or(|v| v.is_table()) => {
                                    known(pt, &["page", "input", "actor", "not"], &format!("{ctx} pushes"), &file, d);
                                    let (actor_id, actor_sub) = match pt.get("actor") {
                                        Some(Value::Table(a)) => {
                                            known(a, &["id", "sub"], &format!("{ctx} pushes actor"), &file, d);
                                            (int_of(a, "id", &ctx, &file, d), str_of(a, "sub", &ctx, &file, d).map(str::to_string))
                                        }
                                        _ => (None, None),
                                    };
                                    Some(Push {
                                        page: pt["page"].as_str().unwrap().to_string(),
                                        input: pt.get("input").and_then(|v| v.as_table()).cloned().unwrap_or_default(),
                                        actor_id,
                                        actor_sub,
                                        not: bool_of(pt, "not", &ctx, &file, d),
                                    })
                                }
                                _ => None,
                            };
                            match entry {
                                Some(e) => pushes.push(e),
                                None => d.fix(
                                    "E013",
                                    &file,
                                    format!("{ctx}: each entry of `pushes` names a live page (`page`, text) and the `input` it is open with (a table)"),
                                    "for example: pushes = [{ page = \"boards/show\", input = { id = 1 } }, { page = \"boards/show\", input = { id = 2 }, not = true }]",
                                ),
                            }
                        }
                    }
                    Some(_) => d.fix(
                        "E013",
                        &file,
                        format!("{ctx}: `pushes` must be a list"),
                        "for example: pushes = [{ page = \"boards/show\", input = { id = 1 } }]; pushes = [] says the call pushes nothing",
                    ),
                }
                let pushes_nothing = matches!(et.get("pushes"), Some(Value::Array(list)) if list.is_empty());
                if pushes_nothing {
                    // The empty list is a statement of its own: no live page is pushed.
                    pushes.push(Push { page: String::new(), input: Table::new(), actor_id: None, actor_sub: None, not: true });
                }
                let absent = strings_of(et, "absent", &ctx, &file, d);
                for k in &absent {
                    match output.iter().find(|f| &f.name == k) {
                        Some(f) if matches!(f.ty, OutTy::Scalar(_, true) | OutTy::OptRow(_)) => {}
                        Some(_) => d.fix(
                            "E013",
                            &file,
                            format!("{ctx}: `absent` names `{k}`, which is always present"),
                            "`absent` lists optional output fields (\"text?\", \"int?\", \"row?:<query>\") that this call must leave out",
                        ),
                        None => {
                            let names: Vec<&str> =
                                output.iter().filter(|f| matches!(f.ty, OutTy::Scalar(_, true) | OutTy::OptRow(_))).map(|f| f.name.as_str()).collect();
                            d.fix(
                                "E013",
                                &file,
                                format!("{ctx}: `absent` names `{k}`, which is not an output field"),
                                format!("optional output fields: {}", names.join(", ")),
                            );
                        }
                    }
                }
                // `signed`: only where requests are signed, and a wrongly signed one is refused.
                let signed = match et.get("signed") {
                    None => true,
                    Some(_) if !has_webhook => {
                        d.fix(
                            "E013",
                            &file,
                            format!("{ctx}: `signed` is for a script with [webhook], and this one has none"),
                            "remove the key, or say how the script's requests are signed: [webhook] with secret and scheme",
                        );
                        true
                    }
                    Some(Value::Boolean(false)) => {
                        if err.as_deref() != Some("unauthorized") {
                            d.fix(
                                "E013",
                                &file,
                                format!(
                                    "{ctx}: a request with a wrong signature is refused before the script runs, so the example cannot expect anything else"
                                ),
                                "write err = \"unauthorized\" in this example (and nothing under ok)",
                            );
                        }
                        false
                    }
                    Some(Value::Boolean(true)) => true,
                    Some(_) => {
                        d.fix(
                            "E013",
                            &file,
                            format!("{ctx}: `signed` must be true or false"),
                            "write signed = false for a request with a wrong signature; rightly signed is the default",
                        );
                        true
                    }
                };
                let signed_at = match et.get("signed_at") {
                    None => None,
                    Some(_) if !has_webhook => {
                        d.fix(
                            "E013",
                            &file,
                            format!("{ctx}: `signed_at` is for a script with [webhook], and this one has none"),
                            "remove `signed_at`, or declare [webhook] on this script",
                        );
                        None
                    }
                    Some(Value::Integer(ts)) => Some(*ts),
                    Some(_) => {
                        d.fix(
                            "E013",
                            &file,
                            format!("{ctx}: `signed_at` must be a Unix timestamp in seconds (whole number)"),
                            "for example: signed_at = 1700000000 (seconds, compared against `now` ms / 1000)",
                        );
                        None
                    }
                };
                let meta = match et.get("meta") {
                    None => None,
                    Some(_) if !request_meta => {
                        d.fix(
                            "E013",
                            &file,
                            format!("{ctx}: `meta` is for a script that declares `request_meta = true` under [effects], and this one does not"),
                            "add request_meta = true under [effects], or remove `meta`",
                        );
                        None
                    }
                    Some(Value::Table(mt)) => {
                        known(
                            mt,
                            &["user_agent", "referer", "origin", "ip_hash", "client_ip", "dnt", "sec_gpc", "accept_language"],
                            &format!("{ctx} meta"),
                            &file,
                            d,
                        );
                        let client_ip = str_of(mt, "client_ip", &ctx, &file, d).unwrap_or("").to_string();
                        if !client_ip.is_empty() && !request_meta_ip {
                            d.fix(
                                "E013",
                                &file,
                                format!("{ctx}: `meta.client_ip` requires `request_meta = {{ client_ip = true }}` under [effects]"),
                                "change `request_meta = true` to `request_meta = { client_ip = true }` under [effects], or remove `client_ip` from `meta`",
                            );
                        }
                        Some(kumi_rt::run::RequestMeta {
                            user_agent: str_of(mt, "user_agent", &ctx, &file, d).unwrap_or("").to_string(),
                            referer: str_of(mt, "referer", &ctx, &file, d).unwrap_or("").to_string(),
                            origin: str_of(mt, "origin", &ctx, &file, d).unwrap_or("").to_string(),
                            ip_hash: str_of(mt, "ip_hash", &ctx, &file, d).unwrap_or("").to_string(),
                            client_ip,
                            dnt: bool_of(mt, "dnt", &ctx, &file, d),
                            sec_gpc: bool_of(mt, "sec_gpc", &ctx, &file, d),
                            accept_language: str_of(mt, "accept_language", &ctx, &file, d).unwrap_or("").to_string(),
                        })
                    }
                    Some(_) => {
                        d.fix(
                            "E013",
                            &file,
                            format!("{ctx}: `meta` must be a table"),
                            "for example: meta = { user_agent = \"Mozilla/5.0\", referer = \"https://example.com\", ip_hash = \"abc123\" }",
                        );
                        None
                    }
                };
                let mut ex_secrets = default_ex_secrets.clone();
                match et.get("secrets") {
                    None => {}
                    Some(_) if secrets.is_empty() => {
                        d.fix(
                            "E013",
                            &file,
                            format!("{ctx}: `secrets` is for a script that declares `secrets = [...]` under [effects], and this one does not"),
                            "add `secrets = [\"MY_SECRET\"]` under [effects], or remove `secrets` from this example",
                        );
                    }
                    Some(Value::Table(st)) => {
                        for (k, v) in st {
                            if !secrets.iter().any(|declared| declared == k) {
                                d.fix(
                                    "E013",
                                    &file,
                                    format!("{ctx}: secret `{k}` is not declared under [effects] secrets"),
                                    format!("add `{k}` to `[effects] secrets`, or use one of: {}", secrets.join(", ")),
                                );
                            }
                            match v.as_str() {
                                Some(val) => {
                                    ex_secrets.insert(k.clone(), val.to_string());
                                }
                                None => d.fix(
                                    "E013",
                                    &file,
                                    format!("{ctx}: secret `{k}` must be a string"),
                                    format!("write `secrets = {{ {k} = \"test-value\" }}`"),
                                ),
                            }
                        }
                    }
                    Some(_) => {
                        d.fix("E013", &file, format!("{ctx}: `secrets` must be a table"), "for example: secrets = { META_VERIFY_TOKEN = \"test-token\" }");
                    }
                }
                let mut ex_env = default_ex_env.clone();
                match et.get("env") {
                    None => {}
                    Some(_) if env_vars.is_empty() => {
                        d.fix(
                            "E013",
                            &file,
                            format!("{ctx}: `env` is for a script that declares `env = [...]` under [effects], and this one does not"),
                            "add `env = [\"MY_CLIENT_ID\"]` under [effects], or remove `env` from this example",
                        );
                    }
                    Some(Value::Table(et_env)) => {
                        for (k, v) in et_env {
                            if !example_env_allowed(k) {
                                d.fix(
                                    "E013",
                                    &file,
                                    format!("{ctx}: env var `{k}` is not declared under [effects] env"),
                                    format!("add `{k}` to `[effects] env`, or use one of: {}", env_vars.join(", ")),
                                );
                            }
                            match v.as_str() {
                                Some(val) => {
                                    ex_env.insert(k.clone(), val.to_string());
                                }
                                None => {
                                    d.fix("E013", &file, format!("{ctx}: env var `{k}` must be a string"), format!("write `env = {{ {k} = \"test-value\" }}`"))
                                }
                            }
                        }
                    }
                    Some(_) => {
                        d.fix("E013", &file, format!("{ctx}: `env` must be a table"), "for example: env = { ZOOM_CLIENT_ID = \"zoom-dev-id\" }");
                    }
                }
                let headers_contain = strings_of(et, "headers_contain", &ctx, &file, d);
                let mut mail_checks = Vec::new();
                if let Some(mv) = et.get("mail") {
                    let entries: Vec<&Table> = match mv {
                        Value::Array(items) => {
                            let mut out = Vec::with_capacity(items.len());
                            for item in items {
                                match item {
                                    Value::Table(t) => out.push(t),
                                    _ => d.fix(
                                        "E013",
                                        &file,
                                        format!("{ctx}: each entry of `mail` must be a table"),
                                        "write mail = [{ to = \"ada@example.com\", contains = [\"...\"], lacks = [\"...\"] }]",
                                    ),
                                }
                            }
                            out
                        }
                        Value::Table(t) => vec![t],
                        _ => {
                            d.fix(
                                "E013",
                                &file,
                                format!("{ctx}: `mail` must be a list of tables"),
                                "write mail = [{ to = \"ada@example.com\", contains = [\"...\"], lacks = [\"...\"] }]",
                            );
                            Vec::new()
                        }
                    };
                    for mt in entries {
                        known(mt, &["to", "subject", "contains", "lacks"], &format!("{ctx} mail"), &file, d);
                        let mc = MailCheck {
                            to: str_of(mt, "to", &ctx, &file, d).map(str::to_string),
                            subject: str_of(mt, "subject", &ctx, &file, d).map(str::to_string),
                            contains: strings_of(mt, "contains", &ctx, &file, d),
                            lacks: strings_of(mt, "lacks", &ctx, &file, d),
                        };
                        if mc.to.is_none() && mc.subject.is_none() && mc.contains.is_empty() && mc.lacks.is_empty() {
                            d.fix(
                                "E013",
                                &file,
                                format!("{ctx}: an entry in `mail` checks nothing"),
                                "set at least one of `to`, `subject`, `contains` or `lacks`",
                            );
                        } else {
                            mail_checks.push(mc);
                        }
                    }
                }
                let cache_hit = et.get("cache_hit").map(|_| bool_of(et, "cache_hit", &ctx, &file, d));
                if cache_hit.is_some() && err.is_some() {
                    d.fix(
                        "E013",
                        &file,
                        format!("{ctx}: `cache_hit` cannot be used with `err`"),
                        "use `cache_hit` on a succeeding (`ok`) example; errors are never cached",
                    );
                }
                let ex_api_key = match et.get("api_key") {
                    None => None,
                    Some(Value::Table(kt)) => {
                        known(kt, &["id", "scope"], &format!("{ctx} api_key"), &file, d);
                        let id = int_of(kt, "id", &ctx, &file, d).unwrap_or(0);
                        let scope = str_of(kt, "scope", &ctx, &file, d).unwrap_or("").to_string();
                        Some(kumi_rt::run::ApiKey { id, scope })
                    }
                    Some(_) => {
                        d.fix("E013", &file, format!("{ctx}: `api_key` must be a table"), "for example: api_key = { id = 1, scope = \"write\" }");
                        None
                    }
                };
                let json_contains = strings_of(et, "json_contains", &ctx, &file, d);
                let json_lacks = strings_of(et, "json_lacks", &ctx, &file, d);
                let mut jobs_queued = Vec::new();
                if let Some(jv) = et.get("jobs_queued") {
                    let entries: Vec<&Table> = match jv {
                        Value::Array(items) => {
                            let mut out = Vec::with_capacity(items.len());
                            for item in items {
                                match item {
                                    Value::Table(t) => out.push(t),
                                    _ => d.fix(
                                        "E013",
                                        &file,
                                        format!("{ctx}: each entry of `jobs_queued` must be a table"),
                                        "write jobs_queued = [{ script = \"mail/send\", contains = [\"...\"], key = \"...\" }]",
                                    ),
                                }
                            }
                            out
                        }
                        Value::Table(t) => vec![t],
                        _ => {
                            d.fix(
                                "E013",
                                &file,
                                format!("{ctx}: `jobs_queued` must be a list of tables"),
                                "write jobs_queued = [{ script = \"mail/send\", contains = [\"...\"], key = \"...\" }]",
                            );
                            Vec::new()
                        }
                    };
                    for jt in entries {
                        known(jt, &["script", "input", "contains", "lacks", "key"], &format!("{ctx} jobs_queued"), &file, d);
                        let input_json = match jt.get("input") {
                            None => None,
                            Some(Value::Table(it)) => Some(toml_to_json(&Value::Table(it.clone())).to_text()),
                            Some(_) => {
                                d.fix(
                                    "E013",
                                    &file,
                                    format!("{ctx}: `input` in `jobs_queued` must be a table"),
                                    "write jobs_queued = [{ script = \"mail/send\", input = { to = \"ada@example.com\" } }]",
                                );
                                None
                            }
                        };
                        let jc = JobCheck {
                            script: str_of(jt, "script", &ctx, &file, d).map(str::to_string),
                            input: input_json,
                            contains: strings_of(jt, "contains", &ctx, &file, d),
                            lacks: strings_of(jt, "lacks", &ctx, &file, d),
                            key: str_of(jt, "key", &ctx, &file, d).map(str::to_string),
                        };
                        if jc.script.is_none() && jc.input.is_none() && jc.contains.is_empty() && jc.lacks.is_empty() && jc.key.is_none() {
                            d.fix(
                                "E013",
                                &file,
                                format!("{ctx}: an entry in `jobs_queued` checks nothing"),
                                "set at least one of `script`, `input`, `contains`, `lacks` or `key`",
                            );
                        } else {
                            jobs_queued.push(jc);
                        }
                    }
                }
                let ex_auth_refused: Option<&'static str> = match et.get("auth_refused") {
                    None => None,
                    Some(Value::Boolean(false)) => None,
                    Some(Value::Boolean(true)) => Some("any"),
                    Some(Value::String(s)) if s == "api_key" => Some("api_key"),
                    Some(Value::String(s)) if s == "jwt" => Some("jwt"),
                    Some(_) => {
                        d.fix(
                            "E013",
                            &file,
                            format!("{ctx}: `auth_refused` must be true, false, \"api_key\", or \"jwt\""),
                            "write `auth_refused = true`, `auth_refused = \"api_key\"`, or `auth_refused = \"jwt\"`",
                        );
                        None
                    }
                };
                if ex_auth_refused.is_some() {
                    if kind == Kind::Job || !script_is_public {
                        d.fix(
                            "E013",
                            &file,
                            format!("{ctx}: `auth_refused` is only for `actor = \"public\"` HTTP scripts"),
                            "set `actor = \"public\"` on the script or remove `auth_refused`",
                        );
                    } else if actor.is_some() || ex_api_key.is_some() {
                        d.fix(
                            "E013",
                            &file,
                            format!("{ctx}: `auth_refused` cannot be combined with `actor` or `api_key`"),
                            "remove `actor` and `api_key` when staging a refused credential (`cx.actor` is `None`)",
                        );
                    }
                }
                let anonymous = bool_of(et, "anonymous", &ctx, &file, d)
                    || ex_auth_refused.is_some()
                    || (default_ex_anonymous && et.get("anonymous").is_none() && actor.is_none() && ex_api_key.is_none());
                let ex_seed = str_of(et, "seed", &ctx, &file, d).map(str::to_string);
                let merged_seed = match (&default_ex_seed, ex_seed) {
                    (Some(base), Some(extra)) => {
                        let sep = if base.trim_end().ends_with(';') { "\n" } else { ";\n" };
                        Some(format!("{base}{sep}{extra}"))
                    }
                    (Some(base), None) => Some(base.clone()),
                    (None, extra) => extra,
                };
                let mut merged_fixtures = default_ex_fixtures.clone();
                merged_fixtures.extend(strings_of(et, "fixtures", &ctx, &file, d));
                let merged_actor = if anonymous { actor } else { actor.or_else(|| default_ex_actor.clone()) };
                let merged_now = now_of(et, &ctx, &file, d).or(default_ex_now);
                let ex_status = match et.get("status") {
                    None => None,
                    Some(Value::Integer(n)) if matches!(n, 200 | 201 | 202 | 204) => {
                        if kind != Kind::Action || file_out.is_some() {
                            d.fix(
                                "E013",
                                &file,
                                format!("{ctx}: `status` in [[example]] is only for JSON/empty actions"),
                                "remove `status` from this example (pages always answer 200 and jobs have no HTTP status)",
                            );
                            None
                        } else if et.get("err").is_some() {
                            d.fix(
                                "E013",
                                &file,
                                format!("{ctx}: `status` in [[example]] asserts a success status and cannot be combined with `err`"),
                                "remove `status` from an error example",
                            );
                            None
                        } else if *n == 204 && !output.is_empty() {
                            d.fix(
                                "E013",
                                &file,
                                format!("{ctx}: `status = 204` is only valid when [output] is empty"),
                                "use 200, 201, or 202 when the action returns fields in [output]",
                            );
                            None
                        } else {
                            Some(*n as u16)
                        }
                    }
                    Some(_) => {
                        d.fix(
                            "E013",
                            &file,
                            format!("{ctx}: `status` in [[example]] must be 200, 201, 202, or 204"),
                            "write `status = 201` (or 200, 202, 204) to check the action's success status",
                        );
                        None
                    }
                };
                let ex_step = match et.get("step") {
                    None => None,
                    Some(_) if steps.is_empty() => {
                        d.fix(
                            "E013",
                            &file,
                            format!("{ctx}: `step` is only for a job that declares `steps = [...]`"),
                            "declare `steps = [...]` in spec.toml or remove `step` from the example",
                        );
                        None
                    }
                    Some(Value::String(s)) => {
                        if !steps.iter().any(|x| x == s) {
                            d.fix("E013", &file, format!("{ctx}: unknown step `{s}`"), format!("use one of the declared steps: {}", steps.join(", ")));
                            None
                        } else {
                            Some(s.clone())
                        }
                    }
                    Some(_) => {
                        d.fix("E013", &file, format!("{ctx}: `step` must be a step name string"), format!("use one of: {}", steps.join(", ")));
                        None
                    }
                };
                let ex_next_step = match et.get("next_step") {
                    None => None,
                    Some(_) if steps.is_empty() => {
                        d.fix(
                            "E013",
                            &file,
                            format!("{ctx}: `next_step` is only for a job that declares `steps = [...]`"),
                            "declare `steps = [...]` in spec.toml or remove `next_step` from the example",
                        );
                        None
                    }
                    Some(Value::Boolean(false)) => Some(None),
                    Some(Value::String(s)) => {
                        if !steps.iter().any(|x| x == s) {
                            d.fix(
                                "E013",
                                &file,
                                format!("{ctx}: unknown `next_step` `{s}`"),
                                format!("use one of the declared steps ({}) or `false`", steps.join(", ")),
                            );
                            None
                        } else {
                            Some(Some(s.clone()))
                        }
                    }
                    Some(_) => {
                        d.fix(
                            "E013",
                            &file,
                            format!("{ctx}: `next_step` must be a declared step name string or `false`"),
                            "write e.g. `next_step = \"enrich\"` or `next_step = false`",
                        );
                        None
                    }
                };
                let ex_attempt = match et.get("attempt") {
                    None => None,
                    Some(_) if kind != Kind::Job => {
                        d.fix("E013", &file, format!("{ctx}: `attempt` is only for `kind = \"job\"` scripts"), "remove `attempt` from this example");
                        None
                    }
                    Some(Value::Integer(n)) => {
                        let max_att = job_retry.as_ref().map_or(kumi_rt::worker::MAX_ATTEMPTS, |r| r.max_attempts);
                        if *n < 1 || *n > max_att {
                            d.fix(
                                "E013",
                                &file,
                                format!("{ctx}: `attempt` {n} is outside 1..={max_att}"),
                                format!("use an attempt number between 1 and {max_att}"),
                            );
                            None
                        } else {
                            Some(*n)
                        }
                    }
                    Some(_) => {
                        d.fix("E013", &file, format!("{ctx}: `attempt` must be a positive integer"), "write e.g. `attempt = 3`");
                        None
                    }
                };
                let ex_jobs = int_of(et, "jobs", &ctx, &file, d);
                if let Some(err_name) = &err
                    && (ex_jobs.is_some_and(|n| n > 0) || !jobs_queued.is_empty())
                    && !error_keep_jobs.contains(err_name)
                {
                    d.fix(
                        "E013",
                        &file,
                        format!("{ctx}: error `{err_name}` rolls back the call and drops queued jobs, so this example cannot expect queued jobs"),
                        format!(
                            "set `keep_jobs = true` on `[errors] {err_name} = {{ ..., keep_jobs = true }}` if `{err_name}` should commit queued jobs after rolling back table writes, or expect `jobs = 0`"
                        ),
                    );
                }
                let err_detail = match et.get("err_detail") {
                    None => None,
                    Some(_) if err.is_none() => {
                        d.fix(
                            "E013",
                            &file,
                            format!("{ctx}: `err_detail` requires `err` in the same example"),
                            "set `err = \"...\"` alongside `err_detail = \"...\"`",
                        );
                        None
                    }
                    Some(Value::String(s)) => Some(s.clone()),
                    Some(_) => {
                        d.fix("E013", &file, format!("{ctx}: `err_detail` must be a string"), "write e.g. `err_detail = \"timed out\"`");
                        None
                    }
                };
                let mut ex_cookies: Vec<(String, String)> = Vec::new();
                match et.get("cookies") {
                    None => {}
                    Some(_) if cookies.is_empty() => d.fix(
                        "E013",
                        &file,
                        format!("{ctx}: `cookies` requires `[effects] cookies = [...]`"),
                        "declare `cookies = [\"...\"]` under [effects], or remove `cookies` from the example",
                    ),
                    Some(Value::Table(ct)) => {
                        for (k, v) in ct {
                            if !cookies.iter().any(|c| c == k) {
                                d.fix(
                                    "E013",
                                    &file,
                                    format!("{ctx}: cookie `{k}` is not declared under [effects] cookies"),
                                    format!("add `{k}` to `[effects] cookies` (declared: {})", cookies.join(", ")),
                                );
                            }
                            if let Some(s) = v.as_str() {
                                ex_cookies.push((k.clone(), s.to_string()));
                            } else {
                                d.fix(
                                    "E013",
                                    &file,
                                    format!("{ctx}: cookie `{k}` value must be a string"),
                                    "write e.g. `cookies = { known_browser = \"abc\" }`",
                                );
                            }
                        }
                    }
                    Some(_) => d.fix("E013", &file, format!("{ctx}: `cookies` must be a table"), "write e.g. `cookies = { known_browser = \"abc\" }`"),
                }
                let mut ex_cookies_set: Vec<(String, String)> = Vec::new();
                match et.get("cookies_set") {
                    None => {}
                    Some(_) if kind != Kind::Action || cookies.is_empty() => d.fix(
                        "E013",
                        &file,
                        format!("{ctx}: `cookies_set` requires an action declaring `[effects] cookies = [...]`"),
                        "declare `cookies = [\"...\"]` on an action, or remove `cookies_set`",
                    ),
                    Some(Value::Table(ct)) => {
                        for (k, v) in ct {
                            if !cookies.iter().any(|c| c == k) {
                                d.fix(
                                    "E013",
                                    &file,
                                    format!("{ctx}: `cookies_set` cookie `{k}` is not declared under [effects] cookies"),
                                    format!("add `{k}` to `[effects] cookies` (declared: {})", cookies.join(", ")),
                                );
                            }
                            if let Some(s) = v.as_str() {
                                ex_cookies_set.push((k.clone(), s.to_string()));
                            } else {
                                d.fix(
                                    "E013",
                                    &file,
                                    format!("{ctx}: `cookies_set` value for `{k}` must be a string"),
                                    "write e.g. `cookies_set = { known_browser = \"abc\" }`",
                                );
                            }
                        }
                    }
                    Some(_) => d.fix("E013", &file, format!("{ctx}: `cookies_set` must be a table"), "write e.g. `cookies_set = { known_browser = \"abc\" }`"),
                }
                let ex_cookies_cleared = strings_of(et, "cookies_cleared", &ctx, &file, d);
                if !ex_cookies_cleared.is_empty() {
                    if kind != Kind::Action || cookies.is_empty() {
                        d.fix(
                            "E013",
                            &file,
                            format!("{ctx}: `cookies_cleared` requires an action declaring `[effects] cookies = [...]`"),
                            "declare `cookies = [\"...\"]` on an action, or remove `cookies_cleared`",
                        );
                    } else {
                        for k in &ex_cookies_cleared {
                            if !cookies.iter().any(|c| c == k) {
                                d.fix(
                                    "E013",
                                    &file,
                                    format!("{ctx}: `cookies_cleared` cookie `{k}` is not declared under [effects] cookies"),
                                    format!("add `{k}` to `[effects] cookies` (declared: {})", cookies.join(", ")),
                                );
                            }
                        }
                    }
                }
                examples.push(Example {
                    name: ename,
                    seed: merged_seed,
                    actor: merged_actor,
                    anonymous,
                    now: merged_now,
                    input: input_t,
                    nulls,
                    ok,
                    err,
                    err_detail,
                    mails: int_of(et, "mails", &ctx, &file, d),
                    jobs: ex_jobs,
                    db,
                    db_rows,
                    db_opens,
                    html_contains: strings_of(et, "html_contains", &ctx, &file, d),
                    html_lacks: strings_of(et, "html_lacks", &ctx, &file, d),
                    absent,
                    mail_contains: strings_of(et, "mail_contains", &ctx, &file, d),
                    mail_lacks: strings_of(et, "mail_lacks", &ctx, &file, d),
                    mail: mail_checks,
                    cache_hit,
                    session: match str_of(et, "session", &ctx, &file, d) {
                        Some(v) if ["signed_in", "signed_out", "unchanged"].contains(&v) => Some(v.to_string()),
                        Some(v) => {
                            d.fix("E013", &file, format!("{ctx}: unknown session `{v}`"), "session is \"signed_in\", \"signed_out\" or \"unchanged\"");
                            None
                        }
                        None => None,
                    },
                    fixtures: merged_fixtures,
                    http: caps::example_answers(et, &ctx, !http.is_empty(), &file, d),
                    http_sent: int_of(et, "http_sent", &ctx, &file, d),
                    http_contains: strings_of(et, "http_contains", &ctx, &file, d),
                    http_lacks: strings_of(et, "http_lacks", &ctx, &file, d),
                    signed,
                    payload,
                    pushes,
                    file: file_want(et, &ctx, file_out.as_ref(), kind == Kind::Action && t.get("form").is_some(), et.get("err").is_some(), &file, d),
                    meta,
                    secrets: ex_secrets,
                    env_vars: ex_env,
                    headers_contain,
                    api_key: ex_api_key,
                    auth_refused: ex_auth_refused,
                    json_contains,
                    json_lacks,
                    jobs_queued,
                    signed_at,
                    status: ex_status,
                    step: ex_step,
                    next_step: ex_next_step,
                    attempt: ex_attempt,
                    cookies: ex_cookies,
                    cookies_set: ex_cookies_set,
                    cookies_cleared: ex_cookies_cleared,
                });
            }
        }
        Some(_) => d.fix("E013", &file, "`example` must be a list of tables", "write each one as [[example]]"),
        None => {}
    }
    for (e, _) in &errors {
        if !examples.is_empty() && !examples.iter().any(|x| x.err.as_deref() == Some(e.as_str())) {
            d.fix(
                "E021",
                &file,
                format!("error `{e}` has no example"),
                format!(
                    "add an [[example]] that ends in it, each key on a line of its own: name = \"when {e} happens\", seed = \"...the rows that lead to it...\", input = {{ {} }}, err = \"{e}\". Or remove `{e}` from [errors] if the body never returns it",
                    input
                        .iter()
                        .filter(|f| !f.optional)
                        .map(|f| {
                            let one = match f.ty {
                                Ty::Int => "1",
                                Ty::Float => "1.5",
                                Ty::Text => "\"...\"",
                                Ty::Bool => "false",
                                Ty::Date => "\"2026-12-31\"",
                                Ty::DateTime => "\"2026-12-31T09:30:00Z\"",
                                Ty::Uuid => "\"550e8400-e29b-41d4-a716-446655440000\"",
                                Ty::Json => "'{\"k\": 1}'",
                                Ty::File => "{ name = \"a.txt\", text = \"...\" }",
                                Ty::Nested => "{ ... }",
                            };
                            if f.list { format!("{} = [{one}]", f.name) } else { format!("{} = {one}", f.name) }
                        })
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            );
        }
    }
    if examples.is_empty() {
        d.fix("E012", &file, "no examples: every script needs at least one", "add [[example]] with name, input and ok or err; examples run as tests");
    }

    let redirect = match t.get("redirect") {
        None => None,
        Some(Value::String(s)) => Some(RedirectSpec { to: s.clone(), status: 303, back: false }),
        Some(Value::Table(rt)) => {
            known(rt, &["to", "back", "status"], "redirect", &file, d);
            let to = str_of(rt, "to", "redirect", &file, d).map(str::to_string);
            let back = str_of(rt, "back", "redirect", &file, d).map(str::to_string);
            let status = match rt.get("status") {
                None => 303,
                Some(Value::Integer(n)) if matches!(*n, 301 | 302 | 303 | 307 | 308) => *n as u16,
                Some(_) => {
                    d.fix("E016", &file, "redirect `status` must be 301, 302, 303, 307 or 308", "set status to 301, 302, 303, 307 or 308 (default 303)");
                    303
                }
            };
            match (to, back) {
                (Some(_), Some(_)) => {
                    d.fix("E016", &file, "redirect table cannot set both `to` and `back`", "use either `to = \"/path\"` or `back = \"/fallback\"`");
                    None
                }
                (Some(to), None) if !to.is_empty() => Some(RedirectSpec { to, status, back: false }),
                (None, Some(fallback)) if fallback.starts_with('/') && !fallback.starts_with("//") => Some(RedirectSpec { to: fallback, status, back: true }),
                (None, Some(_)) => {
                    d.fix("E016", &file, "redirect `back` fallback must be a relative path starting with `/`", "write redirect = { back = \"/dashboard\" }");
                    None
                }
                _ => {
                    d.fix(
                        "E016",
                        &file,
                        "redirect table is missing `to` or `back`",
                        "write redirect = { to = \"/path/{id}\", status = 302 } or redirect = { back = \"/fallback\" }",
                    );
                    None
                }
            }
        }
        Some(_) => {
            d.fix(
                "E016",
                &file,
                "`redirect` must be a path/URL string or a table `{ to = \"...\", status = 302 }` or `{ back = \"/fallback\" }`",
                "write redirect = \"/path/{id}\", redirect = { to = \"{url}\", status = 302 }, or redirect = { back = \"/fallback\" }",
            );
            None
        }
    };
    if let Some(r) = &redirect {
        if kind == Kind::Job {
            d.fix(
                "E016",
                &file,
                "a job cannot have a redirect",
                "remove `redirect`: a job runs from the queue and has no HTTP caller; only pages and actions can redirect",
            );
        }
        for part in r.to.split('{').skip(1) {
            let field = part.split('}').next().unwrap_or("");
            let in_out = output.iter().any(|f| f.name == field && matches!(f.ty, OutTy::Scalar(_, false)));
            let in_in = kind == Kind::Action && input.iter().any(|f| f.name == field && !f.optional && !f.list && f.ty != Ty::File && f.ty != Ty::Nested);
            if !in_out && !in_in {
                d.fix(
                    "E016",
                    &file,
                    format!("redirect uses `{{{field}}}`, which is not a required scalar output or input field"),
                    "add it under [output] (or [input] on an action) as a required scalar field",
                );
            }
        }
    }

    let form = str_of(&t, "form", "spec.toml", &file, d).map(str::to_string);
    if form.is_some() && kind != Kind::Action {
        d.fix(
            "E031",
            &file,
            "only an action can have a `form`",
            "`form` belongs in the spec of the action a form posts to, and names the page that holds the form: form = \"<shard>/<page>\"",
        );
    }
    let form_anchor = str_of(&t, "form_anchor", "spec.toml", &file, d).map(str::to_string);
    if let Some(a) = &form_anchor {
        if form.is_none() {
            d.fix(
                "E031",
                &file,
                "`form_anchor` requires `form` on the same action",
                "add `form = \"<shard>/<page>\"` beside `form_anchor`, or remove `form_anchor`",
            );
        } else if a.is_empty() || !a.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
            d.fix(
                "E031",
                &file,
                format!("`form_anchor` `{a}` must be a plain HTML id (letters, digits, `-`, `_`, without `#`)"),
                "write e.g. `form_anchor = \"signup\"` matching `<section id=\"signup\">`",
            );
        }
    }

    let live = bool_of(&t, "live", "spec.toml", &file, d);
    let mut watch = Vec::new();
    for w in strings_of(&t, "watch", "spec.toml", &file, d) {
        let bad = |d: &mut Diags| {
            d.fix(
                "E017",
                &file,
                format!("cannot read watch `{w}`"),
                "write a table name, or `table.column = actor.id`, or `table.column = actor.sub`, or `table.column = input.<field>`",
            );
        };
        match w.split_once('=') {
            None if is_ident(w.trim()) => watch.push(Watch { table: w.trim().to_string(), key: None }),
            None => bad(d),
            Some((left, right)) => {
                let (left, right) = (left.trim(), right.trim());
                let key = if right == "actor.id" {
                    Some(WatchKey::ActorId)
                } else if right == "actor.sub" {
                    Some(WatchKey::ActorSub)
                } else {
                    right
                        .strip_prefix("input.")
                        .filter(|f| input.iter().any(|i| i.name == *f && !i.optional && !i.list && matches!(i.ty, Ty::Int | Ty::Text | Ty::Uuid)))
                        .map(|f| WatchKey::Input(f.to_string()))
                };
                match (left.split_once('.'), key) {
                    (Some((table, col)), Some(key)) if is_ident(table) && is_ident(col) => {
                        if matches!(key, WatchKey::ActorId | WatchKey::ActorSub) && actor == ActorRule::Public {
                            d.fix(
                                "E017",
                                &file,
                                format!("watch `{w}` needs a signed-in actor, but this page is public"),
                                "set `actor = \"user\"` (or a role) on the page, or compare the column with an input of the page instead of with the actor",
                            );
                        }
                        watch.push(Watch { table: table.to_string(), key: Some((col.to_string(), key)) });
                    }
                    _ => bad(d),
                }
            }
        }
    }
    if (live || !watch.is_empty()) && kind != Kind::Page {
        d.fix("E017", &file, "only a page can be live", "remove `live` and `watch`: they belong to a script with `kind = \"page\"`");
    }

    let cache = parse_cache(&t, &file, d);
    if cache.is_none() {
        for ex in &examples {
            if ex.cache_hit.is_some() {
                d.fix(
                    "E013",
                    &file,
                    format!("example `{}`: `cache_hit` requires `cache` on this page", ex.name),
                    "add `cache = true` (or `cache = { until = \"minute\" }`) to the page spec, or remove `cache_hit`",
                );
            }
        }
    }

    let mut http_later = false;
    let body_path = dir.join("body.rs");
    let body = match std::fs::read_to_string(&body_path) {
        Ok(b) => b,
        Err(_) => {
            d.fix(
                "E009",
                &file,
                "body.rs is missing next to spec.toml",
                "create it with: pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> { ... }",
            );
            String::new()
        }
    };
    if !body.is_empty() {
        let body_file = format!("scripts/{shard}/{name}/body.rs");
        // The types generated for this script: a body may not define one of the same name.
        let mut generated: Vec<String> = ["Input", "Output", "Error", "Cx"].iter().map(|n| n.to_string()).collect();
        generated.extend(queries.iter().map(Query::rust_row));
        let write_queries: Vec<&str> = queries
            .iter()
            .filter(|q| {
                matches!(q.returns, Returns::Exec | Returns::Id) || {
                    let s = q.sql.trim_start().to_ascii_uppercase();
                    s.starts_with("INSERT") || s.starts_with("UPDATE") || s.starts_with("DELETE") || s.starts_with("REPLACE")
                }
            })
            .map(|q| q.name.as_str())
            .collect();
        http_later = caps::body_requests(&body, &body_file, &http, &write_queries, d);
        if kind == Kind::Page && http_later {
            d.fix(
                "E040",
                &body_file,
                "a JSON page cannot queue background http requests (`*_later`)",
                "use a waited read-only call (`cx.http.get` or `cx.http.post_json`) on a GET JSON page, or move queued writes to a POST action",
            );
        }
        // What a body hands to `cx.password` as the password is a secret, and the spec says
        // so: an input that is not marked would be written down with a recorded call.
        if password && kind != Kind::Job {
            for (name, method) in caps::password_inputs(&body) {
                if let Some(f) = input.iter().find(|f| f.name == name && !f.secret && f.ty == Ty::Text && !f.list) {
                    d.fix(
                        "E082",
                        &file,
                        format!("input `{name}` is given to cx.password.{method} as a password, and is not marked secret"),
                        format!(
                            "add secret = true to it: {name} = {{ type = \"text\"{}, secret = true }}. A secret input is never written down: not in a recorded call (KUMI_RECORD), and not into a form shown again",
                            f.max.map(|m| format!(", max = {m}")).unwrap_or_default()
                        ),
                    );
                }
            }
        }
        let body_diags_before = d.list.len();
        if !body::check(&body, &body_file, &generated, d) && d.list.len() == body_diags_before {
            d.fix("E009", &body_file, "body.rs does not define `pub fn run`", "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> { ... }");
        }
    }
    let view = std::fs::read_to_string(dir.join("view.html")).ok();
    let head = std::fs::read_to_string(dir.join("head.html")).ok();
    let island_ts = dir.join("island.ts");
    let island_tsx = dir.join("island.tsx");
    let island = match (island_ts.is_file(), island_tsx.is_file()) {
        (true, true) => {
            d.fix(
                "E097",
                &format!("scripts/{shard}/{name}/island.ts"),
                "a page cannot have both island.ts and island.tsx",
                "keep either island.ts or island.tsx and remove the other",
            );
            Some(island_tsx)
        }
        (true, false) => Some(island_ts),
        (false, true) => Some(island_tsx),
        (false, false) => None,
    };
    match (kind, &view) {
        // A page that answers a file, redirects, or defaults to JSON renders nothing.
        (Kind::Page, None) if file_out.is_some() || redirect.is_some() || json_page => {}
        (Kind::Page, Some(_)) if redirect.is_some() => d.fix(
            "E016",
            &file,
            "a page with `redirect` renders nothing and must not have view.html",
            "remove view.html from this script's folder, or remove `redirect` from spec.toml",
        ),
        (Kind::Page, Some(_)) if json_page => d.fix(
            "E011",
            &file,
            "a page with `format = \"json\"` answers JSON and must not have view.html",
            "remove view.html from this script's folder, or remove `format = \"json\"` from spec.toml",
        ),
        (Kind::Page, None) => d.fix(
            "E011",
            &file,
            "a page needs view.html next to spec.toml",
            "create view.html to render [output], or set `format = \"json\"` in spec.toml for a JSON-only page",
        ),
        (Kind::Action | Kind::Job, Some(_)) => {
            d.fix("E011", &file, "only a page has a view.html", "remove view.html from this script's folder, or make the script a page (`kind = \"page\"`)")
        }
        _ => {}
    }
    if sse_action {
        if redirect.is_some() {
            d.fix("E004", &file, "an action with `format = \"sse\"` cannot set `redirect`", "remove `redirect` from this streaming action");
        }
        if form.is_some() {
            d.fix("E004", &file, "an action with `format = \"sse\"` cannot set `form`", "remove `form` from this streaming action");
        }
        if file_out.is_some() {
            d.fix("E004", &file, "an action with `format = \"sse\"` cannot answer a file", "remove `[output] file` or `format = \"sse\"`");
        }
    }
    if kind == Kind::Page && redirect.is_some() && (live || !watch.is_empty()) {
        d.fix("E016", &file, "a page with `redirect` cannot be live", "remove `live` and `watch` from spec.toml");
    }

    let mut success_status: u16 = 200;
    if let Some(sv) = t.get("status") {
        if kind != Kind::Action {
            d.fix("E004", &file, "`status` is only for actions (`kind = \"action\"`)", "remove `status` from this page or job");
        } else {
            match sv.as_integer() {
                Some(n @ (200 | 201 | 202 | 204)) => {
                    success_status = n as u16;
                    if success_status == 204 && (!output.is_empty() || file_out.is_some()) {
                        d.fix(
                            "E004",
                            &file,
                            "`status = 204` (No Content) cannot declare [output] fields",
                            "remove [output] fields for `status = 204`, or use `status = 200` / `201` / `202` when returning a JSON body",
                        );
                    }
                    if file_out.is_some() && success_status != 200 {
                        d.fix(
                            "E092",
                            &file,
                            format!("a script that answers a file cannot set `status = {success_status}`"),
                            "remove `status`: a file download always answers 200 OK",
                        );
                    }
                }
                _ => d.fix(
                    "E004",
                    &file,
                    "`status` on an action must be 200, 201, 202, or 204",
                    "write `status = 201` (Created), `status = 202` (Accepted), `status = 204` (No Content, empty [output]), or omit for 200 OK",
                ),
            }
        }
    }

    if file_out.is_some() {
        if !output.is_empty() {
            let names: Vec<&str> = output.iter().map(|f| f.name.as_str()).collect();
            d.fix(
                "E090",
                &file,
                format!("a script that answers a file has no other output, and [output] also has {}", names.join(", ")),
                "remove them: the answer is the file and nothing else. What a caller needs beside it belongs in another script (a page that links to this one)",
            );
        }
        let not_here = |what: &str, fix: &str, d: &mut Diags| d.fix("E092", &file, format!("a script that answers a file has no {what}"), fix.to_string());
        if kind == Kind::Job {
            d.fix("E092", &file, "a job answers nobody, so it cannot answer a file", "a job that makes a file keeps it: `files = true` under [effects], `cx.files.keep_text(name, type, text)?`, the id in a row. A page or an action then answers it with FileAnswer::kept(id)");
        }
        if redirect.is_some() {
            not_here("redirect", "remove `redirect`: the answer to the form post is the file itself, which the browser saves", d);
        }
        if form.is_some() && kind != Kind::Action {
            not_here("form to show again", "remove `form`: only a file action (`kind = \"action\"`) can re-render a form page on error", d);
        }
        if live || !watch.is_empty() {
            not_here("live updates", "remove `live` and `watch`: a file is answered once", d);
        }
        if t.contains_key("layout") || t.contains_key("title") {
            not_here("layout or title", "remove `layout` and `title`: nothing is rendered", d);
        }
        if view.is_some() && kind == Kind::Page {
            not_here("view.html", "remove view.html from this script's folder, or remove `file` from [output] and render a page", d);
        }
        file_types_in_body(&body, &format!("{}/body.rs", dir.display()), file_out.as_ref().map_or(&[][..], |f| &f.types), d);
    }

    if let Some(pc) = &cache {
        let err_cache = |msg: &str, fix: &str, d: &mut Diags| d.fix("E047", &file, msg, fix);
        // The cache answers before the script's own check of the caller runs.
        if actor == ActorRule::Key {
            err_cache("a page only API keys may call (`actor = \"key\"`) cannot declare `cache`", "remove `cache`, or set `actor = \"user\"`", d);
        }
        if kind != Kind::Page {
            err_cache("only a page (`kind = \"page\"`) can declare `cache`", "remove `cache`: only GET pages can be response-cached", d);
        }
        match pc.mode {
            CacheMode::Shared => {
                if actor == ActorRule::Public {
                    err_cache(
                        "`cache.shared = true` is for signed-in pages (`actor = \"user\"` or `actor = \"role:...\"`), not public pages",
                        "remove `shared = true`: public pages are already cached for anonymous visitors",
                        d,
                    );
                }
                if body_uses_member(&body, "actor") || body_uses_member(&body, "api_key") {
                    err_cache(
                        "a `cache.shared = true` page cannot read `cx.actor` or `cx.api_key` (that would leak one caller's response to another)",
                        "remove `cx.actor`/`cx.api_key` from body.rs, use `cache = { per = \"actor\" }` for per-caller caching, or remove `cache`",
                        d,
                    );
                }
            }
            CacheMode::PerActor => {
                if actor == ActorRule::Public {
                    err_cache(
                        "`cache.per = \"actor\"` is for signed-in pages (`actor = \"user\"` or `actor = \"role:...\"`), not public pages",
                        "remove `per = \"actor\"`: public pages are cached for anonymous visitors",
                        d,
                    );
                }
                if body_uses_member(&body, "api_key") {
                    err_cache(
                        "a `cache.per = \"actor\"` page cannot read `cx.api_key` (one actor may hold multiple API keys with different scopes)",
                        "remove `cx.api_key` from body.rs, or remove `cache`",
                        d,
                    );
                }
            }
            CacheMode::Public => {
                if actor != ActorRule::Public {
                    err_cache(
                        "only a public page (`actor = \"public\"`) can declare `cache` without `shared = true` or `per = \"actor\"`",
                        "remove `cache`, make the page public (`actor = \"public\"`), add `shared = true` if caller-independent, or add `per = \"actor\"` for per-caller caching",
                        d,
                    );
                }
            }
        }
        if (live || !watch.is_empty()) && !pc.watch {
            err_cache(
                "a live page cannot use `cache` with `watch = false`",
                "remove `watch = false` so the response cache invalidates automatically on every table write",
                d,
            );
        }
        if redirect.is_some() {
            err_cache("a redirect page cannot declare `cache`", "remove `cache` from this redirect page", d);
        }
        if !writes.is_empty() {
            err_cache("a cached page cannot write to the database", "remove `cache` or move writes to an action/job", d);
        }
        if session {
            err_cache("a cached page cannot declare `effects.session`", "remove `cache` or remove `session = true`", d);
        }
        if request_meta {
            err_cache("a cached page cannot declare `effects.request_meta`", "remove `cache`: request metadata varies per visitor", d);
        }
        if !cookies.is_empty() {
            err_cache("a cached page cannot declare `effects.cookies`", "remove `cache`: cookies vary per visitor", d);
        }
        if flags.is_some() {
            err_cache("a cached page cannot declare `effects.flags`", "remove `cache`: feature flags can vary per visitor or flip without a table write", d);
        }
        if crypto || !secrets.is_empty() {
            err_cache("a cached page cannot use secrets or crypto", "remove `cache` from scripts that read secrets or decrypt data", d);
        }
        if mail || !jobs.is_empty() || http_later || files {
            err_cache("a cached page cannot declare mail, jobs, http (*_later) or files effects", "remove `cache`: cached pages must be pure reads", d);
        }
        if !http.is_empty() && (pc.watch || pc.bucket_secs == 0 || !is_json) {
            err_cache(
                "a cached page with `[effects] http` must be `format = \"json\"` with TTL-only caching (`watch = false` and `until`)",
                "write `cache = { until = \"hour\", watch = false }` (or \"minute\" / \"day\") so upstream HTTP answers expire on a time boundary",
                d,
            );
        }
        if body_uses_member(&body, "rng") {
            err_cache("a cached page cannot call `cx.rng` (its output would not be repeatable)", "remove `cache` or remove `cx.rng` from body.rs", d);
        }
        if pc.bucket_secs == 0 && (body_uses_member(&body, "now") || queries_use_clock(&queries)) {
            err_cache(
                "this cached page reads the clock (`cx.now` or SQL `now`), so `cache = true` could serve stale time-relative content",
                "write `cache = { until = \"10s\" }` (or \"second\", \"minute\", \"hour\", \"day\", \"midnight\") so cached answers turn over automatically on time boundaries",
                d,
            );
        }
    }

    let mut page_security_dirs: [Vec<String>; 8] = Default::default();
    if let Some(sv) = t.get("security") {
        if kind != Kind::Page {
            d.fix("E004", &file, "`[security]` on a script is only for HTML pages (`kind = \"page\"`)", "remove `[security]` or move it to a page spec");
        } else if let Value::Table(st) = sv {
            known(st, CSP_DIR_KEYS, "[security]", &file, d);
            page_security_dirs = parse_csp_table(st, "[security]", &file, d);
        } else {
            d.fix(
                "E004",
                &file,
                "`security` must be a table of CSP source lists",
                "write `[security]` with keys like `script_src = [\"https://cdn.example.com\"]`",
            );
        }
    }
    let page_vendors = if t.contains_key("vendors") {
        if kind != Kind::Page {
            d.fix("E004", &file, "`vendors` is only for HTML pages (`kind = \"page\"`)", "remove `vendors` from actions and jobs");
            Vec::new()
        } else {
            strings_of(&t, "vendors", "spec.toml", &file, d)
        }
    } else {
        Vec::new()
    };
    let mut page_words: BTreeMap<String, String> = BTreeMap::new();
    if let Some(wv) = t.get("words") {
        if kind != Kind::Page {
            d.fix("E004", &file, "`[words]` is only for HTML pages (`kind = \"page\"`)", "remove `[words]` from actions and jobs");
        } else if let Value::Table(wt) = wv {
            for (k, v) in wt {
                match v.as_str() {
                    Some(text) => {
                        page_words.insert(k.clone(), text.to_string());
                    }
                    None => d.fix("E004", &file, format!("[words]: `{k}` must be a string"), format!("write `{k} = \"Your text here\"` under [words]")),
                }
            }
        } else {
            d.fix("E004", &file, "`words` must be a table of strings", "write `[words]` with key = \"text\" entries for static scripts and islands");
        }
    }

    let invariants = parse_invariants(&t, &file, d);
    if d.list.len() > before && d.list[before..].iter().any(|x| ["E001", "E003"].contains(&x.code)) {
        return None;
    }
    let doc = str_of(&t, "doc", "spec.toml", "", &mut Diags::default()).unwrap_or("").to_string();
    let record = match t.get("record") {
        Some(Value::Boolean(b)) => Some(*b),
        _ => None,
    };
    let title = str_of(&t, "title", "spec.toml", "", &mut Diags::default()).unwrap_or(name).to_string();
    let layout = str_of(&t, "layout", "spec.toml", "", &mut Diags::default()).map(str::to_string);
    Some(Spec {
        id: format!("{shard}/{name}"),
        shard: shard.to_string(),
        name: name.to_string(),
        dir,
        file,
        kind,
        method,
        path,
        actor,
        doc,
        input,
        output,
        types,
        errors,
        error_msgs,
        error_payloads,
        error_retry_after,
        error_keep_jobs,
        reads,
        writes,
        mail,
        session,
        files,
        file_out,
        password,
        http,
        http_later,
        webhook,
        flags,
        request_meta,
        request_meta_ip,
        cookies,
        secrets,
        env_vars,
        crypto,
        frame_ancestors,
        sandbox,
        security_dirs: page_security_dirs,
        vendors: page_vendors,
        words: page_words,
        cors,
        cors_origins_env,
        cors_headers,
        cors_max_age,
        json_page,
        sse_action,
        success_status,
        omit_none,
        read_committed,
        jwt_skip_query,
        limit,
        limit_unless_role,
        limit_bucket,
        headers,
        record,
        jobs,
        schedule,
        job_retry,
        job_timeout_secs,
        job_concurrency,
        steps,
        queries,
        examples,
        invariants,
        redirect,
        form,
        form_anchor,
        title,
        layout,
        live,
        watch,
        cache,
        body,
        view,
        head,
        island,
        island_href: None,
        island_assets: Vec::new(),
        written: t,
    })
}

/// What an example says about the file its script answers, held to what such an example
/// may and may not have.
fn file_want(et: &Table, ctx: &str, file_out: Option<&FileOut>, has_form: bool, is_err: bool, file: &str, d: &mut Diags) -> FileWant {
    let Some(out) = file_out else {
        if let Some(k) = FileWant::KEYS.into_iter().find(|k| et.contains_key(*k)) {
            d.fix(
                "E092",
                file,
                format!("{ctx}: `{k}` is for a script that answers a file, and this one does not"),
                "remove the key, or let the script answer a file: `file = { types = [\"text/csv\"], max_bytes = 5000000 }` as the only line under [output]",
            );
        }
        return FileWant::default();
    };
    let banned_keys: &[&str] = if has_form && is_err { &["absent"] } else { &["html_contains", "html_lacks", "absent"] };
    if let Some(k) = banned_keys.iter().find(|k| et.contains_key(**k)) {
        d.fix(
            "E092",
            file,
            format!("{ctx}: `{k}` is about a page or its output, and this script answers a file"),
            "say what the file is instead: file_name = \"report.csv\", file_type = \"text/csv\", file_text_contains = [\"id,customer\"], file_bytes = 120 (or file_kept = <id> for FileAnswer::kept)",
        );
    }
    if matches!(et.get("ok"), Some(Value::Table(ok)) if !ok.is_empty()) {
        d.fix(
            "E092",
            file,
            format!("{ctx}: `ok` names output fields, and this script's only output is the file"),
            "write `ok = {}` and say what the file is: file_name = \"report.csv\", file_type = \"text/csv\", file_text_contains = [\"id,customer\"]",
        );
    }
    let want = FileWant {
        name: str_of(et, "file_name", ctx, file, d).map(str::to_string),
        content_type: str_of(et, "file_type", ctx, file, d).map(str::to_string),
        text_contains: strings_of(et, "file_text_contains", ctx, file, d),
        text_lacks: strings_of(et, "file_text_lacks", ctx, file, d),
        bytes: int_of(et, "file_bytes", ctx, file, d),
        kept: int_of(et, "file_kept", ctx, file, d),
    };
    if let Some(ty) = want.content_type.as_deref().filter(|ty| !out.types.iter().any(|t| t == ty)) {
        d.fix(
            "E092",
            file,
            format!("{ctx}: file_type is `{ty}`, which is not one of the types under [output] file ({})", out.types.join(", ")),
            "an example can only expect a type the script may answer: add it to `types`, or correct the example",
        );
    }
    if want.kept.is_some()
        && (want.name.is_some() || want.content_type.is_some() || want.bytes.is_some() || !want.text_contains.is_empty() || !want.text_lacks.is_empty())
    {
        d.fix(
            "E092",
            file,
            format!("{ctx}: `file_kept` stands alone: a kept file's name, type and bytes are in its row and in the store, not in the answer"),
            "keep `file_kept = <id>` and remove the other file_ keys (check the row with `db` if the example needs to)",
        );
    }
    want
}

/// A content type the body writes down where a file is made, held to the script's list
/// while it can be read: `FileAnswer::text("a.csv", "text/tsv", ..)` with `types =
/// ["text/csv"]` would fail every call at run time. A type the body computes is checked
/// there (the call fails as a panic does, and the tests of the script show it).
fn file_types_in_body(body: &str, body_file: &str, types: &[String], d: &mut Diags) {
    let allowed = |ty: &str| types.iter().any(|t| t == ty);
    for (at, _) in body.match_indices("FileAnswer::") {
        let rest = &body[at + "FileAnswer::".len()..];
        let line = body[..at].matches('\n').count() + 1;
        if rest.starts_with("csv") && !rest[3..].starts_with(|c: char| c.is_alphanumeric() || c == '_') {
            if !allowed("text/csv") {
                d.fix(
                    "E093",
                    body_file,
                    format!("line {line}: FileAnswer::csv answers `text/csv`, which is not one of the types under [output] file ({})", types.join(", ")),
                    "add \"text/csv\" to `types` under [output] file in spec.toml",
                );
            }
            continue;
        }
        let Some(open) = ["text(", "bytes("].iter().find(|m| rest.starts_with(**m)).map(|m| m.len()) else { continue };
        // Past the first argument (the name): to the first comma that is in no bracket and no text.
        let (mut depth, mut quoted, mut escaped, mut second) = (0i32, false, false, None);
        for (i, c) in rest[open..].char_indices() {
            match c {
                _ if escaped => escaped = false,
                '\\' if quoted => escaped = true,
                '"' => quoted = !quoted,
                _ if quoted => {}
                '(' | '[' | '{' => depth += 1,
                ')' | ']' | '}' if depth == 0 => break,
                ')' | ']' | '}' => depth -= 1,
                ',' if depth == 0 => {
                    second = Some(open + i + 1);
                    break;
                }
                _ => {}
            }
        }
        let Some(second) = second else { continue };
        let arg = rest[second..].trim_start();
        let Some(ty) = arg.strip_prefix('"').and_then(|a| a.split_once('"')).map(|(ty, _)| ty) else { continue };
        if !allowed(ty) {
            d.fix(
                "E093",
                body_file,
                format!("line {line}: the body answers a file of the type `{ty}`, which is not one of the types under [output] file ({})", types.join(", ")),
                format!("add \"{ty}\" to `types` under [output] file in spec.toml, or answer one of the types it has"),
            );
        }
    }
}

fn dirs(p: &Path, mut on_queries: impl FnMut()) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(p)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| match e.file_type() {
            Ok(ft) if ft.is_dir() => true,
            _ if e.file_name() == "queries.toml" => {
                on_queries();
                false
            }
            Ok(ft) if ft.is_symlink() => e.path().is_dir(),
            _ => false,
        })
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| !n.starts_with('.'))
        .collect();
    v.sort();
    v
}

/// `key_id` of an example's actor, as `cx.actor.key_id` holds it: text, or a number as text.
fn key_id_of(a: &Table, ctx: &str, file: &str, d: &mut Diags) -> Option<String> {
    match a.get("key_id")? {
        Value::Integer(n) => Some(n.to_string()),
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        _ => {
            d.fix("E013", file, format!("{ctx}: actor `key_id` must be a number or non-empty text"), "write e.g. actor = { id = 1, key_id = \"mac-1\" }");
            None
        }
    }
}

/// `[api_keys]` in kumi.toml: how a request's `Authorization: Bearer <key>` becomes a
/// caller. `query` is a SELECT that is given the key's SHA-256 as `:key_hash` and returns the
/// caller's id (and, as a second column, their role, as a third, which key it is); `used`, optional, an UPDATE that
/// notes the key's use (`:key_hash`, `:now`). On SQLite both are prepared against the
/// schema here; on PostgreSQL they are held to their form, and the server finds the rest.
fn api_keys_of(t: &Table, database: Database, schema: &str, d: &mut Diags) -> Option<(String, Option<String>, Vec<String>)> {
    let file = "kumi.toml";
    let form = "write [api_keys] with query = \"SELECT user_id FROM api_keys WHERE key_hash = :key_hash AND revoked_ms IS NULL\": a SELECT that takes the SHA-256 of the key as :key_hash and returns the caller's id first (and their role second, when keys carry one). Optional: used = \"UPDATE api_keys SET last_used_ms = :now WHERE key_hash = :key_hash\", header = \"x-api-key\" (or headers = [\"x-api-key\", \"authorization\"])";
    let table = match t.get("api_keys")? {
        Value::Table(table) => table,
        _ => {
            d.fix("E046", file, "`api_keys` must be a table", form);
            return None;
        }
    };
    known(table, &["query", "used", "header", "headers"], "[api_keys]", file, d);
    let before = d.list.len();
    let text = |key: &str, d: &mut Diags| match table.get(key) {
        None => None,
        Some(Value::String(s)) => Some(s.trim().trim_end_matches(';').to_string()),
        Some(_) => {
            d.fix("E046", file, format!("`{key}` in [api_keys] must be text"), form);
            None
        }
    };
    let (query, used) = (text("query", d), text("used", d));
    let mut headers: Vec<String> = Vec::new();
    let check_hdr = |raw: &str, d: &mut Diags| -> Option<String> {
        let low = raw.trim().to_ascii_lowercase();
        let ok = !low.is_empty()
            && !matches!(low.as_str(), "cookie" | "host" | "content-length" | "transfer-encoding")
            && low.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_');
        if ok {
            Some(low)
        } else {
            d.fix(
                "E046",
                file,
                format!("[api_keys]: invalid header `{raw}`"),
                "write a header name such as `header = \"x-api-key\"` or `headers = [\"x-api-key\", \"authorization\"]`",
            );
            None
        }
    };
    if table.contains_key("header") && table.contains_key("headers") {
        d.fix(
            "E046",
            file,
            "[api_keys]: set either `header` or `headers`, not both",
            "use `headers = [\"x-api-key\", \"authorization\"]` when reading more than one header",
        );
    } else if let Some(v) = table.get("header") {
        match v.as_str() {
            Some(h) => {
                if let Some(low) = check_hdr(h, d) {
                    headers.push(low);
                }
            }
            None => d.fix("E046", file, "`header` in [api_keys] must be text", "write `header = \"x-api-key\"`"),
        }
    } else if let Some(v) = table.get("headers") {
        match v.as_array() {
            Some(arr) if !arr.is_empty() => {
                for item in arr {
                    match item.as_str() {
                        Some(h) => {
                            if let Some(low) = check_hdr(h, d)
                                && !headers.contains(&low)
                            {
                                headers.push(low);
                            }
                        }
                        None => d.fix(
                            "E046",
                            file,
                            "`headers` in [api_keys] must be a list of header names",
                            "write `headers = [\"x-api-key\", \"authorization\"]`",
                        ),
                    }
                }
            }
            _ => {
                d.fix("E046", file, "`headers` in [api_keys] must be a non-empty list of header names", "write `headers = [\"x-api-key\", \"authorization\"]`")
            }
        }
    }
    if headers.is_empty() {
        headers.push("authorization".to_string());
    }
    let Some(query) = query else {
        d.fix("E046", file, "[api_keys] has no query", form);
        return None;
    };
    let starts = |sql: &str, word: &str| sql.get(..word.len()).is_some_and(|w| w.eq_ignore_ascii_case(word));
    if !starts(&query, "select") || !query.contains(":key_hash") {
        d.fix("E046", file, "[api_keys] query must be a SELECT that takes :key_hash", form);
    }
    if let Some(u) = &used
        && (!(starts(u, "update") || starts(u, "insert")) || !u.contains(":key_hash"))
    {
        d.fix("E046", file, "[api_keys] used must be an UPDATE (or INSERT) that takes :key_hash", form);
    }
    if d.list.len() == before && database == Database::Sqlite {
        // Against the schema, as a query of a script is: a table or column that is not there is said now.
        let prepared = rusqlite::Connection::open_in_memory().map_err(|e| e.to_string()).and_then(|c| {
            c.execute_batch(schema).map_err(|e| format!("schema.sql does not load: {e}"))?;
            for (what, sql, args) in [("query", Some(&query), 1), ("used", used.as_ref(), 2)] {
                let Some(sql) = sql else { continue };
                let st = c.prepare(&key_sql(sql)).map_err(|e| format!("`{what}` does not prepare against schema.sql: {e}"))?;
                if st.parameter_count() > args || (what == "query" && st.column_count() == 0) {
                    return Err(format!(
                        "`{what}` takes :key_hash{} and nothing else",
                        if what == "used" { " and :now" } else { ", and returns the caller's id" }
                    ));
                }
            }
            Ok(())
        });
        if let Err(why) = prepared {
            d.fix("E046", file, format!("[api_keys]: {why}"), form);
        }
    }
    (d.list.len() == before).then_some((query, used, headers))
}

/// A statement of `[api_keys]` as the server runs it: the key's hash is its first argument,
/// the time its second.
pub fn key_sql(sql: &str) -> String {
    sql.replace(":key_hash", "?1").replace(":now", "?2")
}

/// `[jwt]` or `[[jwt]]` in `kumi.toml`: declarative RS256/ES256 Bearer-JWT / JWKS verification.
fn jwt_of(t: &Table, database: Database, schema: &str, d: &mut Diags) -> Vec<JwtConfig> {
    let file = "kumi.toml";
    let form = "write [jwt] (or [[jwt]] for multiple providers) with jwks_url (or jwks_url_env) and issuer (or issuer_env), plus optional audience/audience_env, role, role_claim, query (SELECT taking :sub), resource_metadata (e.g. \"/.well-known/oauth-protected-resource\"), and optional = true";
    let Some(raw) = t.get("jwt") else { return Vec::new() };
    let mut tables: Vec<(&Table, String)> = Vec::new();
    match raw {
        Value::Table(table) => tables.push((table, "[jwt]".to_string())),
        Value::Array(items) => {
            if items.is_empty() {
                d.fix("E046", file, "`[[jwt]]` cannot be empty", form);
                return Vec::new();
            }
            for (idx, item) in items.iter().enumerate() {
                match item {
                    Value::Table(table) => tables.push((table, format!("[[jwt]] #{n}", n = idx + 1))),
                    _ => d.fix("E046", file, "`[[jwt]]` entries must be tables", form),
                }
            }
        }
        _ => {
            d.fix("E046", file, "`jwt` must be a table (`[jwt]`) or array of tables (`[[jwt]]`)", form);
            return Vec::new();
        }
    }
    let mut out = Vec::with_capacity(tables.len());
    for (table, section) in tables {
        if let Some(cfg) = parse_jwt_table(table, &section, database, schema, d) {
            out.push(cfg);
        }
    }
    out
}

fn parse_jwt_table(table: &Table, section: &str, database: Database, schema: &str, d: &mut Diags) -> Option<JwtConfig> {
    let file = "kumi.toml";
    let form = "write [jwt] (or [[jwt]] for multiple providers) with jwks_url (or jwks_url_env) and issuer (or issuer_env), plus optional audience/audience_env, role, role_claim, query (SELECT taking :sub), resource_metadata (e.g. \"/.well-known/oauth-protected-resource\"), and optional = true";
    known(
        table,
        &["jwks_url", "jwks_url_env", "issuer", "issuer_env", "audience", "audience_env", "role", "role_claim", "query", "resource_metadata", "optional"],
        section,
        file,
        d,
    );
    let before = d.list.len();
    let text = |key: &str, d: &mut Diags| match table.get(key) {
        None => None,
        Some(Value::String(s)) if !s.trim().is_empty() => Some(s.trim().to_string()),
        Some(_) => {
            d.fix("E046", file, format!("`{key}` in {section} must be non-empty text"), form);
            None
        }
    };
    let check_env_name = |key: &str, val: Option<String>, d: &mut Diags| -> Option<String> {
        let name = val?;
        let ok = !name.is_empty()
            && !name.starts_with("KUMI_")
            && name.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
            && name.as_bytes()[0].is_ascii_uppercase();
        if ok {
            Some(name)
        } else {
            d.fix("E046", file, format!("{section} `{key}`: `{name}` is not a valid UPPER_SNAKE_CASE env var name"), form);
            None
        }
    };
    let jwks_url = text("jwks_url", d);
    let jwks_url_env = check_env_name("jwks_url_env", text("jwks_url_env", d), d);
    match (&jwks_url, &jwks_url_env) {
        (None, None) => d.fix("E046", file, format!("{section} requires `jwks_url` or `jwks_url_env`"), form),
        (Some(_), Some(_)) => d.fix("E046", file, format!("{section}: set either `jwks_url` or `jwks_url_env`, not both"), form),
        (Some(url), None) => {
            if kumi_rt::outbound::host_of(url).is_err() {
                d.fix(
                    "E046",
                    file,
                    format!("{section} invalid `jwks_url` `{url}`"),
                    "use an `https://` URL (or `http://127.0.0.1` / `http://localhost` for local dev)",
                );
            }
        }
        (None, Some(_)) => {}
    }
    let issuer = text("issuer", d);
    let issuer_env = check_env_name("issuer_env", text("issuer_env", d), d);
    match (&issuer, &issuer_env) {
        (None, None) => d.fix("E046", file, format!("{section} requires `issuer` or `issuer_env`"), form),
        (Some(_), Some(_)) => d.fix("E046", file, format!("{section}: set either `issuer` or `issuer_env`, not both"), form),
        _ => {}
    }
    let audience = text("audience", d);
    let audience_env = check_env_name("audience_env", text("audience_env", d), d);
    if audience.is_some() && audience_env.is_some() {
        d.fix("E046", file, format!("{section}: set either `audience` or `audience_env`, not both"), form);
    }
    let role = match text("role", d) {
        None => "user".to_string(),
        Some(r) if is_ident(&r) => r,
        Some(r) => {
            d.fix("E046", file, format!("{section}: invalid `role` `{r}`"), "use a lowercase identifier such as `role = \"user\"`");
            "user".to_string()
        }
    };
    let role_claim = text("role_claim", d);
    if let Some(rc) = &role_claim
        && (rc.len() > 64
            || rc.starts_with('.')
            || rc.ends_with('.')
            || rc.contains("..")
            || !rc.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.')))
    {
        d.fix(
            "E046",
            file,
            format!("{section}: invalid `role_claim` `{rc}`"),
            "use a claim key or dotted path such as `role_claim = \"role\"` or `role_claim = \"publicMetadata.role\"`",
        );
    }
    let resource_metadata = text("resource_metadata", d);
    if let Some(rm) = &resource_metadata
        && (!rm.starts_with('/') || rm.chars().any(|c| c.is_control() || matches!(c, ' ' | '"' | '\\')))
    {
        d.fix(
            "E046",
            file,
            format!("{section}: invalid `resource_metadata` path `{rm}`"),
            "write a path starting with `/`, e.g. `resource_metadata = \"/.well-known/oauth-protected-resource\"`",
        );
    }
    let query = text("query", d).map(|s| s.trim_end_matches(';').to_string());
    if let Some(q) = &query {
        let starts_select = q.get(..6).is_some_and(|w| w.eq_ignore_ascii_case("select"));
        if !starts_select || !q.contains(":sub") {
            d.fix("E046", file, format!("{section} query must be a SELECT that takes :sub"), form);
        } else if d.list.len() == before && database == Database::Sqlite {
            let prepared = rusqlite::Connection::open_in_memory().map_err(|e| e.to_string()).and_then(|c| {
                c.execute_batch(schema).map_err(|e| format!("schema.sql does not load: {e}"))?;
                let st = c.prepare(&jwt_sql(q)).map_err(|e| format!("`query` does not prepare against schema.sql: {e}"))?;
                if st.parameter_count() > 1 || st.column_count() == 0 {
                    return Err("`query` takes :sub and returns the caller's id (and optional role)".to_string());
                }
                Ok(())
            });
            if let Err(why) = prepared {
                d.fix("E046", file, format!("{section}: {why}"), form);
            }
        }
    }
    let optional = match table.get("optional") {
        None => false,
        Some(Value::Boolean(b)) => *b,
        Some(_) => {
            d.fix("E046", file, format!("{section}: `optional` must be true or false"), form);
            false
        }
    };
    (d.list.len() == before).then_some(JwtConfig {
        jwks_url,
        jwks_url_env,
        issuer,
        issuer_env,
        audience,
        audience_env,
        role,
        role_claim,
        query,
        resource_metadata,
        optional,
    })
}

/// A `[jwt] query` statement as the server runs it: `:sub` is its first argument.
pub fn jwt_sql(sql: &str) -> String {
    sql.replace(":sub", "?1")
}

const CSP_DIR_KEYS: &[&str] = &["img_src", "media_src", "connect_src", "font_src", "frame_src", "style_src", "script_src", "worker_src"];

fn toml_to_json(v: &Value) -> kumi_rt::json::Json {
    use kumi_rt::json::Json;
    match v {
        Value::String(s) => Json::Str(s.clone()),
        Value::Integer(n) => Json::Int(*n),
        Value::Float(f) => Json::Float(*f),
        Value::Boolean(b) => Json::Bool(*b),
        Value::Datetime(dt) => Json::Str(dt.to_string()),
        Value::Array(items) => Json::Arr(items.iter().map(toml_to_json).collect()),
        Value::Table(t) => Json::Obj(t.iter().map(|(k, v)| (k.clone(), toml_to_json(v))).collect()),
    }
}

fn validate_csp_placeholders(v: &str) -> Result<(), String> {
    let bytes = v.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'$' && i + 1 < bytes.len() && bytes[i + 1] == b'{' {
            let start = i + 2;
            let Some(rel_end) = v[start..].find('}') else {
                return Err("unclosed `${...}` placeholder".to_string());
            };
            let var = &v[start..start + rel_end];
            let valid = !var.is_empty()
                && var.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
                && !var.starts_with(|c: char| c.is_ascii_digit())
                && !var.starts_with("KUMI_");
            if !valid {
                return Err(format!("`${{{var}}}` is not a valid environment variable name (use UPPER_SNAKE_CASE not starting with `KUMI_`)"));
            }
            i = start + rel_end + 1;
        } else if bytes[i] == b'{' || bytes[i] == b'}' {
            return Err("stray `{` or `}` (write environment placeholders as `${VAR_NAME}`)".to_string());
        } else {
            i += 1;
        }
    }
    Ok(())
}

fn parse_csp_table(tbl: &Table, ctx: &str, file: &str, d: &mut Diags) -> [Vec<String>; 8] {
    let mut out: [Vec<String>; 8] = Default::default();
    for (idx, &key) in CSP_DIR_KEYS.iter().enumerate() {
        let strict_script = key == "script_src";
        let vals = strings_of(tbl, key, ctx, file, d);
        for v in &vals {
            if v.trim().is_empty() || v.contains(['\r', '\n', '\0', ';', ',']) || v.chars().any(|c| c.is_ascii_whitespace() || c.is_control()) {
                d.fix(
                    "E003",
                    file,
                    format!("{ctx} {key}: `{v}` is not a valid CSP source"),
                    "write single origins or keywords without spaces, commas, semicolons or line breaks (for example `https://cdn.example.com` or `https://${API_HOST}`)",
                );
            } else if let Err(why) = validate_csp_placeholders(v) {
                d.fix(
                    "E003",
                    file,
                    format!("{ctx} {key}: `{v}` has an invalid placeholder: {why}"),
                    "reference environment variables as `https://${API_HOST}` or `${CDN_ORIGIN}` using UPPER_SNAKE_CASE names not starting with `KUMI_`",
                );
            } else if strict_script {
                let low = v.to_ascii_lowercase();
                if matches!(low.as_str(), "'unsafe-inline'" | "'unsafe-eval'" | "'unsafe-hashes'" | "*" | "data:" | "javascript:")
                    || low.starts_with("data:")
                    || low.starts_with("javascript:")
                {
                    d.fix(
                        "E003",
                        file,
                        format!("{ctx} script_src: `{v}` is refused because it disables Kumi's script-injection protection"),
                        "allow specific trusted https:// origins instead of `'unsafe-inline'`, `'unsafe-eval'`, `'unsafe-hashes'`, `*`, or `data:`; to show HTML that somebody else wrote, scripts and all, give it a page of its own with `sandbox = true`",
                    );
                }
            }
        }
        out[idx] = vals;
    }
    out
}

fn merge_csp_dirs(base: &[Vec<String>; 8], extra: &[Vec<String>; 8]) -> [Vec<String>; 8] {
    let mut merged = base.clone();
    for (dst, add) in merged.iter_mut().zip(extra.iter()) {
        for v in add {
            if !dst.contains(v) {
                dst.push(v.clone());
            }
        }
    }
    merged
}

fn build_csp(dirs: &[Vec<String>; 8]) -> Option<String> {
    if dirs.iter().all(Vec::is_empty) {
        return None;
    }
    let join_extra = |base: &str, extra: &[String]| -> String { if extra.is_empty() { base.to_string() } else { format!("{base} {}", extra.join(" ")) } };
    let mut parts =
        vec!["default-src 'self'".to_string(), join_extra("style-src 'self' 'unsafe-inline'", &dirs[5]), join_extra("img-src 'self' data:", &dirs[0])];
    if !dirs[1].is_empty() {
        parts.push(join_extra("media-src 'self'", &dirs[1]));
    }
    if !dirs[2].is_empty() {
        parts.push(join_extra("connect-src 'self'", &dirs[2]));
    }
    if !dirs[3].is_empty() {
        parts.push(join_extra("font-src 'self'", &dirs[3]));
    }
    if !dirs[4].is_empty() {
        parts.push(join_extra("frame-src 'self'", &dirs[4]));
    }
    if !dirs[6].is_empty() {
        parts.push(join_extra("script-src 'self'", &dirs[6]));
    }
    if !dirs[7].is_empty() {
        parts.push(join_extra("worker-src 'self'", &dirs[7]));
    }
    parts.push("base-uri 'none'".to_string());
    parts.push("form-action 'self'".to_string());
    Some(parts.join("; "))
}

/// Parse `[security]` and optional `[security.dev]` in `kumi.toml` and build the merged
/// default HTML `Content-Security-Policy` strings plus the raw prod directive lists.
fn parse_security(t: &Table, d: &mut Diags) -> (Option<String>, Option<String>, [Vec<String>; 8]) {
    let st = match t.get("security") {
        None => return (None, None, Default::default()),
        Some(Value::Table(st)) => st,
        Some(_) => {
            d.fix(
                "E004",
                "kumi.toml",
                "`security` must be a table",
                "write `[security]` with directives like `img_src = [\"https://cdn.example.com\"]` or `media_src = [\"https://cdn.example.com\"]`",
            );
            return (None, None, Default::default());
        }
    };
    known(st, &["img_src", "media_src", "connect_src", "font_src", "frame_src", "style_src", "script_src", "worker_src", "dev"], "[security]", "kumi.toml", d);
    let prod_dirs = parse_csp_table(st, "[security]", "kumi.toml", d);
    let prod_csp = build_csp(&prod_dirs);
    let dev_csp = match st.get("dev") {
        None => None,
        Some(Value::Table(dt)) => {
            known(dt, CSP_DIR_KEYS, "[security.dev]", "kumi.toml", d);
            let dev_only = parse_csp_table(dt, "[security.dev]", "kumi.toml", d);
            if dev_only.iter().all(Vec::is_empty) { None } else { build_csp(&merge_csp_dirs(&prod_dirs, &dev_only)) }
        }
        Some(_) => {
            d.fix(
                "E004",
                "kumi.toml",
                "[security] `dev` must be a table",
                "write `[security.dev]` with dev-only directives like `frame_src = [\"http://127.0.0.1:*\"]`",
            );
            None
        }
    };
    (prod_csp, dev_csp, prod_dirs)
}

fn parse_vendors(t: &Table, d: &mut Diags) -> BTreeMap<String, [Vec<String>; 8]> {
    let mut out = BTreeMap::new();
    let Some(v) = t.get("vendors") else { return out };
    let Value::Table(vt) = v else {
        d.fix(
            "E004",
            "kumi.toml",
            "`vendors` must be a table of named vendor CSP bundles",
            "write `[vendors.clerk]` with keys like `script_src = [\"https://clerk.example.com\"]`",
        );
        return out;
    };
    for (name, val) in vt {
        if !is_ident(name) {
            d.fix(
                "E004",
                "kumi.toml",
                format!("[vendors.{name}]: invalid vendor name"),
                "use lower-case letters, digits and underscores (for example `[vendors.clerk]`)",
            );
            continue;
        }
        match val {
            Value::Table(dt) => {
                let ctx = format!("[vendors.{name}]");
                known(dt, CSP_DIR_KEYS, &ctx, "kumi.toml", d);
                out.insert(name.clone(), parse_csp_table(dt, &ctx, "kumi.toml", d));
            }
            _ => d.fix("E004", "kumi.toml", format!("[vendors.{name}] must be a table"), "write CSP source arrays like `script_src = [\"https://...\"]`"),
        }
    }
    out
}

/// The id of an app whose `[desktop]` or `[mobile]` names none.
pub fn default_app_id(name: &str) -> String {
    format!("com.example.{}", name.replace('_', ""))
}

/// What `GET /_kumi/app-info` answers, for an app with `[desktop]` or `[mobile]`: the ids its
/// installed apps carry. `ids` is there only when the two tables name different ones.
fn app_info(t: &toml::Table, name: &str) -> Option<String> {
    let tables: Vec<&toml::Table> = ["desktop", "mobile"].iter().filter_map(|k| t.get(*k)?.as_table()).collect();
    let text = |k: &str| tables.iter().find_map(|t| t.get(k)?.as_str()).map(str::to_string);
    let mut ids: Vec<String> = Vec::new();
    for table in &tables {
        let id = table.get("id").and_then(Value::as_str).map_or_else(|| default_app_id(name), str::to_string);
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    let quoted = |s: &str| {
        let mut o = String::new();
        kumi_rt::json::str_into(&mut o, s);
        o
    };
    let all = if ids.len() > 1 { format!("\"ids\":[{}],", ids.iter().map(|i| quoted(i)).collect::<Vec<_>>().join(",")) } else { String::new() };
    Some(format!(
        "{{\"app_id\":{},{all}\"name\":{},\"kumi\":{}}}",
        quoted(ids.first()?),
        quoted(&text("name").unwrap_or_else(|| kumi_rt::http::humanize(name))),
        quoted(env!("CARGO_PKG_VERSION")),
    ))
}

/// Whether the page's answer is a sealed document: `sandbox = true`, or a policy of its own
/// under `[headers]` that is a sandbox. The seal is in the answer's headers and in nothing else,
/// so such a page is never shown from another answer, from a copy or inside another page.
pub fn sealed(s: &Spec) -> bool {
    let is_sandbox =
        |csp: &str| csp.split([';', ',']).any(|part| part.split_ascii_whitespace().next().is_some_and(|name| name.eq_ignore_ascii_case("sandbox")));
    s.sandbox || s.headers.iter().any(|(k, v)| k.eq_ignore_ascii_case("content-security-policy") && is_sandbox(v))
}

/// The headers that seal a `sandbox = true` page. No origin (so no cookies, no storage and no
/// way into the page around it), no network, no forms: what is inline runs and is shown,
/// pictures and fonts come from `data:` addresses, and only the app itself may frame it.
/// `[security]`, `vendors` and `frame_ancestors` of the page's own spec add to that; the
/// app-wide `[security]` does not reach in here. Never adds `allow-same-origin`.
pub fn sandbox_headers(app: &App, s: &Spec) -> Vec<(String, String)> {
    let mut dirs = s.security_dirs.clone();
    for vendor in s.vendors.iter().filter_map(|v| app.vendors.get(v)) {
        dirs = merge_csp_dirs(&dirs, vendor);
    }
    let mut csp = "sandbox allow-scripts; default-src 'none'".to_string();
    // As `CSP_DIR_KEYS` orders them, with what the seal gives by itself.
    const GIVEN: [(&str, &str); 8] = [
        ("img-src", " data: blob:"),
        ("media-src", ""),
        ("connect-src", ""),
        ("font-src", " data:"),
        ("frame-src", ""),
        ("style-src", " 'unsafe-inline'"),
        ("script-src", " 'unsafe-inline'"),
        ("worker-src", ""),
    ];
    for ((name, given), more) in GIVEN.iter().zip(&dirs) {
        if !given.is_empty() || !more.is_empty() {
            csp.push_str(&format!("; {name}{given}"));
            for source in more {
                csp.push(' ');
                csp.push_str(source);
            }
        }
    }
    let own = vec!["'self'".to_string()];
    let ancestors = s.frame_ancestors.as_ref().unwrap_or(&own);
    csp.push_str(&format!("; form-action 'none'; base-uri 'none'; frame-ancestors {}", ancestors.join(" ")));
    let frame = match ancestors.as_slice() {
        [one] if one == "'none'" => "DENY",
        [one] if one == "'self'" => "SAMEORIGIN",
        // Empty: the default X-Frame-Options is left out (`net::encode_head_of`).
        _ => "",
    };
    [("content-security-policy", csp.as_str()), ("x-frame-options", frame), ("x-content-type-options", "nosniff"), ("referrer-policy", "no-referrer")]
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .to_vec()
}

/// Whether these headers bring a `Content-Security-Policy` of their own.
fn sets_csp(headers: &[(String, String)]) -> bool {
    headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("content-security-policy"))
}

/// Merged Content-Security-Policy for a specific page if it adds per-page `[security]` or `vendors`.
pub fn page_csp(app: &App, s: &Spec) -> Option<String> {
    if s.vendors.is_empty() && s.security_dirs.iter().all(Vec::is_empty) {
        return None;
    }
    let mut dirs = app.security_dirs.clone();
    for vname in &s.vendors {
        if let Some(vdirs) = app.vendors.get(vname) {
            dirs = merge_csp_dirs(&dirs, vdirs);
        }
    }
    dirs = merge_csp_dirs(&dirs, &s.security_dirs);
    build_csp(&dirs)
}

/// Validate template tags in `layouts/error.html` at `kumi check` time so unsupported
/// tags produce `E020` instead of printing literal `{% ... %}` at runtime.
fn validate_error_template(src: &str, d: &mut Diags) {
    const FIX: &str = "layouts/error.html supports {{ message }}, {{ code }}, {{ status }}, {{ back }}, and {% if back %} / {% if status == 404 %} / {% if code == \"not_found\" %} (== or !=, {% else %}, {% end %})";
    let mut depth = 0usize;
    let mut rest = src;
    while !rest.is_empty() {
        let next_expr = rest.find("{{");
        let next_tag = rest.find("{%");
        let next = match (next_expr, next_tag) {
            (Some(a), Some(b)) => Some((a.min(b), a <= b)),
            (Some(a), None) => Some((a, true)),
            (None, Some(b)) => Some((b, false)),
            (None, None) => None,
        };
        let Some((at, is_expr)) = next else { break };
        rest = &rest[at + 2..];
        let close = if is_expr { "}}" } else { "%}" };
        let Some(end) = rest.find(close) else {
            d.fix("E020", "layouts/error.html", format!("unclosed template tag `{}`", if is_expr { "{{" } else { "{%" }), FIX);
            return;
        };
        let inner = rest[..end].trim();
        rest = &rest[end + 2..];
        if is_expr {
            if !matches!(inner, "message" | "code" | "status" | "back") {
                d.fix("E020", "layouts/error.html", format!("unknown error page variable `{{{{ {inner} }}}}`"), FIX);
            }
        } else if inner == "else" {
            if depth == 0 {
                d.fix("E020", "layouts/error.html", "`{% else %}` without a matching `{% if ... %}`", FIX);
            }
        } else if inner == "end" || inner == "endif" {
            if depth == 0 {
                d.fix("E020", "layouts/error.html", format!("`{{% {inner} %}}` without a matching `{{% if ... %}}`"), FIX);
            } else {
                depth -= 1;
            }
        } else if let Some(cond) = inner.strip_prefix("if ") {
            let cond = cond.trim();
            let parsed = cond.split_once("==").or_else(|| cond.split_once("!="));
            let ok = if cond == "back" {
                true
            } else {
                match parsed {
                    Some((lhs, rhs)) => match lhs.trim() {
                        "status" => rhs.trim().parse::<u16>().is_ok(),
                        "code" | "back" => {
                            let r = rhs.trim();
                            r.len() >= 2 && r.starts_with('"') && r.ends_with('"')
                        }
                        _ => false,
                    },
                    None => false,
                }
            };
            if !ok {
                d.fix("E020", "layouts/error.html", format!("unsupported condition `{{% {inner} %}}` in layouts/error.html"), FIX);
            }
            depth += 1;
        } else {
            d.fix("E020", "layouts/error.html", format!("unsupported tag `{{% {inner} %}}` in layouts/error.html"), FIX);
        }
    }
    if depth > 0 {
        d.fix("E020", "layouts/error.html", "unclosed `{% if ... %}` block (missing `{% end %}`)", FIX);
    }
}

/// The effective HTTP response headers that the server emits for `s` (default security headers
/// including any `[security]` CSP from `kumi.toml`, overlaid with per-script `[headers]`).
pub fn effective_headers(app: &App, s: &Spec) -> Vec<(String, String)> {
    const BUILTIN_CSP: &str = "default-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; base-uri 'none'; form-action 'self'";
    let mut out: Vec<(String, String)> =
        vec![("x-content-type-options".to_string(), "nosniff".to_string()), ("referrer-policy".to_string(), "same-origin".to_string())];
    let is_html = s.kind == Kind::Page && s.file_out.is_none() && s.redirect.is_none();
    let sealed = if is_html && s.sandbox { sandbox_headers(app, s) } else { Vec::new() };
    if is_html && !s.sandbox {
        let merged_page_csp = page_csp(app, s);
        let base_csp = merged_page_csp.as_deref().or(app.security_csp.as_deref()).unwrap_or(BUILTIN_CSP);
        if let Some(ancestors) = &s.frame_ancestors {
            if ancestors.len() == 1 && ancestors[0] == "'none'" {
                out.push(("x-frame-options".to_string(), "DENY".to_string()));
            } else if ancestors.len() == 1 && ancestors[0] == "'self'" {
                out.push(("x-frame-options".to_string(), "SAMEORIGIN".to_string()));
            }
            out.push(("content-security-policy".to_string(), format!("{base_csp}; frame-ancestors {}", ancestors.join(" "))));
        } else {
            out.push(("x-frame-options".to_string(), "DENY".to_string()));
            out.push(("content-security-policy".to_string(), base_csp.to_string()));
        }
    }
    for (k, v) in app.headers.iter().chain(&sealed).chain(&s.headers) {
        if v.is_empty() {
            out.retain(|(ek, _)| !ek.eq_ignore_ascii_case(k));
        } else if let Some(slot) = out.iter_mut().find(|(ek, _)| ek.eq_ignore_ascii_case(k)) {
            slot.1 = v.clone();
        } else {
            out.push((k.to_ascii_lowercase(), v.clone()));
        }
    }
    out
}

/// Load the whole app and run the L0 checks. Returns None when kumi.toml itself is unusable.
pub fn load(root: &Path, d: &mut Diags) -> Option<App> {
    let t = read_toml(&root.join("kumi.toml"), "kumi.toml", d)?;
    // Which format the app's files are written in (and any pinned kumi version) is checked
    // first, and in one place (upgrade.rs): a file of another format is not judged by this one's rules.
    if !crate::upgrade::accept_root(root, &t, d) {
        return None;
    }
    known(
        &t,
        &[
            "name",
            "format",
            "kumi",
            "database",
            "schema",
            "seed",
            "login",
            "default_layout",
            "invariant",
            "fixtures",
            "mobile",
            "desktop",
            "api_keys",
            "jwt",
            "ui",
            "security",
            "headers",
            "cors",
            "vendors",
            "sessions",
            "messages",
            "static",
            "http",
            "locale",
            "db",
            "jobs",
            "cloud",
            "ops",
        ],
        "kumi.toml",
        "kumi.toml",
        d,
    );
    let ops = parse_ops(&t, d);
    let default_layout = str_of(&t, "default_layout", "kumi.toml", "kumi.toml", d).map(str::to_string);
    let mut ui_css = false;
    let mut ui_preflight = true;
    let mut ui_nav = false;
    let mut ui_lang: Option<String> = None;
    match t.get("ui") {
        None => {}
        Some(Value::Table(ut)) => {
            known(ut, &["tailwind", "css", "preflight", "lang", "nav"], "[ui]", "kumi.toml", d);
            let tw = bool_of(ut, "tailwind", "[ui]", "kumi.toml", d);
            let css = bool_of(ut, "css", "[ui]", "kumi.toml", d);
            ui_css = tw || css;
            ui_nav = bool_of(ut, "nav", "[ui]", "kumi.toml", d);
            if let Some(v) = ut.get("preflight") {
                match v.as_bool() {
                    Some(b) => ui_preflight = b,
                    None => d.fix("E004", "kumi.toml", "[ui]: `preflight` must be true or false", "write `preflight = false` to omit the built-in reset"),
                }
            }
            if let Some(lang) = str_of(ut, "lang", "[ui]", "kumi.toml", d) {
                if !lang.is_empty() && lang.len() <= 35 && lang.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
                    ui_lang = Some(lang.to_string());
                } else {
                    d.fix("E004", "kumi.toml", format!("[ui]: invalid lang `{lang}`"), "write a BCP 47 tag such as `lang = \"da\"` or `lang = \"en-US\"`");
                }
            }
        }
        Some(_) => d.fix("E004", "kumi.toml", "`ui` must be a table", "write `[ui]` with `tailwind = true` or `css = true`"),
    }
    let (security_csp, security_dev_csp, security_dirs) = parse_security(&t, d);
    let app_headers = t.get("headers").map(|v| parse_headers_value(v, "kumi.toml", d)).unwrap_or_default();
    let app_cors = t.get("cors").map(|v| parse_cors_value(v, "[cors]", "kumi.toml", d));
    let vendors = parse_vendors(&t, d);
    let mut session_max_age: Option<i64> = None;
    let mut session_idle_timeout: Option<i64> = None;
    match t.get("sessions") {
        None => {}
        Some(Value::Table(st)) => {
            known(st, &["max_age", "idle_timeout"], "[sessions]", "kumi.toml", d);
            if let Some(secs) = int_of(st, "max_age", "[sessions]", "kumi.toml", d) {
                if (60..=31_536_000).contains(&secs) {
                    session_max_age = Some(secs);
                } else {
                    d.fix(
                        "E004",
                        "kumi.toml",
                        format!("[sessions] max_age: `{secs}` must be between 60 and 31536000 seconds"),
                        "write a lifetime in seconds between 1 minute and 365 days, for example `max_age = 604800` (7 days)",
                    );
                }
            }
            if let Some(secs) = int_of(st, "idle_timeout", "[sessions]", "kumi.toml", d) {
                if (60..=31_536_000).contains(&secs) {
                    session_idle_timeout = Some(secs);
                } else {
                    d.fix(
                        "E004",
                        "kumi.toml",
                        format!("[sessions] idle_timeout: `{secs}` must be between 60 and 31536000 seconds"),
                        "write a sliding idle timeout in seconds between 1 minute and 365 days, for example `idle_timeout = 1800` (30 minutes)",
                    );
                }
            }
        }
        Some(_) => {
            d.fix("E004", "kumi.toml", "`sessions` must be a table", "write `[sessions]` with `max_age = 604800` and/or `idle_timeout = 1800` (seconds)")
        }
    }
    const MESSAGE_KEYS: &[&str] =
        &["unauthorized", "forbidden", "not_found", "rate_limited", "cross_origin", "invalid", "internal", "script_stuck", "insufficient_storage", "envelope"];
    let mut messages: Vec<(String, String)> = Vec::new();
    let mut error_envelope_message = false;
    match t.get("messages") {
        None => {}
        Some(Value::Table(mt)) => {
            known(mt, MESSAGE_KEYS, "[messages]", "kumi.toml", d);
            for (k, v) in mt {
                if !MESSAGE_KEYS.contains(&k.as_str()) {
                    continue;
                }
                if k == "envelope" {
                    match v.as_str() {
                        Some("standard") => {}
                        Some("message-as-error") => error_envelope_message = true,
                        _ => d.fix(
                            "E004",
                            "kumi.toml",
                            "[messages]: `envelope` must be \"standard\" or \"message-as-error\"",
                            "write `envelope = \"message-as-error\"` to emit `{\"error\": \"<message>\"}` on JSON errors",
                        ),
                    }
                    continue;
                }
                match v.as_str() {
                    Some(text) if !text.is_empty() && !text.bytes().any(|b| b < 0x20 || b == 0x7f) => {
                        messages.push((k.clone(), text.to_string()));
                    }
                    _ => d.fix(
                        "E004",
                        "kumi.toml",
                        format!("[messages]: `{k}` must be a non-empty single-line string"),
                        format!("write `{k} = \"Custom error message\"` under [messages]"),
                    ),
                }
            }
        }
        Some(_) => d.fix(
            "E004",
            "kumi.toml",
            "`messages` must be a table of built-in error code overrides",
            "write `[messages]` with keys such as `unauthorized`, `forbidden`, `not_found`, `rate_limited`, `envelope`",
        ),
    }
    let mut extra_static_roots: Vec<String> = Vec::new();
    match t.get("static") {
        None => {}
        Some(Value::Table(st)) => {
            known(st, &["root"], "[static]", "kumi.toml", d);
            for name in strings_of(st, "root", "[static]", "kumi.toml", d) {
                let clean = name.trim_start_matches('/');
                let ok = !clean.is_empty() && !clean.contains("..") && !clean.contains('\\') && !clean.starts_with('.');
                if !ok {
                    d.fix(
                        "E004",
                        "kumi.toml",
                        format!("[static] root: `{name}` is not a valid relative file path under static/"),
                        "name a file inside static/, for example `root = [\"badge.svg\", \"embed.js\"]`",
                    );
                } else {
                    extra_static_roots.push(clean.to_string());
                }
            }
        }
        Some(_) => d.fix("E004", "kumi.toml", "`static` must be a table", "write `[static]` with `root = [\"badge.svg\", \"embed.js\"]`"),
    }
    let mut default_user_agent: Option<String> = None;
    match t.get("http") {
        None => {}
        Some(Value::Table(ht)) => {
            known(ht, &["user_agent"], "[http]", "kumi.toml", d);
            match ht.get("user_agent") {
                None => {}
                Some(Value::String(ua)) if !ua.is_empty() && ua.len() <= 200 && ua.bytes().all(|b| (0x20..0x7f).contains(&b)) => {
                    default_user_agent = Some(ua.clone());
                }
                Some(_) => d.fix(
                    "E004",
                    "kumi.toml",
                    "[http]: `user_agent` must be a non-empty printable ASCII string of at most 200 characters",
                    "write `[http]\nuser_agent = \"MyAppBot/1.0 (+https://example.com/bot)\"`",
                ),
            }
        }
        Some(_) => d.fix("E004", "kumi.toml", "`http` must be a table", "write `[http]` with `user_agent = \"MyAppBot/1.0\"`"),
    }
    let locale = parse_locale(&t, d);
    let database = match str_of(&t, "database", "kumi.toml", "kumi.toml", d) {
        None | Some("sqlite") => Database::Sqlite,
        Some("postgres") => Database::Postgres,
        Some(other) => {
            d.fix("E003", "kumi.toml", format!("unknown database `{other}`"), "database is \"sqlite\" (the default) or \"postgres\"");
            Database::Sqlite
        }
    };
    let mut external_migrations = false;
    let mut runtime_schema: Option<String> = None;
    let mut live_triggers_override: Option<bool> = None;
    let mut db_server_version: Option<u32> = None;
    match t.get("db") {
        None => {}
        Some(Value::Table(dbt)) => {
            known(dbt, &["migrations", "runtime_schema", "live_triggers", "server_version"], "[db]", "kumi.toml", d);
            match str_of(dbt, "migrations", "[db]", "kumi.toml", d) {
                None | Some("kumi") => {}
                Some("external") => external_migrations = true,
                Some(other) => d.fix(
                    "E004",
                    "kumi.toml",
                    format!("[db]: unknown migrations mode `{other}`"),
                    "write `migrations = \"kumi\"` (the default) or `migrations = \"external\"` when another tool owns the database schema",
                ),
            }
            if let Some(rs) = str_of(dbt, "runtime_schema", "[db]", "kumi.toml", d) {
                let valid = is_ident(rs) && !rs.starts_with("pg_") && rs != "information_schema";
                if !valid {
                    d.fix(
                        "E004",
                        "kumi.toml",
                        format!("[db]: invalid runtime_schema `{rs}`"),
                        "use a lower-case SQL identifier (letters, digits, underscores), e.g. `runtime_schema = \"kumi_app\"`",
                    );
                } else if database != Database::Postgres {
                    d.fix(
                        "E003",
                        "kumi.toml",
                        "[db]: `runtime_schema` is only supported with `database = \"postgres\"`",
                        "remove `runtime_schema` for SQLite, or switch to `database = \"postgres\"`",
                    );
                } else {
                    runtime_schema = Some(rs.to_string());
                }
            }
            if let Some(v) = dbt.get("live_triggers") {
                match v.as_bool() {
                    Some(b) => {
                        if database != Database::Postgres {
                            d.fix(
                                "E003",
                                "kumi.toml",
                                "[db]: `live_triggers` is only supported with `database = \"postgres\"`",
                                "remove `live_triggers` for SQLite, or switch to `database = \"postgres\"`",
                            );
                        } else {
                            live_triggers_override = Some(b);
                        }
                    }
                    None => {
                        d.fix("E004", "kumi.toml", "[db]: `live_triggers` must be true or false", "write `live_triggers = true` or `live_triggers = false`")
                    }
                }
            }
            match dbt.get("server_version") {
                None => {}
                Some(Value::Integer(n)) if (16..=99).contains(n) => {
                    if database != Database::Postgres {
                        d.fix(
                            "E003",
                            "kumi.toml",
                            "[db]: `server_version` is only supported with `database = \"postgres\"`",
                            "remove `server_version` for SQLite, or switch to `database = \"postgres\"`",
                        );
                    } else {
                        db_server_version = Some(*n as u32);
                    }
                }
                Some(_) => d.fix(
                    "E004",
                    "kumi.toml",
                    "[db]: `server_version` must be a PostgreSQL major version integer of 16 or newer",
                    "write e.g. `server_version = 17` under `[db]`",
                ),
            }
        }
        Some(_) => d.fix(
            "E004",
            "kumi.toml",
            "`db` must be a table",
            "write `[db]` with `migrations = \"external\"`, `runtime_schema = \"kumi\"`, or `server_version = 17`",
        ),
    }
    let mut schedules_default_off = false;
    match t.get("jobs") {
        None => {}
        Some(Value::Table(jt)) => {
            known(jt, &["schedules_default"], "[jobs]", "kumi.toml", d);
            match str_of(jt, "schedules_default", "[jobs]", "kumi.toml", d) {
                None | Some("all") => {}
                Some("off") => schedules_default_off = true,
                Some(other) => d.fix(
                    "E004",
                    "kumi.toml",
                    format!("[jobs]: unknown schedules_default `{other}`"),
                    "write `schedules_default = \"all\"` (the default) or `schedules_default = \"off\"` (overridden by KUMI_SCHEDULES)",
                ),
            }
        }
        Some(_) => d.fix("E004", "kumi.toml", "`jobs` must be a table", "write `[jobs]` with `schedules_default = \"off\"` or `\"all\"`"),
    }
    let mut fixtures = BTreeMap::new();
    match t.get("fixtures") {
        Some(Value::Table(ft)) => {
            for (k, v) in ft {
                match v.as_str() {
                    Some(sql) => {
                        fixtures.insert(k.to_string(), sql.to_string());
                    }
                    None => d.fix(
                        "E004",
                        "kumi.toml",
                        format!("fixture `{k}` must be a string of SQL"),
                        format!("write `{k} = \"INSERT INTO ... VALUES (...)\"` under [fixtures]"),
                    ),
                }
            }
        }
        Some(_) => d.fix(
            "E004",
            "kumi.toml",
            "`fixtures` must be a table of name = \"SQL\"",
            "write `[fixtures]` with one line per fixture: `ada = \"INSERT INTO users (id, name) VALUES (7, 'Ada')\"`",
        ),
        None => {}
    }
    // Also load `fixtures/<name>.sql` files so large apps can keep modular SQL fixtures on disk
    // with optional `-- requires: a, b` dependency headers.
    let fixtures_dir = root.join("fixtures");
    if let Ok(rd) = std::fs::read_dir(&fixtures_dir) {
        let mut files: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "sql")).collect();
        files.sort();
        for p in files {
            let Some(stem) = p.file_stem().and_then(|s| s.to_str()) else { continue };
            let rel = format!("fixtures/{stem}.sql");
            if !is_ident(stem) {
                d.fix(
                    "E004",
                    &rel,
                    format!("fixture file name `{stem}` is not a valid identifier"),
                    "use lower-case letters, digits and underscores, e.g. fixtures/demo_user.sql",
                );
                continue;
            }
            if fixtures.contains_key(stem) {
                d.fix("E004", &rel, format!("fixture `{stem}` is defined both in [fixtures] (kumi.toml) and in {rel}"), "keep the fixture in one place");
                continue;
            }
            match std::fs::read_to_string(&p) {
                Ok(sql) => {
                    fixtures.insert(stem.to_string(), sql);
                }
                Err(e) => d.fix("E004", &rel, format!("cannot read fixture file `{rel}`: {e}"), "ensure the file is readable UTF-8 SQL"),
            }
        }
    }
    // Validate `-- requires: a, b` dependencies across fixtures and detect cycles.
    for (fname, sql) in &fixtures {
        for dep in fixture_requires(sql) {
            if !fixtures.contains_key(&dep) {
                let names: Vec<&str> = fixtures.keys().map(|k| k.as_str()).collect();
                d.fix("E004", "kumi.toml", format!("fixture `{fname}` requires unknown fixture `{dep}`"), format!("available fixtures: {}", names.join(", ")));
            }
        }
    }
    for fname in fixtures.keys() {
        let mut stack = vec![fname.as_str()];
        let mut visiting = vec![fname.as_str()];
        fn check_cycle<'a>(
            cur: &'a str,
            fixtures: &'a BTreeMap<String, String>,
            visiting: &mut Vec<&'a str>,
            visited: &mut BTreeSet<&'a str>,
        ) -> Option<Vec<String>> {
            if let Some(sql) = fixtures.get(cur) {
                for dep in fixture_requires(sql) {
                    if let Some((k, _)) = fixtures.get_key_value(&dep) {
                        let k_str = k.as_str();
                        if let Some(pos) = visiting.iter().position(|x| *x == k_str) {
                            let mut cyc: Vec<String> = visiting[pos..].iter().map(|s| (*s).to_string()).collect();
                            cyc.push(k_str.to_string());
                            return Some(cyc);
                        }
                        if !visited.contains(k_str) {
                            visiting.push(k_str);
                            if let Some(cyc) = check_cycle(k_str, fixtures, visiting, visited) {
                                return Some(cyc);
                            }
                            visiting.pop();
                        }
                    }
                }
            }
            visited.insert(cur);
            None
        }
        let mut visited = BTreeSet::new();
        let _ = &mut stack;
        if let Some(cyc) = check_cycle(fname.as_str(), &fixtures, &mut visiting, &mut visited) {
            d.fix("E004", "kumi.toml", format!("fixture dependency cycle: {}", cyc.join(" -> ")), "remove the cycle from `-- requires:` lines");
            break;
        }
    }
    let name = str_of(&t, "name", "kumi.toml", "kumi.toml", d).unwrap_or("").to_string();
    if !is_ident(&name) {
        d.fix("E003", "kumi.toml", "missing or invalid `name`", "add name = \"my_app\" (lower-case letters, digits, underscores)");
        return None;
    }
    let schema_file = str_of(&t, "schema", "kumi.toml", "kumi.toml", d).unwrap_or("schema.sql").to_string();
    let schema = read_schema(root, &schema_file)
        .map_err(|why| d.fix("E003", "kumi.toml", why, "create schema.sql with the CREATE TABLE statements and use readable UTF-8 schema fragments"))
        .ok()?;
    let mut seed_file = str_of(&t, "seed", "kumi.toml", "kumi.toml", d).map(str::to_string);
    let mut seed_parts_loaded: Vec<(String, String)> = Vec::new();
    let seed_base_path = seed_file.as_deref().map(|f| root.join(f));
    if let Some(f) = &seed_file {
        match std::fs::read_to_string(root.join(f)) {
            Ok(s) => seed_parts_loaded.push((f.clone(), s)),
            Err(e) => {
                d.fix("E003", "kumi.toml", format!("cannot read seed file `{f}`: {e}"), format!("create {f}, or remove the `seed` line from kumi.toml"));
            }
        }
    }
    match seed_parts(root) {
        Ok(paths) => {
            for path in paths {
                if seed_base_path.as_ref().is_some_and(|b| b == &path) {
                    continue;
                }
                let Some(fname) = path.file_name().and_then(|s| s.to_str()) else { continue };
                let rel = format!("seed/{fname}");
                match std::fs::read_to_string(&path) {
                    Ok(s) => seed_parts_loaded.push((rel, s)),
                    Err(e) => d.fix("E003", &rel, format!("cannot read seed fragment `{rel}`: {e}"), "ensure the file is readable UTF-8 SQL"),
                }
            }
        }
        Err(e) => d.fix("E003", "seed", format!("cannot list seed files: {e}"), "ensure seed/ is a readable directory"),
    }
    let seed = if seed_parts_loaded.is_empty() {
        None
    } else {
        if seed_file.is_none() {
            seed_file = Some(seed_parts_loaded[0].0.clone());
        }
        let mut combined = String::new();
        for (idx, (_, sql)) in seed_parts_loaded.iter().enumerate() {
            if idx > 0 {
                // A trailing line comment or missing final semicolon must not swallow the next file.
                combined.push_str("\n;\n");
            }
            combined.push_str(sql);
        }
        Some(combined)
    };
    let mut layouts = BTreeMap::new();
    let mut error_page = None;
    if let Ok(rd) = std::fs::read_dir(root.join("layouts")) {
        for e in rd.flatten() {
            let p = e.path();
            if p.extension().is_some_and(|x| x == "html")
                && let (Some(stem), Ok(src)) = (p.file_stem().and_then(|s| s.to_str()), std::fs::read_to_string(&p))
            {
                if stem == "error" {
                    error_page = Some(src);
                    continue;
                }
                if !src.contains("{{ content }}") {
                    d.fix(
                        "E020",
                        &format!("layouts/{stem}.html"),
                        "a layout must contain {{ content }}",
                        "put {{ content }} where the page goes; {{ title }} is optional",
                    );
                }
                layouts.insert(stem.to_string(), src);
            }
        }
    }
    // Partials: read whole, and read as templates here so that one that cannot be parsed is
    // reported once, against its own file. What a partial may name depends on what it is
    // given, so that is checked where it is included.
    let mut partials = BTreeMap::new();
    if let Ok(rd) = std::fs::read_dir(root.join("partials")) {
        let mut files: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.is_file()).collect();
        files.sort();
        for p in files {
            let Some(fname) = p.file_name().and_then(|s| s.to_str()) else { continue };
            let file = format!("partials/{fname}");
            match (fname.strip_suffix(".html"), std::fs::read_to_string(&p)) {
                (Some(stem), Ok(src)) if is_ident(stem) => {
                    if let Err(e) = crate::tmpl::parse(&src) {
                        d.fix("E020", &file, e, "fix the tag on that line; the tags are {{ field }}, {{ field | money }}, {% for row in rows %}, {% if field %}, {% else %}, {% end %} and {% include \"file.html\" with value %}");
                    }
                    partials.insert(fname.to_string(), src);
                }
                (_, Err(e)) => d.fix("E001", &file, format!("cannot read: {e}"), "make it a file this user can read, written as UTF-8 text"),
                _ => d.fix(
                    "E020",
                    &file,
                    "a partial is named <name>.html, and the value it is given is called <name> inside it",
                    "rename it with lower-case letters, digits and underscores, starting with a letter (not a Rust keyword), ending in .html",
                ),
            }
        }
    }
    let mut error_partials = BTreeSet::new();
    if let Some(src) = &mut error_page {
        if src.contains("include") {
            match crate::tmpl::expand_error(src, &partials, &mut error_partials) {
                Ok(html) => *src = html,
                Err(why) => d.fix("E020", "layouts/error.html", why, "include an existing partial without arguments and remove any include cycle"),
            }
        }
        if !src.contains("{{ message }}") {
            d.fix("E020", "layouts/error.html", "the error page must contain {{ message }}", "put {{ message }} in the page or an included partial");
        }
        validate_error_template(src, d);
    }
    // Shared pure Rust helpers under `helpers/*.rs`: checked with the same static rules as
    // `body.rs` (pure, deterministic, bounded) plus a cross-helper acyclicity check so two
    // helper modules cannot recurse through each other.
    let mut helpers: Vec<(String, String)> = Vec::new();
    let mut helper_tests: Vec<(String, String, Vec<String>)> = Vec::new();
    if let Ok(rd) = std::fs::read_dir(root.join("helpers")) {
        let mut files: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.is_file()).collect();
        files.sort();
        for p in files {
            let Some(fname) = p.file_name().and_then(|s| s.to_str()) else { continue };
            if fname.starts_with('.') {
                continue;
            }
            let file = format!("helpers/{fname}");
            match (fname.strip_suffix(".rs"), std::fs::read_to_string(&p)) {
                (Some(stem), Ok(src)) if is_ident(stem) && stem != "helpers" && stem.ends_with("_test") => {
                    let fns = body::check_helper_test(&src, &file, d);
                    helper_tests.push((stem.to_string(), src, fns));
                }
                (Some(stem), Ok(src)) if is_ident(stem) && stem != "helpers" => {
                    body::check_helper(&src, &file, d);
                    helpers.push((stem.to_string(), src));
                }
                (_, Err(e)) => d.fix("E001", &file, format!("cannot read: {e}"), "make it a file this user can read, written as UTF-8 text"),
                _ => d.fix(
                    "E010",
                    &file,
                    "a helper module must be named <name>.rs with a valid Rust identifier (not `helpers`)",
                    "rename it with lower-case letters, digits and underscores, starting with a letter (not a Rust keyword), ending in .rs",
                ),
            }
        }
        // Check for cross-helper call cycles (`helpers::<other>`).
        let names: BTreeSet<&str> = helpers.iter().map(|(n, _)| n.as_str()).collect();
        let mut edges: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
        for (stem, src) in &helpers {
            let mut refs = BTreeSet::new();
            if let Ok(toks) = body::lex(src) {
                for w in toks.windows(3) {
                    if w[0].kind == body::Kind::Ident
                        && w[0].s == "helpers"
                        && w[1].kind == body::Kind::Punct
                        && w[1].s == "::"
                        && w[2].kind == body::Kind::Ident
                        && names.contains(w[2].s)
                    {
                        refs.insert(names.get(w[2].s).copied().unwrap());
                    }
                }
            }
            edges.insert(stem.as_str(), refs);
        }
        fn has_cycle<'a>(
            node: &'a str,
            edges: &BTreeMap<&'a str, BTreeSet<&'a str>>,
            visiting: &mut Vec<&'a str>,
            done: &mut BTreeSet<&'a str>,
        ) -> Option<String> {
            if let Some(pos) = visiting.iter().position(|&x| x == node) {
                let mut chain: Vec<&str> = visiting[pos..].to_vec();
                chain.push(node);
                return Some(chain.join(" -> "));
            }
            if done.contains(node) {
                return None;
            }
            visiting.push(node);
            if let Some(nexts) = edges.get(node) {
                for &next in nexts {
                    if let Some(c) = has_cycle(next, edges, visiting, done) {
                        return Some(c);
                    }
                }
            }
            visiting.pop();
            done.insert(node);
            None
        }
        let mut done = BTreeSet::new();
        for (stem, _) in &helpers {
            let mut visiting = Vec::new();
            if let Some(chain) = has_cycle(stem.as_str(), &edges, &mut visiting, &mut done) {
                d.fix(
                    "E010",
                    &format!("helpers/{stem}.rs"),
                    format!("helper modules call each other in a cycle: {chain}"),
                    "break the cycle so helpers form a directed acyclic graph (no recursion across helper files)",
                );
                break;
            }
        }
        // `super::<other>` is the other way to write it: files may know each other so, and a
        // function may still not come back to itself.
        if done.len() == helpers.len()
            && let Some(way) = body::recursion_across(&helpers)
        {
            let file = way[0].split("::").next().unwrap_or_default();
            d.fix(
                "E010",
                &format!("helpers/{file}.rs"),
                format!(
                    "the function `{}` can call itself through {}: recursion is not allowed in helpers",
                    way[0],
                    way[1..way.len() - 1].iter().map(|f| format!("`{f}`")).collect::<Vec<_>>().join(" and ")
                ),
                "a script must finish in bounded time and stack: use `for` over a collection or a range with an end",
            );
        }
    }
    // A layout with tags of its own is a template over title, content and actor.
    let mut actor_layouts: BTreeSet<String> = BTreeSet::new();
    for (stem, src) in &layouts {
        if !crate::tmpl::plain_layout(src) {
            match crate::tmpl::compile_layout(src, &partials, &mut String::new(), 0) {
                Ok(true) => {
                    actor_layouts.insert(stem.clone());
                }
                Ok(false) => {}
                Err(e) => d.fix("E020", &format!("layouts/{stem}.html"), e, crate::tmpl::LAYOUT_FIX),
            }
        }
    }
    let mut statics = Vec::new();
    let static_root = root.join("static");
    if std::fs::symlink_metadata(&static_root).is_ok_and(|m| m.is_dir()) {
        let mut files: Vec<(String, PathBuf)> = Vec::new();
        walk_static_dir(&static_root, &static_root, &mut files);
        files.sort_by(|a, b| a.0.cmp(&b.0));
        for (rel, p) in files {
            let ext = p.extension().and_then(|x| x.to_str()).map(str::to_ascii_lowercase);
            let ctype = match ext.as_deref() {
                Some("css") => "text/css",
                Some("js") => "text/javascript",
                Some("svg") => "image/svg+xml",
                Some("png") => "image/png",
                Some("jpg" | "jpeg") => "image/jpeg",
                Some("webp") => "image/webp",
                Some("avif") => "image/avif",
                Some("ico") => "image/x-icon",
                Some("txt") => "text/plain",
                Some("xml") => "application/xml",
                Some("json") => "application/json",
                Some("webmanifest") => "application/manifest+json",
                Some("woff2") => "font/woff2",
                _ => {
                    d.fix(
                        "E003",
                        &format!("static/{rel}"),
                        "unsupported static file type",
                        "supported: css, js, svg, png, jpg, jpeg, webp, avif, ico, txt, xml, json, webmanifest, woff2",
                    );
                    continue;
                }
            };
            statics.push((format!("/static/{rel}"), p, ctype));
        }
    }
    let mut specs = Vec::new();
    // Scripts whose spec could not be read far enough to know what they take.
    let mut unread: Vec<String> = Vec::new();
    let mut pairs: Vec<(String, String)> = Vec::new();
    let mut shared_queries = SharedQueries::default();
    for shard in dirs(&root.join("scripts"), || {}) {
        for script in dirs(&root.join("scripts").join(&shard), || shared_queries.load_shard(root, &shard, d)) {
            pairs.push((shard.clone(), script));
        }
    }
    // Shared app-level types (`types.toml`) and queries (`queries.toml`, `queries/*.toml`).
    let shared_types: Vec<TypeDef> = if root.join("types.toml").is_file() {
        match read_toml(&root.join("types.toml"), "types.toml", d) {
            Some(tt) => parse_types_table(&tt, &[], "types.toml", d)
                .into_iter()
                .map(|mut td| {
                    td.shared = true;
                    td
                })
                .collect(),
            None => Vec::new(),
        }
    } else {
        Vec::new()
    };
    let mut load_shared_queries = |path: &Path, rel: &str, d: &mut Diags| {
        let Some(qt) = read_toml(path, rel, d) else { return };
        for (qname, qv) in &qt {
            let ctx = format!("[{qname}]");
            name_ok(qname, "shared query", rel, d);
            let Value::Table(q) = qv else {
                d.fix("E004", rel, format!("{ctx} must be a table"), "write `[<name>]` with `sql = \"...\"` and `returns = \"...\"`");
                continue;
            };
            if shared_queries.app.contains_key(qname) {
                d.fix("E002", rel, format!("shared query `{qname}` is defined twice"), "give each shared query in queries.toml / queries/*.toml a unique name");
                continue;
            }
            if let Some(mut parsed) = parse_query_table(qname, q, &ctx, rel, d) {
                parsed.shared_source = Some((rel.to_string(), qname.clone()));
                shared_queries.app.insert(qname.clone(), parsed);
            }
        }
    };
    if root.join("queries.toml").is_file() {
        load_shared_queries(&root.join("queries.toml"), "queries.toml", d);
    }
    if let Ok(rd) = std::fs::read_dir(root.join("queries")) {
        let mut files: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.is_file() && p.extension().is_some_and(|x| x == "toml")).collect();
        files.sort();
        for p in files {
            if let Some(fname) = p.file_name().and_then(|s| s.to_str()) {
                load_shared_queries(&p, &format!("queries/{fname}"), d);
            }
        }
    }
    let shared_types_ref = &shared_types;
    let shared_queries_ref = &shared_queries;
    if pairs.len() >= 16 {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let workers = crate::driver::available_cpus().min(pairs.len());
        let next = AtomicUsize::new(0);
        let pairs_ref = &pairs;
        let run_worker = || {
            let mut out = Vec::new();
            loop {
                let idx = next.fetch_add(1, Ordering::Relaxed);
                let Some((shard, script)) = pairs_ref.get(idx) else { break };
                let mut local = Diags::default();
                let loaded = load_spec(root, shard, script, shared_types_ref, shared_queries_ref, &mut local);
                out.push((idx, loaded, format!("{shard}/{script}"), local));
            }
            out
        };
        let mut results: Vec<(usize, SpecLoad, String, Diags)> = std::thread::scope(|sc| {
            let handles: Vec<_> = (1..workers).map(|_| sc.spawn(run_worker)).collect();
            let mut all = run_worker();
            for h in handles {
                all.extend(h.join().unwrap());
            }
            all
        });
        results.sort_unstable_by_key(|(idx, _, _, _)| *idx);
        for (_, loaded, id, local) in results {
            d.list.extend(local.list);
            match loaded {
                SpecLoad::Loaded(s) => specs.push(*s),
                SpecLoad::EmptyDir => {}
                SpecLoad::Failed => unread.push(id),
            }
        }
    } else {
        for (shard, script) in &pairs {
            match load_spec(root, shard, script, shared_types_ref, shared_queries_ref, d) {
                SpecLoad::Loaded(s) => specs.push(*s),
                SpecLoad::EmptyDir => {}
                SpecLoad::Failed => unread.push(format!("{shard}/{script}")),
            }
        }
    }
    if specs.is_empty() && d.ok() {
        d.fix("E003", "kumi.toml", "no scripts found", "create one with: kumi new <shard>/<name>");
    }
    // A sandboxed page is a document of its own: no layout unless it names one.
    for s in specs.iter_mut().filter(|s| s.sandbox) {
        if s.json_page || s.file_out.is_some() || s.redirect.is_some() {
            d.fix(
                "E047",
                &s.file,
                "`sandbox = true` is only for pages that render view.html",
                "remove `sandbox`: JSON, a file and a redirect hold no page to seal",
            );
        }
        if s.island.is_some() {
            d.fix(
                "E047",
                &s.file,
                "a sandboxed page cannot have an island: it loads nothing from the app",
                "write the script inline in view.html, or put the island on the page around the iframe",
            );
        }
        s.layout.get_or_insert_default();
    }
    // Apply default_layout from kumi.toml to rendered pages that omit `layout`.
    // An explicit `layout = ""` opts a page out to bare HTML.
    if let Some(dl) = &default_layout {
        if !layouts.contains_key(dl) {
            d.fix("E020", "kumi.toml", format!("default_layout `{dl}` does not exist"), format!("create layouts/{dl}.html"));
        }
        for s in &mut specs {
            if s.kind == Kind::Page && s.file_out.is_none() && s.redirect.is_none() && !s.json_page {
                match s.layout.as_deref() {
                    None => s.layout = Some(dl.clone()),
                    Some("") => s.layout = None,
                    Some(_) => {}
                }
            }
        }
    } else {
        for s in &mut specs {
            if s.layout.as_deref() == Some("") {
                s.layout = None;
            }
        }
    }
    // Checks that need the whole app.
    let by_id: std::collections::HashMap<&str, &Spec> = specs.iter().map(|s| (s.id.as_str(), s)).collect();
    let mut routes: BTreeMap<String, &str> = BTreeMap::new();
    for s in &specs {
        if s.cache.as_ref().is_some_and(|c| c.mode == CacheMode::Shared)
            && !s.json_page
            && s.file_out.is_none()
            && let Some(lname) = s.layout.as_deref()
            && actor_layouts.contains(lname)
        {
            d.fix(
                "E047",
                &s.file,
                format!("`cache.shared = true` page uses layout `layouts/{lname}.html`, which reads `actor` (that would leak one caller's HTML to another)"),
                "use a caller-free layout, set `layout = \"\"`, use `format = \"json\"`, or switch to `cache = { per = \"actor\" }`",
            );
        }
        if s.kind != Kind::Job {
            let shape: String = s.path.iter().map(|g| if let Seg::Lit(l) = g { format!("/{l}") } else { "/:".to_string() }).collect();
            if let Some(other) = routes.insert(format!("{} {shape}", s.method), &s.id) {
                d.fix(
                    "E007",
                    &s.file,
                    format!("route {} {} is already taken by {other}", s.method, if shape.is_empty() { "/" } else { &shape }),
                    "give one of the two scripts another route: a method and a path belong to one script",
                );
            }
        }
        for j in &s.jobs {
            match by_id.get(j.as_str()).copied() {
                Some(x) if x.kind == Kind::Job => {}
                Some(_) => d.fix(
                    "E014",
                    &s.file,
                    format!("effects.jobs lists `{j}`, which is not a job"),
                    format!("list the id of a script with `kind = \"job\"` (`<shard>/<name>`), or give `{j}` that kind"),
                ),
                // The job is there, but what it takes is not known: this script cannot be built before it can.
                None if unread.contains(j) => d.fix(
                    "E014",
                    &s.file,
                    format!("effects.jobs lists `{j}`, whose own spec.toml has an error, so what the job takes is not known"),
                    format!("fix scripts/{j}/spec.toml first (its error is listed with this one)"),
                ),
                None => {
                    let jobs: Vec<&str> = specs.iter().filter(|x| x.kind == Kind::Job).map(|x| x.id.as_str()).collect();
                    d.fix("E014", &s.file, format!("effects.jobs lists unknown script `{j}`"), format!("jobs in this app: {}", jobs.join(", ")));
                }
            }
        }
        for ex in &s.examples {
            for f in &ex.fixtures {
                if !fixtures.contains_key(f) {
                    let names: Vec<&str> = fixtures.keys().map(|k| k.as_str()).collect();
                    d.fix("E013", &s.file, format!("example `{}` uses unknown fixture `{f}`", ex.name), format!("fixtures in kumi.toml: {}", names.join(", ")));
                }
            }
        }
        // An action's `form`: a page of the same shard, which can be shown from what the action is given.
        if let (Some(f), Kind::Action) = (&s.form, s.kind) {
            let pages_msg = || {
                let pages: Vec<&str> = specs.iter().filter(|x| x.kind == Kind::Page && x.shard == s.shard).map(|x| x.id.as_str()).collect();
                if pages.is_empty() { format!("shard `{}` has no page", s.shard) } else { format!("pages of shard `{}`: {}", s.shard, pages.join(", ")) }
            };
            match by_id.get(f.as_str()).copied() {
                None if unread.contains(f) => d.fix(
                    "E031",
                    &s.file,
                    format!("form names `{f}`, whose own spec.toml has an error, so what the page takes is not known"),
                    format!("fix scripts/{f}/spec.toml first (its error is listed with this one)"),
                ),
                None => {
                    d.fix("E031", &s.file, format!("form names unknown script `{f}`"), format!("name the page that holds this action's form; {}", pages_msg()))
                }
                Some(page) if page.kind != Kind::Page => d.fix(
                    "E031",
                    &s.file,
                    format!("form names `{f}`, which is not a page"),
                    format!("name the page that holds this action's form; {}", pages_msg()),
                ),
                Some(page) if page.shard != s.shard => d.fix(
                    "E031",
                    &s.file,
                    format!("form names `{f}`, a page of another shard"),
                    format!("a form's page and its action are in one shard (they are compiled together): move one of them; {}", pages_msg()),
                ),
                Some(page) if page.redirect.is_some() => d.fix(
                    "E031",
                    &s.file,
                    format!("form names `{f}`, which redirects and has no view.html"),
                    format!("name a page that renders the form; {}", pages_msg()),
                ),
                Some(page) if sealed(page) => d.fix(
                    "E047",
                    &s.file,
                    format!("form names `{f}`, a sandboxed page: shown again in this action's answer it would have the action's headers and no sandbox"),
                    format!("keep the form on a page of its own, outside the sandbox, and name that one, or remove `form`; {}", pages_msg()),
                ),
                Some(page) => {
                    // The page is shown again from the action's own request: what it needs must be in there.
                    for pf in page.input.iter().filter(|pf| pf.required()) {
                        match s.input.iter().find(|af| af.name == pf.name) {
                            Some(af) if af.ty == pf.ty && af.list == pf.list => {}
                            Some(af) => d.fix(
                                "E031",
                                &s.file,
                                format!("the form's page `{f}` takes `{}` as {}, but this action takes it as {}", pf.name, pf.ty.name(), af.ty.name()),
                                "give the field one type in both specs: the page is shown again from what the action was sent",
                            ),
                            None => d.fix(
                                "E031",
                                &s.file,
                                format!("the form's page `{f}` needs the input `{}`, which this action does not take", pf.name),
                                format!(
                                    "the page is shown again from what the action was sent: add {} to this action's [input] (and to its route or its form), or make it optional in the page",
                                    pf.name
                                ),
                            ),
                        }
                    }
                    for name in crate::tmpl::FORM_NAMES {
                        if page.output.iter().any(|o| o.name == name) {
                            d.fix(
                                "E031",
                                &s.file,
                                format!("the form's page `{f}` has an output field named `{name}`, which is what its view calls the form's state"),
                                format!("rename the output field `{name}` in scripts/{f}/spec.toml: in the view of a page that holds a form, `form`, `invalid` and `form_error` are taken"),
                            );
                        }
                    }
                }
            }
        }
        if let Some(l) = &s.layout
            && !layouts.contains_key(l)
        {
            d.fix("E020", &s.file, format!("layout `{l}` does not exist"), format!("create layouts/{l}.html"));
        }
    }
    // Register root well-known files from `static/` at `/<name>` as well as `/static/<name>`
    // unless a script route already claims `GET /<name>`.
    let mut root_aliases = Vec::new();
    for name in ["favicon.ico", "favicon.svg", "robots.txt", "sitemap.xml", "llms.txt", "og.png", "apple-touch-icon.png", "site.webmanifest"] {
        let static_url = format!("/static/{name}");
        let claimed = specs.iter().any(|s| s.kind != Kind::Job && s.method == "GET" && s.path.len() == 1 && matches!(&s.path[0], Seg::Lit(l) if l == name));
        if !claimed && let Some((_, path, ctype)) = statics.iter().find(|(u, _, _)| u == &static_url) {
            root_aliases.push((format!("/{name}"), path.clone(), *ctype));
        }
    }
    for name in &extra_static_roots {
        let static_url = format!("/static/{name}");
        let alias_url = format!("/{name}");
        if root_aliases.iter().any(|(u, _, _)| u == &alias_url) {
            continue;
        }
        match statics.iter().find(|(u, _, _)| u == &static_url) {
            Some((_, path, ctype)) => {
                let segs: Vec<&str> = name.split('/').collect();
                let claimed = specs.iter().any(|s| {
                    s.kind != Kind::Job
                        && s.method == "GET"
                        && s.path.len() == segs.len()
                        && s.path.iter().zip(&segs).all(|(p, want)| matches!(p, Seg::Lit(l) if l == want))
                });
                if !claimed {
                    root_aliases.push((alias_url, path.clone(), *ctype));
                }
            }
            None => d.fix(
                "E004",
                "kumi.toml",
                format!("[static] root names `{name}`, which is not in static/ (or has an unsupported file type)"),
                format!("place the file at static/{name} or remove `{name}` from [static] root"),
            ),
        }
    }
    statics.extend(root_aliases);
    version_static_refs(root, &mut layouts, &mut partials, &mut error_page, &mut specs, &mut statics);
    check_ui_attrs(&specs, &layouts, &partials, d);
    // Feature flags: one table for the whole app, with the columns the runtime reads.
    let mut flags_table: Option<&str> = None;
    for s in specs.iter().filter(|s| s.flags.is_some()) {
        let table = s.flags.as_deref().unwrap_or("");
        let fix = "flags names the app's flags table: flags = \"feature_flags\" under [effects], a table with the columns name (text), scope ('all', 'user' or 'team'), subject_id (a whole number) and enabled (0 or 1). `kumi add feature-flags` brings one";
        let found =
            crate::land::statements(&schema).0.into_iter().find(|st| crate::land::object_of(&st.norm).is_some_and(|(o, _)| o == format!("table:{table}")));
        match found {
            None => d.fix("E045", &s.file, format!("effects.flags names `{table}`, and the schema has no such table"), fix),
            Some(st) => {
                let have: Vec<String> = crate::migrate::table_columns(&st.norm).into_iter().map(|(n, _)| n).collect();
                let missing: Vec<&str> = kumi_rt::flags::COLUMNS.into_iter().filter(|c| !have.iter().any(|h| h == c)).collect();
                if !missing.is_empty() {
                    d.fix("E045", &s.file, format!("effects.flags names `{table}`, which has no column {}", missing.join(", ")), fix);
                }
            }
        }
        match flags_table {
            Some(first) if first != table => d.fix(
                "E045",
                &s.file,
                format!("effects.flags names `{table}`, and another script names `{first}`: an app has one flags table"),
                format!("write flags = \"{first}\" here too; the server keeps one table in memory"),
            ),
            _ => flags_table = Some(table),
        }
    }
    // On kumi's own PostgreSQL server every app has a role of its own for checking and testing.
    if database == Database::Postgres {
        crate::pg::use_app(&name, root);
    }
    let api_keys = api_keys_of(&t, database, &schema, d);
    let jwt = jwt_of(&t, database, &schema, d);
    {
        let mut bucket_limits: BTreeMap<&str, (&str, &str, kumi_rt::ratelimit::Limit)> = BTreeMap::new();
        for s in &specs {
            if let (Some(bucket), Some(lim)) = (s.limit_bucket.as_deref(), s.limit.as_deref())
                && let Ok(parsed) = kumi_rt::ratelimit::parse(lim)
            {
                if let Some((first_id, first_lim, first_parsed)) = bucket_limits.get(bucket) {
                    if first_parsed != &parsed {
                        d.fix(
                            "E043",
                            &s.file,
                            format!("`limit_bucket = \"{bucket}\"` declares `{lim}`, but `{first_id}` uses `{first_lim}` for the same bucket"),
                            "use the same `limit` rule on every script that shares a `limit_bucket`",
                        );
                    }
                } else {
                    bucket_limits.insert(bucket, (&s.id, lim, parsed));
                }
            }
        }
    }
    if api_keys.is_none() {
        for s in &specs {
            if s.actor == ActorRule::Key {
                d.fix(
                    "E003",
                    &s.file,
                    "`actor = \"key\"` takes API keys only, but kumi.toml declares no [api_keys]: nobody could call this",
                    "add [api_keys] with a `query` to kumi.toml (`kumi add api-keys` brings the table), or use actor = \"user\"",
                );
            }
            if let Some(lim) = &s.limit
                && kumi_rt::ratelimit::parse(lim).is_ok_and(|l| l.per == kumi_rt::ratelimit::Per::Key)
            {
                d.fix(
                    "E043",
                    &s.file,
                    format!("limit `{lim}` counts per key, but kumi.toml declares no [api_keys]"),
                    "add [api_keys] to kumi.toml, or count by `per actor` / `per address`",
                );
            }
            for ex in &s.examples {
                if ex.actor.as_ref().is_some_and(|a| a.key_id.is_some()) {
                    d.fix(
                        "E013",
                        &s.file,
                        format!("example `{}` sets `key_id` on its actor, but kumi.toml declares no [api_keys]", ex.name),
                        "add [api_keys] to kumi.toml, or remove `key_id` from this example",
                    );
                }
                if ex.api_key.is_some() {
                    d.fix(
                        "E013",
                        &s.file,
                        format!("example `{}` sets `api_key`, but kumi.toml declares no [api_keys]", ex.name),
                        "add [api_keys] to kumi.toml, or remove `api_key` from this example",
                    );
                }
            }
        }
    }
    for s in &mut specs {
        for ex in &mut s.examples {
            match ex.auth_refused {
                Some("any") => {
                    if api_keys.is_none() && jwt.is_empty() {
                        d.fix(
                            "E013",
                            &s.file,
                            format!("example `{}` sets `auth_refused = true`, but kumi.toml declares neither [api_keys] nor [jwt]", ex.name),
                            "add [api_keys] or [jwt] to kumi.toml, or remove `auth_refused` from this example",
                        );
                    } else {
                        ex.auth_refused = Some(if api_keys.is_some() { "api_key" } else { "jwt" });
                    }
                }
                Some("api_key") if api_keys.is_none() => {
                    d.fix(
                        "E013",
                        &s.file,
                        format!("example `{}` sets `auth_refused = \"api_key\"`, but kumi.toml does not declare [api_keys]", ex.name),
                        "add [api_keys] to kumi.toml, or use `auth_refused = \"jwt\"`",
                    );
                }
                Some("jwt") if jwt.is_empty() => {
                    d.fix(
                        "E013",
                        &s.file,
                        format!("example `{}` sets `auth_refused = \"jwt\"`, but kumi.toml does not declare [jwt]", ex.name),
                        "add [jwt] to kumi.toml, or use `auth_refused = \"api_key\"`",
                    );
                }
                _ => {}
            }
        }
    }
    // Static CSP check: warn when views/layouts/partials contain inline `<script>` or `on*=`
    // handlers that the default CSP (`script-src 'self'`) will block in the browser.
    let allows_inline_script = security_csp
        .as_deref()
        .is_some_and(|csp| csp.split(';').map(str::trim).find(|dir| dir.starts_with("script-src ")).is_some_and(|dir| dir.contains("'unsafe-inline'")));
    // An app or a page with a policy of its own is not under the default one.
    if !allows_inline_script && !sets_csp(&app_headers) {
        for (name, html) in &layouts {
            warn_inline_csp(&format!("layouts/{name}.html"), html);
        }
        for (name, html) in &partials {
            warn_inline_csp(&format!("partials/{name}"), html);
        }
        for s in specs.iter().filter(|s| !s.sandbox && !sets_csp(&s.headers)) {
            if let Some(html) = &s.view {
                warn_inline_csp(&format!("scripts/{}/view.html", s.id), html);
            }
            if let Some(html) = &s.head {
                warn_inline_csp(&format!("scripts/{}/head.html", s.id), html);
            }
        }
    }

    for s in &specs {
        for vname in &s.vendors {
            if !vendors.contains_key(vname) {
                let known_names: Vec<&str> = vendors.keys().map(String::as_str).collect();
                d.fix(
                    "E004",
                    &s.file,
                    format!("`vendors` names `{vname}`, which is not declared under [vendors] in kumi.toml"),
                    if known_names.is_empty() {
                        format!("add `[vendors.{vname}]` to kumi.toml with its CSP source lists")
                    } else {
                        format!("declared vendors in kumi.toml: {}; or add `[vendors.{vname}]`", known_names.join(", "))
                    },
                );
            }
        }
    }

    let mut invariants = Vec::new();
    let mut invariant_files: BTreeMap<String, String> = BTreeMap::new();
    let mut push_invariants = |list: Vec<Invariant>, rel: &str, d: &mut Diags| {
        for inv in list {
            if let Some(prev) = invariant_files.get(&inv.name) {
                let msg = if prev == rel {
                    format!("invariant `{}` is defined twice in {rel}", inv.name)
                } else {
                    format!("invariant `{}` is defined both in {prev} and in {rel}", inv.name)
                };
                d.fix("E002", rel, msg, "give each invariant a unique name, or remove the duplicate");
                continue;
            }
            invariant_files.insert(inv.name.clone(), rel.to_string());
            invariants.push(inv);
        }
    };
    push_invariants(parse_invariants(&t, "kumi.toml", d), "kumi.toml", d);
    match invariant_parts(root) {
        Ok(paths) => {
            for path in paths {
                let Some(fname) = path.file_name().and_then(|s| s.to_str()) else { continue };
                let rel = format!("invariants/{fname}");
                if let Some(it) = read_toml(&path, &rel, d) {
                    let parsed = parse_invariant_toml(&it, &rel, d);
                    push_invariants(parsed, &rel, d);
                }
            }
        }
        Err(e) => d.fix("E001", "invariants", format!("cannot list invariant files: {e}"), "ensure invariants/ is a readable directory"),
    }

    let info = app_info(&t, &name);
    let login = str_of(&t, "login", "kumi.toml", "kumi.toml", d).map(str::to_string);
    Some(App {
        root: root.to_path_buf(),
        name,
        database,
        schema,
        seed,
        seed_file,
        seed_parts: seed_parts_loaded,
        seed_ids: Vec::new(),
        test_sql_literals: Default::default(),
        api_keys,
        jwt,
        login,
        invariants,
        invariant_files,
        layouts,
        partials,
        helpers,
        helper_groups: Default::default(),
        helper_tests,
        fixtures,
        shared_types,
        error_page,
        error_partials,
        statics,
        ui_css,
        ui_preflight,
        ui_nav,
        app_info: info,
        ui_lang,
        ui_css_href: None,
        security_csp,
        security_dev_csp,
        security_dirs,
        vendors,
        headers: app_headers,
        cors: app_cors.filter(|c| !c.origins.is_empty() || c.origins_env.is_some()),
        messages,
        error_envelope_message,
        default_user_agent,
        locale,
        session_max_age,
        session_idle_timeout,
        ops,
        external_migrations,
        runtime_schema,
        live_triggers: live_triggers_override.unwrap_or(!external_migrations),
        db_server_version,
        schedules_default_off,
        specs,
        written: t,
    })
}

fn script_type_mime(attrs: &str) -> Option<&str> {
    let bytes = attrs.as_bytes();
    let mut i = 0;
    while i + 4 <= bytes.len() {
        let prev_ok = i == 0 || bytes[i - 1].is_ascii_whitespace();
        if prev_ok && &bytes[i..i + 4] == b"type" {
            let mut j = i + 4;
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if j < bytes.len() && bytes[j] == b'=' {
                j += 1;
                while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                let raw = if j < bytes.len() && (bytes[j] == b'"' || bytes[j] == b'\'') {
                    let q = bytes[j];
                    j += 1;
                    let start = j;
                    while j < bytes.len() && bytes[j] != q {
                        j += 1;
                    }
                    &attrs[start..j]
                } else {
                    let start = j;
                    while j < bytes.len() && !bytes[j].is_ascii_whitespace() {
                        j += 1;
                    }
                    &attrs[start..j]
                };
                return Some(raw.split(';').next().unwrap_or("").trim());
            }
        }
        i += 1;
    }
    None
}

fn is_non_js_script_type(attrs: &str) -> bool {
    matches!(
        script_type_mime(attrs),
        Some("application/json" | "application/ld+json" | "text/plain" | "text/template" | "text/html" | "application/xml" | "text/xml")
    )
}

fn warn_inline_csp(file: &str, html: &str) {
    const EVENTS: &[&str] = &[
        "onclick=",
        "onchange=",
        "onsubmit=",
        "onload=",
        "onerror=",
        "oninput=",
        "onkeydown=",
        "onkeyup=",
        "onfocus=",
        "onblur=",
        "onmouseover=",
        "onmouseout=",
    ];
    if !crate::graph::contains_ascii_ci(html, b"<script") && !EVENTS.iter().any(|ev| crate::graph::contains_ascii_ci(html, ev.as_bytes())) {
        return;
    }
    let lower = html.to_ascii_lowercase();
    let mut inline_script = false;
    let mut rest = lower.as_str();
    while let Some(at) = rest.find("<script") {
        let after = &rest[at + 7..];
        let next = after.as_bytes().first().copied().unwrap_or(0);
        if next != b'>' && !next.is_ascii_whitespace() {
            rest = after;
            continue;
        }
        if let Some(gt) = after.find('>') {
            let attrs = &after[..gt];
            let has_src = attrs.contains("src=");
            let is_data_block = is_non_js_script_type(attrs);
            if !has_src && !is_data_block {
                inline_script = true;
                break;
            }
            rest = &after[gt + 1..];
        } else {
            break;
        }
    }
    let mut inline_handler: Option<&str> = None;
    for ev in EVENTS {
        for (idx, _) in lower.match_indices(ev) {
            let prev = idx.checked_sub(1).and_then(|p| lower.as_bytes().get(p).copied()).unwrap_or(b' ');
            if prev.is_ascii_whitespace() {
                inline_handler = Some(&ev[..ev.len() - 1]);
                break;
            }
        }
        if inline_handler.is_some() {
            break;
        }
    }
    if inline_script {
        eprintln!(
            "kumi: note: {file} contains an inline <script> tag which the default CSP (`script-src 'self'`) blocks in browsers; move it to static/*.js or an island.ts"
        );
    }
    if let Some(ev) = inline_handler {
        eprintln!(
            "kumi: note: {file} contains an inline `{ev}=` handler which the default CSP (`script-src 'self'`) blocks in browsers; use `data-on:*` / `data-action` or an external static/*.js / island.ts"
        );
    }
}

fn parse_cors_value(val: &Value, ctx: &str, file: &str, d: &mut Diags) -> AppCors {
    let mut origins: Vec<String> = Vec::new();
    let mut origins_env: Option<String> = None;
    let mut headers: Vec<String> = Vec::new();
    let mut max_age: u32 = 600;
    let check_origins = |v: &Value, origins: &mut Vec<String>, d: &mut Diags| match v {
        Value::String(s) => {
            if s == "*" || valid_cors_origin(s) {
                origins.push(s.clone());
            } else {
                d.fix(
                    "E047",
                    file,
                    format!("invalid `{ctx}` origin `{s}`"),
                    "write `\"*\"`, `\"https://app.example.com\"`, or a subdomain wildcard like `\"https://*.example.com\"` (no trailing slash or path)",
                );
            }
        }
        Value::Array(list) if !list.is_empty() && list.iter().all(|x| x.is_str()) => {
            for item in list {
                let s = item.as_str().unwrap();
                if s == "*" || valid_cors_origin(s) {
                    if !origins.iter().any(|x| x == s) {
                        origins.push(s.to_string());
                    }
                } else {
                    d.fix(
                        "E047",
                        file,
                        format!("invalid `{ctx}` origin `{s}`"),
                        "write `\"*\"`, `\"https://app.example.com\"`, or a subdomain wildcard like `\"https://*.example.com\"` (no trailing slash or path)",
                    );
                }
            }
        }
        _ => d.fix(
            "E047",
            file,
            format!("`{ctx}` origins must be `\"*\"` or a non-empty list of origins"),
            "write `origins = \"*\"` or `origins = [\"https://app.example.com\", \"https://*.example.com\"]`",
        ),
    };
    match val {
        Value::Table(ct) => {
            known(ct, &["origins", "origins_env", "headers", "max_age"], ctx, file, d);
            if let Some(v) = ct.get("origins") {
                check_origins(v, &mut origins, d);
            }
            if let Some(ev) = ct.get("origins_env") {
                match ev.as_str() {
                    Some(name) if !name.is_empty() && name.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_') => {
                        origins_env = Some(name.to_string());
                    }
                    _ => d.fix(
                        "E047",
                        file,
                        format!("`{ctx}.origins_env` must be an uppercase environment variable name"),
                        "write e.g. `origins_env = \"CORS_ORIGINS\"`",
                    ),
                }
            }
            if origins.is_empty() && origins_env.is_none() && ct.get("origins").is_none() && ct.get("origins_env").is_none() {
                d.fix(
                    "E047",
                    file,
                    format!("`{ctx}` table needs `origins` or `origins_env`"),
                    "write `origins = [\"https://app.example.com\"]` and/or `origins_env = \"CORS_ORIGINS\"`",
                );
            }
            if let Some(hv) = ct.get("headers") {
                match hv.as_array() {
                    Some(arr) if arr.len() <= 32 && arr.iter().all(|v| v.is_str()) => {
                        for item in arr {
                            let low = item.as_str().unwrap().trim().to_ascii_lowercase();
                            let ok = !low.is_empty()
                                && low.len() <= 64
                                && low.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_'));
                            if ok {
                                if !headers.contains(&low) {
                                    headers.push(low);
                                }
                            } else {
                                d.fix(
                                    "E047",
                                    file,
                                    format!("invalid `{ctx}.headers` name `{}`", item.as_str().unwrap()),
                                    "use plain HTTP header names such as `headers = [\"accept\", \"mcp-protocol-version\"]`",
                                );
                            }
                        }
                    }
                    _ => d.fix(
                        "E047",
                        file,
                        format!("`{ctx}.headers` must be a list of up to 32 header names"),
                        "write e.g. `headers = [\"accept\", \"mcp-session-id\"]`",
                    ),
                }
            }
            if let Some(mv) = ct.get("max_age") {
                match mv.as_integer() {
                    Some(n) if (0..=86_400).contains(&n) => max_age = n as u32,
                    _ => d.fix("E047", file, format!("`{ctx}.max_age` must be a whole number of seconds from 0 to 86400"), "write e.g. `max_age = 86400`"),
                }
            }
        }
        other => check_origins(other, &mut origins, d),
    }
    AppCors { origins, origins_env, headers, max_age }
}

fn valid_cors_origin(s: &str) -> bool {
    let rest = match s.strip_prefix("https://").or_else(|| s.strip_prefix("http://")) {
        Some(r) => r,
        None => return false,
    };
    if rest.is_empty() || rest.contains(['/', '?', '#', ' ', '\t', '\r', '\n']) {
        return false;
    }
    let host = rest.split(':').next().unwrap_or("");
    if let Some(base) = host.strip_prefix("*.") {
        // Subdomain wildcard: allow `https://*.example.com` (require at least two labels) or `http://*.localhost`.
        if s.starts_with("http://") && base != "localhost" {
            return false;
        }
        if base != "localhost" && !base.contains('.') {
            return false;
        }
        return !base.is_empty()
            && !base.starts_with(['.', '-'])
            && !base.ends_with(['.', '-'])
            && !base.contains("..")
            && base.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-');
    }
    if s.starts_with("http://") && host != "localhost" && host != "127.0.0.1" {
        return false;
    }
    !host.is_empty() && host.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
}

/// `[ops]` in kumi.toml: the parts of the runtime for whoever runs the app, which a release
/// carries only when they are asked for here (a development build always has them).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Ops {
    /// The dashboard under `/_kumi/`, for the role `KUMI_DASHBOARD` names.
    pub dashboard: bool,
    /// Running a recorded call again with the release's own binary (`KUMI_REPLAY`).
    pub replay: bool,
    /// Sending errors to `KUMI_ERRORS_DSN`.
    pub errors: bool,
    /// The call log and recording input (`KUMI_CALL_LOG`, `KUMI_RECORD`).
    pub call_log: bool,
}

impl Ops {
    /// The call log is in a release: asked for, or with the dashboard, which shows it.
    pub fn logs_calls(&self) -> bool {
        self.call_log || self.dashboard
    }
    /// Replay is in a release: asked for, or with the dashboard, which has a button for it.
    pub fn replays(&self) -> bool {
        self.replay || self.dashboard
    }
}

fn parse_ops(t: &Table, d: &mut Diags) -> Ops {
    match t.get("ops") {
        None => Ops::default(),
        Some(Value::Table(ot)) => {
            known(ot, &["dashboard", "replay", "errors", "call_log"], "[ops]", "kumi.toml", d);
            Ops {
                dashboard: bool_of(ot, "dashboard", "[ops]", "kumi.toml", d),
                replay: bool_of(ot, "replay", "[ops]", "kumi.toml", d),
                errors: bool_of(ot, "errors", "[ops]", "kumi.toml", d),
                call_log: bool_of(ot, "call_log", "[ops]", "kumi.toml", d),
            }
        }
        Some(_) => {
            d.fix(
                "E004",
                "kumi.toml",
                "`ops` must be a table",
                "write `[ops]` with `dashboard = true`, `call_log = true`, `errors = true` and/or `replay = true`",
            );
            Ops::default()
        }
    }
}

fn parse_locale(t: &Table, d: &mut Diags) -> Option<kumi_rt::fmt::Locale> {
    let lt = match t.get("locale")? {
        Value::Table(lt) => lt,
        _ => {
            d.fix(
                "E004",
                "kumi.toml",
                "`locale` must be a table",
                "write `[locale]` with optional keys: time_zone, decimal, thousands, currency_prefix, currency_suffix, date_format",
            );
            return None;
        }
    };
    known(lt, &["time_zone", "decimal", "thousands", "currency_prefix", "currency_suffix", "date_format"], "[locale]", "kumi.toml", d);
    let mut loc = kumi_rt::fmt::Locale::default();
    if let Some(tz) = str_of(lt, "time_zone", "[locale]", "kumi.toml", d) {
        if kumi_rt::time::tz_offset_mins(tz, 0).is_some() {
            loc.time_zone = Some(tz.to_string());
        } else {
            d.fix(
                "E004",
                "kumi.toml",
                format!("[locale]: unknown time_zone `{tz}`"),
                "use a supported IANA time zone name such as \"Europe/Copenhagen\", \"America/New_York\", \"Asia/Bangkok\" or \"UTC\"",
            );
        }
    }
    for (key, slot) in [
        ("decimal", &mut loc.decimal),
        ("thousands", &mut loc.thousands),
        ("currency_prefix", &mut loc.currency_prefix),
        ("currency_suffix", &mut loc.currency_suffix),
    ] {
        if let Some(s) = str_of(lt, key, "[locale]", "kumi.toml", d) {
            if s.len() <= 16 && !s.bytes().any(|b| b < 0x20 || b == 0x7f) {
                *slot = s.to_string();
            } else {
                d.fix(
                    "E004",
                    "kumi.toml",
                    format!("[locale]: `{key}` must be a short single-line string (at most 16 bytes)"),
                    format!("for example `{key} = \",\"`"),
                );
            }
        }
    }
    if let Some(df) = str_of(lt, "date_format", "[locale]", "kumi.toml", d) {
        if matches!(df, "yyyy-MM-dd" | "dd/MM/yyyy" | "dd.MM.yyyy" | "dd-MM-yyyy" | "MM/dd/yyyy") {
            loc.date_format = df.to_string();
        } else {
            d.fix(
                "E004",
                "kumi.toml",
                format!("[locale]: unknown date_format `{df}`"),
                "use one of: \"yyyy-MM-dd\" (default), \"dd/MM/yyyy\", \"dd.MM.yyyy\", \"dd-MM-yyyy\", \"MM/dd/yyyy\"",
            );
        }
    }
    Some(loc)
}

/// Recursively walk `static/`, collecting `(relative/posix/path, full_path)` while safely
/// skipping hidden dotfiles/dotdirs and symlinks.
fn walk_static_dir(base: &Path, dir: &Path, out: &mut Vec<(String, PathBuf)>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for entry in rd.flatten() {
        let p = entry.path();
        let Some(name) = p.file_name().and_then(|s| s.to_str()) else { continue };
        if name.starts_with('.') {
            continue;
        }
        let Ok(meta) = std::fs::symlink_metadata(&p) else { continue };
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            walk_static_dir(base, &p, out);
        } else if meta.is_file()
            && let Ok(rel) = p.strip_prefix(base)
        {
            out.push((rel.to_string_lossy().replace('\\', "/"), p));
        }
    }
}

/// Static checks on declarative UI attributes (`data-action`, `data-state`) in views, layouts
/// and partials: every `data-action` names a declared route (`E095`), and every static
/// `data-state` holds a valid JSON object (`E096`).
fn check_ui_attrs(specs: &[Spec], layouts: &BTreeMap<String, String>, partials: &BTreeMap<String, String>, d: &mut Diags) {
    let has_ui = |html: &str| crate::graph::contains_ascii_ci(html, b"data-action") || crate::graph::contains_ascii_ci(html, b"data-state");
    if !specs.iter().filter_map(|s| s.view.as_deref()).chain(layouts.values().map(String::as_str)).chain(partials.values().map(String::as_str)).any(has_ui) {
        return;
    }
    #[derive(Default)]
    struct RouteTrie<'a> {
        lit: std::collections::HashMap<&'a str, RouteTrie<'a>>,
        param: Option<Box<RouteTrie<'a>>>,
        terminal: bool,
    }
    impl<'a> RouteTrie<'a> {
        fn insert(&mut self, segs: &'a [Seg]) {
            let Some((head, tail)) = segs.split_first() else {
                self.terminal = true;
                return;
            };
            match head {
                Seg::Lit(l) => self.lit.entry(l.as_str()).or_default().insert(tail),
                Seg::Param(_) => self.param.get_or_insert_with(Default::default).insert(tail),
            }
        }
        fn matches(&self, segs: &[&str]) -> bool {
            let Some((&head, tail)) = segs.split_first() else {
                return self.terminal;
            };
            if head.contains("{{") {
                if self.param.as_deref().is_some_and(|p| p.matches(tail)) {
                    return true;
                }
                return self.lit.values().any(|child| child.matches(tail));
            }
            if self.lit.get(head).is_some_and(|child| child.matches(tail)) {
                return true;
            }
            self.param.as_deref().is_some_and(|p| p.matches(tail))
        }
    }

    let routes: Vec<(&str, &[Seg])> = specs.iter().filter(|s| s.kind != Kind::Job).map(|s| (s.method.as_str(), s.path.as_slice())).collect();
    // Trie keyed by (method, segment count) keeps `data-action` matching O(path depth) even when
    // thousands of routes share a prefix such as `/api/...` or `/v1/...`.
    let mut tries: std::collections::HashMap<(&str, usize), RouteTrie<'_>> = std::collections::HashMap::new();
    for &(m, segs) in &routes {
        tries.entry((m, segs.len())).or_default().insert(segs);
    }
    let route_list = || {
        let mut names: Vec<String> = routes
            .iter()
            .take(8)
            .map(|(m, segs)| {
                if segs.is_empty() {
                    format!("{m} /")
                } else {
                    let p: String = segs
                        .iter()
                        .map(|g| match g {
                            Seg::Lit(l) => format!("/{l}"),
                            Seg::Param(p) => format!("/:{p}"),
                        })
                        .collect();
                    format!("{m} {p}")
                }
            })
            .collect();
        if routes.len() > 8 {
            names.push("...".to_string());
        }
        names.join(", ")
    };

    let check_html = |file: &str, html: &str, d: &mut Diags| {
        if !has_ui(html) {
            return;
        }
        let bytes = html.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i..].starts_with(b"<!--") {
                i = html[i + 4..].find("-->").map_or(bytes.len(), |k| i + 4 + k + 3);
                continue;
            }
            if bytes[i] != b'<' || i + 1 >= bytes.len() || !bytes[i + 1].is_ascii_alphabetic() {
                i += 1;
                continue;
            }
            // Find the end of the opening tag, respecting quoted attribute values and `{{ ... }}`.
            let tag_start = i;
            let mut j = i + 1;
            let mut quote: u8 = 0;
            while j < bytes.len() {
                let b = bytes[j];
                if quote != 0 {
                    if b == quote {
                        quote = 0;
                    }
                    j += 1;
                } else if b == b'"' || b == b'\'' {
                    quote = b;
                    j += 1;
                } else if bytes[j..].starts_with(b"{{") {
                    j = html[j + 2..].find("}}").map_or(bytes.len(), |k| j + 2 + k + 2);
                } else if b == b'>' {
                    break;
                } else {
                    j += 1;
                }
            }
            let tag = &html[tag_start..j.min(bytes.len())];
            i = (j + 1).min(bytes.len());
            if !tag.contains("data-action=") && !tag.contains("data-state=") {
                continue;
            }
            let tag_name = tag[1..].split(|c: char| c.is_ascii_whitespace() || c == '/' || c == '>').next().unwrap_or("");
            let attrs = parse_tag_attrs(tag);
            let form_method = if tag_name.eq_ignore_ascii_case("form") {
                attrs.iter().find(|(k, _)| k.eq_ignore_ascii_case("method")).map(|(_, v)| v.to_ascii_uppercase()).unwrap_or_else(|| "POST".to_string())
            } else {
                "GET".to_string()
            };
            for (k, v) in &attrs {
                if k == "data-action" {
                    let raw = v.trim();
                    if raw.is_empty() {
                        continue;
                    }
                    let (method, target) = match raw.split_once(' ') {
                        Some((m, rest)) if matches!(m.to_ascii_uppercase().as_str(), "GET" | "POST" | "PUT" | "PATCH" | "DELETE") => {
                            (m.to_ascii_uppercase(), rest.trim())
                        }
                        _ => (form_method.clone(), raw),
                    };
                    let path_only = target.split(['?', '#']).next().unwrap_or("");
                    if !path_only.starts_with('/') {
                        d.fix(
                            "E095",
                            file,
                            format!("data-action `{raw}` must name a route starting with `/`"),
                            "write e.g. data-action=\"POST /items/{{ item.id }}/toggle\" or data-action=\"/items\"",
                        );
                        continue;
                    }
                    let segs: Vec<&str> = path_only.split('/').filter(|s| !s.is_empty()).collect();
                    let matched = tries.get(&(method.as_str(), segs.len())).is_some_and(|t| t.matches(&segs));
                    if !matched {
                        d.fix(
                            "E095",
                            file,
                            format!("data-action `{raw}` does not match any declared route ({method} {path_only})"),
                            format!("declared routes: {}", route_list()),
                        );
                    }
                } else if k == "data-state" && !v.contains("{{") && !v.contains("{%") {
                    let decoded = v.replace("&quot;", "\"").replace("&#39;", "'").replace("&amp;", "&");
                    let trimmed = decoded.trim();
                    let has_sync_url = attrs.iter().any(|(ak, _)| ak == "data-sync-url");
                    // Plain CSS/Radix/shadcn state tokens (e.g. `data-state="open"`, `closed`,
                    // `active`, `checked`) are untouched by Kumi's runtime unless the element
                    // also declares `data-sync-url`; Kumi client-state JSON objects start with `{`.
                    let plain_token = !has_sync_url && !trimmed.is_empty() && trimmed.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
                    if !plain_token {
                        match kumi_rt::json::parse(trimmed) {
                            Ok(kumi_rt::json::Json::Obj(_)) => {}
                            _ => d.fix(
                                "E096",
                                file,
                                format!("data-state `{v}` is not a valid JSON object"),
                                "write a JSON object, e.g. data-state='{\"tab\":\"open\",\"modal\":false}', or a plain CSS/Radix state token like data-state=\"open\"",
                            ),
                        }
                    }
                }
            }
        }
    };

    for s in specs {
        if let Some(view) = &s.view {
            let file = s.file.replace("spec.toml", "view.html");
            check_html(&file, view, d);
        }
    }
    for (name, src) in layouts {
        check_html(&format!("layouts/{name}.html"), src, d);
    }
    for (name, src) in partials {
        check_html(&format!("partials/{name}"), src, d);
    }
}

/// Extract `(name, value)` attribute pairs from a single HTML opening tag (`<tag ...>`).
fn parse_tag_attrs(tag: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let bytes = tag.as_bytes();
    let mut i = 1;
    while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    while i < bytes.len() {
        while i < bytes.len() && (bytes[i].is_ascii_whitespace() || bytes[i] == b'/') {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let start = i;
        while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'=' && bytes[i] != b'>' && bytes[i] != b'/' {
            i += 1;
        }
        let name = tag[start..i].to_ascii_lowercase();
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i < bytes.len() && bytes[i] == b'=' {
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i < bytes.len() && (bytes[i] == b'"' || bytes[i] == b'\'') {
                let q = bytes[i];
                i += 1;
                let vstart = i;
                while i < bytes.len() && bytes[i] != q {
                    i += 1;
                }
                out.push((name, tag[vstart..i].to_string()));
                if i < bytes.len() {
                    i += 1;
                }
            } else {
                let vstart = i;
                while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'>' {
                    i += 1;
                }
                out.push((name, tag[vstart..i].to_string()));
            }
        }
    }
    out
}

fn parse_cache(t: &Table, file: &str, d: &mut Diags) -> Option<PageCache> {
    const FIX: &str = "write `cache = true` (invalidates on every write to its read tables), `cache = { until = \"minute\" }` (\"hour\", \"day\", \"midnight\", optional `tz = \"Europe/Copenhagen\"` with \"day\"/\"midnight\", optional `watch = false` for TTL-only with no table triggers), or add `shared = true` / `per = \"actor\"` on a signed-in page";
    match t.get("cache") {
        None | Some(Value::Boolean(false)) => None,
        Some(Value::Boolean(true)) => Some(PageCache { bucket_secs: 0, tz: None, mode: CacheMode::Public, watch: true }),
        Some(Value::Table(ct)) => {
            known(ct, &["until", "tz", "shared", "per", "watch"], "cache", file, d);
            let shared = bool_of(ct, "shared", "cache", file, d);
            let watch = match ct.get("watch") {
                None => true,
                Some(Value::Boolean(b)) => *b,
                Some(_) => {
                    d.fix(
                        "E047",
                        file,
                        "cache.watch must be true or false",
                        "write `watch = false` alongside `until = \"hour\"` for a TTL-only cache with no table triggers",
                    );
                    return None;
                }
            };
            let per_actor = match ct.get("per") {
                None => false,
                Some(Value::String(v)) if v == "actor" => true,
                Some(Value::String(other)) => {
                    d.fix(
                        "E047",
                        file,
                        format!("cache.per `{other}` is not supported"),
                        "write `per = \"actor\"` to isolate cache entries per signed-in caller",
                    );
                    return None;
                }
                Some(_) => {
                    d.fix("E047", file, "cache.per must be \"actor\"", "write `per = \"actor\"` to isolate cache entries per signed-in caller");
                    return None;
                }
            };
            if shared && per_actor {
                d.fix(
                    "E047",
                    file,
                    "`cache` cannot set both `shared = true` and `per = \"actor\"`",
                    "use `shared = true` for a caller-independent shared entry, or `per = \"actor\"` for one entry per signed-in caller",
                );
                return None;
            }
            let mode = if shared {
                CacheMode::Shared
            } else if per_actor {
                CacheMode::PerActor
            } else {
                CacheMode::Public
            };
            let bucket_secs = match ct.get("until") {
                Some(Value::String(u)) => match u.as_str() {
                    "second" => 1,
                    "10s" => 10,
                    "minute" => 60,
                    "hour" => 3600,
                    "day" | "midnight" => 86400,
                    other => {
                        d.fix("E047", file, format!("cache.until `{other}` is not supported"), FIX);
                        return None;
                    }
                },
                Some(_) => {
                    d.fix("E047", file, "cache.until must be \"second\", \"10s\", \"minute\", \"hour\", \"day\" or \"midnight\"", FIX);
                    return None;
                }
                None if mode != CacheMode::Public => 0,
                None => {
                    d.fix(
                        "E047",
                        file,
                        "cache table requires `until` (\"minute\", \"hour\", \"day\" or \"midnight\"), `shared = true`, or `per = \"actor\"`",
                        FIX,
                    );
                    return None;
                }
            };
            let tz = match ct.get("tz") {
                None => None,
                Some(Value::String(name)) => {
                    if bucket_secs != 86400 {
                        d.fix("E047", file, "cache.tz only applies to `until = \"day\"` or `until = \"midnight\"`", FIX);
                        return None;
                    }
                    if kumi_rt::time::tz_offset_mins(name, 0).is_none() {
                        d.fix(
                            "E047",
                            file,
                            format!("cache.tz `{name}` is not a supported IANA time zone"),
                            "use an IANA zone such as \"Europe/Copenhagen\", \"UTC\", or \"America/New_York\"",
                        );
                        return None;
                    }
                    Some(name.clone())
                }
                Some(_) => {
                    d.fix("E047", file, "cache.tz must be a text IANA time zone name", FIX);
                    return None;
                }
            };
            if !watch && bucket_secs == 0 {
                d.fix(
                    "E047",
                    file,
                    "`cache.watch = false` requires `until` (\"minute\", \"hour\", \"day\" or \"midnight\")",
                    "without table-write invalidation a cached entry needs a time window to expire: add `until = \"hour\"` (or \"minute\", \"day\", \"midnight\")",
                );
                return None;
            }
            Some(PageCache { bucket_secs, tz, mode, watch })
        }
        Some(_) => {
            d.fix(
                "E047",
                file,
                "`cache` must be `true`, `false`, or `{ until = \"minute\" | \"hour\" | \"day\" | \"midnight\", shared = true | per = \"actor\" }`",
                FIX,
            );
            None
        }
    }
}

/// True if `body.rs` accesses `.<member>` (e.g. `cx.now`, `cx.rng`) in executable code,
/// ignoring line/block comments and normal/raw Rust string literals (so `"Date.now()"` in a
/// code sample does not false-trigger a clock check).
fn body_uses_member(body: &str, member: &str) -> bool {
    let code = strip_rust_comments_and_strings(body);
    let needle = format!(".{member}");
    let word = |c: char| c.is_alphanumeric() || c == '_';
    for (at, _) in code.match_indices(&needle) {
        let after = &code[at + needle.len()..];
        if !after.starts_with(word) {
            return true;
        }
    }
    false
}

/// Replace Rust comments (`//`, `/* ... */`), char/byte literals (`'"'`, `b'"'`, `'\''`), and
/// string literals (`"..."`, `r#"..."#`, `br#"..."#`, `cr#"..."#`) with spaces so lexical checks
/// do not match text inside documentation or literals and char literals like `'"'` never desync
/// string scanning.
pub(crate) fn strip_rust_comments_and_strings(src: &str) -> String {
    let b = src.as_bytes();
    let mut out = String::with_capacity(src.len());
    let mut i = 0;
    while i < b.len() {
        // Line comment
        if i + 1 < b.len() && b[i] == b'/' && b[i + 1] == b'/' {
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
            out.push(' ');
            continue;
        }
        // Block comment (nested)
        if i + 1 < b.len() && b[i] == b'/' && b[i + 1] == b'*' {
            let mut depth = 1usize;
            i += 2;
            while i + 1 < b.len() && depth > 0 {
                if b[i] == b'/' && b[i + 1] == b'*' {
                    depth += 1;
                    i += 2;
                } else if b[i] == b'*' && b[i + 1] == b'/' {
                    depth -= 1;
                    i += 2;
                } else {
                    i += 1;
                }
            }
            if depth > 0 {
                i = b.len();
            }
            out.push(' ');
            continue;
        }
        // Raw string literal: r"...", r#"..."#, br#"..."#, cr#"..."#
        let prev_ident = i > 0 && (b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'_');
        if !prev_ident && (b[i] == b'r' || ((b[i] == b'b' || b[i] == b'c') && b.get(i + 1) == Some(&b'r'))) {
            let mut j = if b[i] == b'r' { i + 1 } else { i + 2 };
            let mut hashes = 0usize;
            while j < b.len() && b[j] == b'#' {
                hashes += 1;
                j += 1;
            }
            if j < b.len() && b[j] == b'"' {
                j += 1;
                while j < b.len() {
                    if b[j] == b'"' {
                        let mut k = j + 1;
                        let mut seen = 0;
                        while seen < hashes && k < b.len() && b[k] == b'#' {
                            seen += 1;
                            k += 1;
                        }
                        if seen == hashes {
                            j = k;
                            break;
                        }
                    }
                    j += 1;
                }
                out.push(' ');
                i = j;
                continue;
            }
        }
        // Char or byte literal (`'"'`, `b'"'`, `'\''`, `'\u{22}'`), preserving lifetimes (`'a`, `'static`).
        let char_quote = if b[i] == b'\'' {
            Some(i)
        } else if !prev_ident && b[i] == b'b' && b.get(i + 1) == Some(&b'\'') {
            Some(i + 1)
        } else {
            None
        };
        if let Some(q) = char_quote {
            if b.get(q + 1) == Some(&b'\\') {
                let mut j = q + 2;
                if j < b.len() {
                    j += 1;
                }
                while j < b.len() && j - q <= 16 && b[j] != b'\'' && b[j] != b'\n' && b[j] != b'\r' {
                    j += 1;
                }
                if b.get(j) == Some(&b'\'') {
                    out.push(' ');
                    i = j + 1;
                    continue;
                }
            } else if let Some(ch) = src.get(q + 1..).and_then(|s| s.chars().next())
                && ch != '\''
                && ch != '\\'
                && ch != '\n'
                && ch != '\r'
                && b.get(q + 1 + ch.len_utf8()) == Some(&b'\'')
            {
                out.push(' ');
                i = q + 1 + ch.len_utf8() + 1;
                continue;
            }
        }
        // Normal / byte / C string literal
        if b[i] == b'"' {
            i += 1;
            while i < b.len() {
                if b[i] == b'\\' && i + 1 < b.len() {
                    i += 2;
                    continue;
                }
                if b[i] == b'"' {
                    i += 1;
                    break;
                }
                i += 1;
            }
            out.push(' ');
            continue;
        }
        let ch = src[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// True if any query SQL calls a wall-clock function (`'now'`, `CURRENT_TIMESTAMP`, `CURRENT_DATE`,
/// `CURRENT_TIME`, `unixepoch(`, `now(`).
fn queries_use_clock(queries: &[Query]) -> bool {
    for q in queries {
        let lower = q.sql.to_ascii_lowercase();
        if lower.contains("'now'")
            || lower.contains("current_timestamp")
            || lower.contains("current_date")
            || lower.contains("current_time")
            || lower.contains("unixepoch(")
            || lower.contains("now(")
        {
            return true;
        }
    }
    false
}

/// Rewrite `url("/static/...")`, `url('/static/...')`, `url(/static/...)`, and `@import "/static/..."`
/// inside a CSS file with matching `?v=<12-hex>` cache-busters so `<link rel="preload">` URLs in
/// HTML match the CSS `url(...)` byte-for-byte and CSS-referenced assets cache `immutable`.
fn rewrite_css_static_urls(css: &str, versions: &[(String, String)]) -> Option<String> {
    if !css.contains("/static/") || versions.is_empty() {
        return None;
    }
    let mut out = css.to_string();
    let mut changed = false;
    for (url, h) in versions {
        let ver = format!("{url}?v={h}");
        for q in ['"', '\''] {
            let from = format!("{q}{url}{q}");
            if out.contains(&from) {
                out = out.replace(&from, &format!("{q}{ver}{q}"));
                changed = true;
            }
        }
        if out.contains(url.as_str()) {
            let mut next = String::with_capacity(out.len() + 32);
            let mut i = 0;
            let mut did_unquoted = false;
            let bytes = out.as_bytes();
            while i < bytes.len() {
                if out[i..].starts_with(url.as_str()) {
                    let before = out[..i].trim_end_matches([' ', '\t']);
                    let after_idx = i + url.len();
                    let after = out[after_idx..].trim_start_matches([' ', '\t']);
                    let b = before.as_bytes();
                    if b.len() >= 4 && b[b.len() - 4..].eq_ignore_ascii_case(b"url(") && after.starts_with(')') {
                        next.push_str(&ver);
                        i = after_idx;
                        did_unquoted = true;
                        continue;
                    }
                }
                let ch = out[i..].chars().next().unwrap();
                next.push(ch);
                i += ch.len_utf8();
            }
            if did_unquoted {
                out = next;
                changed = true;
            }
        }
    }
    changed.then_some(out)
}

/// Stamp content-hashed `?v=<12-hex>` cache-busters onto exact quoted `"/static/<path>"` and
/// `'/static/<path>'` references across layouts, partials, views, heads, `layouts/error.html`,
/// AND `url(/static/...)` inside served `.css` files (hashing the rewritten CSS so HTML `<link>`
/// and `<link rel="preload">` URLs match CSS `url(...)` byte-for-byte and serve `immutable`).
fn version_static_refs(
    root: &Path,
    layouts: &mut BTreeMap<String, String>,
    partials: &mut BTreeMap<String, String>,
    error_page: &mut Option<String>,
    specs: &mut [Spec],
    statics: &mut [(String, PathBuf, &'static str)],
) {
    // Pass 1: hash all non-CSS `/static/*` assets (fonts, images, JS, etc.).
    let mut non_css: Vec<(String, String)> = Vec::new();
    for (url, path, ctype) in statics.iter() {
        if !url.starts_with("/static/") || *ctype == "text/css" {
            continue;
        }
        let Ok(bytes) = std::fs::read(path) else { continue };
        let h = kumi_rt::sha::hex(&kumi_rt::checksum::sha256(&bytes)[..6]);
        non_css.push((url.clone(), h));
    }

    // Pass 2: rewrite `url(/static/...)` inside CSS files using Pass 1 hashes, write rewritten
    // CSS into `.kumi/static/<hash>.css`, update `statics` paths, and hash the final CSS bytes.
    let mut all_versions: Vec<(String, String)> = non_css.clone();
    let mut path_updates: Vec<(PathBuf, PathBuf)> = Vec::new();
    for (url, path, ctype) in statics.iter() {
        if !url.starts_with("/static/") || *ctype != "text/css" {
            continue;
        }
        let Ok(bytes) = std::fs::read(path) else { continue };
        if let Ok(text) = std::str::from_utf8(&bytes)
            && let Some(rewritten) = rewrite_css_static_urls(text, &non_css)
        {
            let h = kumi_rt::sha::hex(&kumi_rt::checksum::sha256(rewritten.as_bytes())[..6]);
            let dir = root.join(".kumi").join("static");
            let dest = dir.join(format!("{h}.css"));
            let ok = dest.is_file() || (std::fs::create_dir_all(&dir).is_ok() && std::fs::write(&dest, rewritten.as_bytes()).is_ok());
            if ok {
                path_updates.push((path.clone(), dest));
                all_versions.push((url.clone(), h));
                continue;
            }
        }
        let h = kumi_rt::sha::hex(&kumi_rt::checksum::sha256(&bytes)[..6]);
        all_versions.push((url.clone(), h));
    }
    for (old_path, new_path) in path_updates {
        for (_, p, _) in statics.iter_mut() {
            if *p == old_path {
                *p = new_path.clone();
            }
        }
    }

    if all_versions.is_empty() {
        return;
    }
    let pairs: Vec<(String, String, String, String)> =
        all_versions.iter().map(|(url, h)| (format!("\"{url}\""), format!("\"{url}?v={h}\""), format!("'{url}'"), format!("'{url}?v={h}'"))).collect();
    let rewrite = |html: &mut String| {
        if !html.contains("/static/") {
            return;
        }
        for (dq_from, dq_to, sq_from, sq_to) in &pairs {
            if html.contains(dq_from.as_str()) {
                *html = html.replace(dq_from.as_str(), dq_to.as_str());
            }
            if html.contains(sq_from.as_str()) {
                *html = html.replace(sq_from.as_str(), sq_to.as_str());
            }
        }
    };
    for html in layouts.values_mut() {
        rewrite(html);
    }
    for html in partials.values_mut() {
        rewrite(html);
    }
    if let Some(err) = error_page.as_mut() {
        rewrite(err);
    }
    for s in specs {
        if let Some(v) = s.view.as_mut() {
            rewrite(v);
        }
        if let Some(h) = s.head.as_mut() {
            rewrite(h);
        }
    }
}

/// Parse `[headers]` in `kumi.toml` or `spec.toml`.
fn parse_headers_value(v: &Value, file: &str, d: &mut Diags) -> Vec<(String, String)> {
    const RESERVED: &[&str] = &[
        "content-length",
        "transfer-encoding",
        "connection",
        "host",
        "set-cookie",
        "content-type",
        "content-encoding",
        "upgrade",
        "te",
        "trailer",
        "date",
        "etag",
        "location",
    ];
    let mut headers = Vec::new();
    let Value::Table(ht) = v else {
        d.fix("E047", file, "`headers` must be a table of header names and text values", "write:\n[headers]\n\"Referrer-Policy\" = \"no-referrer\"");
        return headers;
    };
    for (k, v) in ht {
        let valid_name = !k.is_empty()
            && k.bytes().all(|b| {
                b.is_ascii_alphanumeric()
                    || matches!(b, b'!' | b'#' | b'$' | b'%' | b'&' | b'\'' | b'*' | b'+' | b'-' | b'.' | b'^' | b'_' | b'`' | b'|' | b'~')
            });
        let low = k.to_ascii_lowercase();
        if !valid_name {
            d.fix(
                "E047",
                file,
                format!("[headers]: `{k}` is not a valid HTTP header name"),
                "use ASCII letters, digits and hyphens, for example \"Referrer-Policy\" = \"no-referrer\"",
            );
            continue;
        }
        if RESERVED.contains(&low.as_str()) {
            d.fix(
                "E047",
                file,
                format!("[headers]: `{k}` is owned by the HTTP server and cannot be overridden"),
                "remove it from [headers]; framing, session cookies, content-type and redirects are managed by kumi",
            );
            continue;
        }
        match v {
            Value::String(val) => {
                if val.bytes().any(|b| b < 0x20 || b == 0x7f) {
                    d.fix(
                        "E047",
                        file,
                        format!("[headers]: value for `{k}` contains a control character"),
                        "header values must be a single line of printable characters",
                    );
                } else {
                    headers.push((low, val.clone()));
                }
            }
            _ => d.fix("E047", file, format!("[headers]: value for `{k}` must be text"), format!("write \"{k}\" = \"...\"")),
        }
    }
    headers
}

/// The same bytes must reach the SQL checker, server, test engines and migration drafts.
pub fn read_schema(root: &Path, file: &str) -> Result<String, String> {
    let base = root.join(file);
    let mut schema = strip_pg_dump_meta(&std::fs::read_to_string(&base).map_err(|e| format!("cannot read schema file `{file}`: {e}"))?);
    for path in schema_parts(root).map_err(|e| format!("cannot list schema files: {e}"))? {
        if path == base {
            continue;
        }
        let sql = std::fs::read_to_string(&path).map_err(|e| format!("cannot read schema fragment `{}`: {e}", path.display()))?;
        // A trailing line comment or missing final semicolon must not swallow the next file.
        schema.push_str("\n;\n");
        schema.push_str(&strip_pg_dump_meta(&sql));
    }
    Ok(schema)
}

pub fn schema_part(name: &str) -> bool {
    !name.starts_with('.') && !name.contains('/') && name.ends_with(".sql")
}

pub fn schema_parts(root: &Path) -> std::io::Result<Vec<PathBuf>> {
    dir_parts(&root.join("schema"), schema_part)
}

pub fn seed_part(name: &str) -> bool {
    !name.starts_with('.') && !name.contains('/') && name.ends_with(".sql")
}

pub fn seed_parts(root: &Path) -> std::io::Result<Vec<PathBuf>> {
    dir_parts(&root.join("seed"), seed_part)
}

pub fn invariant_part(name: &str) -> bool {
    !name.starts_with('.') && !name.contains('/') && name.ends_with(".toml")
}

pub fn invariant_parts(root: &Path) -> std::io::Result<Vec<PathBuf>> {
    dir_parts(&root.join("invariants"), invariant_part)
}

/// Parse an `invariants/<name>.toml` file: accepts either `[[invariant]]` entries (the same
/// shape as `kumi.toml`), a single top-level invariant (`name`, `sql`, `is`), or an empty file.
pub fn parse_invariant_toml(t: &Table, file: &str, d: &mut Diags) -> Vec<Invariant> {
    if t.is_empty() {
        return Vec::new();
    }
    if t.contains_key("invariant") {
        known(t, &["invariant"], file, file, d);
        return parse_invariants(t, file, d);
    }
    known(t, &["name", "sql", "is"], file, file, d);
    match (str_of(t, "name", file, file, d), str_of(t, "sql", file, file, d), int_of(t, "is", file, file, d)) {
        (Some(name), Some(sql), Some(is)) => vec![Invariant { name: name.to_string(), sql: sql.to_string(), is }],
        _ => {
            d.fix(
                "E003",
                file,
                "an invariant file needs name, sql and is (or one or more [[invariant]] entries)",
                "for example: name = \"no negative totals\", sql = \"SELECT COUNT(*) FROM invoices WHERE total < 0\", is = 0",
            );
            Vec::new()
        }
    }
}

fn dir_parts(dir_path: &Path, keep: fn(&str) -> bool) -> std::io::Result<Vec<PathBuf>> {
    let dir = match std::fs::read_dir(dir_path) {
        Ok(dir) => dir,
        Err(e) if matches!(e.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory) => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let mut parts = Vec::new();
    for entry in dir {
        let entry = entry?;
        if entry.file_name().to_str().is_some_and(keep) && entry.file_type()?.is_file() {
            parts.push(entry.path());
        }
    }
    parts.sort();
    Ok(parts)
}

/// Strip standalone `psql` `\restrict <key>` and `\unrestrict <key>` lines emitted by
/// PostgreSQL 17.6+/18 `pg_dump --schema-only` so dumped schemas load directly without `E108`,
/// preserving line numbers with empty lines.
pub(crate) fn strip_pg_dump_meta(sql: &str) -> String {
    if !sql.contains("\\restrict") && !sql.contains("\\unrestrict") {
        return sql.to_string();
    }
    let mut out = String::with_capacity(sql.len());
    for line in sql.split_inclusive('\n') {
        let t = line.trim();
        if t == "\\restrict" || t.starts_with("\\restrict ") || t == "\\unrestrict" || t.starts_with("\\unrestrict ") {
            if line.ends_with('\n') {
                out.push('\n');
            }
        } else {
            out.push_str(line);
        }
    }
    out
}

/// Strip leading whitespace and SQL comments (`-- ...` / `/* ... */`) and return true iff
/// the statement begins with `INSERT` followed by ASCII whitespace (covers both plain
/// `INSERT INTO ...` and `INSERT ... ON CONFLICT DO UPDATE ...`, while rejecting `UPDATE`,
/// `DELETE`, `REPLACE`, and `WITH ... DELETE/UPDATE ...` on GET JSON pages).
pub(crate) fn is_insert_only_sql(sql: &str) -> bool {
    let mut s = sql.trim_start();
    loop {
        if let Some(rest) = s.strip_prefix("--") {
            s = rest.split_once('\n').map_or("", |(_, tail)| tail).trim_start();
        } else if let Some(rest) = s.strip_prefix("/*") {
            let Some((_, tail)) = rest.split_once("*/") else {
                return false;
            };
            s = tail.trim_start();
        } else {
            break;
        }
    }
    let bytes = s.as_bytes();
    bytes.len() >= 7 && bytes[..6].eq_ignore_ascii_case(b"insert") && bytes[6].is_ascii_whitespace()
}

/// On a `format = "json"` GET page that declares `[effects] write`, only `INSERT` statements
/// (metering/audit append or `INSERT ... ON CONFLICT DO UPDATE`) are allowed; `UPDATE`/`DELETE`
/// mutations remain forbidden on GET (`E015`).
pub(crate) fn check_page_write_sql(kind: Kind, q: &Query, file: &str, d: &mut Diags) {
    if kind == Kind::Page && !q.writes.is_empty() && !is_insert_only_sql(&q.sql) {
        d.fix(
            "E015",
            file,
            format!("[query.{}] on a GET JSON or file page must be an `INSERT` (metering/audit append or upsert), not `UPDATE` or `DELETE`", q.name),
            "GET JSON and file pages only allow `INSERT` (including `INSERT ... ON CONFLICT DO UPDATE`) for usage metering and audit logs; move `UPDATE`/`DELETE` mutations into an action (`POST`/`PUT`/`PATCH`/`DELETE`)",
        );
    }
}

/// Parse a compact duration string (`"500ms"`, `"2s"`, `"15m"`, `"1h"`, `"7d"`) into milliseconds.
pub(crate) fn parse_duration_ms(raw: &str) -> Option<i64> {
    let s = raw.trim();
    let (num, mult): (&str, i64) = if let Some(n) = s.strip_suffix("ms") {
        (n, 1)
    } else if let Some(n) = s.strip_suffix('s') {
        (n, 1_000)
    } else if let Some(n) = s.strip_suffix('m') {
        (n, 60_000)
    } else if let Some(n) = s.strip_suffix('h') {
        (n, 3_600_000)
    } else {
        let n = s.strip_suffix('d')?;
        (n, 86_400_000)
    };
    if num.is_empty() || !num.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let v: i64 = num.parse().ok()?;
    if v <= 0 {
        return None;
    }
    v.checked_mul(mult)
}
