//! The plan of a script's tests: which calls are made, on which rows, by whom, with which
//! inputs, and what is expected of each. It is worked out here, once, from the spec.
//!
//! Two things consume it. The code generator writes it out as Rust (`codegen::tests_module`),
//! which the compiler turns into the tests `kumi test` runs. The interpreter
//! (`interp::harness`) carries it out directly. Neither reads an example or decides a
//! generated input on its own, so the two cannot come to test different things; where the
//! plan has to be spelled as Rust text, the functions that do it are here, next to the data.
use crate::codegen::{form_page, json_value, page_render, typed_text, watched, writes_anything};
use crate::diag::Diags;
use crate::spec::*;
use std::fmt::Write;
use std::sync::{Arc, Mutex};
use toml::Value;

pub(crate) fn lit(s: &str) -> String {
    format!("{s:?}")
}

fn slug(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.ends_with('_') {
            out.push('_');
        }
    }
    out.trim_matches('_').to_string()
}

/// A value an example gives an input field.
#[derive(Debug, Clone, PartialEq)]
pub enum Lit {
    Int(i64),
    Float(f64),
    Text(String),
    Bool(bool),
    /// A day, as the milliseconds at which it starts, and as it is written (`2026-12-04`).
    Date(i64, String),
    /// An instant in UTC, in milliseconds, and as it is written.
    DateTime(i64, String),
    /// The items of a list.
    List(Vec<Lit>),
    /// An explicit JSON `null` given for a `nullable = true` input field (`Some(None)`).
    Null,
    /// The example's value is not of the field's type (the spec checks report that): the
    /// type's default.
    Default(Ty),
}

/// One field of an example's input.
#[derive(Debug, Clone, PartialEq)]
pub struct Arg {
    pub name: String,
    pub optional: bool,
    /// `nullable = true`: tri-state `Option<Option<T>>`.
    pub nullable: bool,
    /// The field is a list (`list:int`): left out, it is the empty list.
    pub list: bool,
    /// The type of the field, or of a list's items.
    pub ty: Ty,
    /// `None`: the example leaves the field out. Then it is absent when optional, and the
    /// type's default otherwise (a required bool reads as false, as in a request).
    pub value: Option<Lit>,
}

impl Lit {
    /// The value an example gives a field of type `ty`.
    pub fn of(ty: Ty, v: &Value) -> Lit {
        match (ty, v) {
            (Ty::Int, Value::Integer(n)) => Lit::Int(*n),
            (Ty::Float, v) => match float_val(v) {
                Some(f) => Lit::Float(f),
                None => Lit::Default(ty),
            },
            (Ty::Text, Value::String(x)) => Lit::Text(x.clone()),
            (Ty::Uuid, v) => match uuid_text(v) {
                Some(u) => Lit::Text(u),
                None => Lit::Default(ty),
            },
            (Ty::Json, v) => match json_example_text(v) {
                Some(j) => Lit::Text(j),
                None => match v {
                    // Pass invalid JSON string through to `validate()` so `err = "invalid"` rejects it cleanly.
                    Value::String(s) => Lit::Text(s.clone()),
                    _ => Lit::Default(ty),
                },
            },
            (Ty::Bool, Value::Boolean(b)) => Lit::Bool(*b),
            // Read once here, so the test holds the value and cannot fail to parse it.
            (Ty::Date, v) => match time_text(ty, v) {
                Some(text) => Lit::Date(kumi_rt::time::Date::parse(&text).map_or(0, |d| d.start_ms()), text),
                None => Lit::Default(ty),
            },
            (Ty::DateTime, v) => match time_text(ty, v) {
                Some(text) => Lit::DateTime(kumi_rt::time::DateTime::parse(&text).map_or(0, |t| t.ms()), text),
                None => Lit::Default(ty),
            },
            _ => Lit::Default(ty),
        }
    }
    /// As a Rust expression.
    pub fn rust(&self) -> String {
        match self {
            Lit::Int(n) => format!("{n}i64"),
            Lit::Float(f) => format!("{f:?}_f64"),
            Lit::Text(s) => format!("{}.to_string()", lit(s)),
            Lit::Bool(b) => b.to_string(),
            Lit::Date(ms, _) => format!("Date::from_ms({ms})"),
            Lit::DateTime(ms, _) => format!("DateTime::from_ms({ms})"),
            Lit::List(items) => format!("vec![{}]", items.iter().map(Lit::rust).collect::<Vec<_>>().join(", ")),
            Lit::Null => "None".to_string(),
            Lit::Default(_) => "Default::default()".to_string(),
        }
    }
}

impl Arg {
    /// What an example gives the input field `f`.
    pub fn of(f: &Field, v: Option<&Value>) -> Arg {
        let value = match (f.list, v) {
            (true, None) if f.optional => None,
            (true, Some(Value::Array(items))) => Some(Lit::List(items.iter().map(|v| Lit::of(f.ty, v)).collect())),
            (true, _) => Some(Lit::List(Vec::new())),
            (false, Some(v)) if f.nullable && f.ty == Ty::Json && json_example_text(v).as_deref() == Some("null") => Some(Lit::Null),
            (false, v) => v.map(|v| Lit::of(f.ty, v)),
        };
        Arg { name: f.name.clone(), optional: f.optional, nullable: f.nullable, list: f.list, ty: f.ty, value }
    }
    /// The field's value as a Rust expression.
    pub fn rust(&self) -> String {
        match &self.value {
            None => if self.optional { "None" } else { "Default::default()" }.to_string(),
            Some(Lit::Null) => "Some(None)".to_string(),
            Some(v) if self.nullable => format!("Some(Some({}))", v.rust()),
            Some(v) if self.optional => format!("Some({})", v.rust()),
            Some(v) => v.rust(),
        }
    }
}

/// The files of the app folder that the examples of a `spec.toml` give as input
/// (`{ file = "fixtures/a.png" }`), as they are written there. Whoever copies an app to check
/// it elsewhere copies these with it.
pub fn example_files(spec: &str) -> Vec<String> {
    fn of(v: &Value, out: &mut Vec<String>) {
        match v {
            Value::Table(t) => out.extend(t.get("file").and_then(Value::as_str).map(str::to_string)),
            Value::Array(items) => items.iter().for_each(|v| of(v, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    let Ok(table) = spec.parse::<toml::Table>() else { return out };
    for example in table.get("example").and_then(Value::as_array).into_iter().flatten() {
        for (_, v) in example.get("input").and_then(Value::as_table).into_iter().flatten() {
            of(v, &mut out);
        }
    }
    out
}

/// An example's value as a form would send it: a plain value under its field's name, and a
/// nested one as one pair per place (`lines[0].sku`, `ship_to.zip`).
fn typed_pairs(name: &str, v: &Value, out: &mut Vec<(String, String)>) {
    match v {
        Value::Table(fields) => fields.iter().for_each(|(k, v)| typed_pairs(&format!("{name}.{k}"), v, out)),
        Value::Array(items) if items.iter().any(|i| i.is_table()) => items.iter().enumerate().for_each(|(i, v)| typed_pairs(&format!("{name}[{i}]"), v, out)),
        v => out.push((name.to_string(), typed_text(v))),
    }
}

/// A file as an example gives it, as the JSON a caller would send (`{"name", "type",
/// "base64"}`); a list of files as a JSON array. `Err` says what is wrong with it.
///
/// - `{ file = "fixtures/a.png" }`: a file inside the app folder, read now. Its name is the
///   file's own unless `name` gives another.
/// - `{ name = "a.txt", text = "..." }`, `{ name = "a.bin", base64 = "..." }`.
///
/// Each may say `type`, the content type the sender claims; without it the type is the one
/// a browser would name for a file of that ending (`.png`, `.pdf`, `.csv`, ...), and
/// `text/plain` for one given as `text`.
pub fn file_json(root: &std::path::Path, v: &Value) -> Result<String, String> {
    if let Value::Array(items) = v {
        let all: Result<Vec<String>, String> = items.iter().map(|v| file_json(root, v)).collect();
        return Ok(format!("[{}]", all?.join(",")));
    }
    let Value::Table(t) = v else { return Err("it is not a table".to_string()) };
    let text = |k: &str| t.get(k).and_then(Value::as_str);
    if let Some(other) = t.keys().find(|k| !["file", "name", "type", "text", "base64", "raw"].contains(&k.as_str())) {
        return Err(format!("`{other}` is not a key of a file"));
    }
    let raw = match t.get("raw") {
        None => false,
        Some(Value::Boolean(b)) => *b,
        Some(_) => return Err("`raw` must be true or false".to_string()),
    };
    let (name, bytes) = match (text("file"), text("text"), text("base64")) {
        (Some(path), None, None) => {
            let rel = std::path::Path::new(path);
            if rel.is_absolute() || rel.components().any(|c| !matches!(c, std::path::Component::Normal(_))) {
                return Err(format!("`{path}` is not a path inside the app folder"));
            }
            let bytes = std::fs::read(root.join(rel)).map_err(|e| format!("{path} cannot be read: {e}"))?;
            (text("name").map(str::to_string).unwrap_or_else(|| rel.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()), bytes)
        }
        (None, Some(x), None) => {
            let n = match text("name") {
                Some(n) => n.to_string(),
                None if raw => "upload".to_string(),
                None => return Err("it has no `name`".to_string()),
            };
            (n, x.as_bytes().to_vec())
        }
        (None, None, Some(b)) => {
            let n = match text("name") {
                Some(n) => n.to_string(),
                None if raw => "upload".to_string(),
                None => return Err("it has no `name`".to_string()),
            };
            (n, kumi_rt::files::base64_decode(b).ok_or("its `base64` is not base64")?)
        }
        _ => return Err("it needs exactly one of `file`, `text` and `base64`".to_string()),
    };
    let mut json = String::from("{\"name\":");
    kumi_rt::json::str_into(&mut json, &name);
    // A browser names a type by the file's ending; an example that names none gets the same.
    let by_name = match name.rsplit_once('.').map(|(_, ext)| ext.to_ascii_lowercase()).as_deref() {
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("pdf") => "application/pdf",
        Some("csv") => "text/csv",
        Some("txt") => "text/plain",
        _ if t.contains_key("text") => "text/plain",
        _ => "application/octet-stream",
    };
    json.push_str(",\"type\":");
    kumi_rt::json::str_into(&mut json, text("type").unwrap_or(by_name));
    json.push_str(",\"base64\":");
    kumi_rt::json::str_into(&mut json, &kumi_rt::files::base64_encode(&bytes));
    if raw {
        json.push_str(",\"raw\":true");
    }
    json.push('}');
    Ok(json)
}

/// Who makes an example's call.
#[derive(Debug, Clone, PartialEq)]
pub enum Caller {
    /// A job has no caller.
    System,
    Nobody,
    Actor(i64, String),
    ActorSub(String, String),
    /// One of the two above, calling with an API key: which one, when the example says.
    Key(Box<Caller>, Option<String>),
}

impl Caller {
    /// As a Rust expression of type `Option<Actor>`.
    pub fn rust(&self) -> String {
        match self {
            Caller::System | Caller::Nobody => "None".to_string(),
            Caller::Actor(id, role) => format!("Some(Actor::new({id}, {}))", lit(role)),
            Caller::ActorSub(sub, role) => format!("Some(Actor::with_sub({}, {}))", lit(sub), lit(role)),
            Caller::Key(who, key) => {
                format!("{}.map(|a| a.with_key({}))", who.rust(), key.as_deref().map_or("None".to_string(), |k| format!("Some({})", lit(k))))
            }
        }
    }
    /// As a failure report names the caller.
    pub fn who(&self) -> String {
        match self {
            Caller::System => "the system (a job has no caller)".to_string(),
            Caller::Nobody => "nobody signed in".to_string(),
            Caller::Actor(id, role) => format!("actor id {id} with role `{role}`"),
            Caller::ActorSub(sub, role) => format!("actor sub `{sub}` with role `{role}`"),
            Caller::Key(who, Some(key)) => format!("{}, by API key `{key}`", who.who()),
            Caller::Key(who, None) => format!("{}, by an API key", who.who()),
        }
    }
}

/// One comparison of an output field with what the example's `ok` table says.
/// What an output field of a declared type is: one value, one that may be absent, a list.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum JsonOf {
    One,
    Opt,
    List,
}

#[derive(Debug, Clone, PartialEq)]
pub enum OutCheck {
    /// A value of a declared type against what the example writes of it, both as JSON.
    Json {
        field: String,
        shape: JsonOf,
        want: String,
    },
    Int {
        field: String,
        optional: bool,
        want: i64,
    },
    Text {
        field: String,
        optional: bool,
        want: String,
    },
    Float {
        field: String,
        optional: bool,
        want: f64,
    },
    /// A `json` scalar output compared structurally as parsed JSON.
    JsonText {
        field: String,
        optional: bool,
        want: String,
    },
    Bool {
        field: String,
        optional: bool,
        want: bool,
    },
    /// A `date` or `datetime` field compared as the text the runtime prints.
    Time {
        field: String,
        optional: bool,
        want: String,
    },
    /// A list compared with how many items it has, or with its items.
    ListLen {
        field: String,
        want: i64,
    },
    ListInts {
        field: String,
        want: Vec<i64>,
    },
    ListTexts {
        field: String,
        want: Vec<String>,
    },
    /// A `rows:<query>` field compared with a number of rows.
    RowCount {
        field: String,
        want: i64,
    },
    /// A `row?:<query>` field compared with true or false.
    Present {
        field: String,
        want: bool,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub enum Expect {
    /// The call must fail with this error code.
    Err(String),
    /// The call must succeed. `absent` names optional output fields that must be left out.
    /// For a page (`page`: how it is rendered) the output is rendered too, and the HTML must
    /// contain every text of `html_contains` and none of `html_lacks`.
    Ok { checks: Vec<OutCheck>, absent: Vec<String>, page: Option<Render>, html_contains: Vec<String>, html_lacks: Vec<String> },
}

/// How a page is rendered for an example.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Render {
    /// `render(o)`.
    Plain,
    /// The page's layout is a template: it is rendered for the example's caller.
    ForCaller,
    /// The page holds a form and its layout is plain: rendered with no caller and no form state.
    WithForm,
}

/// A failed example of an action with a `form`: the form's page as a browser gets it again,
/// with what was typed and what went wrong.
#[derive(Debug, Clone, PartialEq)]
pub struct FormAgain {
    /// The page: its module's name and its id.
    pub page: String,
    pub page_id: String,
    /// What was typed: every input of the example, as a form would send it.
    pub typed: Vec<(String, String)>,
    /// The page's own input, from the example's values.
    pub input: Vec<Arg>,
    pub html_contains: Vec<String>,
    pub html_lacks: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SessionWant {
    SignedIn,
    SignedOut,
    Unchanged,
}

/// What a `db` check of an example expects of its query's first column.
#[derive(Debug, Clone, PartialEq)]
pub enum DbWant {
    Int(i64),
    Float(f64),
    Text(String),
    /// Both drivers read a flag as 1 or 0, also a PostgreSQL `boolean`.
    Flag(bool),
    /// Sealed column (`enc:v1:...`) that must decrypt under the test encryption key to this plaintext.
    Opens(String),
}

/// One example: an empty database, its rows, one call, and everything checked afterwards.
#[derive(Debug, Clone, PartialEq)]
pub struct ExamplePlan {
    pub name: String,
    /// The test's function name: `example_<n>_<name>`.
    pub test: String,
    /// Where a failure points: the spec file and the example.
    pub at: String,
    /// Rows to load before the call, each with the place a failure to load them names.
    pub seeds: Vec<(String, String)>,
    /// The example names rows to start from: they must hold every invariant themselves,
    /// and that is checked before the call, so a failure does not read as the script's.
    pub seed_checked: bool,
    /// A query of the script may roll its transaction back by itself: see `rolls_back`.
    pub plain_db: bool,
    /// The clock, when the example sets it.
    pub now: Option<i64>,
    pub caller: Caller,
    /// One entry per input field of the script, in the spec's order.
    pub input: Vec<Arg>,
    /// When the example leaves a required input out, or gives one as another type: its input
    /// as the JSON of a request. There is no `Input` to build then, so the call goes through
    /// the script's parser, and what the parser says is the outcome.
    pub through_parser: Option<String>,
    pub form: Option<FormAgain>,
    /// `db` checks that count rows: the statement, and how many rows it must return.
    pub db_rows: Vec<(String, i64)>,
    pub expect: Expect,
    pub mails: Option<i64>,
    pub mail_contains: Vec<String>,
    pub mail_lacks: Vec<String>,
    pub mail: Vec<crate::spec::MailCheck>,
    pub cache_hit: Option<bool>,
    pub session: Option<SessionWant>,
    pub jobs: Option<i64>,
    pub jobs_queued: Vec<crate::spec::JobCheck>,
    pub json_contains: Vec<String>,
    pub json_lacks: Vec<String>,
    pub err_detail: Option<String>,
    /// For a script that may send requests to other servers: what the example's waited-for
    /// requests are answered, in order (status, body, optional headers). Nothing goes out in a test.
    pub http_answers: Option<Vec<crate::spec::ExampleHttpAnswer>>,
    /// How many requests the call made or stored.
    pub http_sent: Option<i64>,
    /// Each must appear in one of the call's requests.
    pub http_contains: Vec<String>,
    pub http_lacks: Vec<String>,
    /// For a script that answers a file: what the example says the file is.
    pub file: crate::spec::FileWant,
    /// For a script with `[webhook]`: whether the example's request is rightly signed, its body as
    /// the JSON a sender posts, and an optional signing time in Unix seconds (`signed_at`).
    pub signed: Option<(bool, String, Option<i64>)>,
    pub db: Vec<(String, DbWant)>,
    /// `pushes`: which live pages the call must push or leave alone, checked right after the
    /// call against what the database's own change tracking saw it commit. `None` when the
    /// example says nothing about live pages.
    pub pushes: Option<Vec<PushWant>>,
    /// Optional request metadata (`user_agent`, `referer`, `ip_hash`) for scripts declaring
    /// `[effects] request_meta = true`.
    pub meta: Option<kumi_rt::run::RequestMeta>,
    /// True when the script declares `[effects] secrets = [...]`.
    pub has_secrets: bool,
    /// Staged secret pairs `(NAME, value)` for this example.
    pub secrets: Vec<(String, String)>,
    /// True when the script declares `[effects] env = [...]`.
    pub has_env: bool,
    /// Staged non-secret config env pairs `(NAME, value)` for this example.
    pub env_vars: Vec<(String, String)>,
    /// Substrings that must appear in the effective HTTP response headers.
    pub headers_contain: Vec<String>,
    /// Effective HTTP response headers for this script (for `headers_contain`).
    pub effective_headers: Vec<(String, String)>,
    /// Optional API key metadata staged for this example.
    pub api_key: Option<kumi_rt::run::ApiKey>,
    /// Kind of refused credential staged for this example (`Some("api_key")` or `Some("jwt")`).
    pub auth_refused: Option<&'static str>,
    /// Optional app-wide `[locale]` formatting rules to activate for this test.
    pub locale: Option<kumi_rt::fmt::Locale>,
    /// Optional expected HTTP success status (`status = 200 | 201 | 202 | 204`).
    pub status: Option<u16>,
    /// Optional active step staged for multi-step job examples (`step = "enrich"`).
    pub step: Option<String>,
    /// Optional expected next step (`next_step = "finalize"` or `next_step = false`).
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

/// One entry of an example's `pushes`.
#[derive(Debug, Clone, PartialEq)]
pub enum PushWant {
    /// `pushes = []`: the call pushes no live page.
    Nothing,
    /// A live page as someone has it open: how a failure names it, the topics it watches
    /// for that input and caller, and whether the call must push it (or must not).
    Page { label: String, watched: Vec<String>, want: bool },
}

impl ExamplePlan {
    /// `Input { .. }` as a Rust expression.
    pub fn rust_input(&self) -> String {
        let fields: Vec<String> = self.input.iter().map(|a| format!("{}: {}", a.name, a.rust())).collect();
        format!("Input {{ {} }}", fields.join(", "))
    }
    /// The Rust statements that open the example's database (`t`), load its rows, set its
    /// clock and build its `input`. They name `at` (where a failure points) and `INVARIANTS`.
    pub fn rust_setup(&self, w: &mut String) {
        let _ = writeln!(w, "            let mut t = TestDb::open(DATABASE, SCHEMA);");
        if self.plain_db {
            let _ = writeln!(w, "            t.keep_plain();");
        }
        if self.pushes.is_some() {
            let _ = writeln!(w, "            t.watch(WATCH);");
        }
        if let Some(now) = self.now {
            let _ = writeln!(w, "            t.now_ms = {now};");
        }
        for (what, sql) in &self.seeds {
            let _ = writeln!(w, "            t.seed_from({}, {});", lit(what), lit(sql));
        }
        if self.seed_checked {
            let _ = writeln!(w, "            t.check_seeded(INVARIANTS, at);");
        }
        if let Some(m) = &self.meta {
            let _ = writeln!(
                w,
                "            t.meta = ::kumi_rt::run::RequestMeta {{ user_agent: {}.to_string(), referer: {}.to_string(), origin: {}.to_string(), ip_hash: {}.to_string(), client_ip: {}.to_string(), dnt: {}, sec_gpc: {}, accept_language: {}.to_string() }};",
                lit(&m.user_agent),
                lit(&m.referer),
                lit(&m.origin),
                lit(&m.ip_hash),
                lit(&m.client_ip),
                m.dnt,
                m.sec_gpc,
                lit(&m.accept_language)
            );
        }
        if !self.cookies.is_empty() {
            let pairs: Vec<String> = self.cookies.iter().map(|(k, v)| format!("({}.to_string(), {}.to_string())", lit(k), lit(v))).collect();
            let _ = writeln!(w, "            t.cookies = vec![{}];", pairs.join(", "));
        }
        if let Some(ak) = &self.api_key {
            let _ = writeln!(w, "            t.api_key = Some(::kumi_rt::run::ApiKey::new({}, {}));", ak.id, lit(&ak.scope));
        }
        if let Some(kind) = self.auth_refused {
            let _ = writeln!(w, "            t.auth_refused = Some({});", lit(kind));
        }
        if let Some(loc) = &self.locale {
            let tz = loc.time_zone.as_deref().map_or("None".to_string(), |z| format!("Some({}.to_string())", lit(z)));
            let _ = writeln!(
                w,
                "            ::kumi_rt::fmt::set_locale(::kumi_rt::fmt::Locale {{ time_zone: {tz}, decimal: {}.to_string(), thousands: {}.to_string(), currency_prefix: {}.to_string(), currency_suffix: {}.to_string(), date_format: {}.to_string() }});",
                lit(&loc.decimal),
                lit(&loc.thousands),
                lit(&loc.currency_prefix),
                lit(&loc.currency_suffix),
                lit(&loc.date_format),
            );
        }
        if self.pushes.is_some() {
            // What loading the rows changed is not the call's.
            let _ = writeln!(w, "            t.pushed();");
        }
        if self.through_parser.is_none() {
            let _ = writeln!(w, "            let input = {};", self.rust_input());
        }
        if let Some(answers) = &self.http_answers {
            let needs_full = answers.iter().any(|a| !a.headers.is_empty() || !a.error.is_empty());
            if needs_full {
                let items: Vec<String> = answers
                    .iter()
                    .map(|a| {
                        let hs: Vec<String> = a.headers.iter().map(|(k, v)| format!("({}, {})", lit(k), lit(v))).collect();
                        format!("({}, {}, &[{}][..], {})", a.status, lit(&a.body), hs.join(", "), lit(&a.error))
                    })
                    .collect();
                let _ = writeln!(w, "            ::kumi_rt::outbound::test_answers_full(&[{}]);", items.join(", "));
            } else {
                let items: Vec<String> = answers.iter().map(|a| format!("({}, {})", a.status, lit(&a.body))).collect();
                let _ = writeln!(w, "            ::kumi_rt::outbound::test_answers(&[{}]);", items.join(", "));
            }
        }
        if self.has_secrets {
            if self.secrets.is_empty() {
                let _ = writeln!(w, "            ::kumi_rt::run::clear_test_secrets();");
            } else {
                let pairs: Vec<String> = self.secrets.iter().map(|(k, v)| format!("({}, {})", lit(k), lit(v))).collect();
                let _ = writeln!(w, "            ::kumi_rt::run::set_test_secrets(&[{}]);", pairs.join(", "));
            }
        }
        if self.has_env {
            if self.env_vars.is_empty() {
                let _ = writeln!(w, "            ::kumi_rt::run::clear_test_env();");
            } else {
                let pairs: Vec<String> = self.env_vars.iter().map(|(k, v)| format!("({}, {})", lit(k), lit(v))).collect();
                let _ = writeln!(w, "            ::kumi_rt::run::set_test_env(&[{}]);", pairs.join(", "));
            }
        }
    }
    /// The Rust expression that makes the call: its value is the call's outcome.
    pub fn rust_out(&self) -> String {
        let actor = self.caller.rust();
        let call = match &self.through_parser {
            Some(json) => format!(
                "match Fields::from_json({}).map_err(Error::Invalid).and_then(|f| parse(&f)) {{\n                Ok(input) => call(&mut t.env(), {actor}, input),\n                Err(e) => Outcome {{ result: Err(e), effects: Effects::default() }},\n            }}",
                lit(json)
            ),
            None => format!("call(&mut t.env(), {actor}, input)"),
        };
        match &self.signed {
            None => call,
            // The request as its sender makes it: the body, signed with the test secret (or
            // with another one), and the server's own check on it. Only a request that
            // passes reaches the script.
            Some((signed, body, signed_at)) => {
                let sign_ms = match signed_at {
                    Some(ts) => format!("{}i64", ts.saturating_mul(1000)),
                    None => "t.now_ms".to_string(),
                };
                format!(
                    "{{\n                let body: &str = {};\n                t.body = body.as_bytes().to_vec();\n                let headers = ::kumi_rt::webhook::test_headers(&WEBHOOK, body.as_bytes(), {sign_ms}, {signed});\n                match ::kumi_rt::webhook::check(&WEBHOOK, ::kumi_rt::webhook::TEST_SECRET, &headers, body.as_bytes(), t.now_ms) {{\n                    Ok(()) => {call},\n                    Err(_) => Outcome {{ result: Err(Error::Unauthorized), effects: Effects::default() }},\n                }}\n            }}",
                    lit(body)
                )
            }
        }
    }
    /// The Rust statement that makes the call and names its outcome `out`.
    pub fn rust_call(&self, w: &mut String) {
        if let Some(st) = &self.step {
            let _ = writeln!(w, "            ::kumi_rt::run::set_test_job_step(Some({}));", lit(st));
        }
        if let Some(att) = self.attempt {
            let _ = writeln!(w, "            ::kumi_rt::run::set_test_job_attempt(Some({att}));");
        }
        let _ = writeln!(w, "            let out = {};", self.rust_out());
        if self.attempt.is_some() {
            let _ = writeln!(w, "            ::kumi_rt::run::set_test_job_attempt(None);");
        }
        if self.step.is_some() {
            let _ = writeln!(w, "            ::kumi_rt::run::set_test_job_step(None);");
        }
        if self.has_secrets {
            let _ = writeln!(w, "            ::kumi_rt::run::clear_test_secrets();");
        }
        if self.has_env {
            let _ = writeln!(w, "            ::kumi_rt::run::clear_test_env();");
        }
    }
    /// The Rust statements that check the example's `pushes`, right after the call.
    pub fn rust_pushes(&self, w: &mut String) {
        let Some(pushes) = &self.pushes else { return };
        let _ = writeln!(w, "            let pushed = t.pushed();");
        for push in pushes {
            match push {
                PushWant::Nothing => {
                    let _ = writeln!(w, "            ex_same(at, \"what the call pushes to live pages\", pushed.clone(), Vec::<String>::new());");
                }
                PushWant::Page { label, watched, want } => {
                    let _ = writeln!(
                        w,
                        "            ex_pushes(at, {}, &[{}], &pushed, {want});",
                        lit(label),
                        watched.iter().map(|t| lit(t)).collect::<Vec<_>>().join(", ")
                    );
                }
            }
        }
    }
}

/// Who makes the calls of a property test.
#[derive(Debug, Clone, PartialEq)]
pub enum CallerDraw {
    /// A job: nobody.
    System,
    /// A public script: nobody or a user, one time in two each.
    Coin,
    User,
    /// A user, by one of a few API keys.
    Key,
    Role(String),
    /// One of several roles; in a sequence's first call the roles are walked through.
    Roles(Vec<String>),
}

impl CallerDraw {
    /// As a Rust expression of type `Option<Actor>` that draws from the generator `g`.
    pub fn rust(&self) -> String {
        match self {
            CallerDraw::System => "None".to_string(),
            CallerDraw::Coin => "if g.range(0, 1) == 0 { None } else { Some(Actor::new(g.range(1, 4), \"user\")) }".to_string(),
            CallerDraw::User => "Some(Actor::new(g.range(1, 4), \"user\"))".to_string(),
            CallerDraw::Key => "Some(Actor::new(g.range(1, 4), \"user\").with_key(Some(&g.range(1, 4).to_string())))".to_string(),
            CallerDraw::Role(role) => format!("Some(Actor::new(g.range(1, 4), {}))", lit(role)),
            CallerDraw::Roles(roles) => format!(
                "{{\n                        let role = g.pick(&[{}]);\n                        Some(Actor::new(g.range(1, 4), role))\n                    }}",
                roles.iter().map(|r| lit(r)).collect::<Vec<_>>().join(", ")
            ),
        }
    }
}

/// How one input field's value is drawn.
#[derive(Debug, Clone, PartialEq)]
pub enum Draw {
    /// `None`: the type's own limit.
    Int {
        min: Option<i64>,
        max: Option<i64>,
    },
    Float {
        min: Option<f64>,
        max: Option<f64>,
    },
    Pick(Vec<String>),
    Text {
        min: i64,
        max: i64,
    },
    Flag,
    /// Any day, or any instant, from 1970 to 2100: the property test's clock stands in 2027.
    Date,
    DateTime,
    Uuid,
    Json,
    /// A file within its field's rule: up to `max_bytes` (and never more than a few
    /// kilobytes), of one of the content types the field takes.
    File {
        max_bytes: i64,
        accept: Vec<String>,
    },
    /// A value of a declared type, or a list of them, within every bound of its shape
    /// (`Gen::nested`): the type's name, whether the field is a list, and the field's shape.
    Nested {
        ty: String,
        list: bool,
        shape: kumi_rt::nested::Shape,
    },
}

/// The last instant a generated date or time may be: the start of 2100.
pub const LAST_MS: i64 = 4_102_444_800_000;

#[derive(Debug, Clone, PartialEq)]
pub struct FieldDraw {
    pub name: String,
    /// An optional field is given two times in three.
    pub optional: bool,
    /// `nullable = true`: omitted (`None`), explicit null (`Some(None)`), or value (`Some(Some(v))`).
    pub nullable: bool,
    /// For a list: the fewest and the most items it may hold. It gets from no items to a
    /// few, and now and then one more than it may hold.
    pub list: Option<(i64, i64)>,
    pub draw: Draw,
}

impl FieldDraw {
    /// For a list: how many items it gets when it gets one too many, and the range otherwise.
    pub fn list_sizes(&self) -> Option<(i64, i64, i64)> {
        self.list.map(|(lo, hi)| (hi + 1, lo, hi.min(lo + 3)))
    }
}

impl FieldDraw {
    /// `name: <expression drawing from g>`, as a field of an `Input { .. }` expression.
    /// Optionally reads `min`/`max` from `kumi_rt::test::bound` in dev test builds.
    pub fn rust_for(&self, script_id: &str, dynamic_bounds: bool) -> String {
        let g = match &self.draw {
            Draw::Int { min, max } => {
                let lo = match (dynamic_bounds, min) {
                    (true, Some(_)) => format!("::kumi_rt::test::bound({}, i64::MIN)", lit(&format!("{script_id}:{}:min", self.name))),
                    (false, Some(n)) => format!("{n}i64"),
                    (_, None) => "i64::MIN".into(),
                };
                let hi = match (dynamic_bounds, max) {
                    (true, Some(_)) => format!("::kumi_rt::test::bound({}, i64::MAX)", lit(&format!("{script_id}:{}:max", self.name))),
                    (false, Some(n)) => format!("{n}i64"),
                    (_, None) => "i64::MAX".into(),
                };
                format!("g.int({lo}, {hi})")
            }
            Draw::Float { min, max } => {
                let lo = min.unwrap_or(-1000.0);
                let hi = max.unwrap_or(1000.0);
                format!("g.float({lo:?}_f64, {hi:?}_f64)")
            }
            Draw::Pick(of) => format!("g.pick(&[{}]).to_string()", of.iter().map(|x| lit(x)).collect::<Vec<_>>().join(", ")),
            Draw::Text { min, max } => {
                if dynamic_bounds {
                    format!(
                        "g.text(::kumi_rt::test::bound({}, 1).max(1), ::kumi_rt::test::bound({}, 40))",
                        lit(&format!("{script_id}:{}:min", self.name)),
                        lit(&format!("{script_id}:{}:max", self.name))
                    )
                } else {
                    format!("g.text({min}, {max})")
                }
            }
            Draw::Flag => "g.flag()".to_string(),
            Draw::Date => format!("Date::from_ms(g.int(0, {}))", "4_102_444_800_000"),
            Draw::DateTime => format!("DateTime::from_ms(g.int(0, {}))", "4_102_444_800_000"),
            Draw::Uuid => "g.uuid()".to_string(),
            Draw::Json => "g.json()".to_string(),
            Draw::File { max_bytes, accept } => format!("g.file({max_bytes}, &[{}])", accept.iter().map(|a| lit(a)).collect::<Vec<_>>().join(", ")),
            Draw::Nested { ty, list: true, shape } => {
                format!("g.nested(&{}).items().iter().map({ty}::from_val).collect::<Vec<{ty}>>()", crate::codegen::shape_expr(shape))
            }
            Draw::Nested { ty, list: false, shape } => format!("{ty}::from_val(&g.nested(&{}))", crate::codegen::shape_expr(shape)),
        };
        if let Some((over, lo, top)) = self.list_sizes() {
            let list = format!("(0..if g.range(0, 15) == 0 {{ {over} }} else {{ g.range({lo}, {top}) }}).map(|_| {g}).collect()");
            if self.optional { format!("{}: if g.given() {{ Some({list}) }} else {{ None }}", self.name) } else { format!("{}: {list}", self.name) }
        } else if self.nullable {
            format!("{}: if !g.given() {{ None }} else if g.range(0, 3) == 0 {{ Some(None) }} else {{ Some(Some({g})) }}", self.name)
        } else if self.optional {
            format!("{}: if g.given() {{ Some({g}) }} else {{ None }}", self.name)
        } else {
            format!("{}: {g}", self.name)
        }
    }
}

/// The property test: `kumi_rt::test::SEQUENCES` sequences of generated calls.
#[derive(Debug, Clone, PartialEq)]
pub struct PropertyPlan {
    /// What the script's inputs are drawn from, with the number of the sequence.
    pub seed: u64,
    /// Every sequence starts from an emptied database with the seed loaded again. Without
    /// it (a script that declares no writes) the seed is loaded once.
    pub fresh_rows: bool,
    /// A query of the script may roll its transaction back by itself: see `rolls_back`.
    pub plain_db: bool,
    pub caller: CallerDraw,
    pub fields: Vec<FieldDraw>,
    /// A page's output is rendered after every successful call.
    pub page: bool,
    /// On PostgreSQL a call the server stopped for colliding with another is not a failure.
    pub retries: bool,
    /// The script may send requests to other servers: in a test nothing goes out, and what
    /// its requests are answered changes from call to call.
    pub http: bool,
}

impl PropertyPlan {
    /// The Rust statements from the first line of the test up to the point where sequence
    /// `seq`, call `n` has its `actor` and `input` and is about to be made; they leave two
    /// loops open. `SEQUENCES`, `sequence_len`, `Gen` and `TestDb` are the runtime's.
    pub fn rust_head(&self, w: &mut String) {
        self.rust_head_for("", false, w);
    }

    pub fn rust_head_for(&self, script_id: &str, dynamic_bounds: bool, w: &mut String) {
        let _ = writeln!(w, "            let mut t = TestDb::open(DATABASE, SCHEMA);");
        if self.plain_db {
            let _ = writeln!(w, "            t.keep_plain();");
        }
        let _ = writeln!(w, "            for seq in 0..SEQUENCES {{");
        if self.fresh_rows {
            let _ = writeln!(w, "                if seq > 0 {{\n                    t.restart(DATABASE, SCHEMA);\n                }}");
            let _ = writeln!(w, "                if !APP_SEED.is_empty() {{\n                    t.seed_from(SEED_FILE, APP_SEED);\n                }}");
        } else {
            // A script that declares no writes leaves the rows as they were (the checks hold it to
            // that), so the database it starts from is the one the seed was loaded into once.
            let _ = writeln!(
                w,
                "                if seq == 0 && !APP_SEED.is_empty() {{\n                    t.seed_from(SEED_FILE, APP_SEED);\n                }}"
            );
        }
        // Every sequence starts from the same rows: what they break on their own is said once.
        let _ = writeln!(
            w,
            "                if seq == 0 {{\n                    t.check(INVARIANTS, &if SEED_FILE.is_empty() {{ \"an empty database, before any call\".to_string() }} else {{ format!(\"{{SEED_FILE}}, before any call (the seed's own rows)\") }});\n                }}"
        );
        let _ = writeln!(w, "                t.calls_from(seq as u64 * 1000);");
        // A job with no input draws nothing from the generator.
        let _ = writeln!(w, "                let mut g = Gen::new({}, seq, SEED_IDS);\n                let _ = &mut g;", self.seed);
        let _ = writeln!(w, "                let mut trace = Trace::new(FILE, SEED_FILE, seq);");
        let _ = writeln!(w, "                for n in 0..sequence_len(seq) {{\n                    g.call(n);");
        // The caller is drawn before the input: in a sequence's first call the roles are the
        // counter's first digit, so each role meets each seeded id.
        let _ = writeln!(w, "                    let actor: Option<Actor> = {};", self.caller.rust());
        let fields: Vec<String> = self.fields.iter().map(|f| f.rust_for(script_id, dynamic_bounds)).collect();
        let _ = writeln!(w, "                    let input = Input {{ {} }};", fields.join(", "));
        if self.http {
            // The answers change from call to call: the declared one, a 500, none at all.
            let _ = writeln!(w, "                    ::kumi_rt::outbound::test_mode((seq * 7 + n) as u64);");
        }
    }
}

/// Everything `kumi test` does for one script.
#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    pub examples: Vec<ExamplePlan>,
    pub property: PropertyPlan,
    /// The app's invariants that still need checking, then the script's: `(name, sql, expected)`. Checked after every call.
    pub invariants: Vec<(String, String, i64)>,
    /// The seed file's name, or nothing when the app has no seed.
    pub seed_file: String,
    /// What the app's live pages watch (table, the columns pages key on), when an example
    /// of the script says what a call pushes: the test database then tracks these.
    pub watch: Option<Vec<(String, Vec<String>)>>,
}

/// The seed file as tests name it: empty when the app loads no seed.
pub fn seed_file(app: &App) -> &str {
    app.seed_file.as_deref().filter(|_| app.seed.is_some()).unwrap_or("")
}

/// Whether a query of the script may end its transaction by itself (`INSERT OR ROLLBACK`). Such
/// a script needs a test database whose transactions are the database's own (`TestDb::keep_plain`).
fn rolls_back(s: &Spec) -> bool {
    s.queries.iter().any(|q| kumi_rt::test::has_word(&q.sql, &["rollback"]))
}

/// The name of the property test of every script.
pub const PROPERTY_TEST: &str = "property_random_inputs";

/// The generated test function name for the `i`-th (0-based) example of a script.
pub fn example_test_name(i: usize, name: &str) -> String {
    format!("example_{}_{}", i + 1, slug(name))
}

/// An invariant may already fail on the empty database or on the app seed, even when
/// no selected script can write its table. Prove the common "no bad rows" case once
/// on both starting states. Everything outside the proof keeps its runtime checks.
struct InvariantIndex {
    by_table: std::collections::HashMap<String, Vec<usize>>,
    always: Vec<usize>,
}

/// Only a count over one ordinary table with a simple comparison against an integer.
/// In particular, never infer dependencies from a substring of arbitrary SELECTs.
fn counted_table(inv: &Invariant) -> Option<String> {
    let sql = inv.sql.trim().trim_end_matches(';').to_ascii_lowercase();
    let parts: Vec<_> = sql.split_ascii_whitespace().collect();
    let table = match parts.as_slice() {
        ["select", "count(*)", "from", table] => table,
        ["select", "count(*)", "from", table, "where", col, "=" | "!=" | "<>" | "<" | ">" | "<=" | ">=", n]
            if is_ident(col) && !col.starts_with("current_") && n.parse::<i64>().is_ok() =>
        {
            table
        }
        _ => return None,
    };
    (inv.is == 0 && is_ident(table) && !table.starts_with("kumi_") && !table.starts_with("sqlite_")).then(|| table.to_string())
}

/// Allow only plain tables and indexes. Views, triggers, virtual tables, cascading
/// foreign keys and computed defaults can introduce indirect writes or varying rows.
/// Refuse them rather than assuming that a query's direct write set covers them.
fn initial_rows(schema: &str, seed: Option<&str>) -> Option<rusqlite::Connection> {
    use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
    let lower = schema.to_ascii_lowercase();
    if lower.contains("current_") || lower.split(|c: char| !c.is_ascii_alphabetic()).any(|w| matches!(w, "cascade" | "set")) {
        return None;
    }
    let mut db = rusqlite::Connection::open_in_memory().ok()?;
    // Inserts cannot cascade here. Avoid treating FK existence checks as seed reads.
    db.execute_batch("PRAGMA foreign_keys=OFF").ok()?;
    db.authorizer(Some(|ctx: AuthContext<'_>| match ctx.action {
        AuthAction::CreateTable { .. }
        | AuthAction::CreateIndex { .. }
        | AuthAction::Reindex { .. }
        | AuthAction::Read { .. }
        | AuthAction::Insert { table_name: "sqlite_master" }
        | AuthAction::Update { table_name: "sqlite_master", .. } => Authorization::Allow,
        _ => Authorization::Deny,
    }))
    .ok()?;
    db.execute_batch(schema).ok()?;
    db.authorizer(None::<fn(AuthContext<'_>) -> Authorization>).ok()?;
    // SQLite can evaluate a default without consulting the function authorizer.
    let computed: bool =
        db.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master m, pragma_table_info(m.name) c WHERE instr(c.dflt_value, '('))", [], |r| r.get(0)).ok()?;
    if computed {
        return None;
    }
    if let Some(seed) = seed {
        if seed.contains(":now") || seed.contains(":today") || seed.to_ascii_lowercase().contains("current_") {
            return None;
        }
        // Literal INSERTs only. A SELECT reading a table, a clock, a function, DDL or
        // a connection setting is not a repeatable seed for this proof.
        db.authorizer(Some(|ctx: AuthContext<'_>| match ctx.action {
            AuthAction::Insert { .. } | AuthAction::Select => Authorization::Allow,
            _ => Authorization::Deny,
        }))
        .ok()?;
        // A subsequent implicit rowid can be random once the largest i64 is used.
        let max_id = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let seen = max_id.clone();
        db.update_hook(Some(move |_, _: &str, _: &str, id| {
            if id == i64::MAX {
                seen.store(true, std::sync::atomic::Ordering::Relaxed);
            }
        }))
        .ok()?;
        db.execute_batch(seed).ok()?;
        if max_id.load(std::sync::atomic::Ordering::Relaxed) {
            return None;
        }
        db.authorizer(None::<fn(AuthContext<'_>) -> Authorization>).ok()?;
    }
    Some(db)
}

impl InvariantIndex {
    fn new(app: &App) -> Self {
        let mut index = Self { by_table: Default::default(), always: Vec::new() };
        let db = std::cell::OnceCell::new();
        for (i, inv) in app.invariants.iter().enumerate() {
            if let Some(table) = counted_table(inv)
                && let Some(db) = db.get_or_init(|| initial_rows(&app.schema, app.seed.as_deref()))
                && db.query_row("SELECT 1 FROM sqlite_master WHERE type='table' AND name=? COLLATE NOCASE", [&table], |_| Ok(())).is_ok()
                && db.query_row(&inv.sql, [], |row| row.get::<_, i64>(0)).ok() == Some(0)
            {
                index.by_table.entry(table).or_default().push(i);
            } else {
                index.always.push(i);
            }
        }
        index
    }
}

// The code generator and interpreter both call plan::of from scoped workers. Share a
// table index only while the exact immutable App is borrowed. Outside a run (e.g.
// generating diagnostics for a build) keep the full list and do no SQL work.
static RUNS: Mutex<Vec<(usize, Arc<InvariantIndex>)>> = Mutex::new(Vec::new());

pub fn with_invariant_index<T>(app: &App, run: impl FnOnce() -> T) -> T {
    if app.database != Database::Sqlite || app.invariants.is_empty() {
        return run();
    }
    // Keep the guard private to this function so it cannot outlive the borrow or
    // be forgotten by a caller. The address is only compared, never dereferenced.
    struct Active(Arc<InvariantIndex>);
    impl Drop for Active {
        fn drop(&mut self) {
            RUNS.lock().unwrap().retain(|(_, idx)| !Arc::ptr_eq(idx, &self.0));
        }
    }
    let active = Active(Arc::new(InvariantIndex::new(app)));
    RUNS.lock().unwrap().push((std::ptr::from_ref(app).addr(), active.0.clone()));
    run()
}

fn plan_invariants(app: &App, s: &Spec, examples: &[ExamplePlan]) -> Vec<(String, String, i64)> {
    let copy = |inv: &Invariant| (inv.name.clone(), inv.sql.clone(), inv.is);
    let all = || app.invariants.iter().chain(&s.invariants).map(copy).collect();
    if app.database != Database::Sqlite || app.invariants.is_empty() || s.queries.iter().any(|q| q.positional.is_empty()) {
        return all();
    }
    let addr = std::ptr::from_ref(app).addr();
    let index = RUNS.lock().unwrap().iter().find(|(p, _)| *p == addr).map(|(_, idx)| idx.clone());
    let Some(idx) = index else { return all() };
    if idx.by_table.is_empty() {
        return all();
    }
    let mut keep = idx.always.clone();
    let mut touch = |name: &str| {
        if let Some(ids) = idx.by_table.get(&name.to_ascii_lowercase()) {
            keep.extend_from_slice(ids);
        }
    };
    for table in s.writes.iter().chain(s.queries.iter().flat_map(|q| &q.writes)) {
        touch(table);
    }
    // Fixtures are already expanded here. Include quoted identifiers and even text
    // literals conservatively. DDL or connection changes invalidate the whole proof.
    for sql in
        examples.iter().flat_map(|e| e.seeds.iter().map(|(_, sql)| sql).chain(e.db.iter().map(|(sql, _)| sql)).chain(e.db_rows.iter().map(|(sql, _)| sql)))
    {
        for word in sql.split(|c: char| !c.is_ascii_alphanumeric() && c != '_').filter(|w| !w.is_empty()) {
            match word.to_ascii_lowercase().as_str() {
                "create" | "drop" | "alter" | "pragma" | "attach" | "detach" | "vacuum" => return all(),
                _ => touch(word),
            }
        }
    }
    keep.sort_unstable();
    keep.dedup();
    keep.into_iter().map(|i| &app.invariants[i]).chain(&s.invariants).map(copy).collect()
}

pub fn of(app: &App, s: &Spec, d: &mut Diags) -> Plan {
    let default_role = s.actor.default_role();
    let mut examples = Vec::new();
    for (i, ex) in s.examples.iter().enumerate() {
        let mut seeds = Vec::new();
        for f in crate::spec::expand_fixtures(&ex.fixtures, &app.fixtures) {
            if let Some(sql) = app.fixtures.get(&f) {
                seeds.push((format!("{}, example `{}`: fixture `{f}`", s.file, ex.name), sql.clone()));
            }
        }
        if let Some(seed) = &ex.seed {
            seeds.push((format!("{}, example `{}`: its seed", s.file, ex.name), seed.clone()));
        }
        // What the example leaves out of `actor` keeps its default: id 1, the role the script requires.
        let caller = if s.kind == Kind::Job {
            Caller::System
        } else if ex.anonymous || (ex.actor.is_none() && s.actor == ActorRule::Public) {
            Caller::Nobody
        } else {
            let ea = ex.actor.clone().unwrap_or_default();
            let role = ea.role.unwrap_or_else(|| default_role.to_string());
            let who = match ea.sub {
                Some(sub) => Caller::ActorSub(sub, role),
                None => Caller::Actor(ea.id.unwrap_or(1), role),
            };
            // An example that says nothing of its caller is called as whoever the script is
            // for: by a key, where it takes keys. One that names a caller without a `key_id`
            // is called by a session.
            let staged = ex.api_key.as_ref().map(|k| k.id.to_string());
            match ea.key_id.or(staged) {
                Some(key) => Caller::Key(Box::new(who), Some(key)),
                None if ex.actor.is_none() && s.actor == ActorRule::Key => Caller::Key(Box::new(who), Some("1".to_string())),
                None => who,
            }
        };
        // A key that names itself is `cx.api_key` too, as it is in a server.
        let api_key = ex.api_key.clone().or_else(|| match &caller {
            Caller::Key(_, Some(key)) => Some(kumi_rt::run::ApiKey { id: key.parse().unwrap_or(0), scope: String::new() }),
            _ => None,
        });
        let input: Vec<Arg> = s.input.iter().map(|f| Arg::of(f, ex.input.get(&f.name))).collect();
        // An example that gives a file goes through the parser too: a file is held to its
        // field's rule (its size, what its bytes are) where it is read, as on a server.
        let gives_file = s.input.iter().any(|f| f.ty == Ty::File && ex.input.contains_key(&f.name));
        // The example leaves a required input out, or gives one as another type: it goes
        // through the parser as a request would.
        let left_out = s.input.iter().any(|f| !f.optional && !f.list && f.ty != Ty::Bool && !ex.input.contains_key(&f.name));
        let other_type = s.input.iter().any(|f| {
            ex.input.get(&f.name).is_some_and(|v| {
                if f.list {
                    !matches!(v, Value::Array(items) if items.iter().all(|x| crate::spec::example_fits(f.ty, x)))
                } else if f.ty == Ty::Json && v.is_str() {
                    // Invalid JSON text in a TOML string is validated directly by `validate()`
                    // instead of being wrapped into a JSON string literal.
                    false
                } else {
                    !crate::spec::example_fits(f.ty, v)
                }
            })
        });
        // The example's input as the JSON body of a request. (It reports a file that cannot
        // be read, so it is made once, and only where it is used.)
        let mut as_json = || {
            let mut json = String::from("{");
            let mut count = 0usize;
            for (k, v) in &ex.input {
                if count > 0 {
                    json.push(',');
                }
                count += 1;
                let wire = s.input.iter().find(|f| &f.name == k).map_or(k.as_str(), Field::wire_name);
                kumi_rt::json::str_into(&mut json, wire);
                json.push(':');
                if s.input.iter().any(|f| f.ty == Ty::File && &f.name == k) {
                    match file_json(&app.root, v) {
                        Ok(file) => json.push_str(&file),
                        Err(why) => {
                            d.fix(
                                "E063",
                                &s.file,
                                format!("example `{}`: the file given as `{k}` cannot be used: {why}", ex.name),
                                format!(
                                    "a file in an example is {k} = {{ file = \"fixtures/a.png\" }} (a path inside the app folder), {{ name = \"a.txt\", text = \"...\" }} or {{ name = \"a.bin\", base64 = \"...\" }}; each may add type = \"image/png\"; a list of files is a list of these"
                                ),
                            );
                            json.push_str("null");
                        }
                    }
                    continue;
                }
                if s.input.iter().any(|f| f.ty == Ty::Json && &f.name == k)
                    && let Some(raw) = crate::spec::json_example_text(v)
                {
                    json.push_str(&raw);
                    continue;
                }
                json_value(&mut json, v);
            }
            for k in &ex.nulls {
                if count > 0 {
                    json.push(',');
                }
                count += 1;
                let wire = s.input.iter().find(|f| &f.name == k).map_or(k.as_str(), Field::wire_name);
                kumi_rt::json::str_into(&mut json, wire);
                json.push_str(":null");
            }
            json.push('}');
            json
        };
        // A nested value is held to its type's rules where it is read, as on a server.
        let nested = s.input.iter().any(|f| f.ty == Ty::Nested);
        let parsed = left_out || other_type || gives_file || nested || !ex.nulls.is_empty();
        let body = (ex.payload.is_none() && (parsed || s.webhook.is_some())).then(&mut as_json);
        // A webhook's payload is the request's body as it is: the parser reads the input out of it,
        // with any `input = { ... }` fields (such as route parameters or query params) merged on
        // top — while `signed` keeps the exact raw `payload` bytes untouched.
        let through_parser = match &ex.payload {
            Some(raw) if !ex.input.is_empty() => Some(merge_json_obj(raw, &as_json())),
            Some(raw) => Some(raw.clone()),
            None => body.clone().filter(|_| parsed),
        };
        let signed = s.webhook.as_ref().map(|_| (ex.signed, ex.payload.clone().or_else(|| body.clone()).unwrap_or_default(), ex.signed_at));
        let expect = match &ex.err {
            Some(err) => Expect::Err(err.clone()),
            None => {
                let mut checks = Vec::new();
                for (k, v) in ex.ok.iter().flatten() {
                    let Some(f) = s.output.iter().find(|f| &f.name == k) else { continue };
                    let field = k.clone();
                    checks.push(match (&f.ty, v) {
                        (OutTy::Scalar(Ty::Int, optional), Value::Integer(n)) => OutCheck::Int { field, optional: *optional, want: *n },
                        (OutTy::Scalar(Ty::Float, optional), v) if float_val(v).is_some() => {
                            OutCheck::Float { field, optional: *optional, want: float_val(v).unwrap_or(0.0) }
                        }
                        (OutTy::Scalar(Ty::Text, optional), Value::String(x)) => OutCheck::Text { field, optional: *optional, want: x.clone() },
                        (OutTy::Scalar(Ty::Uuid, optional), v) if uuid_text(v).is_some() => {
                            OutCheck::Text { field, optional: *optional, want: uuid_text(v).unwrap_or_default() }
                        }
                        (OutTy::Scalar(Ty::Json, optional), v) if json_example_text(v).is_some() => {
                            OutCheck::JsonText { field, optional: *optional, want: json_example_text(v).unwrap_or_default() }
                        }
                        (OutTy::Scalar(Ty::Bool, optional), Value::Boolean(b)) => OutCheck::Bool { field, optional: *optional, want: *b },
                        (OutTy::Scalar(ty, optional), v) if ty.is_time() && time_text(*ty, v).is_some() => {
                            OutCheck::Time { field, optional: *optional, want: time_text(*ty, v).unwrap_or_default() }
                        }
                        (OutTy::Rows(_), Value::Integer(n)) => OutCheck::RowCount { field, want: *n },
                        (OutTy::List(_), Value::Integer(n)) => OutCheck::ListLen { field, want: *n },
                        (OutTy::List(Ty::Int), Value::Array(items)) if items.iter().all(|x| x.is_integer()) => {
                            OutCheck::ListInts { field, want: items.iter().map(|x| x.as_integer().unwrap_or(0)).collect() }
                        }
                        (OutTy::List(Ty::Text), Value::Array(items)) if items.iter().all(|x| x.is_str()) => {
                            OutCheck::ListTexts { field, want: items.iter().map(|x| x.as_str().unwrap_or("").to_string()).collect() }
                        }
                        (OutTy::List(Ty::Uuid), Value::Array(items)) if items.iter().all(|x| uuid_text(x).is_some()) => {
                            OutCheck::ListTexts { field, want: items.iter().map(|x| uuid_text(x).unwrap_or_default()).collect() }
                        }
                        (OutTy::OptRow(_) | OutTy::Obj(_, true), Value::Boolean(b)) => OutCheck::Present { field, want: *b },
                        (OutTy::Objs(_), Value::Integer(n)) => OutCheck::ListLen { field, want: *n },
                        // A nested value or query row(s) compares to what the example writes of it:
                        // every field the example names must be there and equal; a list item by item.
                        (OutTy::Obj(_, optional), Value::Table(_)) => {
                            let mut want = String::new();
                            json_value(&mut want, v);
                            OutCheck::Json { field, shape: if *optional { JsonOf::Opt } else { JsonOf::One }, want }
                        }
                        (OutTy::Row(_), Value::Table(_)) => {
                            let mut want = String::new();
                            json_value(&mut want, v);
                            OutCheck::Json { field, shape: JsonOf::One, want }
                        }
                        (OutTy::OptRow(_), Value::Table(_)) => {
                            let mut want = String::new();
                            json_value(&mut want, v);
                            OutCheck::Json { field, shape: JsonOf::Opt, want }
                        }
                        (OutTy::Objs(_) | OutTy::Rows(_), Value::Array(_)) => {
                            let mut want = String::new();
                            json_value(&mut want, v);
                            OutCheck::Json { field, shape: JsonOf::List, want }
                        }
                        _ => {
                            d.fix(
                                "E013",
                                &s.file,
                                format!("example `{}`: cannot compare output `{k}` with that value", ex.name),
                                "scalars compare to a value of their type (to check an optional field is absent/None, use `absent = [\"field\"]` on the example, not in `ok`); row:<query> to a table of columns ({ id = 1, ... }); rows:<query> to a row count or a list of row tables; row?:<query> to true/false or a table of columns; a list to its items ([\"a\", \"b\"]) or to how many it has",
                            );
                            continue;
                        }
                    });
                }
                let page = (s.kind == Kind::Page && s.file_out.is_none() && s.redirect.is_none() && !s.json_page).then(|| page_render(app, s));
                Expect::Ok {
                    checks,
                    absent: ex.absent.clone(),
                    page,
                    html_contains: if page.is_some() { ex.html_contains.clone() } else { Vec::new() },
                    html_lacks: if page.is_some() { ex.html_lacks.clone() } else { Vec::new() },
                }
            }
        };
        let db: Vec<(String, DbWant)> = ex
            .db
            .iter()
            .filter_map(|(sql, is)| {
                Some((
                    sql.clone(),
                    match is {
                        Value::Integer(n) => DbWant::Int(*n),
                        Value::Float(f) if f.is_finite() => DbWant::Float(*f),
                        Value::String(x) => DbWant::Text(x.clone()),
                        Value::Boolean(b) => DbWant::Flag(*b),
                        _ => return None,
                    },
                ))
            })
            .collect();
        examples.push(ExamplePlan {
            name: ex.name.clone(),
            test: example_test_name(i, &ex.name),
            at: format!("{}, example `{}`", s.file, ex.name),
            seeds,
            seed_checked: ex.seed.is_some() || !ex.fixtures.is_empty(),
            plain_db: rolls_back(s),
            now: ex.now,
            form: match (form_page(app, s), ex.err.is_some(), !ex.html_contains.is_empty() || !ex.html_lacks.is_empty()) {
                (Some(page), true, true) => Some(FormAgain {
                    page: page.name.clone(),
                    page_id: page.id.clone(),
                    typed: {
                        let mut typed = Vec::new();
                        // A secret is not given back to the form.
                        ex.input.iter().filter(|(k, _)| !s.input.iter().any(|f| f.secret && &f.name == *k)).for_each(|(k, v)| typed_pairs(k, v, &mut typed));
                        typed
                    },
                    input: page.input.iter().map(|f| Arg::of(f, ex.input.get(&f.name))).collect(),
                    html_contains: ex.html_contains.clone(),
                    html_lacks: ex.html_lacks.clone(),
                }),
                _ => None,
            },
            db_rows: ex.db_rows.clone(),
            through_parser,
            caller,
            input,
            expect,
            mails: ex.mails,
            mail_contains: ex.mail_contains.clone(),
            mail_lacks: ex.mail_lacks.clone(),
            mail: ex.mail.clone(),
            cache_hit: ex.cache_hit,
            session: ex.session.as_deref().map(|x| match x {
                "signed_in" => SessionWant::SignedIn,
                "signed_out" => SessionWant::SignedOut,
                _ => SessionWant::Unchanged,
            }),
            jobs: ex.jobs,
            jobs_queued: ex.jobs_queued.clone(),
            json_contains: ex.json_contains.clone(),
            json_lacks: ex.json_lacks.clone(),
            err_detail: ex.err_detail.clone(),
            http_answers: (!s.http.is_empty()).then(|| ex.http.clone()),
            http_sent: ex.http_sent,
            http_contains: ex.http_contains.clone(),
            http_lacks: ex.http_lacks.clone(),
            file: ex.file.clone(),
            signed,
            pushes: (!ex.pushes.is_empty()).then(|| pushes_of(app, s, ex, d)),
            meta: ex.meta.clone(),
            has_secrets: !s.secrets.is_empty(),
            secrets: ex.secrets.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
            has_env: !s.env_vars.is_empty(),
            env_vars: ex.env_vars.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
            headers_contain: ex.headers_contain.clone(),
            effective_headers: if ex.headers_contain.is_empty() { Vec::new() } else { crate::spec::effective_headers(app, s) },
            api_key,
            auth_refused: ex.auth_refused,
            locale: app.locale.clone(),
            status: ex.status,
            step: ex.step.clone(),
            next_step: ex.next_step.clone(),
            attempt: ex.attempt,
            cookies: ex.cookies.clone(),
            cookies_set: ex.cookies_set.clone(),
            cookies_cleared: ex.cookies_cleared.clone(),
            db: {
                let mut db = db;
                for (sql, want) in &ex.db_opens {
                    db.push((sql.clone(), DbWant::Opens(want.clone())));
                }
                db
            },
        });
    }

    let caller = match (&s.actor, s.kind) {
        (_, Kind::Job) => CallerDraw::System,
        (ActorRule::Public, _) => CallerDraw::Coin,
        (ActorRule::User, _) => CallerDraw::User,
        (ActorRule::Key, _) => CallerDraw::Key,
        (ActorRule::Roles(roles), _) if roles.len() == 1 => CallerDraw::Role(roles[0].clone()),
        (ActorRule::Roles(roles), _) => CallerDraw::Roles(roles.clone()),
    };
    let fields = s
        .input
        .iter()
        .map(|f| FieldDraw {
            name: f.name.clone(),
            optional: f.optional,
            nullable: f.nullable,
            // A nested list is drawn whole, within its own bounds (`Draw::Nested`).
            list: (f.list && f.ty != Ty::Nested).then(|| (f.min_items.unwrap_or(0).max(0), f.max_items.unwrap_or(4).max(0))),
            draw: match f.ty {
                Ty::Nested => Draw::Nested { ty: f.obj.clone().unwrap_or_default(), list: f.list, shape: crate::spec::field_shape(&s.types, f) },
                Ty::Int => Draw::Int { min: f.min, max: f.max },
                Ty::Float => Draw::Float { min: f.min_f, max: f.max_f },
                Ty::Text if !f.one_of.is_empty() => Draw::Pick(f.one_of.clone()),
                Ty::Text => Draw::Text { min: f.min.unwrap_or(1).max(1), max: f.max.unwrap_or(40) },
                Ty::Bool => Draw::Flag,
                Ty::Date => Draw::Date,
                Ty::DateTime => Draw::DateTime,
                Ty::Uuid => Draw::Uuid,
                Ty::Json => Draw::Json,
                Ty::File => Draw::File { max_bytes: f.max_bytes.unwrap_or(0), accept: f.accept.clone() },
            },
        })
        .collect();
    let property = PropertyPlan {
        seed: s.id.bytes().fold(0xE44A_u64, |a, b| a.wrapping_mul(31).wrapping_add(b as u64)),
        fresh_rows: writes_anything(s),
        plain_db: rolls_back(s),
        caller,
        fields,
        page: s.kind == Kind::Page && s.file_out.is_none() && s.redirect.is_none() && !s.json_page,
        retries: app.database == Database::Postgres,
        http: !s.http.is_empty(),
    };
    Plan {
        invariants: plan_invariants(app, s, &examples),
        examples,
        property,
        seed_file: seed_file(app).to_string(),
        watch: s.examples.iter().any(|ex| !ex.pushes.is_empty()).then(|| watched(app)),
    }
}

/// An example's `pushes`, worked out here: for every entry, the topics that page watches (from
/// its `watch` lines and the entry's input) and whether the call must meet them. A page is
/// named across shards by its spec alone.
fn pushes_of(app: &App, s: &Spec, ex: &crate::spec::Example, d: &mut Diags) -> Vec<PushWant> {
    let mut out = Vec::new();
    for push in &ex.pushes {
        if push.page.is_empty() {
            out.push(PushWant::Nothing);
            continue;
        }
        let ctx = format!("example `{}`: pushes", ex.name);
        let Some(page) = app.specs.iter().find(|p| p.id == push.page && p.live) else {
            let live: Vec<&str> = app.specs.iter().filter(|p| p.live).map(|p| p.id.as_str()).collect();
            d.fix(
                "E013",
                &s.file,
                format!("{ctx} names `{}`, which is not a live page", push.page),
                format!("a live page is a page with a `watch` line; this app has: {}", if live.is_empty() { "none".to_string() } else { live.join(", ") }),
            );
            continue;
        };
        let mut shown = Vec::new();
        for (k, v) in &push.input {
            let fits = page
                .input
                .iter()
                .find(|f| &f.name == k)
                .map(|f| matches!((f.ty, v), (Ty::Int, Value::Integer(_)) | (Ty::Text, Value::String(_)) | (Ty::Bool, Value::Boolean(_))));
            match fits {
                Some(true) => shown.push(match v {
                    Value::String(x) => format!("{k} = {x:?}"),
                    Value::Integer(n) => format!("{k} = {n}"),
                    other => format!("{k} = {}", other.as_bool().unwrap_or(false)),
                }),
                Some(false) => d.fix(
                    "E013",
                    &s.file,
                    format!("{ctx}: input `{k}` of {} has another type", page.id),
                    "give the example's input a value of the type the form's page declares for that field, or rename one of the two fields",
                ),
                None => {
                    let names: Vec<&str> = page.input.iter().map(|f| f.name.as_str()).collect();
                    d.fix("E013", &s.file, format!("{ctx}: `{k}` is not an input field of {}", page.id), format!("its input fields: {}", names.join(", ")));
                }
            }
        }
        let mut topics = Vec::new();
        let mut asked_for: Vec<&str> = Vec::new();
        for wt in &page.watch {
            match &wt.key {
                None => topics.push(wt.table.clone()),
                Some((col, WatchKey::ActorId)) => topics.push(format!("{}.{col}={}", wt.table, push.actor_id.unwrap_or(1))),
                Some((col, WatchKey::ActorSub)) => {
                    if let Some(sub) = &push.actor_sub {
                        topics.push(format!("{}.{col}={sub}", wt.table));
                    } else {
                        d.fix(
                            "E013",
                            &s.file,
                            format!("{ctx}: {} watches by `actor.sub`, which the entry does not give", page.id),
                            format!("say who has it open: pushes = [{{ page = \"{}\", actor = {{ sub = \"...\" }} }}]", page.id),
                        );
                    }
                }
                Some((col, WatchKey::Input(field))) => match push.input.get(field) {
                    Some(Value::Integer(n)) => topics.push(format!("{}.{col}={n}", wt.table)),
                    Some(Value::String(x)) => topics.push(format!("{}.{col}={x}", wt.table)),
                    Some(Value::Boolean(b)) => topics.push(format!("{}.{col}={}", wt.table, *b as u8)),
                    Some(_) => {}
                    // An optional field left out: the page then watches nothing by it.
                    None if page.input.iter().any(|f| &f.name == field && f.optional) || asked_for.contains(&field.as_str()) => {}
                    None => {
                        asked_for.push(field);
                        d.fix(
                            "E013",
                            &s.file,
                            format!("{ctx}: {} watches by its input `{field}`, which the entry does not give", page.id),
                            format!("say which one is open: pushes = [{{ page = \"{}\", input = {{ {field} = ... }} }}]", page.id),
                        )
                    }
                },
            }
        }
        let label = if shown.is_empty() { page.id.clone() } else { format!("{} with {}", page.id, shown.join(", ")) };
        out.push(PushWant::Page { label, watched: topics, want: !push.not });
    }
    out
}

fn merge_json_obj(payload: &str, overlay: &str) -> String {
    let (Ok(kumi_rt::json::Json::Obj(mut base)), Ok(kumi_rt::json::Json::Obj(extra))) = (kumi_rt::json::parse(payload), kumi_rt::json::parse(overlay)) else {
        return payload.to_string();
    };
    for (k, v) in extra {
        if let Some(slot) = base.iter_mut().find(|(bk, _)| bk == &k) {
            slot.1 = v;
        } else {
            base.push((k, v));
        }
    }
    kumi_rt::json::Json::Obj(base).to_text()
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_proven_counts_on_unreachable_tables_are_skipped() {
        use super::*;
        let dir = std::env::temp_dir().join(format!("kumi-invariant-index-{}", std::process::id()));
        let script = dir.join("scripts/notes/add");
        std::fs::create_dir_all(&script).unwrap();
        std::fs::write(dir.join("kumi.toml"), "name = \"notes\"").unwrap();
        std::fs::write(dir.join("schema.sql"), "CREATE TABLE notes (id INTEGER PRIMARY KEY); CREATE TABLE logs (id INTEGER PRIMARY KEY);").unwrap();
        std::fs::write(
            script.join("spec.toml"),
            r#"kind = "action"
route = "POST /notes"
actor = "public"
[output]
n = "int"
[[example]]
name = "works"
ok = { n = 1 }
"#,
        )
        .unwrap();
        std::fs::write(script.join("body.rs"), "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> { Ok(Output { n: 1 }) }").unwrap();
        let mut d = Diags::default();
        let mut app = crate::spec::load(&dir, &mut d).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        let mut s = app.specs[0].clone();
        s.writes.insert("notes".into());
        app.invariants = ["notes", "logs"].map(|t| Invariant { name: t.into(), sql: format!("SELECT COUNT(*) FROM {t} WHERE id < 0"), is: 0 }).into();
        let planned =
            |app: &App, s: &Spec| with_invariant_index(app, || of(app, s, &mut Diags::default()).invariants.into_iter().map(|i| i.0).collect::<Vec<_>>());
        app.seed = Some("INSERT INTO logs VALUES (1)".into());
        assert_eq!(planned(&app, &s), ["notes"]);
        app.seed = Some("INSERT INTO logs VALUES (-1)".into());
        assert_eq!(planned(&app, &s), ["notes", "logs"]);
        app.seed = None;
        s.examples[0].seed = Some("INSERT INTO [LOGS] VALUES (-2)".into());
        assert_eq!(planned(&app, &s), ["notes", "logs"]);
        s.examples[0].seed = None;
        app.fixtures.insert("bad".into(), "INSERT INTO logs VALUES (-1)".into());
        s.examples[0].fixtures = vec!["bad".into()];
        assert_eq!(planned(&app, &s), ["notes", "logs"]);
        s.examples[0].fixtures.clear();
        assert_eq!(planned(&app, &s), ["notes"]);
        for suffix in [
            "CREATE VIEW bad AS SELECT * FROM logs;",
            "CREATE TRIGGER log AFTER INSERT ON notes BEGIN INSERT INTO logs VALUES (-1); END;",
            "CREATE TABLE child(id INTEGER REFERENCES logs ON UPDATE CASCADE);",
        ] {
            let mut other = app.clone();
            other.schema.push_str(suffix);
            assert_eq!(planned(&other, &s), ["notes", "logs"]);
        }
        app.invariants[1].is = 1;
        assert_eq!(planned(&app, &s), ["notes", "logs"]);
        app.invariants[1].is = 0;
        app.invariants[1].sql = "SELECT random()".into();
        assert_eq!(planned(&app, &s), ["notes", "logs"]);
    }

    #[test]
    fn the_files_examples_give_are_found_also_in_lists() {
        let spec = r#"
kind = "action"
[[example]]
name = "one"
input = { doc = { file = "fixtures/a.pdf" }, title = "x" }
[[example]]
name = "many"
input = { photos = [{ file = "fixtures/b.png" }, { name = "c.txt", text = "inline" }] }
"#;
        assert_eq!(super::example_files(spec), ["fixtures/a.pdf", "fixtures/b.png"]);
        assert!(super::example_files("not toml [").is_empty());
    }
}
