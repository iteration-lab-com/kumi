//! What generated code does around a body, done directly from the parsed spec: the typed
//! queries, the capabilities, `call` (who may call, the input rules, the transaction) and the
//! page template. Then the script's tests: the plan `plan::of` works out, the same one the
//! code generator writes out as Rust, carried out here with the runtime's own test database,
//! input generator and failure reports (`kumi_rt::test`).
//!
//! What is written a second time in this file, next to `codegen.rs`, is `call`, the query
//! methods, the job payload and the template. `kumi engines` and the suite's differential
//! test compare every observable of every call between the two.
use super::ast::{File, Ty as AstTy};
use super::eval::{Ctl, E, Host, Interp, Layout, un};
use super::value::*;
use crate::codegen::rows_of;
use crate::codegen::{
    TITLE_MARK, canonical_row_name, form_fields, has_forbidden_auto, has_redirect_err, has_unauthorized, late_begin, layout_parts, layout_template,
    writes_anything,
};
use crate::plan::{Arg, Caller, CallerDraw, DbWant, Draw, ExamplePlan, Expect, FieldDraw, Lit, OutCheck, Plan, PushWant, Render, SessionWant};
use crate::spec::*;
use crate::tmpl::{self, Node, Operand};
use kumi_rt::db::{Conn, DbError, Row, Val};
use kumi_rt::http::FormState;
use kumi_rt::run::{Actor, Effects, Env, Job, Mail, Rng, SessionChange};
use kumi_rt::test::{Gen, SEQUENCES, TestDb, Trace, ex_fail, ex_pushes, ex_same, sequence_len};
use std::cell::Cell;
use std::collections::BTreeMap;
use std::fmt::Write;
use std::rc::Rc;

/// A page's template, parsed, with the layout's HTML before and after it.
pub struct View {
    nodes: Vec<Node>,
    /// A plain layout's two halves. With a layout that is a template: what stands around the
    /// view inside `{{ content }}` (the live wrapper, or nothing).
    pre: String,
    post: String,
    /// The title's own template, when the layout shows a title that depends on the output.
    title: Option<Vec<Node>>,
    /// The layout, when it is a template of its own (`codegen::layout_template`), parsed, and
    /// the page's title when it is a fixed text, escaped.
    layout: Option<Vec<Node>>,
    fixed_title: String,
    /// The fields of the forms the page holds (`codegen::form_fields`).
    forms: Option<Vec<String>>,
    /// The app's partials by file name, each parsed or with the reason it cannot be.
    partials: BTreeMap<String, Result<Vec<Node>, String>>,
    /// Optional per-page `<head>` template (`head.html`).
    head: Option<Vec<Node>>,
    /// True when the layout explicitly prints `{{ head }}`.
    layout_has_head: bool,
    /// Public URL of the page's bundled client island module, when present.
    island_href: Option<String>,
    /// Pre-formatted `<script id="kumi-island-assets">...</script>` tag when worklets/workers exist.
    island_assets_tag: String,
}

/// What a template is rendered with besides its scope: `tmpl::Cx` and the layout's own names.
struct Shown<'v> {
    partials: &'v BTreeMap<String, Result<Vec<Node>, String>>,
    /// Names that hold HTML already and are printed as they are: a layout's `title` and `content`.
    html: &'v [(&'v str, &'v str)],
    /// How many partials deep the rendering is.
    depth: Cell<usize>,
}

/// `tmpl::MAX_PARTIALS`: deeper is a circle, which `kumi check` refuses.
const MAX_PARTIALS: usize = 8;

pub type Layouts = std::cell::RefCell<std::collections::HashMap<String, Option<Rc<Layout>>>>;

pub struct Script<'a> {
    pub app: &'a App,
    pub spec: &'a Spec,
    pub file: &'static File,
    pub helpers: &'static [(String, Result<File, String>)],
    pub view: Option<View>,
    /// The script's tests: what the code generator writes out as Rust.
    pub plan: Plan,
    /// The hosts the script may send requests to (`hosts_of`).
    pub hosts: &'static [kumi_rt::outbound::Host],
    /// What the spec says of the file the script answers, when it answers one (`answers_of`).
    pub answers: Option<&'static kumi_rt::files::Answers>,
    /// The types of the spec a body has built or looked into so far (`CallHost::layout_of`).
    pub layouts: Layouts,
    /// Ids the seed gives its rows, for the input generator.
    pub seed_ids: &'static [i64],
    /// The spec file and the seed file, as failure reports name them.
    pub file_name: &'static str,
    pub seed_file: &'static str,
}

fn error(variant: &str) -> V {
    V::Enum(Rc::from("Error"), Rc::from(variant), Vec::new())
}

fn invalid(msg: String) -> V {
    V::Enum(Rc::from("Error"), Rc::from("Invalid"), vec![V::Str(msg)])
}

fn db_error(e: DbError) -> V {
    V::Enum(Rc::from("Error"), Rc::from("Db"), vec![V::DbErr(e.0)])
}

fn actor_value(a: &Actor) -> V {
    V::object(
        Rc::from("Actor"),
        vec![
            (Rc::from("id"), V::int(a.id)),
            (Rc::from("role"), V::str(&a.role)),
            (Rc::from("sub"), V::str(&a.sub)),
            (Rc::from("key_id"), V::Opt(a.key_id.as_ref().map(|k| Box::new(V::str(k))))),
            (Rc::from("by_key"), V::Bool(a.by_key)),
        ],
    )
}

fn meta_value(m: &kumi_rt::run::RequestMeta) -> V {
    V::object(
        Rc::from("RequestMeta"),
        vec![
            (Rc::from("user_agent"), V::str(&m.user_agent)),
            (Rc::from("referer"), V::str(&m.referer)),
            (Rc::from("origin"), V::str(&m.origin)),
            (Rc::from("ip_hash"), V::str(&m.ip_hash)),
            (Rc::from("client_ip"), V::str(&m.client_ip)),
            (Rc::from("dnt"), V::Bool(m.dnt)),
            (Rc::from("sec_gpc"), V::Bool(m.sec_gpc)),
            (Rc::from("accept_language"), V::str(&m.accept_language)),
        ],
    )
}

/// `Error::detail` of the generated module: an invalid input's `field: reason`.
fn error_detail(e: &V) -> Option<&str> {
    match e {
        V::Enum(_, variant, payload) if variant.as_ref() == "Invalid" => match payload.first() {
            Some(V::Str(d)) => Some(d.as_str()),
            _ => None,
        },
        _ => None,
    }
}

/// `Error::message` of the generated module: the sentence a person is shown.
fn error_message(s: &Spec, e: &V) -> String {
    let V::Enum(_, variant, payload) = e else { return String::new() };
    match variant.as_ref() {
        "Unauthorized" if has_unauthorized(s) => "Sign in to continue.".into(),
        "Forbidden" if has_forbidden_auto(s) => "You do not have access to this.".into(),
        "Redirect" if has_redirect_err(s) => "Redirecting.".into(),
        "Invalid" => match payload.first() {
            Some(V::Str(d)) => kumi_rt::http::humanize(d),
            _ => String::new(),
        },
        "Db" => "Something went wrong on our side.".into(),
        v => match s.errors.iter().map(|(n, _)| n).find(|n| camel(n) == v) {
            Some(n) => {
                if !matches!(s.error_payloads.get(n).copied().unwrap_or(crate::spec::ErrorPayload::Static), crate::spec::ErrorPayload::Static)
                    && let Some(V::Str(d)) = payload.first()
                {
                    d.clone()
                } else {
                    s.error_msgs.get(n).cloned().unwrap_or_else(|| kumi_rt::http::humanize(n))
                }
            }
            None => String::new(),
        },
    }
}

/// The page that holds an action's form, as a script the interpreter can call and render: its
/// body parsed and its view read. `Err`: why the interpreter does not take that page on.
fn form_page_script<'a>(sc: &Script<'a>, id: &str) -> Result<Script<'a>, String> {
    let app = sc.app;
    let Some(page) = app.specs.iter().find(|p| p.id == id) else { return Err(format!("the form's page `{id}` is not in the app")) };
    let through = |why: String| format!("the form's page `{id}` is not run by the interpreter: {why}");
    if let Some(why) = super::known::stranger_in_spec(page) {
        return Err(through(why));
    }
    let file = super::parse_body(app, page, sc.helpers).map_err(through)?;
    let view = view_of(app, page).map_err(|e| through(format!("view.html: {e}")))?;
    let mut d = crate::diag::Diags::default();
    let plan = crate::plan::of(app, page, &mut d);
    if let Some(x) = d.list.first() {
        return Err(through(format!("{}: {}", x.code, x.msg)));
    }
    Ok(Script {
        app,
        spec: page,
        file,
        helpers: sc.helpers,
        view,
        plan,
        hosts: hosts_of(app, page),
        answers: answers_of(page),
        layouts: Default::default(),
        seed_ids: sc.seed_ids,
        file_name: Box::leak(page.file.clone().into_boxed_str()),
        seed_file: sc.seed_file,
    })
}

/// The code a caller sees for an error value.
pub fn error_code(s: &Spec, e: &V) -> String {
    let V::Enum(_, variant, _) = e else { return "?".into() };
    match variant.as_ref() {
        "Unauthorized" if has_unauthorized(s) => "unauthorized".into(),
        "Forbidden" if has_forbidden_auto(s) => "forbidden".into(),
        "Redirect" if has_redirect_err(s) => "redirect".into(),
        "Invalid" => "invalid".into(),
        "Db" => "internal".into(),
        v => s.errors.iter().map(|(n, _)| n).find(|n| camel(n) == v).cloned().unwrap_or_else(|| "?".into()),
    }
}

pub(crate) fn error_status(s: &Spec, code: &str) -> u16 {
    match code {
        "unauthorized" => 401,
        "forbidden" => 403,
        "redirect" => 303,
        "invalid" => 422,
        "internal" => 500,
        other => s.errors.iter().find(|(n, _)| n == other).map_or(500, |(_, st)| *st),
    }
}

fn error_retry_after(s: &Spec, e: &V) -> Option<u32> {
    let code = error_code(s, e);
    if let Some(&secs) = s.error_retry_after.get(&code) {
        return Some(secs);
    }
    let status = error_status(s, &code);
    if status == 503 { Some(1) } else { None }
}

fn error_keep_jobs(s: &Spec, e: &V) -> bool {
    let code = error_code(s, e);
    s.error_keep_jobs.contains(&code)
}

fn scalar_ty(ty: Ty, optional: bool) -> AstTy {
    let base = AstTy::Path(
        match ty {
            Ty::Int => "i64",
            Ty::Float => "f64",
            Ty::Text | Ty::Uuid | Ty::Json => "String",
            Ty::Bool => "bool",
            Ty::Date => "Date",
            Ty::DateTime => "DateTime",
            Ty::File => "UploadedFile",
            Ty::Nested => "Nested",
        }
        .to_string(),
        Vec::new(),
    );
    if optional { AstTy::Path("Option".into(), vec![base]) } else { base }
}

/// Is `v` a value of this spec type? The compiler checks this for every value that crosses
/// into generated code; the interpreter can only check the values that actually arrive.
fn fits(v: &V, ty: Ty, optional: bool) -> bool {
    match (v, optional) {
        (V::Opt(None), true) => true,
        (V::Opt(Some(x)), true) => fits(x, ty, false),
        (V::Int(_, IntTy::I64 | IntTy::Infer), false) => ty == Ty::Int,
        (V::Float(_), false) => ty == Ty::Float,
        (V::Str(_), false) => matches!(ty, Ty::Text | Ty::Uuid | Ty::Json),
        (V::Bool(_), false) => ty == Ty::Bool,
        (V::Date(_), false) => ty == Ty::Date,
        (V::DateTime(_), false) => ty == Ty::DateTime,
        _ => false,
    }
}

/// Is `v` a list of this item type?
fn fits_list(v: &V, item: Ty) -> bool {
    matches!(v, V::Vec(items) if items.iter().all(|x| fits(x, item, false)))
}

/// A list of whole numbers or of texts as the runtime's own functions take it.
fn ints_of(v: &V) -> Vec<i64> {
    match v {
        V::Vec(items) => items.iter().filter_map(|x| if let V::Int(n, _) = x { Some(*n as i64) } else { None }).collect(),
        _ => Vec::new(),
    }
}

fn texts_of(v: &V) -> Vec<String> {
    match v {
        V::Vec(items) => items.iter().filter_map(|x| if let V::Str(t) = x { Some(t.clone()) } else { None }).collect(),
        _ => Vec::new(),
    }
}

fn to_val(v: &V) -> Val {
    match v {
        V::Int(n, _) => Val::Int(*n as i64),
        V::Float(f) => Val::Float(*f),
        V::Bool(b) => Val::Int(*b as i64),
        V::Str(s) => Val::Text(s.clone()),
        V::Date(d) => Val::from(*d),
        V::DateTime(t) => Val::from(*t),
        V::Opt(Some(x)) => to_val(x),
        _ => Val::Null,
    }
}

fn read_col(r: &mut Row, ty: Ty, nullable: bool) -> Result<V, DbError> {
    Ok(match (ty, nullable) {
        (Ty::Int, false) => V::int(r.int()?),
        (Ty::Float, false) => V::Float(r.float()?),
        (Ty::Text, false) => V::Str(r.text()?),
        (Ty::Uuid, false) => V::Str(r.uuid()?),
        (Ty::Json, false) => V::Str(r.json()?),
        (Ty::Bool, false) => V::Bool(r.bool()?),
        (Ty::Int, true) => V::Opt(r.opt_int()?.map(|n| Box::new(V::int(n)))),
        (Ty::Float, true) => V::Opt(r.opt_float()?.map(|f| Box::new(V::Float(f)))),
        (Ty::Text, true) => V::Opt(r.opt_text()?.map(|s| Box::new(V::Str(s)))),
        (Ty::Uuid, true) => V::Opt(r.opt_uuid()?.map(|s| Box::new(V::Str(s)))),
        (Ty::Json, true) => V::Opt(r.opt_json()?.map(|s| Box::new(V::Str(s)))),
        (Ty::Bool, true) => V::Opt(r.opt_bool()?.map(|b| Box::new(V::Bool(b)))),
        (Ty::Date, false) => V::Date(r.date()?),
        (Ty::DateTime, false) => V::DateTime(r.datetime()?),
        (Ty::Date, true) => V::Opt(r.opt_date()?.map(|d| Box::new(V::Date(d)))),
        (Ty::DateTime, true) => V::Opt(r.opt_datetime()?.map(|t| Box::new(V::DateTime(t)))),
        // A column is never a file, nor a nested value.
        (Ty::File | Ty::Nested, _) => V::Unit,
    })
}

fn read_row(s: &Spec, q: &Query, vals: Vec<Val>) -> Result<V, DbError> {
    let mut r = Row::new(vals);
    let mut fields = Vec::with_capacity(q.cols.len());
    for c in &q.cols {
        fields.push((Rc::from(c.name.as_str()), read_col(&mut r, c.ty, c.nullable)?));
    }
    Ok(V::object(Rc::from(canonical_row_name(s, &q.name).as_str()), fields))
}

fn result_of(r: Result<V, DbError>) -> V {
    match r {
        Ok(v) => V::ok(v),
        Err(e) => V::err(V::DbErr(e.0)),
    }
}

/// Where a call's statements go.
pub enum Statements<'c> {
    /// To the connection, in the transaction that was opened before the body.
    Begun(&'c mut dyn Conn),
    /// Through the runtime's own late transaction (`codegen::late_begin`).
    Late(kumi_rt::tx::Shared<'c>),
}

impl Statements<'_> {
    /// Run one statement; `writes` says that it changes rows.
    fn run<T>(&mut self, writes: bool, ask: impl FnOnce(&mut dyn Conn) -> Result<T, DbError>) -> Result<T, DbError> {
        match self {
            Statements::Begun(conn) => ask(&mut **conn),
            Statements::Late(tx) => ask(tx.borrow_mut().conn(writes)?),
        }
    }
}

/// One call's view of the world: what `Cx` holds in generated code.
pub struct CallHost<'c> {
    pub app: &'c App,
    pub spec: &'c Spec,
    pub layouts: &'c Layouts,
    pub db: Statements<'c>,
    pub actor: V,
    pub api_key: Option<&'c kumi_rt::run::ApiKey>,
    pub auth_refused: Option<&'static str>,
    pub now: i64,
    pub rng: Rng,
    pub mails: Vec<Mail>,
    pub jobs: Vec<Job>,
    pub cancelled_jobs: Vec<(&'static str, String)>,
    pub session: Option<SessionChange>,
    /// The users whose sessions the call ends (`cx.session.end_all`).
    pub ended: Vec<i64>,
    /// The runtime's own: its salts come from the call's seed, and its cost is a test's.
    pub password: Option<kumi_rt::password::Password>,
    /// File store capability (`[effects] files = true`).
    pub files: Option<kumi_rt::files::Files>,
    /// Authenticated encryption (`[effects] crypto = true`).
    pub crypto: Option<kumi_rt::crypto::Crypto>,
    /// Opt-in request metadata (`[effects] request_meta = true`).
    pub meta: Option<V>,
    /// Declared secrets (`[effects] secrets = [...]`).
    pub secrets: kumi_rt::run::Secrets,
    /// Declared non-secret config env vars (`[effects] env = [...]`).
    pub env_vars: kumi_rt::run::AppEnv,
    /// The app's feature flags as they were when the call began (`[effects] flags = "<table>"`).
    pub flags: kumi_rt::flags::Flags,
    /// Incoming cookies matching declared `[effects] cookies = [...]`.
    pub cookies_in: Vec<(String, String)>,
    /// Queued cookie mutations (`cx.cookies.set` / `.clear`).
    pub cookie_changes: Vec<kumi_rt::run::CookieChange>,
    /// Raw webhook JSON payload reader (`cx.payload`, for `[webhook]` scripts).
    pub payload: kumi_rt::webhook::Payload,
    /// Dynamic HTTP success status chosen by an action body (`cx.status(200 | 201 | 202 | 204)`).
    pub status: Option<u16>,
    pub status_err: Option<DbError>,
    /// Dynamic `Retry-After` seconds chosen by a script body (`cx.retry_after(secs)`).
    pub retry_after: Option<u32>,
    pub retry_after_err: Option<DbError>,
    /// Job execution metadata (`cx.job`).
    pub job: Option<kumi_rt::run::JobInfo>,
    /// Multi-step job cursor (`cx.steps`).
    pub steps: Option<kumi_rt::run::JobSteps>,
    /// Requests to other servers (`[effects] http`), the runtime's own: in a test it sends
    /// nothing and gives the answers the plan says.
    pub http: Option<kumi_rt::outbound::Http<'c>>,
    /// Active read-query pipelines (`cx.db.pipeline()`).
    pub pipelines: Vec<Vec<(String, Vec<Val>)>>,
    /// Completed pipeline result batches (`PipelineOut`).
    pub pipeline_outs: Vec<Vec<Vec<Vec<Val>>>>,
}

impl CallHost<'_> {
    /// The fields of a type the spec gives the script, in order.
    fn fields_of(&self, name: &str) -> Option<Vec<String>> {
        match name {
            "Output" if self.spec.file_out.is_some() => Some(vec!["file".into()]),
            "Output" => Some(self.spec.output.iter().map(|f| f.name.clone()).collect()),
            "Input" => Some(self.spec.input.iter().map(|f| f.name.clone()).collect()),
            "ApiKey" => Some(["id", "scope"].map(String::from).to_vec()),
            "Actor" => Some(["id", "role", "sub", "key_id", "by_key"].map(String::from).to_vec()),
            "PresignedUpload" => Some(["key", "url", "content_type", "max_bytes", "expires_in"].map(String::from).to_vec()),
            _ => self
                .spec
                .types
                .iter()
                .find(|t| t.name == name)
                .map(|t| t.fields.iter().map(|f| f.name.clone()).collect())
                .or_else(|| self.spec.queries.iter().find(|q| q.rust_row() == name).map(|q| q.cols.iter().map(|c| c.name.clone()).collect())),
        }
    }

    /// A field's type, as the generated struct has it.
    fn field_type(&self, strukt: &str, field: &str) -> Option<AstTy> {
        // A field of a declared type: its plain type, as the generated struct has it.
        if let Some(t) = self.spec.types.iter().find(|t| t.name == strukt) {
            let f = t.fields.iter().find(|f| f.name == field)?;
            return match (f.ty, f.list) {
                (Ty::Nested, true) => Some(AstTy::Path("Vec".into(), Vec::new())),
                (Ty::Nested, false) if f.optional => Some(AstTy::Path("Option".into(), Vec::new())),
                (Ty::Nested, false) => f.obj.as_ref().map(|o| AstTy::Path(o.clone(), Vec::new())),
                (item, true) => Some(AstTy::Path("Vec".into(), vec![scalar_ty(item, false)])),
                (ty, false) => Some(scalar_ty(ty, f.optional)),
            };
        }
        if strukt == "Input" {
            let f = self.spec.input.iter().find(|f| f.name == field)?;
            return match (f.ty, f.list) {
                (Ty::Nested | Ty::File, _) => None,
                (item, true) if f.optional => Some(AstTy::Path("Option".into(), vec![AstTy::Path("Vec".into(), vec![scalar_ty(item, false)])])),
                (item, true) => Some(AstTy::Path("Vec".into(), vec![scalar_ty(item, false)])),
                (ty, false) if f.nullable => Some(AstTy::Path("Option".into(), vec![scalar_ty(ty, true)])),
                (ty, false) => Some(scalar_ty(ty, f.optional)),
            };
        }
        if strukt == "ApiKey" {
            return match field {
                "id" => Some(scalar_ty(Ty::Int, false)),
                "scope" => Some(scalar_ty(Ty::Text, false)),
                _ => None,
            };
        }
        if strukt == "Actor" {
            return match field {
                "id" => Some(AstTy::Path("i64".into(), Vec::new())),
                "role" | "sub" => Some(AstTy::Path("String".into(), Vec::new())),
                "key_id" => Some(AstTy::Path("Option".into(), vec![AstTy::Path("String".into(), Vec::new())])),
                "by_key" => Some(AstTy::Path("bool".into(), Vec::new())),
                _ => None,
            };
        }
        if strukt == "Output" {
            return match &self.spec.output.iter().find(|f| f.name == field)?.ty {
                OutTy::Scalar(ty, opt) => Some(scalar_ty(*ty, *opt)),
                OutTy::Rows(_) => Some(AstTy::Path("Vec".into(), Vec::new())),
                OutTy::List(item) => Some(AstTy::Path("Vec".into(), vec![scalar_ty(*item, false)])),
                _ => None,
            };
        }
        if let Some(q) = self.spec.queries.iter().find(|q| q.rust_row() == strukt) {
            let c = q.cols.iter().find(|c| c.name == field)?;
            return Some(scalar_ty(c.ty, c.nullable));
        }
        None
    }
}

impl Host for CallHost<'_> {
    fn cx_field(&mut self, name: &str) -> E<V> {
        let s = self.spec;
        Ok(match name {
            "db" => V::CapDb,
            "now" => V::int(self.now),
            "rng" => V::CapRng,
            "actor" if s.kind != Kind::Job => self.actor.clone(),
            "api_key" if s.kind != Kind::Job && self.app.api_keys.is_some() => match self.api_key {
                Some(key) => V::some(V::object(Rc::from("ApiKey"), vec![(Rc::from("id"), V::int(key.id)), (Rc::from("scope"), V::str(&key.scope))])),
                None => V::none(),
            },
            "auth_refused" if s.kind != Kind::Job && s.actor == ActorRule::Public && (self.app.api_keys.is_some() || !self.app.jwt.is_empty()) => {
                V::Bool(self.auth_refused.is_some())
            }
            "auth_refused_kind" if s.kind != Kind::Job && s.actor == ActorRule::Public && (self.app.api_keys.is_some() || !self.app.jwt.is_empty()) => {
                V::Opt(self.auth_refused.map(|k| Box::new(V::Str(k.to_string()))))
            }
            "mail" if s.mail => V::CapMail,
            "files" if s.files => V::CapFiles,
            "jobs" if !s.jobs.is_empty() => V::CapJobs,
            "session" if s.session => V::CapSession,
            "password" if s.password => V::CapPassword,
            "crypto" if s.crypto => V::CapCrypto,
            "meta" if s.request_meta => self.meta.clone().unwrap_or(V::Unit),
            "secrets" if !s.secrets.is_empty() => V::CapSecrets,
            "env" if !s.env_vars.is_empty() => V::CapEnv,
            "flags" if s.flags.is_some() => V::CapFlags,
            "cookies" if !s.cookies.is_empty() => V::CapCookies,
            "payload" if s.webhook.is_some() => V::CapPayload,
            "http" if !s.http.is_empty() => V::CapHttp,
            "job" if s.kind == Kind::Job => V::CapJob,
            "steps" if !s.steps.is_empty() => V::CapSteps,
            _ => return un(format!("`cx.{name}`: this script's Cx has no such field (the compiler rejects this)")),
        })
    }

    fn cap_call(&mut self, cap: &V, method: &str, args: Vec<V>) -> E<V> {
        match cap {
            V::Cx => match (method, args.as_slice()) {
                ("status", [V::Int(code, _)]) if self.spec.kind == Kind::Action && self.spec.file_out.is_none() => {
                    let allow_204 = self.spec.output.is_empty();
                    if matches!(*code, 200..=202) || (*code == 204 && allow_204) {
                        self.status = Some(*code as u16);
                    } else {
                        self.status_err =
                            Some(DbError(format!("cx.status({code}) is not allowed here (use 200, 201, 202{})", if allow_204 { ", or 204" } else { "" })));
                    }
                    Ok(V::Unit)
                }
                ("retry_after", [V::Int(secs, _)]) if self.spec.kind != Kind::Job => {
                    if (1..=86_400).contains(secs) {
                        self.retry_after = Some(*secs as u32);
                    } else {
                        self.retry_after_err = Some(DbError(format!("cx.retry_after({secs}) is out of range (must be 1..=86400 seconds)")));
                    }
                    Ok(V::Unit)
                }
                _ => un(format!("`cx.{method}` with these arguments (the compiler rejects this)")),
            },
            V::CapDb => {
                if method == "pipeline"
                    && args.is_empty()
                    && !self.spec.queries.iter().any(|q| q.name == "pipeline" || q.name == "run")
                    && self.spec.queries.iter().any(|q| q.writes.is_empty() && !matches!(q.returns, Returns::Exec | Returns::Id))
                {
                    let id = self.pipelines.len();
                    self.pipelines.push(Vec::new());
                    return Ok(V::CapPipeline(id));
                }
                let Some(q) = self.spec.queries.iter().find(|q| q.name == method) else {
                    return un(format!("`cx.db.{method}`: the spec declares no such query (the compiler rejects this)"));
                };
                if args.len() != q.args.len() {
                    return un(format!("`cx.db.{method}` takes {} arguments, got {} (the compiler rejects this)", q.args.len(), args.len()));
                }
                for ((name, ty, opt), v) in q.args.iter().zip(&args) {
                    let fitting = if q.lists.contains(name) { fits_list(v, *ty) } else { fits(v, *ty, *opt) };
                    if !fitting {
                        return un(format!("`cx.db.{method}`: argument `{name}` is {}, not {} (the compiler rejects this)", v.kind(), ty.rust_arg(*opt)));
                    }
                }
                // Bound in the order the SQL names them, as the generated function does.
                // A list travels as one value: a JSON text on SQLite, an array literal on PostgreSQL.
                let is_pg = self.app.database == Database::Postgres;
                let vals: Vec<Val> = q
                    .order
                    .iter()
                    .map(|n| {
                        let Some(i) = q.args.iter().position(|(a, _, _)| a == n) else { return Val::Null };
                        match crate::sql::list_item(q, n) {
                            Some(Ty::Int) if is_pg => kumi_rt::list::ints_array(&ints_of(&args[i])),
                            Some(Ty::Int) => kumi_rt::list::ints_json(&ints_of(&args[i])),
                            Some(_) if is_pg => kumi_rt::list::texts_array(&texts_of(&args[i])),
                            Some(_) => kumi_rt::list::texts_json(&texts_of(&args[i])),
                            None => to_val(&args[i]),
                        }
                    })
                    .collect();
                let sql = q.positional.as_str();
                let writes = !q.writes.is_empty();
                let no_row = || DbError(format!("query `{}` returned no row", q.name));
                Ok(result_of(match &q.returns {
                    Returns::Exec => self.db.run(writes, |c| c.exec(sql, &vals)).map(|n| V::int(n as i64)),
                    Returns::Id => self.db.run(writes, |c| c.insert(sql, &vals)).map(V::int),
                    Returns::Many => self
                        .db
                        .run(writes, |c| c.query(sql, &vals))
                        .and_then(|rows| rows.into_iter().map(|r| read_row(self.spec, q, r)).collect::<Result<Vec<V>, DbError>>())
                        .map(V::list),
                    Returns::OneOpt => self
                        .db
                        .run(writes, |c| c.query(sql, &vals))
                        .and_then(|rows| rows.into_iter().next().map(|r| read_row(self.spec, q, r)).transpose())
                        .map(|o| V::Opt(o.map(Box::new))),
                    Returns::One => self.db.run(writes, |c| c.query(sql, &vals)).and_then(|rows| match rows.into_iter().next() {
                        Some(r) => read_row(self.spec, q, r),
                        None => Err(no_row()),
                    }),
                    Returns::Scalar(ty, opt) => self.db.run(writes, |c| c.query(sql, &vals)).and_then(|rows| match (rows.into_iter().next(), opt) {
                        (Some(r), _) => read_col(&mut Row::new(r), *ty, *opt),
                        (None, true) => Ok(V::none()),
                        (None, false) => Err(no_row()),
                    }),
                }))
            }
            V::CapMail => match (method, args.as_slice()) {
                ("live", []) => Ok(V::Bool(matches!(kumi_rt::run::env_kumi("KUMI_MAIL").as_deref(), Some("smtp" | "resend")))),
                ("send", [V::Str(to), V::Str(subject), V::Str(text)]) => {
                    self.mails.push(Mail::new(to, subject, text));
                    Ok(V::Unit)
                }
                ("send_mail", [V::Mail(mail)]) => {
                    self.mails.push(mail.as_ref().clone());
                    Ok(V::Unit)
                }
                ("send_html", [V::Str(to), V::Str(subject), V::Str(text), V::Str(html)]) => {
                    self.mails.push(Mail::new(to, subject, text).html(html));
                    Ok(V::Unit)
                }
                ("send_with", [V::Str(to), V::Str(subject), V::Str(text), html, reply_to]) => {
                    let opt_str = |v: &V| -> Option<Option<String>> {
                        match v {
                            V::Opt(None) => Some(None),
                            V::Opt(Some(inner)) => match inner.as_ref() {
                                V::Str(s) => Some(Some(s.clone())),
                                _ => None,
                            },
                            _ => None,
                        }
                    };
                    let (Some(html), Some(reply_to)) = (opt_str(html), opt_str(reply_to)) else {
                        return un("`cx.mail.send_with` expects Option<&str> for html and reply_to".to_string());
                    };
                    self.mails.push(Mail {
                        to: to.clone(),
                        subject: subject.clone(),
                        text: text.clone(),
                        html,
                        reply_to,
                        list_unsubscribe: None,
                        from: None,
                        tags: Vec::new(),
                        idempotency_key: None,
                    });
                    Ok(V::Unit)
                }
                _ => un(format!("`cx.mail.{method}` with these arguments (the compiler rejects this)")),
            },
            V::CapSecrets => match (method, args.as_slice()) {
                ("equals", [V::Str(name), V::Str(candidate)]) => Ok(V::Bool(self.secrets.equals(name, candidate))),
                ("is_set", [V::Str(name)]) => Ok(V::Bool(self.secrets.is_set(name))),
                ("hmac_sha256_hex", [V::Str(name), V::Str(text)]) => Ok(match self.secrets.hmac_sha256_hex(name, text) {
                    Some(sig) => V::some(V::Str(sig)),
                    None => V::none(),
                }),
                ("hmac_sha256_base64", [V::Str(name), V::Str(text)]) => Ok(match self.secrets.hmac_sha256_base64(name, text) {
                    Some(sig) => V::some(V::Str(sig)),
                    None => V::none(),
                }),
                ("hmac_sha256_base64_key", [V::Str(name), V::Str(text)]) => Ok(match self.secrets.hmac_sha256_base64_key(name, text) {
                    Some(sig) => V::some(V::Str(sig)),
                    None => V::none(),
                }),
                ("sign_rs256_jwt", [V::Str(name), V::Str(claims)]) => Ok(match self.secrets.sign_rs256_jwt(name, claims) {
                    Ok(tok) => V::ok(V::Str(tok)),
                    Err(e) => V::err(V::Str(e)),
                }),
                ("sign_rs256_jwt_with_kid", [V::Str(name), V::Str(kid), V::Str(claims)]) => Ok(match self.secrets.sign_rs256_jwt_with_kid(name, kid, claims) {
                    Ok(tok) => V::ok(V::Str(tok)),
                    Err(e) => V::err(V::Str(e)),
                }),
                _ => un(format!("`cx.secrets.{method}` with these arguments (the compiler rejects this)")),
            },
            V::CapEnv => match (method, args.as_slice()) {
                ("get", [V::Str(name)]) => Ok(match self.env_vars.get(name) {
                    Some(v) => V::some(V::Str(v.to_string())),
                    None => V::none(),
                }),
                _ => un(format!("`cx.env.{method}` with these arguments (the compiler rejects this)")),
            },
            V::CapFlags => match (method, args.as_slice()) {
                ("on", [V::Str(name)]) => Ok(V::Bool(self.flags.on(name))),
                ("on_for_user", [V::Str(name), V::Int(id, _)]) => Ok(V::Bool(self.flags.on_for_user(name, *id as i64))),
                ("on_for_team", [V::Str(name), V::Int(id, _)]) => Ok(V::Bool(self.flags.on_for_team(name, *id as i64))),
                _ => un(format!("`cx.flags.{method}` with these arguments (the compiler rejects this)")),
            },
            V::CapCookies => match (method, args.as_slice()) {
                ("get", [V::Str(name)]) => Ok(if self.spec.cookies.iter().any(|c| c == name) {
                    match self.cookies_in.iter().find(|(k, _)| k == name) {
                        Some((_, v)) => V::some(V::Str(v.clone())),
                        None => V::none(),
                    }
                } else {
                    V::none()
                }),
                ("set", [V::Str(name), V::Str(value), V::Int(max_age, _)]) if self.spec.kind == Kind::Action => {
                    if !self.spec.cookies.iter().any(|c| c == name) {
                        return Err(Ctl::Panic(format!("cx.cookies.set: `{name}` is not declared under [effects] cookies")));
                    }
                    if !kumi_rt::run::cookie_value_ok(value) {
                        return Err(Ctl::Panic(format!(
                            "cx.cookies.set: value for `{name}` contains invalid cookie bytes (only printable ASCII without whitespace, `;`, `,`, `\"`, `\\`; max 4096 bytes)"
                        )));
                    }
                    let max_age = (*max_age as i64).clamp(1, 31_536_000);
                    self.cookie_changes.retain(|c| match c {
                        kumi_rt::run::CookieChange::Set { name: n, .. } | kumi_rt::run::CookieChange::Clear { name: n } => n != name,
                    });
                    self.cookie_changes.push(kumi_rt::run::CookieChange::Set { name: name.clone(), value: value.clone(), max_age });
                    Ok(V::Unit)
                }
                ("clear", [V::Str(name)]) if self.spec.kind == Kind::Action => {
                    if !self.spec.cookies.iter().any(|c| c == name) {
                        return Err(Ctl::Panic(format!("cx.cookies.clear: `{name}` is not declared under [effects] cookies")));
                    }
                    self.cookie_changes.retain(|c| match c {
                        kumi_rt::run::CookieChange::Set { name: n, .. } | kumi_rt::run::CookieChange::Clear { name: n } => n != name,
                    });
                    self.cookie_changes.push(kumi_rt::run::CookieChange::Clear { name: name.clone() });
                    Ok(V::Unit)
                }
                _ => un(format!("`cx.cookies.{method}` with these arguments (the compiler rejects this)")),
            },
            V::CapSession => match (method, args.as_slice()) {
                ("sign_in", [V::Int(id, _), V::Str(role)]) => {
                    // `Session::sign_in` of the runtime panics for a role a cookie cannot hold.
                    if !kumi_rt::run::role_ok(role) {
                        return Err(Ctl::Panic(kumi_rt::run::BAD_ROLE.to_string()));
                    }
                    self.session = Some(SessionChange::SignIn { id: *id as i64, role: role.clone(), sub: String::new() });
                    Ok(V::Unit)
                }
                ("sign_in_sub", [V::Str(sub), V::Str(role)]) => {
                    if !kumi_rt::run::sub_ok(sub) {
                        return Err(Ctl::Panic(kumi_rt::run::BAD_SUB.to_string()));
                    }
                    if !kumi_rt::run::role_ok(role) {
                        return Err(Ctl::Panic(kumi_rt::run::BAD_ROLE.to_string()));
                    }
                    self.session = Some(SessionChange::SignIn { id: Actor::sub_id(sub), role: role.clone(), sub: sub.clone() });
                    Ok(V::Unit)
                }
                ("sign_out", []) => {
                    self.session = Some(SessionChange::SignOut);
                    Ok(V::Unit)
                }
                ("end_all", [V::Int(id, _)]) => {
                    // As `Session::end_all` of the runtime: a user is listed once.
                    if !self.ended.contains(&(*id as i64)) {
                        self.ended.push(*id as i64);
                    }
                    Ok(V::Unit)
                }
                ("end_all_sub", [V::Str(sub)]) => {
                    let id = Actor::sub_id(sub);
                    if !self.ended.contains(&id) {
                        self.ended.push(id);
                    }
                    Ok(V::Unit)
                }
                _ => un(format!("`cx.session.{method}` with these arguments (the compiler rejects this)")),
            },
            // The runtime's own hashing, as generated code calls it in a test build.
            V::CapPassword => {
                let Some(pw) = self.password.as_mut() else { return un("`cx.password` without `password = true`".to_string()) };
                match (method, args.as_slice()) {
                    ("hash", [V::Str(password)]) => Ok(V::Str(pw.hash(password))),
                    ("verify", [V::Str(password), V::Str(hash)]) => Ok(V::Bool(pw.verify(password, hash))),
                    ("verify_absent", [V::Str(password)]) => Ok(V::Bool(pw.verify_absent(password))),
                    ("outdated", [V::Str(hash)]) => Ok(V::Bool(pw.outdated(hash))),
                    _ => un(format!("`cx.password.{method}` with these arguments (the compiler rejects this)")),
                }
            }
            V::CapCrypto => {
                let Some(cr) = self.crypto.as_mut() else { return un("`cx.crypto` without `crypto = true`".to_string()) };
                match (method, args.as_slice()) {
                    ("seal", [V::Str(p)]) => Ok(V::Str(cr.seal(p))),
                    ("open", [V::Str(t)]) => Ok(V::Opt(cr.open(t).map(|s| Box::new(V::Str(s))))),
                    ("try_open", [V::Str(t)]) => Ok(match cr.try_open(t) {
                        Ok(s) => V::ok(V::Str(s)),
                        Err(e) => V::err(V::Str(e.to_string())),
                    }),
                    ("is_sealed", [V::Str(t)]) => Ok(V::Bool(cr.is_sealed(t))),
                    _ => un(format!("`cx.crypto.{method}` with these arguments (the compiler rejects this)")),
                }
            }
            V::CapFiles => {
                let Some(f) = self.files.as_mut() else { return un("`cx.files` without `files = true`".to_string()) };
                let to_bytes = |v: &V| -> Option<Vec<u8>> {
                    let V::Vec(items) = v else { return None };
                    let mut out = Vec::with_capacity(items.len());
                    for item in items.iter() {
                        let V::Int(n, _) = item else { return None };
                        out.push(u8::try_from(*n).ok()?);
                    }
                    Some(out)
                };
                match (method, args.as_slice()) {
                    ("keep_text", [V::Str(name), V::Str(ct), V::Str(text)]) => Ok(match f.keep_text(name, ct, text.clone()) {
                        Ok(id) => V::ok(V::int(id)),
                        Err(e) => V::err(V::DbErr(e.0)),
                    }),
                    ("keep_bytes", [V::Str(name), V::Str(ct), raw]) => {
                        let Some(bytes) = to_bytes(raw) else {
                            return un("`cx.files.keep_bytes` expects Vec<u8>".to_string());
                        };
                        Ok(match f.keep_bytes(name, ct, bytes) {
                            Ok(id) => V::ok(V::int(id)),
                            Err(e) => V::err(V::DbErr(e.0)),
                        })
                    }
                    ("presign_upload", [V::Str(ct), V::Int(max_bytes, _), V::Int(ttl_secs, _)]) => {
                        Ok(match f.presign_upload(ct, *max_bytes as i64, *ttl_secs as i64) {
                            Ok(p) => V::ok(V::object(
                                Rc::from("PresignedUpload"),
                                vec![
                                    (Rc::from("key"), V::Str(p.key)),
                                    (Rc::from("url"), V::Str(p.url)),
                                    (Rc::from("content_type"), V::Str(p.content_type)),
                                    (Rc::from("max_bytes"), V::int(p.max_bytes)),
                                    (Rc::from("expires_in"), V::int(p.expires_in)),
                                ],
                            )),
                            Err(e) => V::err(V::DbErr(e.0)),
                        })
                    }
                    ("confirm_upload", [V::Str(key), V::Str(name), V::Str(ct), V::Int(max_bytes, _)]) => {
                        Ok(match f.confirm_upload(key, name, ct, *max_bytes as i64) {
                            Ok(id) => V::ok(V::int(id)),
                            Err(e) => V::err(V::DbErr(e.0)),
                        })
                    }
                    ("forget", [V::Int(id, _)]) => {
                        f.forget(*id as i64);
                        Ok(V::Unit)
                    }
                    ("url", [V::Int(id, _)]) => Ok(V::Str(f.url(*id as i64))),
                    ("public_url", [V::Int(id, _)]) => Ok(V::Str(f.public_url(*id as i64))),
                    ("keep", _) => un("`cx.files.keep` on an uploaded file (multipart file inputs use the compiled engine)".to_string()),
                    _ => un(format!("`cx.files.{method}` with these arguments (the compiler rejects this)")),
                }
            }
            V::CapPayload => super::eval::payload_method(&self.payload, method, &args),
            V::CapHttp => {
                let Some(http) = self.http.as_mut() else { return un("`cx.http` of a script without `http` under [effects] (the compiler rejects this)") };
                let answered = |a: kumi_rt::outbound::HttpAnswer| Ok(V::HttpAnswer(Rc::new(a)));
                match (method, args.as_slice()) {
                    // What is said of the next request, and the capability again.
                    ("header", [V::Str(name), V::Str(value)]) => {
                        http.header(name, value);
                        Ok(V::CapHttp)
                    }
                    ("bearer", [V::Str(token)]) => {
                        http.bearer(token);
                        Ok(V::CapHttp)
                    }
                    ("authorization", [V::Str(value)]) => {
                        http.authorization(value);
                        Ok(V::CapHttp)
                    }
                    ("key", [V::Str(key)]) => {
                        http.key(key);
                        Ok(V::CapHttp)
                    }
                    ("retries", [V::Int(n, _)]) => {
                        http.retries(*n as i64);
                        Ok(V::CapHttp)
                    }
                    ("get", [V::Str(url)]) => answered(http.get(url)),
                    ("delete", [V::Str(url)]) => answered(http.delete(url)),
                    ("post_json", [V::Str(url), V::Str(body)]) => answered(http.post_json(url, body)),
                    ("put_json", [V::Str(url), V::Str(body)]) => answered(http.put_json(url, body)),
                    ("patch_json", [V::Str(url), V::Str(body)]) => answered(http.patch_json(url, body)),
                    ("delete_json", [V::Str(url), V::Str(body)]) => answered(http.delete_json(url, body)),
                    ("post_text", [V::Str(url), V::Str(ty), V::Str(body)]) => answered(http.post_text(url, ty, body)),
                    ("put_text", [V::Str(url), V::Str(ty), V::Str(body)]) => answered(http.put_text(url, ty, body)),
                    ("post_form", [V::Str(url), V::Vec(fields)]) => {
                        let mut pairs: Vec<(&str, &str)> = Vec::with_capacity(fields.len());
                        for f in fields {
                            match f {
                                V::Tuple(kv) => match kv.as_slice() {
                                    [V::Str(k), V::Str(v)] => pairs.push((k, v)),
                                    _ => return un("`cx.http.post_form` with a field that is not two texts (the compiler rejects this)"),
                                },
                                other => return un(format!("`cx.http.post_form` with {} for a field (the compiler rejects this)", other.kind())),
                            }
                        }
                        answered(http.post_form(url, &pairs))
                    }
                    ("post_json_later", [V::Str(url), V::Str(body)]) => {
                        http.post_json_later(url, body);
                        Ok(V::Unit)
                    }
                    ("get_file" | "post_file" | "put_file", _) => un(format!("`cx.http.{method}`: the interpreter has no value for a file")),
                    _ => un(format!("`cx.http.{method}` with these arguments (the compiler rejects this)")),
                }
            }
            V::CapRng => match (method, args.as_slice()) {
                ("range", [V::Int(lo, _), V::Int(hi, _)]) => Ok(V::int(self.rng.range(*lo as i64, *hi as i64))),
                ("token", []) => Ok(V::Str(self.rng.token())),
                ("next", []) => Ok(V::Int(self.rng.next() as i128, IntTy::U64)),
                _ => un(format!("`cx.rng.{method}` with these arguments (the compiler rejects this)")),
            },
            V::CapJobs => {
                if let Some(base) = method.strip_prefix("cancel_")
                    && let Some(id) = self.spec.jobs.iter().find(|j| j.replace('/', "_") == base)
                {
                    let [V::Str(key)] = args.as_slice() else {
                        return un(format!("`cx.jobs.{method}` takes a single key: &str (the compiler rejects this)"));
                    };
                    let script: &'static str = Box::leak(id.clone().into_boxed_str());
                    self.jobs.retain(|j| !(j.script == script && j.key.as_deref() == Some(key.as_str())));
                    self.cancelled_jobs.push((script, key.clone()));
                    return Ok(V::Unit);
                }
                let (id, keyed, absolute) = if let Some(id) = self.spec.jobs.iter().find(|j| j.replace('/', "_") == method) {
                    (id, false, false)
                } else if let Some(id) = method.strip_suffix("_once_at").and_then(|base| self.spec.jobs.iter().find(|j| j.replace('/', "_") == base)) {
                    (id, true, true)
                } else if let Some(id) = method.strip_suffix("_once").and_then(|base| self.spec.jobs.iter().find(|j| j.replace('/', "_") == base)) {
                    (id, true, false)
                } else if let Some(id) = method.strip_suffix("_at").and_then(|base| self.spec.jobs.iter().find(|j| j.replace('/', "_") == base)) {
                    (id, false, true)
                } else {
                    return un(format!("`cx.jobs.{method}`: the spec declares no such job (the compiler rejects this)"));
                };
                let Some(target) = self.app.specs.iter().find(|x| &x.id == id) else { return un(format!("job `{id}` is not in the app")) };
                let (raw_time, key, rest) = if keyed {
                    match args.as_slice() {
                        [V::Int(t, _), V::Str(k), rest @ ..] => (*t as i64, Some(k.clone()), rest),
                        _ => return un(format!("`cx.jobs.{method}` needs time and key first (the compiler rejects this)")),
                    }
                } else {
                    match args.as_slice() {
                        [V::Int(t, _), rest @ ..] => (*t as i64, None, rest),
                        _ => return un(format!("`cx.jobs.{method}` needs time first (the compiler rejects this)")),
                    }
                };
                let delay = if absolute { raw_time.saturating_sub(self.now).max(0) } else { raw_time };
                if rest.len() != target.input.len() {
                    return un(format!("`cx.jobs.{method}` takes {} arguments after delay_ms (the compiler rejects this)", target.input.len()));
                }
                // The payload, byte for byte as the generated method writes it.
                let mut p = String::from("{");
                for (i, (f, v)) in target.input.iter().zip(rest).enumerate() {
                    if !(if f.list { fits_list(v, f.ty) } else { fits(v, f.ty, f.optional) }) {
                        return un(format!("`cx.jobs.{method}`: argument `{}` is {} (the compiler rejects this)", f.name, v.kind()));
                    }
                    let _ = write!(p, "{}\"{}\":", if i > 0 { "," } else { "" }, f.name);
                    if f.list {
                        match f.ty {
                            Ty::Int => kumi_rt::json::ints_into(&mut p, &ints_of(v)),
                            _ => kumi_rt::json::strs_into(&mut p, &texts_of(v)),
                        }
                        continue;
                    }
                    // A date or a time is written as the runtime writes it into JSON.
                    let inner = match v {
                        V::Opt(Some(x)) => x.as_ref(),
                        v => v,
                    };
                    match inner {
                        V::Date(d) => {
                            kumi_rt::time::json_into(&mut p, d);
                            continue;
                        }
                        V::DateTime(t) => {
                            kumi_rt::time::json_into(&mut p, t);
                            continue;
                        }
                        _ => {}
                    }
                    match to_val(v) {
                        Val::Null => p.push_str("null"),
                        Val::Int(n) if f.ty == Ty::Bool => p.push_str(if n != 0 { "true" } else { "false" }),
                        Val::Int(n) => kumi_rt::json::int_into(&mut p, n),
                        Val::Float(x) => kumi_rt::json::float_into(&mut p, x),
                        Val::Text(t) if f.ty == Ty::Json => kumi_rt::json::raw_into(&mut p, &t),
                        Val::Text(t) => kumi_rt::json::str_into(&mut p, &t),
                    }
                }
                p.push('}');
                let max_attempts = target.job_retry.as_ref().map(|r| r.max_attempts);
                let conc_limit = target.job_concurrency.as_ref().map(|c| c.limit);
                let conc_key = target.job_concurrency.as_ref().and_then(|c| c.key_field.as_deref()).and_then(|kf| {
                    target.input.iter().zip(rest).find(|(f, _)| f.name == kf).and_then(|(f, v)| {
                        let inner = match v {
                            V::Opt(Some(x)) => x.as_ref(),
                            V::Opt(None) => return None,
                            other => other,
                        };
                        match inner {
                            V::Int(n, _) => Some(n.to_string()),
                            V::Float(x) => Some(x.to_string()),
                            V::Bool(b) => Some(b.to_string()),
                            V::Str(s) => Some(s.clone()),
                            V::Date(d) => Some(d.to_string()),
                            V::DateTime(dt) => Some(dt.to_string()),
                            _ => match to_val(v) {
                                Val::Null => None,
                                Val::Int(n) if f.ty == Ty::Bool => Some((n != 0).to_string()),
                                Val::Int(n) => Some(n.to_string()),
                                Val::Float(x) => Some(x.to_string()),
                                Val::Text(t) => Some(t),
                            },
                        }
                    })
                });
                let step = target.steps.first().cloned();
                // The runtime's `Job` names its script with a `'static` string; ids are few.
                let script: &'static str = Box::leak(id.clone().into_boxed_str());
                if key.is_none() || !self.jobs.iter().any(|j| j.script == script && j.key.as_deref() == key.as_deref()) {
                    self.jobs.push(Job { script, payload: p, delay_ms: delay, key, max_attempts, conc_key, conc_limit, step });
                }
                Ok(V::Unit)
            }
            V::CapPipeline(pid) => {
                if method == "run" && args.is_empty() {
                    let queued = self.pipelines.get(*pid).cloned().unwrap_or_default();
                    let pairs: Vec<(&str, &[Val])> = queued
                        .iter()
                        .filter_map(|(qname, vals)| {
                            let q = self.spec.queries.iter().find(|q| &q.name == qname)?;
                            Some((q.positional.as_str(), vals.as_slice()))
                        })
                        .collect();
                    return Ok(result_of(self.db.run(false, |c| c.query_pipeline(&pairs)).map(|rows| {
                        let oid = self.pipeline_outs.len();
                        self.pipeline_outs.push(rows);
                        V::CapPipelineOut(oid)
                    })));
                }
                let Some(q) = self.spec.queries.iter().find(|q| q.name == method && q.writes.is_empty() && !matches!(q.returns, Returns::Exec | Returns::Id))
                else {
                    return un(format!("`pipeline.{method}`: not a read query on this script (the compiler rejects this)"));
                };
                if args.len() != q.args.len() {
                    return un(format!("`pipeline.{method}` takes {} arguments, got {} (the compiler rejects this)", q.args.len(), args.len()));
                }
                for ((name, ty, opt), v) in q.args.iter().zip(&args) {
                    let fitting = if q.lists.contains(name) { fits_list(v, *ty) } else { fits(v, *ty, *opt) };
                    if !fitting {
                        return un(format!("`pipeline.{method}`: argument `{name}` is {}, not {} (the compiler rejects this)", v.kind(), ty.rust_arg(*opt)));
                    }
                }
                let is_pg = self.app.database == Database::Postgres;
                let vals: Vec<Val> = q
                    .order
                    .iter()
                    .map(|n| {
                        let Some(i) = q.args.iter().position(|(a, _, _)| a == n) else { return Val::Null };
                        match crate::sql::list_item(q, n) {
                            Some(Ty::Int) if is_pg => kumi_rt::list::ints_array(&ints_of(&args[i])),
                            Some(Ty::Int) => kumi_rt::list::ints_json(&ints_of(&args[i])),
                            Some(_) if is_pg => kumi_rt::list::texts_array(&texts_of(&args[i])),
                            Some(_) => kumi_rt::list::texts_json(&texts_of(&args[i])),
                            None => to_val(&args[i]),
                        }
                    })
                    .collect();
                let list = &mut self.pipelines[*pid];
                let idx = list.len();
                list.push((q.name.clone(), vals));
                let slot_name = format!("{}Slot", camel(&q.name));
                Ok(V::object(Rc::from(slot_name), vec![(Rc::from("0"), V::usize(idx))]))
            }
            V::CapPipelineOut(oid) => {
                let Some(q) = self.spec.queries.iter().find(|q| q.name == method && q.writes.is_empty() && !matches!(q.returns, Returns::Exec | Returns::Id))
                else {
                    return un(format!("`pipeline_out.{method}`: not a read query on this script (the compiler rejects this)"));
                };
                let slot_name = format!("{}Slot", camel(&q.name));
                let idx = match args.as_slice() {
                    [V::Struct(ty, fields)] if ty.as_ref() == slot_name => match fields.first() {
                        Some((_, V::Int(n, _))) => *n as usize,
                        _ => return un("bad pipeline slot"),
                    },
                    _ => return un(format!("`pipeline_out.{method}` expects a {slot_name} (the compiler rejects this)")),
                };
                let Some(rows) = self.pipeline_outs.get(*oid).and_then(|all| all.get(idx)) else {
                    return Ok(result_of(Err(DbError("pipeline slot out of range".to_string()))));
                };
                let no_row = || DbError(format!("query `{}` returned no row", q.name));
                Ok(result_of(match &q.returns {
                    Returns::Many => rows.iter().cloned().map(|r| read_row(self.spec, q, r)).collect::<Result<Vec<V>, DbError>>().map(V::list),
                    Returns::OneOpt => rows.first().cloned().map(|r| read_row(self.spec, q, r)).transpose().map(|o| V::Opt(o.map(Box::new))),
                    Returns::One => match rows.first().cloned() {
                        Some(r) => read_row(self.spec, q, r),
                        None => Err(no_row()),
                    },
                    Returns::Scalar(ty, opt) => match (rows.first().cloned(), opt) {
                        (Some(r), _) => read_col(&mut Row::new(r), *ty, *opt),
                        (None, true) => Ok(V::none()),
                        (None, false) => Err(no_row()),
                    },
                    Returns::Exec | Returns::Id => Err(DbError("write query cannot be pipelined".to_string())),
                }))
            }
            V::CapJob => {
                let Some(job) = self.job.as_ref() else { return un("`cx.job` on a non-job script".to_string()) };
                match (method, args.as_slice()) {
                    ("attempt", []) => Ok(V::int(job.attempt())),
                    ("max_attempts", []) => Ok(V::int(job.max_attempts())),
                    ("is_last_attempt", []) => Ok(V::Bool(job.is_last_attempt())),
                    ("elapsed_ms", []) => Ok(V::int(job.elapsed_ms())),
                    _ => un(format!("`cx.job.{method}` with these arguments (the compiler rejects this)")),
                }
            }
            V::CapSteps => {
                let Some(steps) = self.steps.as_mut() else { return un("`cx.steps` without `steps = [...]`".to_string()) };
                match (method, args.as_slice()) {
                    ("current", []) => Ok(V::Str(steps.current().to_string())),
                    ("advance", [V::Int(delay, _)]) => Ok(V::Bool(steps.advance(*delay as i64))),
                    ("goto", [V::Str(name), V::Int(delay, _)]) => {
                        if !self.spec.steps.iter().any(|s| s == name) {
                            return Err(Ctl::Panic(format!("cx.steps.goto({name:?}): not a declared step (declared: {:?})", self.spec.steps)));
                        }
                        steps.goto(name, *delay as i64);
                        Ok(V::Unit)
                    }
                    _ => un(format!("`cx.steps.{method}` with these arguments (the compiler rejects this)")),
                }
            }
            _ => un("a method on this capability"),
        }
    }

    fn http_stream(&mut self, events: bool, args: Vec<V>) -> E<(V, Vec<Vec<V>>)> {
        let (Some(http), [V::Str(url), V::Str(body)]) = (self.http.as_mut(), args.as_slice()) else {
            return un("a streamed request with these arguments (the compiler rejects this)");
        };
        let mut given: Vec<Vec<V>> = Vec::new();
        let answer = if events {
            http.stream_post_json_sse(url, body, |event, data| {
                given.push(vec![V::str(event), V::str(data)]);
                true
            })
        } else {
            http.stream_post_json(url, body, |line| {
                given.push(vec![V::str(line)]);
                true
            })
        };
        Ok((V::HttpAnswer(Rc::new(answer)), given))
    }

    fn layout_of(&self, name: &str) -> Option<Rc<Layout>> {
        if let Some(known) = self.layouts.borrow().get(name) {
            return known.clone();
        }
        let layout = self.fields_of(name).map(|fields| {
            let row = self.spec.queries.iter().find(|q| q.rust_row() == name && !self.spec.types.iter().any(|t| t.name == name));
            Rc::new(Layout {
                name: Rc::from(row.map_or_else(|| name.to_string(), |q| canonical_row_name(self.spec, &q.name)).as_str()),
                fields: fields.iter().map(|f| (Rc::from(f.as_str()), self.field_type(name, f))).collect(),
            })
        });
        self.layouts.borrow_mut().insert(name.to_string(), layout.clone());
        layout
    }

    fn query_return_ty(&self, query: &str) -> Option<AstTy> {
        let q = self.spec.queries.iter().find(|q| q.name == query)?;
        match q.returns {
            Returns::Scalar(ty, true) => Some(scalar_ty(ty, false)),
            _ => None,
        }
    }

    fn error_variants(&self) -> Vec<String> {
        let s = self.spec;
        let mut v: Vec<String> = s.errors.iter().map(|(n, _)| camel(n)).collect();
        if has_unauthorized(s) {
            v.push("Unauthorized".into());
        }
        if has_forbidden_auto(s) {
            v.push("Forbidden".into());
        }
        if has_redirect_err(s) {
            v.push("Redirect".into());
        }
        v.push("Invalid".into());
        v.push("Db".into());
        v
    }

    fn error_has_string_payload(&self, variant: &str) -> bool {
        if matches!(variant, "Invalid" | "Redirect") {
            return true;
        }
        self.spec.errors.iter().any(|(n, _)| {
            camel(n) == variant && matches!(self.spec.error_payloads.get(n), Some(crate::spec::ErrorPayload::Detail | crate::spec::ErrorPayload::Json))
        })
    }
}

/// How a call ended, as far as a test can tell.
// One per call, made and taken apart at once: its size is the size of what a call queued.
#[allow(clippy::large_enum_variant)]
pub enum Ended {
    /// `call` returned: the result and what it queued.
    Returned(Result<V, V>, Effects),
    /// The compiled body would have panicked here.
    Panicked(String),
    /// The interpreter cannot run this body: nothing is known about it.
    Unsupported(String),
}

/// The rules of one input field against one value (for a list: against one item).
fn rule_broken(f: &Field, v: &V) -> Option<String> {
    let n = f.wire_name();
    match (f.ty, v) {
        (Ty::Int, V::Int(x, _)) => {
            if let Some(lo) = f.min.filter(|lo| *x < *lo as i128) {
                return Some(format!("{n}: must be at least {lo}"));
            }
            if let Some(hi) = f.max.filter(|hi| *x > *hi as i128) {
                return Some(format!("{n}: must be at most {hi}"));
            }
        }
        (Ty::Float, V::Float(x)) => {
            if !x.is_finite() {
                return Some(format!("{n}: must be a finite number"));
            }
            if let Some(lo) = f.min_f.filter(|lo| *x < *lo) {
                return Some(format!("{n}: must be at least {lo}"));
            }
            if let Some(hi) = f.max_f.filter(|hi| *x > *hi) {
                return Some(format!("{n}: must be at most {hi}"));
            }
        }
        (Ty::Uuid, V::Str(x)) => {
            if kumi_rt::fmt::parse_uuid(x).is_none() {
                return Some(format!("{n}: must be a UUID like 550e8400-e29b-41d4-a716-446655440000"));
            }
        }
        (Ty::Json, V::Str(x)) => {
            if kumi_rt::json::parse(x).is_err() {
                return Some(format!("{n}: must be valid JSON"));
            }
        }
        (Ty::Text, V::Str(x)) => {
            let len = x.chars().count() as i64;
            if let Some(lo) = f.min.filter(|lo| len < *lo) {
                let msg = if lo == 1 { "must not be empty".to_string() } else { format!("must be at least {lo} characters") };
                return Some(format!("{n}: {msg}"));
            }
            if let Some(hi) = f.max.filter(|hi| len > *hi) {
                return Some(format!("{n}: must be at most {hi} characters"));
            }
            if !f.one_of.is_empty() && !f.one_of.iter().any(|o| o == x) {
                return Some(format!("{n}: must be one of {}", f.one_of.join(", ")));
            }
        }
        _ => {}
    }
    None
}

fn validate(s: &Spec, input: &V) -> Option<V> {
    let V::Struct(_, fields) = input else { return None };
    let mut errs: Vec<String> = Vec::new();
    for (f, (_, v)) in s.input.iter().zip(fields) {
        let n = f.wire_name();
        // A nested value is held to its type's rules by the runtime, as the generated
        // `validate` has it held.
        if f.ty == Ty::Nested {
            // One that may be absent (or explicit null) and is: nothing to hold.
            let shape = crate::spec::field_shape(&s.types, f);
            let absent = matches!(v, V::Opt(None)) || matches!(v, V::Opt(Some(x)) if matches!(x.as_ref(), V::Opt(None)));
            if !absent && let Err(why) = kumi_rt::nested::holds(&val_of(v, &shape), &shape, n) {
                errs.push(why);
            }
            continue;
        }
        if f.list {
            // How many items first, then each item against the field's rules.
            let v = if let V::Opt(Some(inner)) = v { inner.as_ref() } else { v };
            let V::Vec(items) = v else { continue };
            let len = items.len() as i64;
            if let Some(lo) = f.min_items.filter(|lo| len < *lo) {
                let msg = if lo == 1 { "must have at least one item".to_string() } else { format!("must have at least {lo} items") };
                errs.push(format!("{n}: {msg}"));
                continue;
            }
            if let Some(hi) = f.max_items.filter(|hi| len > *hi) {
                errs.push(format!("{n}: must have at most {hi} items"));
                continue;
            }
            if let Some(e) = items.iter().find_map(|item| rule_broken(f, item)) {
                errs.push(e);
            }
            continue;
        }
        let v = match (f.nullable, f.optional, v) {
            (true, _, V::Opt(None)) => continue,
            (true, _, V::Opt(Some(x))) => match x.as_ref() {
                V::Opt(None) => continue,
                V::Opt(Some(inner)) => inner.as_ref(),
                other => other,
            },
            (false, true, V::Opt(None)) => continue,
            (false, true, V::Opt(Some(x))) => x.as_ref(),
            (_, _, v) => v,
        };
        if let Some(e) = rule_broken(f, v) {
            errs.push(e);
        }
    }
    if errs.is_empty() { None } else { Some(invalid(errs.join("\n"))) }
}

/// Is `v` a value of the declared type `name`?
fn is_a(v: &V, name: &str) -> bool {
    matches!(v, V::Struct(n, _) if n.as_ref() == name)
}

/// A value that the runtime's reader held to a field's shape, as the value the generated
/// `from_val` makes of it: the structs of the declared types, in their fields' order.
fn nested_value(s: &Spec, f: &Field, v: &kumi_rt::nested::Val) -> V {
    let one = |v: &kumi_rt::nested::Val| match f.ty {
        Ty::Int => V::int(v.int()),
        Ty::Float => V::Float(v.float()),
        Ty::Text | Ty::File => V::Str(v.text()),
        Ty::Uuid => V::Str(v.uuid()),
        Ty::Json => V::Str(v.json()),
        Ty::Bool => V::Bool(v.bool()),
        Ty::Date => V::Date(v.date()),
        Ty::DateTime => V::DateTime(v.datetime()),
        Ty::Nested => {
            let name = f.obj.as_deref().unwrap_or("");
            let members = s.types.iter().find(|t| t.name == name).map(|t| t.fields.as_slice()).unwrap_or_default();
            V::object(Rc::from(name), members.iter().map(|m| (Rc::from(m.name.as_str()), nested_value(s, m, v.get(m.wire_name())))).collect())
        }
    };
    if f.list {
        V::list(v.items().iter().map(one).collect())
    } else if f.optional {
        match v.opt() {
            Some(v) => V::some(one(v)),
            None => V::none(),
        }
    } else {
        one(v)
    }
}

/// A value of a declared type as the runtime's own: what the generated `to_val` makes.
fn val_of(v: &V, shape: &kumi_rt::nested::Shape) -> kumi_rt::nested::Val {
    use kumi_rt::nested::{Shape, Val};
    match (v, shape) {
        (V::Opt(None), _) => Val::Null,
        (V::Opt(Some(x)), shape) => val_of(x, shape),
        (V::Int(n, _), _) => Val::Int(*n as i64),
        (V::Float(f), _) => Val::Float(*f),
        (V::Str(s), Shape::Uuid) => Val::Uuid(s.clone()),
        (V::Str(s), Shape::Json) => Val::Json(s.clone()),
        (V::Str(s), _) => Val::Text(s.clone()),
        (V::Bool(b), _) => Val::Bool(*b),
        (V::Date(d), _) => Val::Date(*d),
        (V::DateTime(t), _) => Val::DateTime(*t),
        (V::Vec(items), Shape::List { item, .. }) => Val::List(items.iter().map(|x| val_of(x, item)).collect()),
        (V::Struct(_, fields), Shape::Obj(members)) => {
            Val::Obj(fields.iter().zip(members.iter()).map(|((_, x), m)| (m.name.clone(), val_of(x, &m.shape))).collect())
        }
        _ => Val::Null,
    }
}

/// A value of the interpreter as JSON: what the generated `json` of a declared type writes.
pub(crate) fn value_json(s: &Spec, v: &V, out: &mut String) {
    match v {
        V::Int(n, _) => kumi_rt::json::int_into(out, *n as i64),
        V::Float(f) => kumi_rt::json::float_into(out, *f),
        V::Str(x) => kumi_rt::json::str_into(out, x),
        V::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        V::Date(d) => kumi_rt::time::json_into(out, d),
        V::DateTime(t) => kumi_rt::time::json_into(out, t),
        V::Opt(Some(x)) => value_json(s, x, out),
        V::Vec(items) => {
            out.push('[');
            for (i, x) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                value_json(s, x, out);
            }
            out.push(']');
        }
        V::Struct(name, fields) => {
            let def = s.types.iter().find(|t| t.name == name.as_ref());
            let output = name.as_ref() == "Output";
            // `omit_none = true`: what is absent is left out of the output and of the declared
            // types in it. A query's row writes all its columns.
            let omits = s.omit_none && (output || def.is_some());
            out.push('{');
            let mut first = true;
            for (k, x) in fields {
                if omits && matches!(x, V::Opt(None)) {
                    continue;
                }
                if !std::mem::take(&mut first) {
                    out.push(',');
                }
                let declared = s.output.iter().find(|f| output && f.name == k.as_ref());
                let fdef = def.and_then(|t| t.fields.iter().find(|f| f.name == k.as_ref()));
                kumi_rt::json::str_into(out, fdef.map_or(k.as_ref(), crate::spec::Field::wire_name));
                out.push(':');
                let is_json = fdef.is_some_and(|f| f.ty == Ty::Json && !f.list) || declared.is_some_and(|f| matches!(f.ty, OutTy::Scalar(Ty::Json, _)));
                if is_json {
                    match x {
                        V::Str(raw) => kumi_rt::json::raw_into(out, raw),
                        V::Opt(Some(inner)) if matches!(inner.as_ref(), V::Str(_)) => {
                            if let V::Str(raw) = inner.as_ref() {
                                kumi_rt::json::raw_into(out, raw);
                            }
                        }
                        _ => out.push_str("null"),
                    }
                } else {
                    value_json(s, x, out);
                }
            }
            out.push('}');
        }
        _ => out.push_str("null"),
    }
}

/// Does `Output` hold what the spec declares? In compiled code the struct's types say so.
fn check_output(s: &Spec, out: &V) -> Result<(), String> {
    let V::Struct(name, fields) = out else { return Err(format!("`run` returned Ok({}), not an Output", out.kind())) };
    if name.as_ref() != "Output" {
        return Err(format!("`run` returned Ok({name}), not an Output"));
    }
    let row_ok = |v: &V, q: &str| {
        let want = canonical_row_name(s, q);
        matches!(v, V::Struct(n, _) if n.as_ref() == want || s.queries.iter().find(|x| x.rust_row() == n.as_ref()).is_some_and(|x| canonical_row_name(s, &x.name) == want))
    };
    if s.file_out.is_some() {
        return match fields.as_slice() {
            [(_, V::File(_))] => Ok(()),
            _ => Err("`run` returned an Output without the file the spec declares".into()),
        };
    }
    for (f, (_, v)) in s.output.iter().zip(fields) {
        let ok = match &f.ty {
            OutTy::Scalar(ty, opt) => fits(v, *ty, *opt),
            OutTy::Row(q) => row_ok(v, q),
            OutTy::OptRow(q) => matches!(v, V::Opt(None)) || matches!(v, V::Opt(Some(x)) if row_ok(x, q)),
            OutTy::Rows(q) => matches!(v, V::Vec(items) if items.iter().all(|x| row_ok(x, q))),
            OutTy::List(item) => fits_list(v, *item),
            OutTy::Obj(name, false) => is_a(v, name),
            OutTy::Obj(name, true) => matches!(v, V::Opt(None)) || matches!(v, V::Opt(Some(x)) if is_a(x, name)),
            OutTy::Objs(name) => matches!(v, V::Vec(items) if items.iter().all(|x| is_a(x, name))),
        };
        if !ok {
            return Err(format!("Output field `{}` holds {}, which is not what the spec declares", f.name, v.kind()));
        }
    }
    Ok(())
}

/// Normalize before checking. Stateful draws use the same rules as calls.
pub(crate) fn valid_input(s: &Spec, input: &mut V) -> Option<V> {
    if let V::Struct(_, fields) = input {
        for (f, (_, v)) in s.input.iter().zip(fields.iter_mut()) {
            if !f.trim {
                continue;
            }
            let v = match v {
                V::Opt(Some(inner)) if f.list => inner.as_mut(),
                other => other,
            };
            *v = match std::mem::replace(v, V::Unit) {
                // Each item of a list is trimmed, and the empty ones are dropped unless the
                // field's own rule refuses them.
                V::Vec(items) if f.list => V::list(
                    items
                        .into_iter()
                        .filter_map(|x| match x {
                            V::Str(x) if x.trim().is_empty() && f.drops_blank_items() => None,
                            V::Str(x) => Some(V::Str(x.trim().to_string())),
                            other => Some(other),
                        })
                        .collect(),
                ),
                V::Str(x) => V::Str(x.trim().to_string()),
                // An optional text that was given stays given, trimmed: whether a blank one
                // counts as left out is the parser's to say (it does for a form's field).
                V::Opt(Some(x)) => match *x {
                    V::Str(x) => V::some(V::Str(x.trim().to_string())),
                    V::Opt(Some(inner)) => match *inner {
                        V::Str(x) => V::some(V::some(V::Str(x.trim().to_string()))),
                        other => V::some(V::some(other)),
                    },
                    other => V::some(other),
                },
                other => other,
            };
        }
    }
    validate(s, input)
}

/// `sealed::call` of the generated module.
pub fn call(sc: &Script, env: &mut Env, actor: Option<Actor>, mut input: V) -> Ended {
    let s = sc.spec;
    let fail = |e: V| Ended::Returned(Err(e), Effects::default());
    let actor_v = match (&s.actor, s.kind) {
        (_, Kind::Job) => V::Unit,
        (ActorRule::Public, _) => V::Opt(actor.as_ref().map(|a| Box::new(actor_value(a)))),
        (ActorRule::User, _) => match &actor {
            Some(a) => actor_value(a),
            None => return fail(error("Unauthorized")),
        },
        (ActorRule::Key, _) => match &actor {
            None => return fail(error("Unauthorized")),
            Some(a) if !a.by_key => return fail(error("Forbidden")),
            Some(a) => actor_value(a),
        },
        (ActorRule::Roles(roles), _) => match &actor {
            None => return fail(error("Unauthorized")),
            Some(a) if !roles.contains(&a.role) => return fail(error("Forbidden")),
            Some(a) => actor_value(a),
        },
    };
    if let Some(e) = valid_input(s, &mut input) {
        return fail(e);
    }
    let flags = s.flags.as_deref().map(|table| kumi_rt::flags::load(&mut *env.conn, table)).unwrap_or_default();
    // A script that hashes passwords or sends requests opens its transaction at its first
    // query, and ends it before a request it waits for: the runtime's own transaction does
    // that, for generated code and here. Any other script's is opened before the body.
    let late = late_begin(s);
    let no_tx = crate::codegen::needs_no_tx(s, sc.app);
    if !late && !no_tx {
        let begin_res = if s.read_committed { env.conn.begin_read_committed(writes_anything(s)) } else { env.conn.begin(writes_anything(s)) };
        if let Err(e) = begin_res {
            return fail(db_error(e));
        }
    }
    let job = env.job.is_some();
    let db = if late {
        Statements::Late(kumi_rt::tx::Tx::share_with_isolation(&mut *env.conn, writes_anything(s), job, s.read_committed))
    } else {
        Statements::Begun(&mut *env.conn)
    };
    let http = match &db {
        Statements::Late(tx) if !s.http.is_empty() => {
            let script: &'static str = Box::leak(s.id.clone().into_boxed_str());
            Some(kumi_rt::outbound::Http::new(script, sc.hosts, tx.clone(), env.seed, job, true, kumi_rt::outbound::Memo::default()))
        }
        _ => None,
    };
    let mut host = CallHost {
        app: sc.app,
        spec: s,
        layouts: &sc.layouts,
        db,
        http,
        actor: actor_v,
        api_key: env.api_key.as_ref(),
        auth_refused: env.auth_refused,
        now: env.now_ms,
        rng: Rng::new(env.seed),
        mails: Vec::new(),
        jobs: Vec::new(),
        cancelled_jobs: Vec::new(),
        session: None,
        ended: Vec::new(),
        password: s.password.then(|| kumi_rt::password::Password::new(env.seed, true)),
        files: s.files.then(|| kumi_rt::files::Files::new(env.seed, Box::leak(s.id.clone().into_boxed_str()))),
        crypto: s.crypto.then(|| kumi_rt::crypto::Crypto::for_call(env.seed, true)),
        flags,
        meta: s.request_meta.then(|| meta_value(env.meta.unwrap_or(&kumi_rt::run::EMPTY_META))),
        secrets: if s.secrets.is_empty() {
            kumi_rt::run::Secrets::default()
        } else {
            let names: Vec<&str> = s.secrets.iter().map(String::as_str).collect();
            kumi_rt::run::Secrets::for_call(&names, true)
        },
        env_vars: if s.env_vars.is_empty() {
            kumi_rt::run::AppEnv::default()
        } else {
            let names: Vec<&str> = s.env_vars.iter().map(String::as_str).collect();
            kumi_rt::run::AppEnv::for_call(&names, true)
        },
        cookies_in: if s.cookies.is_empty() { Vec::new() } else { env.cookies.iter().filter(|(k, _)| s.cookies.iter().any(|a| a == k)).cloned().collect() },
        cookie_changes: Vec::new(),
        payload: kumi_rt::webhook::Payload::new(if s.webhook.is_some() { env.body } else { &[] }),
        status: None,
        status_err: None,
        retry_after: None,
        retry_after_err: None,
        job: (s.kind == Kind::Job).then(|| kumi_rt::run::JobInfo::for_call(s.job_retry.as_ref().map_or(kumi_rt::worker::MAX_ATTEMPTS, |r| r.max_attempts))),
        steps: if s.steps.is_empty() {
            None
        } else {
            let names: &'static [&'static str] =
                Box::leak(s.steps.iter().map(|st| &*Box::leak(st.clone().into_boxed_str())).collect::<Vec<&'static str>>().into_boxed_slice());
            Some(kumi_rt::run::JobSteps::for_call(names))
        },
        pipelines: Vec::new(),
        pipeline_outs: Vec::new(),
    };
    let result = Interp::with_helpers(sc.file, sc.helpers, &mut host).call_named("run", vec![V::Cx, input]);
    let status_err = host.status_err.take();
    let retry_after_err = host.retry_after_err.take();
    // A request that was refused fails the call, whatever the body made of it.
    let (http_sent, http_refused) = match host.http.take() {
        Some(http) => {
            let (sent, refused, _) = http.finish();
            (sent, refused)
        }
        None => (Vec::new(), None),
    };
    let (files_kept, files_forgotten) = match host.files.take() {
        Some(f) => (f.kept, f.forgotten),
        None => (Vec::new(), Vec::new()),
    };
    let effects = Effects {
        mails: std::mem::take(&mut host.mails),
        jobs: std::mem::take(&mut host.jobs),
        cancelled_jobs: std::mem::take(&mut host.cancelled_jobs),
        session: host.session.take(),
        cookies: std::mem::take(&mut host.cookie_changes),
        http: http_sent,
        sessions_ended: std::mem::take(&mut host.ended),
        files_kept,
        files_forgotten,
        status: host.status,
        retry_after: host.retry_after,
        next_step: host.steps.as_mut().and_then(|st| st.next.take()),
        job_output: None,
    };
    // A body that ran no query opened nothing: what it queued still needs a transaction.
    let unopened = match (&host.db, &result) {
        (Statements::Late(tx), Ok(V::Res(Ok(_)))) if http_refused.is_none() && status_err.is_none() && retry_after_err.is_none() => {
            tx.borrow_mut().ensure_open().err()
        }
        _ => None,
    };
    drop(host);
    let result = if let Some(e) = http_refused.or(retry_after_err).or(status_err).or(unopened)
        && result.is_ok()
    {
        Err(db_error(e))
    } else {
        match result {
            Ok(V::Res(Ok(o))) => match check_output(s, &o) {
                Ok(()) => Ok(*o),
                Err(why) => {
                    if !no_tx {
                        let _ = env.conn.rollback();
                    }
                    return Ended::Unsupported(format!("{why} (the compiler rejects this)"));
                }
            },
            Ok(V::Res(Err(e))) => match *e {
                e @ V::Enum(..) if matches!(&e, V::Enum(t, _, _) if t.as_ref() == "Error") => Err(e),
                other => {
                    if !no_tx {
                        let _ = env.conn.rollback();
                    }
                    return Ended::Unsupported(format!("`run` returned Err({}), not an Error (the compiler rejects this)", other.kind()));
                }
            },
            Ok(other) => {
                if !no_tx {
                    let _ = env.conn.rollback();
                }
                return Ended::Unsupported(format!("`run` returned {}, not a Result (the compiler rejects this)", other.kind()));
            }
            Err(Ctl::Panic(msg)) => {
                if !no_tx {
                    let _ = env.conn.rollback();
                }
                return Ended::Panicked(msg);
            }
            Err(Ctl::Unsupported(msg)) => {
                if !no_tx {
                    let _ = env.conn.rollback();
                }
                return Ended::Unsupported(msg);
            }
            Err(Ctl::Return(_)) | Err(Ctl::Break) | Err(Ctl::Continue) => {
                if !no_tx {
                    let _ = env.conn.rollback();
                }
                return Ended::Unsupported("control flow left `run` in a way the interpreter does not model".into());
            }
        }
    };
    if no_tx {
        return match result {
            Ok(o) => Ended::Returned(Ok(o), effects),
            Err(e) => Ended::Returned(Err(e), Effects { http: waited(effects.http), retry_after: effects.retry_after, ..Effects::default() }),
        };
    }
    match result {
        Ok(o) => match kumi_rt::run::finish(env, &effects) {
            Ok(()) => Ended::Returned(Ok(o), effects),
            Err(e) => {
                let _ = env.conn.rollback();
                fail(db_error(e))
            }
        },
        Err(e) => {
            let _ = env.conn.rollback();
            if error_keep_jobs(s, &e) && !effects.jobs.is_empty() {
                match kumi_rt::run::flush_jobs_only(env, &effects.jobs) {
                    Ok(()) => Ended::Returned(
                        Err(e),
                        Effects { jobs: effects.jobs, http: waited(effects.http), retry_after: effects.retry_after, ..Effects::default() },
                    ),
                    Err(db_e) => fail(db_error(db_e)),
                }
            } else {
                Ended::Returned(Err(e), Effects { http: waited(effects.http), retry_after: effects.retry_after, ..Effects::default() })
            }
        }
    }
}

/// The requests of a failed call: those it waited for were made; the stored ones never will be.
fn waited(sent: Vec<kumi_rt::outbound::HttpOut>) -> Vec<kumi_rt::outbound::HttpOut> {
    sent.into_iter().filter(|r| !r.later).collect()
}

/// `ANSWERS` of the generated module: the file the script may answer. It lives as long as the
/// process, as the script's parsed body does.
pub fn answers_of(s: &Spec) -> Option<&'static kumi_rt::files::Answers> {
    let f = s.file_out.as_ref()?;
    let types: Vec<&'static str> = f.types.iter().map(|t| &*Box::leak(t.clone().into_boxed_str())).collect();
    Some(Box::leak(Box::new(kumi_rt::files::Answers { types: Box::leak(types.into_boxed_slice()), max_bytes: f.max_bytes })))
}

/// Why a server would not send the file in `o`, when there is one it would not. `Err`: what a
/// server does with it is decided by the files it keeps, which the interpreter does not read.
pub fn file_refused(sc: &Script, o: &V) -> Result<Option<String>, String> {
    let (Some(rule), Some(file)) = (sc.answers, file_of(o)) else { return Ok(None) };
    if file.kept_id().is_some() {
        return Err("it answers a kept file, and the interpreter does not read the files a server keeps".into());
    }
    Ok(kumi_rt::files::check_answer(rule, file).err())
}

/// The file in what a script that answers one returned.
fn file_of(o: &V) -> Option<&kumi_rt::files::FileAnswer> {
    match o {
        V::Struct(_, fields) => match fields.first() {
            Some((_, V::File(f))) => Some(f),
            _ => None,
        },
        _ => None,
    }
}

/// `file_checks` of the generated tests: always that the spec allows the file, then what the
/// example says of it.
fn check_file(at: &str, rule: &kumi_rt::files::Answers, file: &kumi_rt::files::FileAnswer, want: &crate::spec::FileWant) {
    if let Err(why) = kumi_rt::files::check_answer(rule, file) {
        ex_fail(at, format!("the script {why}"));
    }
    if let Some(id) = want.kept {
        ex_same(at, "the kept file answered (file_kept)", file.kept_id(), Some(id));
    }
    if let Some(name) = &want.name {
        ex_same(at, "the file's name", file.name(), Some(name.as_str()));
    }
    if let Some(ty) = &want.content_type {
        ex_same(at, "the file's type", file.content_type(), Some(ty.as_str()));
    }
    if let Some(n) = want.bytes {
        ex_same(at, "the file's size in bytes", file.made().map(|b| b.len() as i64), Some(n));
    }
    if want.text_contains.is_empty() && want.text_lacks.is_empty() {
        return;
    }
    let Some(text) = file.made().map(String::from_utf8_lossy) else {
        ex_fail(at, "the example says what the file's text contains or lacks, but the script answered a kept file (FileAnswer::kept): its bytes are in the store, not in the answer".to_string())
    };
    for needle in &want.text_contains {
        if !text.contains(needle.as_str()) {
            ex_fail(at, format!("the file does not contain {needle:?}:\n{text}"));
        }
    }
    for needle in &want.text_lacks {
        if text.contains(needle.as_str()) {
            ex_fail(at, format!("the file contains {needle:?} (expected it to be absent):\n{text}"));
        }
    }
}

/// `HTTP_HOSTS` of the generated module: the hosts the script may send requests to. They
/// live as long as the process, as the script's parsed body does.
pub fn hosts_of(app: &App, s: &Spec) -> &'static [kumi_rt::outbound::Host] {
    fn text(s: &str) -> &'static str {
        Box::leak(s.to_string().into_boxed_str())
    }
    if s.http.is_empty() {
        return &[];
    }
    let own = |t: &Option<String>| t.as_deref().map(text);
    let hosts: Vec<kumi_rt::outbound::Host> = s
        .http
        .iter()
        .map(|h| kumi_rt::outbound::Host {
            host: text(&h.host),
            secret: own(&h.secret),
            header: own(&h.header),
            answer: (h.answer.0, text(&h.answer.1)),
            headers: Box::leak(h.headers.iter().map(|n| text(n)).collect::<Vec<_>>().into_boxed_slice()),
            bearer: h.bearer,
            field: own(&h.field),
            timeout_secs: h.timeout_secs,
            max_bytes: h.max_bytes,
            user_agent: h.user_agent.as_deref().or(app.default_user_agent.as_deref()).map(text),
            follow_redirects: h.follow_redirects,
            basic: h.basic,
            raw_authorization: h.raw_authorization,
            upgrade_http: h.upgrade_http,
            allow_http: h.allow_http,
            allow_private: h.allow_private,
            json_secrets: Box::leak(h.json_secrets.iter().map(|(p, s)| (text(p), text(s))).collect::<Vec<_>>().into_boxed_slice()),
        })
        .collect();
    Box::leak(hosts.into_boxed_slice())
}

/// The page as `codegen::script_module` builds `render`: the layout's two halves
/// (`codegen::layout_parts`), the live-page wrapping, the view, and the title's template when
/// the layout shows a title made from the output.
pub fn view_of(app: &App, s: &Spec) -> Result<Option<View>, String> {
    if s.kind != Kind::Page || s.file_out.is_some() || s.redirect.is_some() || s.json_page {
        return Ok(None);
    }
    // A layout with tags of its own is rendered like a view, around the view's HTML
    // (`render_with` in the generated module); a plain one is cut in two around the content.
    let own = layout_template(app, s);
    let (mut pre, mut post) = if own.is_some() { (String::new(), String::new()) } else { layout_parts(app, s) };
    let css_link = crate::codegen::css_link(app, s);
    if own.is_none()
        && let Some(link) = &css_link
    {
        pre = crate::codegen::inject_head(&pre, link);
    }
    let live_script = "<script src=\"/_kumi/live.js\" defer></script>";
    let ui_script = if app.ui_nav { "<script src=\"/_kumi/ui.js\" defer data-nav=\"\"></script>" } else { "<script src=\"/_kumi/ui.js\" defer></script>" };
    let mut scripts = String::new();
    if !s.words.is_empty() {
        scripts.push_str(&crate::codegen::words_script(&s.words));
    }
    if s.live {
        scripts.push_str(live_script);
    }
    if crate::codegen::uses_ui(app, s) {
        scripts.push_str(ui_script);
    }
    if s.live {
        let marked = s.view.as_deref().is_some_and(|v| v.contains("data-live"));
        let (open, close) = if marked { ("", "") } else { ("<div data-live>", "</div>") };
        pre.push_str(open);
        post = format!("{close}{post}");
    }
    if !scripts.is_empty() && own.is_none() {
        post = match post.rfind("</body>") {
            Some(at) => format!("{}{scripts}{}", &post[..at], &post[at..]),
            None => format!("{post}{scripts}"),
        };
    }
    let (layout, title, fixed_title) = match own {
        Some(src) => {
            let src = match &css_link {
                Some(link) => crate::codegen::inject_head(src, link),
                None => src.clone(),
            };
            // The live/ui scripts go where the cut-in-two layout gets them: before the closing body tag.
            let src = match (!scripts.is_empty(), src.rfind("</body>")) {
                (false, _) => src,
                (true, Some(at)) => format!("{}{scripts}{}", &src[..at], &src[at..]),
                (true, None) => format!("{src}{scripts}"),
            };
            let title = if tmpl::has_tags(&s.title) { Some(tmpl::parse_title(&s.title)?) } else { None };
            let mut fixed = String::new();
            kumi_rt::fmt::esc(&mut fixed, &s.title);
            (Some(tmpl::parse(&src).map_err(|e| format!("layouts/{}.html: {e}", s.layout.as_deref().unwrap_or("")))?), title, fixed)
        }
        None => {
            let titled = tmpl::has_tags(&s.title) && (pre.contains(TITLE_MARK) || post.contains(TITLE_MARK));
            (None, if titled { Some(tmpl::parse_title(&s.title)?) } else { None }, String::new())
        }
    };
    let partials = app.partials.iter().map(|(file, src)| (file.clone(), tmpl::parse(src))).collect();
    Ok(Some(View {
        nodes: tmpl::parse(s.view.as_deref().unwrap_or(""))?,
        pre,
        post,
        title,
        layout,
        fixed_title,
        forms: form_fields(app, s),
        partials,
        head: s.head.as_deref().map(tmpl::parse).transpose()?,
        layout_has_head: own.is_some_and(|src| src.contains("{{ head }}")),
        island_href: s.island_href.clone(),
        island_assets_tag: if s.island_assets.is_empty() {
            String::new()
        } else {
            format!("<script type=\"application/json\" id=\"kumi-island-assets\">{}</script>", crate::islands::assets_json(&s.island_assets))
        },
    }))
}

fn lookup<'a>(scope: &[(&'a str, &'a V)], loop_meta: Option<&'a V>, path: &[String]) -> Option<&'a V> {
    let mut v: &V = if path[0] == "loop"
        && let Some(lm) = loop_meta
    {
        lm
    } else {
        scope.iter().rev().find(|(n, _)| *n == path[0]).map(|(_, v)| *v)?
    };
    // A form's fields: the rest of the path is the field's name as the form has it
    // (`lines[0].sku`), and a field nothing was typed into is the empty text (`FORM_EMPTY`).
    if let V::Struct(name, fields) = v
        && name.as_ref() == "Form"
        && path.len() > 1
    {
        let mut wanted = String::new();
        for (si, seg) in path[1..].iter().enumerate() {
            if si > 0 {
                wanted.push('.');
            }
            if let Some((head, rest)) = seg.split_once('[')
                && let Some(idx) = rest.strip_suffix(']')
            {
                let idx = idx.trim();
                if idx.bytes().all(|b| b.is_ascii_digit()) {
                    wanted.push_str(seg);
                } else {
                    let idx_parts: Vec<String> = idx.split('.').map(str::to_string).collect();
                    let Some(V::Int(n, _)) = lookup(scope, loop_meta, &idx_parts) else {
                        return None;
                    };
                    wanted.push_str(head);
                    wanted.push('[');
                    wanted.push_str(&(*n as i64).to_string());
                    wanted.push(']');
                }
            } else {
                wanted.push_str(seg);
            }
        }
        let find = |n: &str| fields.iter().find(|(have, _)| have.as_ref() == n).map(|(_, v)| v);
        return find(&wanted).or_else(|| find(FORM_EMPTY));
    }
    if let V::Struct(name, fields) = v
        && name.as_ref() == "Page"
        && path.len() > 1
    {
        let find = |n: &str| fields.iter().find(|(have, _)| have.as_ref() == n).map(|(_, v)| v);
        return find(&path[1]).or_else(|| find(FORM_EMPTY));
    }
    for seg in &path[1..] {
        v = match v {
            V::Struct(_, fields) => fields.iter().find(|(n, _)| n.as_ref() == seg).map(|(_, v)| v)?,
            _ => return None,
        };
    }
    Some(v)
}

/// The name under which a form's state holds the empty text, for every field it has
/// nothing for. No field has this name.
const FORM_EMPTY: &str = "";

/// Whether two plain values of a template are the same one. `None`: they are not plain values
/// of one type, which `kumi check` refuses in a `where`.
fn same_value(a: &V, b: &V) -> Option<bool> {
    fn plain(v: &V) -> Option<&V> {
        match v {
            V::Opt(None) => None,
            V::Opt(Some(x)) => Some(x.as_ref()),
            v => Some(v),
        }
    }
    let (Some(a), Some(b)) = (plain(a), plain(b)) else { return Some(false) };
    match (a, b) {
        (V::Int(x, _), V::Int(y, _)) => Some(x == y),
        (V::Float(x), V::Float(y)) => Some(x == y),
        (V::Str(x), V::Str(y)) => Some(x == y),
        (V::Bool(x), V::Bool(y)) => Some(x == y),
        _ => None,
    }
}

/// Whether a value of a template equals a value written in the view (`{% if a == "x" %}`).
/// An absent value equals nothing. `None`: they are not of one type, which `kumi check`
/// refuses (`tmpl::comparison`).
fn equals_written(v: &V, lit: &Operand) -> Option<bool> {
    let v = match v {
        V::Opt(None) => return Some(false),
        V::Opt(Some(x)) => x.as_ref(),
        v => v,
    };
    match (v, lit) {
        (V::Int(x, _), Operand::Int(n)) => Some(*x == *n as i128),
        (V::Float(x), Operand::Int(n)) => Some(*x == *n as f64),
        (V::Float(x), Operand::Float(f)) => Some(x == f),
        (V::Str(x), Operand::Text(t)) => Some(x == t),
        (V::Bool(x), Operand::Bool(b)) => Some(x == b),
        _ => None,
    }
}

/// Compare two template values under `op`. An absent value returns `true` for `!=` and `false`
/// for `==`, `<`, `<=`, `>`, `>=`.
fn compare_values(a: &V, op: crate::tmpl::CmpOp, b: &V) -> Option<bool> {
    use crate::tmpl::CmpOp;
    fn plain(v: &V) -> Option<&V> {
        match v {
            V::Opt(None) => None,
            V::Opt(Some(x)) => Some(x.as_ref()),
            v => Some(v),
        }
    }
    let (Some(a), Some(b)) = (plain(a), plain(b)) else {
        return Some(op == CmpOp::Ne);
    };
    match op {
        CmpOp::Eq => same_value(a, b),
        CmpOp::Ne => same_value(a, b).map(|eq| !eq),
        CmpOp::Lt => match (a, b) {
            (V::Int(x, _), V::Int(y, _)) => Some(x < y),
            (V::Float(x), V::Float(y)) => Some(x < y),
            _ => None,
        },
        CmpOp::Le => match (a, b) {
            (V::Int(x, _), V::Int(y, _)) => Some(x <= y),
            (V::Float(x), V::Float(y)) => Some(x <= y),
            _ => None,
        },
        CmpOp::Gt => match (a, b) {
            (V::Int(x, _), V::Int(y, _)) => Some(x > y),
            (V::Float(x), V::Float(y)) => Some(x > y),
            _ => None,
        },
        CmpOp::Ge => match (a, b) {
            (V::Int(x, _), V::Int(y, _)) => Some(x >= y),
            (V::Float(x), V::Float(y)) => Some(x >= y),
            _ => None,
        },
    }
}

/// Compare a template value with a literal written in the view (`{% if a > 0 %}`).
fn compare_written(v: &V, op: crate::tmpl::CmpOp, lit: &Operand) -> Option<bool> {
    use crate::tmpl::CmpOp;
    let v = match v {
        V::Opt(None) => return Some(op == CmpOp::Ne),
        V::Opt(Some(x)) => x.as_ref(),
        v => v,
    };
    match op {
        CmpOp::Eq => equals_written(v, lit),
        CmpOp::Ne => equals_written(v, lit).map(|eq| !eq),
        CmpOp::Lt | CmpOp::Le | CmpOp::Gt | CmpOp::Ge => {
            let ord = |a: f64, b: f64| match op {
                CmpOp::Lt => a < b,
                CmpOp::Le => a <= b,
                CmpOp::Gt => a > b,
                CmpOp::Ge => a >= b,
                _ => unreachable!(),
            };
            match (v, lit) {
                (V::Int(x, _), Operand::Int(n)) => Some(match op {
                    CmpOp::Lt => *x < *n as i128,
                    CmpOp::Le => *x <= *n as i128,
                    CmpOp::Gt => *x > *n as i128,
                    CmpOp::Ge => *x >= *n as i128,
                    _ => unreachable!(),
                }),
                (V::Float(x), Operand::Int(n)) => Some(ord(*x, *n as f64)),
                (V::Float(x), Operand::Float(f)) => Some(ord(*x, *f)),
                _ => None,
            }
        }
    }
}

fn render_nodes<'a, 's>(cx: &Shown<'a>, nodes: &'a [Node], scope: &mut Vec<(&'s str, &'s V)>, loop_meta: Option<&V>, s: &mut String) -> Result<(), String>
where
    'a: 's,
{
    use crate::tmpl::{IncludeArg, IncludeWith};
    // HTML that is made already (a layout's title and content), when a path names it.
    let html_of = |path: &[String]| cx.html.iter().find(|(n, _)| *n == path[0]).map(|(_, h)| *h);
    for n in nodes {
        match n {
            Node::Text(t) => s.push_str(t),
            // Every field of a node is named here, the ones of no use to rendering too: a field
            // added to a node changes what a template means, and must not go unnoticed by this copy.
            Node::Include { file, with, line: _ } => {
                let partial = match cx.partials.get(file) {
                    Some(Ok(nodes)) => nodes,
                    Some(Err(e)) => return Err(format!("template: in partials/{file}: {e}")),
                    None => return Err(format!("template: there is no partial `{file}`")),
                };
                enum Bound<'b> {
                    Ref(&'b str, &'b V),
                    Owned(&'b str, usize),
                }
                let mut owned_lits: Vec<V> = Vec::new();
                let mut specs: Vec<Bound<'_>> = Vec::new();
                let mut bind_arg = |key: &'a str, arg: &'a IncludeArg| -> Result<(), String> {
                    match arg {
                        IncludeArg::Path(path) => {
                            if html_of(path).is_some() {
                                return Err(format!("template: `{}` given to a partial, which the interpreter does not follow", path.join(".")));
                            }
                            let v = lookup(scope, loop_meta, path).ok_or_else(|| format!("template: no value `{}`", path.join(".")))?;
                            specs.push(Bound::Ref(key, v));
                        }
                        IncludeArg::Str(text) => {
                            let idx = owned_lits.len();
                            owned_lits.push(V::str(text));
                            specs.push(Bound::Owned(key, idx));
                        }
                        IncludeArg::Int(num) => {
                            let idx = owned_lits.len();
                            owned_lits.push(V::int(*num));
                            specs.push(Bound::Owned(key, idx));
                        }
                        IncludeArg::Bool(flag) => {
                            let idx = owned_lits.len();
                            owned_lits.push(V::Bool(*flag));
                            specs.push(Bound::Owned(key, idx));
                        }
                    }
                    Ok(())
                };
                match with {
                    IncludeWith::None => {}
                    IncludeWith::One(arg) => bind_arg(file.trim_end_matches(".html"), arg)?,
                    IncludeWith::Named(pairs) => {
                        for (k, arg) in pairs {
                            bind_arg(k.as_str(), arg)?;
                        }
                    }
                }
                let mut inner: Vec<(&str, &V)> = specs
                    .into_iter()
                    .map(|b| match b {
                        Bound::Ref(k, v) => (k, v),
                        Bound::Owned(k, idx) => (k, &owned_lits[idx]),
                    })
                    .collect();
                if cx.depth.get() >= MAX_PARTIALS {
                    return Err(format!("template: partials include each other more than {MAX_PARTIALS} deep (`{file}` again?)"));
                }
                cx.depth.set(cx.depth.get() + 1);
                let done = render_nodes(&Shown { partials: cx.partials, html: &[], depth: Cell::new(cx.depth.get()) }, partial, &mut inner, None, s);
                cx.depth.set(cx.depth.get() - 1);
                done?;
            }
            Node::Expr { path, filter, line: _, at: _ } => {
                if let Some(html) = html_of(path) {
                    if path.len() > 1 || filter.is_some() {
                        return Err(format!("template: `{}` is HTML already", path.join(".")));
                    }
                    s.push_str(html);
                    continue;
                }
                let v = lookup(scope, loop_meta, path).ok_or_else(|| format!("template: no value `{}`", path.join(".")))?;
                let v = match v {
                    V::Opt(None) => continue,
                    V::Opt(Some(x)) => x.as_ref(),
                    v => v,
                };
                match (filter.as_deref(), v) {
                    (None, V::Int(x, _)) => kumi_rt::fmt::int_into(s, *x as i64),
                    (None, V::Float(f)) => kumi_rt::fmt::float_into(s, *f),
                    (None, V::Str(x)) => kumi_rt::fmt::esc(s, x),
                    (None, V::Bool(b)) => s.push_str(if *b { "true" } else { "false" }),
                    (None | Some("date"), V::Date(d)) => kumi_rt::time::date_into(s, *d),
                    (Some("year"), V::Date(d)) => kumi_rt::fmt::int_into(s, d.year()),
                    (None | Some("datetime"), V::DateTime(t)) => kumi_rt::time::datetime_into(s, *t),
                    (Some("date"), V::DateTime(t)) => kumi_rt::time::datetime_date_into(s, *t),
                    (Some("year"), V::DateTime(t)) => kumi_rt::fmt::int_into(s, t.year()),
                    (Some("iso"), V::Int(ms, _)) => kumi_rt::time::iso_into(s, kumi_rt::time::DateTime::from_ms(*ms as i64)),
                    (Some("iso"), V::DateTime(t)) => kumi_rt::time::iso_into(s, *t),
                    (Some("money"), V::Int(x, _)) => kumi_rt::fmt::money_into(s, *x as i64),
                    (Some("number"), V::Int(x, _)) => kumi_rt::fmt::number_into(s, *x as i64),
                    (Some("number"), V::Float(f)) => kumi_rt::fmt::float_locale_into(s, *f),
                    (Some("date"), V::Int(x, _)) => s.push_str(&kumi_rt::fmt::date(*x as i64)),
                    (Some("datetime"), V::Int(x, _)) => s.push_str(&kumi_rt::fmt::datetime(*x as i64)),
                    (Some("year"), V::Int(x, _)) => kumi_rt::fmt::year_into(s, *x as i64),
                    (Some("url"), V::Str(x)) => s.push_str(&kumi_rt::fmt::url(x)),
                    (Some("json_ld"), V::Str(x)) => kumi_rt::fmt::json_ld(s, x),
                    (Some("json_str"), V::Str(x)) => kumi_rt::fmt::json_str_into(s, x),
                    (Some("json_str"), V::Date(d)) => kumi_rt::fmt::json_str_into(s, &d.to_string()),
                    (Some("json_str"), V::DateTime(t)) => kumi_rt::fmt::json_str_into(s, &t.to_string()),
                    (Some("markdown"), V::Str(x)) => kumi_rt::fmt::markdown_into(s, x),
                    (Some("file_url"), V::Int(x, _)) => kumi_rt::fmt::esc(s, &kumi_rt::files::url(*x as i64)),
                    _ => return Err(format!("template: cannot print `{}`", path.join("."))),
                }
            }
            Node::For { var, path, only, body, line: _ } => {
                let Some(V::Vec(rows)) = lookup(scope, None, path) else { return Err(format!("template: `{}` is not a list", path.join("."))) };
                let mut kept_rows: Vec<&'s V> = Vec::with_capacity(rows.len());
                for row in rows {
                    scope.push((var.as_str(), row));
                    let kept = match only {
                        None => Ok(true),
                        Some((a, b)) => match (lookup(scope, loop_meta, a), lookup(scope, loop_meta, b)) {
                            (Some(x), Some(y)) => {
                                same_value(x, y).ok_or_else(|| format!("template: `{}` and `{}` cannot be compared", a.join("."), b.join(".")))
                            }
                            _ => Err(format!("template: no value `{}` or `{}`", a.join("."), b.join("."))),
                        },
                    };
                    scope.pop();
                    if kept? {
                        kept_rows.push(row);
                    }
                }
                let total = kept_rows.len();
                for (idx, row) in kept_rows.into_iter().enumerate() {
                    let lm = V::object(
                        Rc::from("LoopMeta"),
                        vec![
                            (Rc::from("index"), V::Int(idx as i128, super::value::IntTy::I64)),
                            (Rc::from("first"), V::Bool(idx == 0)),
                            (Rc::from("last"), V::Bool(idx + 1 == total)),
                        ],
                    );
                    scope.push((var.as_str(), row));
                    let done = render_nodes(cx, body, scope, Some(&lm), s);
                    scope.pop();
                    done?;
                }
            }
            Node::If { path, cmp: Some((op, other)), then, els, .. } => {
                let shown = || format!("{} {} {}", path.join("."), op.symbol(), other.shown());
                let value = |p: &[String]| {
                    if html_of(p).is_some() {
                        return Err(format!("template: `{}` is HTML already", p.join(".")));
                    }
                    lookup(scope, loop_meta, p).ok_or_else(|| format!("template: no value `{}`", p.join(".")))
                };
                let a = value(path)?;
                let matched = match other {
                    Operand::Path(b) => compare_values(a, *op, value(b)?),
                    lit => compare_written(a, *op, lit),
                };
                let matched = matched.ok_or_else(|| format!("template: `{}` cannot be compared", shown()))?;
                render_nodes(cx, if matched { then } else { els }, scope, loop_meta, s)?;
            }
            Node::If { path, not, cmp: None, then, els, line: _ } => {
                if let Some(html) = html_of(path) {
                    if path.len() > 1 {
                        return Err(format!("template: `{}` is HTML already", path.join(".")));
                    }
                    render_nodes(cx, if html.is_empty() == *not { then } else { els }, scope, loop_meta, s)?;
                    continue;
                }
                let v = lookup(scope, loop_meta, path).ok_or_else(|| format!("template: no value `{}`", path.join(".")))?;
                let mut bound = false;
                let truth = match v {
                    V::Opt(Some(x)) => {
                        if !*not
                            && matches!(x.as_ref(), V::Struct(..))
                            && let Some(V::Opt(Some(sx))) = lookup(scope, None, path)
                        {
                            scope.push((path.last().map(String::as_str).unwrap_or(path[0].as_str()), sx.as_ref()));
                            bound = true;
                        }
                        true
                    }
                    V::Opt(None) => false,
                    V::Bool(b) => *b,
                    V::Int(x, _) => *x != 0,
                    V::Float(f) => *f != 0.0,
                    V::Str(x) => !x.is_empty(),
                    V::Vec(x) => !x.is_empty(),
                    _ => return Err(format!("template: `{}` cannot be tested", path.join("."))),
                };
                if truth != *not {
                    render_nodes(cx, then, scope, loop_meta, s)?;
                }
                if bound {
                    scope.pop();
                }
                if truth == *not {
                    render_nodes(cx, els, scope, loop_meta, s)?;
                }
            }
        }
    }
    Ok(())
}

/// One half of the layout; with a title, each `{{ title }}` mark becomes it.
fn push_shell(s: &mut String, half: &str, title: Option<&str>) {
    let Some(title) = title else { return s.push_str(half) };
    for (i, part) in half.split(TITLE_MARK).enumerate() {
        if i > 0 {
            s.push_str(title);
        }
        s.push_str(part);
    }
}

/// The page for a caller, with the state of the forms it holds: `render_with` of the generated
/// module, and `render` when there is neither a caller nor a posted form.
pub fn render(sc: &Script, o: &V, actor: Option<&Actor>, form: &FormState) -> Result<String, String> {
    kumi_rt::fmt::with_locale(sc.app.locale.clone(), || render_inner(sc, o, actor, form))
}

fn render_inner(sc: &Script, o: &V, actor: Option<&Actor>, form: &FormState) -> Result<String, String> {
    let Some(view) = &sc.view else { return Err("not a page".into()) };
    let V::Struct(_, fields) = o else { return Err("not an Output".into()) };
    let mut s = String::with_capacity(4096);
    let cx = Shown { partials: &view.partials, html: &[], depth: Cell::new(0) };
    let mut scope: Vec<(&str, &V)> = fields.iter().map(|(n, v)| (n.as_ref(), v)).collect();
    // A title and optional head.html are made from the output alone.
    let title = match &view.title {
        Some(nodes) => {
            let mut t = String::new();
            render_nodes(&cx, nodes, &mut scope.clone(), None, &mut t)?;
            Some(t)
        }
        None => None,
    };
    let head = match &view.head {
        Some(nodes) => {
            let mut h = String::new();
            render_nodes(&cx, nodes, &mut scope.clone(), None, &mut h)?;
            h
        }
        None => String::new(),
    };
    // A page that holds a form also sees what was typed into it and why a post failed
    // (`tmpl::form_scope`): each field a text, empty when no form was posted.
    // The names: the forms' fields, and every place inside a nested field the state has
    // something for (a place has a number in it that no list of fields can foresee).
    let texts = |of: &dyn Fn(&str) -> String| {
        let mut all: Vec<(Rc<str>, V)> = vec![(Rc::from(FORM_EMPTY), V::Str(String::new()))];
        for f in view.forms.iter().flatten().map(String::as_str).chain(form.names()) {
            if !all.iter().any(|(have, _)| have.as_ref() == f) {
                all.push((Rc::from(f), V::Str(of(f))));
            }
        }
        V::object(Rc::from("Form"), all)
    };
    let (typed, refused, sentence, general, action_id, shown_flag) = (
        texts(&|f| form.value(f).to_string()),
        texts(&|f| form.invalid(f).to_string()),
        V::Str(form.error().to_string()),
        V::Str(form.general_error().to_string()),
        V::Str(form.action().to_string()),
        V::Bool(form.shown()),
    );
    if view.forms.is_some() {
        scope.extend([
            ("form", &typed),
            ("invalid", &refused),
            ("form_error", &sentence),
            ("form_general_error", &general),
            ("form_action", &action_id),
            ("form_shown", &shown_flag),
        ]);
    }
    let inject_island = |html: &mut String| {
        if let Some(href) = &view.island_href {
            let mut json = String::new();
            value_json(sc.spec, o, &mut json);
            let props = crate::islands::escape_json_for_script(&json);
            let assets_tag = &view.island_assets_tag;
            let tag = format!(
                "<script type=\"application/json\" id=\"kumi-island-props\">{props}</script>{assets_tag}<script type=\"module\" src=\"{href}\"></script>"
            );
            if let Some(at) = html.rfind("</body>") {
                html.insert_str(at, &tag);
            } else {
                html.push_str(&tag);
            }
        }
    };
    let auto_head = |html: &mut String, explicit: bool| {
        let mut extra = String::new();
        if !head.is_empty() && !explicit {
            extra.push_str(&head);
        }
        if !form.anchor().is_empty() {
            extra.push_str("<meta name=\"kumi-anchor\" content=\"");
            kumi_rt::fmt::esc(&mut extra, form.anchor());
            extra.push_str("\">");
        }
        if !extra.is_empty() {
            if let Some(at) = html.to_ascii_lowercase().find("</head>") {
                html.insert_str(at, &extra);
            } else {
                html.insert_str(0, &extra);
            }
        }
    };
    let Some(layout) = &view.layout else {
        push_shell(&mut s, &view.pre, title.as_deref());
        render_nodes(&cx, &view.nodes, &mut scope, None, &mut s)?;
        push_shell(&mut s, &view.post, title.as_deref());
        auto_head(&mut s, false);
        inject_island(&mut s);
        return Ok(s);
    };
    // The layout is a template: the view is its `content`, the title its `title`, head its `head`,
    // and it may show who is signed in and the current path.
    s.push_str(&view.pre);
    render_nodes(&cx, &view.nodes, &mut scope, None, &mut s)?;
    s.push_str(&view.post);
    let content = s;
    let title = title.unwrap_or_else(|| view.fixed_title.clone());
    let shown = V::Opt(actor.map(|a| Box::new(actor_value(a))));
    let path_v = V::Str(crate::codegen::route_path_str(sc.spec));
    let query_v = V::object(Rc::from("Form"), vec![(Rc::from(FORM_EMPTY), V::Str(String::new()))]);
    let mut page_entries: Vec<(Rc<str>, V)> = vec![(Rc::from(FORM_EMPTY), V::none())];
    for (k, v) in fields {
        page_entries.push((k.clone(), v.clone()));
    }
    let page_v = V::object(Rc::from("Page"), page_entries);
    let html = [("title", title.as_str()), ("head", head.as_str()), ("content", content.as_str())];
    let mut s = String::with_capacity(content.len() + 2048);
    render_nodes(
        &Shown { partials: &view.partials, html: &html, depth: Cell::new(0) },
        layout,
        &mut vec![("actor", &shown), ("path", &path_v), ("query", &query_v), ("page", &page_v)],
        None,
        &mut s,
    )?;
    auto_head(&mut s, view.layout_has_head);
    inject_island(&mut s);
    Ok(s)
}

pub fn hash(s: &str) -> String {
    kumi_rt::sha::hex(&kumi_rt::sha::sha256(s.as_bytes()))[..16].to_string()
}

/// Every row of every table, as a checksum. The compiled trace program holds the same function (`trace.rs`).
pub fn dump(c: &mut dyn Conn, is_pg: bool) -> String {
    let mut s = String::new();
    let table_sql = if is_pg {
        "SELECT tablename FROM pg_tables WHERE schemaname = current_schema() ORDER BY tablename"
    } else {
        "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name"
    };
    let tables = c.query(table_sql, &[]).unwrap_or_default();
    for t in tables {
        if let Some(Val::Text(n)) = t.first() {
            let mut rows: Vec<String> = c.query(&format!("SELECT * FROM \"{n}\""), &[]).unwrap_or_default().into_iter().map(|r| format!("{r:?}")).collect();
            rows.sort();
            let _ = write!(s, "{n}{rows:?}");
        }
    }
    hash(&s)
}

/// A test's verdict in the interpreter. `Behaved` is not "passed": the compiler has not
/// judged the body. `NotRun` is neither: the interpreter could not run it.
#[derive(Debug, Clone, PartialEq)]
pub enum Verdict {
    Behaved,
    Failed(String),
    NotRun(String),
}

/// Run something of the runtime's test support that reports a failure by panicking (a seed
/// that does not load, a comparison that does not hold, a broken invariant), and return the
/// message instead. The messages are therefore the compiled tests' own.
pub(crate) fn guarded<T>(f: impl FnOnce() -> T) -> Result<T, String> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).map_err(|p| match p.downcast::<String>() {
        Ok(s) => *s,
        Err(p) => p.downcast::<&'static str>().map_or_else(|_| "the test support panicked".to_string(), |s| s.to_string()),
    })
}

fn lit_value(l: &Lit) -> V {
    match l {
        Lit::Int(n) => V::int(*n),
        Lit::Float(f) => V::Float(*f),
        Lit::Text(x) => V::Str(x.clone()),
        Lit::Bool(b) => V::Bool(*b),
        Lit::List(items) => V::list(items.iter().map(lit_value).collect()),
        Lit::Null => V::none(),
        Lit::Default(ty) => default_value(*ty),
        Lit::Date(ms, _) => V::Date(kumi_rt::time::Date::from_ms(*ms)),
        Lit::DateTime(ms, _) => V::DateTime(kumi_rt::time::DateTime::from_ms(*ms)),
    }
}

/// `Default::default()` of a field's type.
fn default_value(ty: Ty) -> V {
    match ty {
        Ty::Int => V::int(0),
        Ty::Float => V::Float(0.0),
        Ty::Text | Ty::Uuid | Ty::Json => V::Str(String::new()),
        Ty::Bool => V::Bool(false),
        // Neither has a default: generated code that asked for one would not compile.
        Ty::Date | Ty::DateTime | Ty::File | Ty::Nested => V::Unit,
    }
}

/// The script's `parse`, as `codegen::script_module` writes it: the input out of a request's
/// fields, read with the runtime's own readers in the spec's order. Types only; the first
/// field that is missing or of another type is the answer.
pub(crate) fn parse(s: &Spec, f: &kumi_rt::http::Fields) -> Result<V, V> {
    let mut fields = Vec::new();
    let mut errs: Vec<String> = Vec::new();
    for field in &s.input {
        let n = field.name.as_str();
        let wire = field.wire_name();
        // A nested value: the one reader both engines share, as the generated `parse` calls it.
        if field.ty == Ty::Nested {
            let shape = crate::spec::field_shape(&s.types, field);
            match kumi_rt::nested::read(f, wire, &shape) {
                Ok(Some(v)) if field.nullable => fields.push((Rc::from(n), V::some(nested_value(s, field, &v)))),
                Ok(Some(v)) => fields.push((Rc::from(n), nested_value(s, field, &v))),
                Ok(None) if field.list => match kumi_rt::nested::check(&kumi_rt::json::Json::Arr(Vec::new()), &shape, wire, false) {
                    Ok(_) => fields.push((Rc::from(n), V::list(Vec::new()))),
                    Err(why) => errs.push(why),
                },
                Ok(None) if field.nullable && f.is_null(wire) => fields.push((Rc::from(n), V::some(V::none()))),
                Ok(None) if field.optional => fields.push((Rc::from(n), V::none())),
                Ok(None) => errs.push(format!("{wire}: is required")),
                Err(why) => errs.push(why),
            }
            continue;
        }
        if field.list {
            let (read, list_kind) = match field.ty {
                Ty::Float => (f.floats(wire).map(|v| V::list(v.into_iter().map(V::Float).collect())), "numbers"),
                Ty::Bool => (f.bools(wire).map(|v| V::list(v.into_iter().map(V::Bool).collect())), "booleans"),
                Ty::Int => (f.ints(wire).map(|v| V::list(v.into_iter().map(V::int).collect())), "whole numbers"),
                Ty::Uuid => (f.uuids(wire).map(|v| V::list(v.into_iter().map(V::Str).collect())), "UUIDs"),
                _ => (f.texts(wire).map(|v| V::list(v.into_iter().map(V::Str).collect())), "texts"),
            };
            match read {
                Ok(v) if field.optional => fields.push((Rc::from(n), if f.has_list(wire) { V::some(v) } else { V::none() })),
                Ok(v) => fields.push((Rc::from(n), v)),
                Err(_) => errs.push(format!("{wire}: must be a list of {list_kind}")),
            }
        } else {
            let (read, kind) = match field.ty {
                Ty::Int => (f.int(wire).map(|v| v.map(V::int)), "a whole number"),
                Ty::Float => (f.float(wire).map(|v| v.map(V::Float)), "a number"),
                Ty::Text => (f.text(wire).map(|v| v.map(V::Str)), "text"),
                Ty::Bool => (f.bool(wire).map(|v| v.map(V::Bool)), "true or false"),
                Ty::Date => (f.date(wire).map(|v| v.map(V::Date)), "a date like 2026-12-31"),
                Ty::DateTime => (f.datetime(wire).map(|v| v.map(V::DateTime)), "a time like 2026-12-31T09:30:00Z"),
                Ty::Uuid => (f.uuid(wire).map(|v| v.map(V::Str)), "a UUID like 550e8400-e29b-41d4-a716-446655440000"),
                Ty::Json => (f.json_text(wire).map(|v| v.map(V::Str)), "valid JSON"),
                // A script that takes a file is not run by the interpreter (`known.rs`).
                Ty::File => (Ok(None), "a file"),
                Ty::Nested => unreachable!("read above"),
            };
            // An optional text that is trimmed: from a form, a value of only spaces is a
            // field left empty. From JSON it is a value, and the rules decide.
            let blank = field.optional && field.trim && field.ty == Ty::Text && !f.typed(&[wire]).is_empty();
            match read {
                Ok(Some(V::Str(v))) if blank && v.trim().is_empty() => fields.push((Rc::from(n), V::none())),
                Ok(Some(v)) if field.nullable => fields.push((Rc::from(n), V::some(V::some(v)))),
                Ok(Some(v)) if field.optional => fields.push((Rc::from(n), V::some(v))),
                Ok(Some(v)) => fields.push((Rc::from(n), v)),
                Ok(None) if field.nullable && f.is_null(wire) => fields.push((Rc::from(n), V::some(V::none()))),
                Ok(None) if field.optional => fields.push((Rc::from(n), V::none())),
                Ok(None) if field.ty == Ty::Bool => fields.push((Rc::from(n), V::Bool(false))),
                Ok(None) => errs.push(format!("{wire}: is required")),
                Err(_) => errs.push(format!("{wire}: must be {kind}")),
            }
        }
    }
    if !errs.is_empty() {
        return Err(invalid(errs.join("\n")));
    }
    Ok(V::object(Rc::from("Input"), fields))
}

fn input_value(args: &[Arg]) -> V {
    let fields = args
        .iter()
        .map(|a| {
            let v = match &a.value {
                // Left out: absent when optional, and otherwise the type's default.
                None if a.optional => V::none(),
                None => default_value(a.ty),
                Some(Lit::Null) => V::some(V::none()),
                Some(l) if a.nullable => V::some(V::some(lit_value(l))),
                Some(l) if a.optional => V::some(lit_value(l)),
                Some(l) => lit_value(l),
            };
            (Rc::from(a.name.as_str()), v)
        })
        .collect();
    V::object(Rc::from("Input"), fields)
}

/// Who an example's call is made by.
fn actor_of(caller: &Caller) -> Option<Actor> {
    match caller {
        Caller::Actor(id, role) => Some(Actor::new(*id, role)),
        Caller::ActorSub(sub, role) => Some(Actor::with_sub(sub, role)),
        Caller::Key(who, key) => actor_of(who).map(|a| a.with_key(key.as_deref())),
        Caller::System | Caller::Nobody => None,
    }
}

pub(crate) fn draw_caller(c: &CallerDraw, g: &mut Gen) -> Option<Actor> {
    match c {
        CallerDraw::System => None,
        CallerDraw::Coin => {
            if g.range(0, 1) == 0 {
                None
            } else {
                Some(Actor::new(g.range(1, 4), "user"))
            }
        }
        CallerDraw::User => Some(Actor::new(g.range(1, 4), "user")),
        CallerDraw::Key => Some(Actor::new(g.range(1, 4), "user").with_key(Some(&g.range(1, 4).to_string()))),
        CallerDraw::Role(role) => Some(Actor::new(g.range(1, 4), role)),
        CallerDraw::Roles(roles) => {
            let of: Vec<&str> = roles.iter().map(String::as_str).collect();
            let role = g.pick(&of);
            Some(Actor::new(g.range(1, 4), role))
        }
    }
}

fn draw_one(s: &Spec, d: &Draw, g: &mut Gen) -> V {
    match d {
        // As `FieldDraw::rust` writes it: the whole value from the generator, then the structs.
        Draw::Nested { ty, list, shape } => {
            let v = g.nested(shape);
            let as_field = Field {
                name: String::new(),
                ty: Ty::Nested,
                optional: false,
                nullable: false,
                min: None,
                max: None,
                min_f: None,
                max_f: None,
                one_of: Vec::new(),
                trim: false,
                list: *list,
                min_items: None,
                max_items: None,
                max_bytes: None,
                accept: Vec::new(),
                obj: Some(ty.clone()),
                secret: false,
                param: None,
            };
            nested_value(s, &as_field, &v)
        }
        Draw::Int { min, max } => V::int(g.int(min.unwrap_or(i64::MIN), max.unwrap_or(i64::MAX))),
        Draw::Float { min, max } => V::Float(g.float(min.unwrap_or(-1000.0), max.unwrap_or(1000.0))),
        Draw::Pick(of) => {
            let of: Vec<&str> = of.iter().map(String::as_str).collect();
            V::str(g.pick(&of))
        }
        Draw::Text { min, max } => V::Str(g.text(*min, *max)),
        Draw::Flag => V::Bool(g.flag()),
        Draw::Date => V::Date(kumi_rt::time::Date::from_ms(g.int(0, crate::plan::LAST_MS))),
        Draw::DateTime => V::DateTime(kumi_rt::time::DateTime::from_ms(g.int(0, crate::plan::LAST_MS))),
        Draw::Uuid => V::Str(g.uuid()),
        Draw::Json => V::Str(g.json()),
        // A script that takes a file is not run by the interpreter (`known.rs`).
        Draw::File { .. } => V::Unit,
    }
}

pub(crate) fn draw_field(s: &Spec, f: &FieldDraw, g: &mut Gen) -> V {
    // A list: how many items first, then each one, as `FieldDraw::rust` writes it.
    if let Some((over, lo, top)) = f.list_sizes() {
        if f.optional && !g.given() {
            return V::none();
        }
        let n = if g.range(0, 15) == 0 { over } else { g.range(lo, top) };
        let v = V::list((0..n).map(|_| draw_one(s, &f.draw, g)).collect());
        return if f.optional { V::some(v) } else { v };
    }
    // A nullable optional field asks `given` first, then 1-in-4 explicit null, matching `FieldDraw::rust_for`.
    if f.nullable {
        if !g.given() {
            return V::none();
        }
        if g.range(0, 3) == 0 {
            return V::some(V::none());
        }
        return V::some(V::some(draw_one(s, &f.draw, g)));
    }
    // An optional field asks `given` first, as the generated `if g.given() { Some(..) }` does.
    if f.optional && !g.given() {
        return V::none();
    }
    let v = draw_one(s, &f.draw, g);
    if f.optional { V::some(v) } else { v }
}

/// Write what a call did, in the words the compiled trace program uses.
fn record(sc: &Script, ended: &Ended, t: &mut TestDb, trace: &mut Option<&mut String>) {
    let Some(w) = trace.as_mut() else { return };
    match ended {
        Ended::Panicked(_) => w.push_str("panic\n"),
        Ended::Unsupported(why) => {
            let _ = writeln!(w, "unsupported {why}");
        }
        Ended::Returned(result, fx) => {
            let shown = match result {
                Ok(o) => format!("Ok({})", debug_string(o)),
                Err(e) => format!("Err({})", debug_string(e)),
            };
            let _ = writeln!(w, "result {shown}");
            let _ = writeln!(w, "mails {:?}", fx.mails);
            let _ = writeln!(w, "jobs {:?}", fx.jobs);
            let _ = writeln!(w, "session {:?}", fx.session);
            for r in &fx.http {
                let _ = writeln!(w, "request {} {:?}", r.later, r.shown());
            }
            if !fx.sessions_ended.is_empty() {
                let _ = writeln!(w, "sessions ended {:?}", fx.sessions_ended);
            }
            if let (Kind::Page, Ok(o)) = (sc.spec.kind, result)
                && sc.view.is_some()
            {
                // The compiled trace renders with `render`: nobody signed in, no form posted.
                let _ = writeln!(w, "html {}", render(sc, o, None, FormState::none()).map_or_else(|e| e, |h| hash(&h)));
            }
        }
    }
    let _ = writeln!(w, "db {}", dump(&mut *t.conn, sc.app.database == Database::Postgres));
}

/// Several texts as the runtime takes them.
fn strs(all: &[String]) -> Vec<&str> {
    all.iter().map(String::as_str).collect()
}

/// A date or a time as the runtime prints it.
fn time_text(v: &V) -> Option<String> {
    match v {
        V::Date(d) => Some(d.to_string()),
        V::DateTime(t) => Some(t.to_string()),
        _ => None,
    }
}

fn field<'v>(o: &'v V, name: &str) -> Option<&'v V> {
    let V::Struct(_, fields) = o else { return None };
    fields.iter().find(|(n, _)| n.as_ref() == name).map(|(_, v)| v)
}

/// A seeded SQLite `TestDb` kept across examples of the same script when seeds match and no
/// row was modified (`Conn::changes() == post_seed_changes`), avoiding re-executing fixtures.
pub struct ReusableDb {
    db: TestDb,
    seeds: Vec<(String, String)>,
    now: Option<i64>,
    seed_checked: bool,
    post_seed_changes: Option<u64>,
}

/// One example of the plan: what `codegen::tests_module` writes out for it, carried out.
pub fn run_example(sc: &Script, ex: &ExamplePlan, i: usize, mut trace: Option<&mut String>, reuse: &mut Option<ReusableDb>) -> Verdict {
    let (app, s) = (sc.app, sc.spec);
    let at = ex.at.as_str();
    if let Some(w) = trace.as_mut() {
        let _ = writeln!(w, "## {} example {}", s.id, i + 1);
    }
    let invariants: Vec<(&str, &str, i64)> = sc.plan.invariants.iter().map(|(n, q, is)| (n.as_str(), q.as_str(), *is)).collect();
    // What the app's live pages watch, for an example that says what its call pushes: the
    // test database tracks it with the database's own change tracking, as a server does.
    let watch_cols: Vec<(&str, Vec<&str>)> =
        sc.plan.watch.iter().flatten().map(|(table, cols)| (table.as_str(), cols.iter().map(String::as_str).collect())).collect();
    let watch: Vec<(&str, &[&str])> = watch_cols.iter().map(|(table, cols)| (*table, cols.as_slice())).collect();
    let can_reuse = app.database == Database::Sqlite && !ex.plain_db && ex.pushes.is_none();
    let reused = if can_reuse
        && let Some(r) = reuse.take()
        && r.seeds == ex.seeds
        && r.now == ex.now
        && r.post_seed_changes.is_some()
        && r.db.conn.changes() == r.post_seed_changes
    {
        Some(r)
    } else {
        // Drop any incompatible previous DB so it recycles into `TestDb`'s thread-local IDLE slot before opening.
        *reuse = None;
        None
    };
    let opened = match reused {
        Some(mut r) => {
            r.db.now_ms = ex.now.unwrap_or(kumi_rt::test::TEST_NOW_MS);
            r.db.body.clear();
            r.db.meta = kumi_rt::run::RequestMeta::default();
            r.db.cookies.clear();
            r.db.api_key = None;
            r.db.auth_refused = None;
            r.db.calls_from(0);
            if ex.seed_checked && !r.seed_checked {
                if let Err(msg) = guarded(|| r.db.check_seeded(&invariants, at)) {
                    return Verdict::Failed(msg);
                }
                r.seed_checked = true;
            }
            Ok((r.db, r.post_seed_changes, r.seed_checked))
        }
        None => guarded(|| {
            let mut t = TestDb::open(app.database.name(), &app.schema);
            if ex.plain_db {
                t.keep_plain();
            }
            if let Some(now) = ex.now {
                t.now_ms = now;
            }
            if ex.pushes.is_some() {
                t.watch(&watch);
            }
            for (what, sql) in &ex.seeds {
                t.seed_from(what, sql);
            }
            // The rows the example starts from hold every invariant themselves, or the example
            // fails here, before the call, in the runtime's own words.
            if ex.seed_checked {
                t.check_seeded(&invariants, at);
            }
            let changes = t.conn.changes();
            (t, changes, ex.seed_checked)
        }),
    };
    let (mut t, post_seed_changes, seed_checked) = match opened {
        Ok(x) => x,
        Err(msg) => return Verdict::Failed(msg),
    };
    if let Some(m) = &ex.meta {
        t.meta = m.clone();
    }
    if !ex.cookies.is_empty() {
        t.cookies = ex.cookies.clone();
    }
    t.api_key = ex.api_key.clone();
    if let Some(kind) = ex.auth_refused {
        t.auth_refused = Some(kind);
    }
    let actor = actor_of(&ex.caller);
    // Who the page is rendered for, where its layout shows the caller.
    let shown = actor.clone();
    // A failed example of an action with a `form` calls the form's page too. If the interpreter
    // cannot take that page on, it cannot run this example: said before anything is called.
    let again = match &ex.form {
        Some(form) => match form_page_script(sc, &form.page_id) {
            Ok(page) => Some((form, page)),
            Err(why) => return Verdict::NotRun(why),
        },
        None => None,
    };
    if ex.pushes.is_some() {
        // What loading the rows changed is not the call's.
        t.pushed();
    }
    if ex.step.is_some() {
        kumi_rt::run::set_test_job_step(None);
    }
    if ex.attempt.is_some() {
        kumi_rt::run::set_test_job_attempt(None);
    }
    if let Some(answers) = &ex.http_answers {
        let headers: Vec<Vec<(&str, &str)>> = answers.iter().map(|a| a.headers.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect()).collect();
        let given: Vec<kumi_rt::outbound::TestAnswer<'_>> =
            answers.iter().zip(&headers).map(|(a, h)| (a.status, a.body.as_str(), h.as_slice(), a.error.as_str())).collect();
        kumi_rt::outbound::test_answers_full(&given);
    }
    if ex.has_secrets {
        if ex.secrets.is_empty() {
            kumi_rt::run::clear_test_secrets();
        } else {
            let pairs: Vec<(&str, &str)> = ex.secrets.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
            kumi_rt::run::set_test_secrets(&pairs);
        }
    }
    if ex.has_env {
        if ex.env_vars.is_empty() {
            kumi_rt::run::clear_test_env();
        } else {
            let pairs: Vec<(&str, &str)> = ex.env_vars.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
            kumi_rt::run::set_test_env(&pairs);
        }
    }
    let webhook_ok = if let (Some(wspec), Some((signed, body, signed_at))) = (&s.webhook, &ex.signed) {
        t.body = body.as_bytes().to_vec();
        let hook = kumi_rt::webhook::Webhook {
            script: Box::leak(s.id.clone().into_boxed_str()),
            secret: Box::leak(wspec.secret.clone().into_boxed_str()),
            scheme: match wspec.scheme {
                crate::spec::WebhookScheme::Stripe => kumi_rt::webhook::Scheme::Stripe,
                crate::spec::WebhookScheme::Svix => kumi_rt::webhook::Scheme::Svix,
                crate::spec::WebhookScheme::Hmac => kumi_rt::webhook::Scheme::Hmac,
                crate::spec::WebhookScheme::Token => kumi_rt::webhook::Scheme::Token,
                crate::spec::WebhookScheme::None => kumi_rt::webhook::Scheme::None,
            },
            header: Box::leak(wspec.header.clone().into_boxed_str()),
            encoding: if wspec.base64 { kumi_rt::webhook::Encoding::Base64 } else { kumi_rt::webhook::Encoding::Hex },
            prefix: Box::leak(wspec.prefix.clone().into_boxed_str()),
            timestamp: wspec.timestamp.as_ref().map(|x| &*Box::leak(x.clone().into_boxed_str())),
            tolerance: wspec.tolerance,
        };
        let sign_ms = signed_at.map(|ts| ts.saturating_mul(1000)).unwrap_or(t.now_ms);
        let headers = kumi_rt::webhook::test_headers(&hook, body.as_bytes(), sign_ms, *signed);
        kumi_rt::webhook::check(&hook, kumi_rt::webhook::TEST_SECRET, &headers, body.as_bytes(), t.now_ms).is_ok()
    } else {
        true
    };
    if let Some(st) = &ex.step {
        kumi_rt::run::set_test_job_step(Some(st));
    }
    if let Some(att) = ex.attempt {
        kumi_rt::run::set_test_job_attempt(Some(att));
    }
    let ended = if !webhook_ok {
        Ended::Returned(Err(V::Enum(Rc::from("Error"), Rc::from("Unauthorized"), Vec::new())), Effects::default())
    } else {
        match &ex.through_parser {
            // The example leaves a required input out, or gives one as another type: the request's
            // fields are read as the script's parser reads them, and what that says is the outcome.
            Some(json) => match kumi_rt::http::Fields::from_json(json).map_err(invalid).and_then(|f| parse(s, &f)) {
                Ok(input) => call(sc, &mut t.env(), actor, input),
                Err(e) => Ended::Returned(Err(e), Effects::default()),
            },
            None => call(sc, &mut t.env(), actor, input_value(&ex.input)),
        }
    };
    if ex.attempt.is_some() {
        kumi_rt::run::set_test_job_attempt(None);
    }
    if ex.step.is_some() {
        kumi_rt::run::set_test_job_step(None);
    }
    if ex.has_secrets {
        kumi_rt::run::clear_test_secrets();
    }
    if ex.has_env {
        kumi_rt::run::clear_test_env();
    }
    record(sc, &ended, &mut t, &mut trace);
    let (result, fx) = match ended {
        Ended::Returned(r, fx) => (r, fx),
        Ended::Panicked(msg) => return Verdict::Failed(format!("{at}: the script panicked: {msg}")),
        Ended::Unsupported(why) => return Verdict::NotRun(why),
    };
    let who = ex.caller.who();
    // What the call pushed to live pages, first, as in the generated test: the topics are
    // the ones the database's change tracking collected, and the comparison is the runtime's.
    if let Some(pushes) = &ex.pushes {
        let checked = guarded(|| {
            let pushed = t.pushed();
            for push in pushes {
                match push {
                    PushWant::Nothing => ex_same(at, "what the call pushes to live pages", pushed.clone(), Vec::<String>::new()),
                    PushWant::Page { label, watched, want } => {
                        let watched: Vec<&str> = watched.iter().map(String::as_str).collect();
                        ex_pushes(at, label, &watched, &pushed, *want)
                    }
                }
            }
        });
        if let Err(msg) = checked {
            return Verdict::Failed(msg);
        }
    }
    // The comparisons are the runtime's (`ex_same`, `ex_fail`, `TestDb::check`), which report
    // by panicking. What comes back as `Ok(Some(..))` is a value the interpreter cannot compare.
    let checked = guarded(|| -> Option<String> {
        match (&ex.expect, &result) {
            (Expect::Err(err), Err(e)) => {
                let code = error_code(s, e);
                ex_same(at, "the error", code.as_str(), err.as_str());
                let det = match e {
                    V::Enum(_, _, payload) => match payload.first() {
                        Some(V::Str(d)) => Some(d.as_str()),
                        _ => None,
                    },
                    _ => None,
                };
                if let Some(needle) = &ex.err_detail {
                    let actual = det.unwrap_or("");
                    if !actual.contains(needle.as_str()) {
                        ex_fail(at, format!("the error detail does not contain {needle:?}: {actual:?}"));
                    }
                }
                if !ex.json_contains.is_empty() || !ex.json_lacks.is_empty() {
                    let is_raw_json = matches!(s.error_payloads.get(&code), Some(crate::spec::ErrorPayload::Json));
                    let msg = error_message(s, e);
                    let rendered_json = if is_raw_json {
                        kumi_rt::http::Resp::fail_json(400, &code, det.unwrap_or(""), false, None, None).text()
                    } else {
                        kumi_rt::http::Resp::fail_page(400, &code, &msg, det, false, None, None).text()
                    };
                    for needle in &ex.json_contains {
                        if !rendered_json.contains(needle.as_str()) {
                            ex_fail(at, format!("the JSON error does not contain {needle:?}: {rendered_json}"));
                        }
                    }
                    for needle in &ex.json_lacks {
                        if rendered_json.contains(needle.as_str()) {
                            ex_fail(at, format!("the JSON error contains {needle:?} (expected it to be absent): {rendered_json}"));
                        }
                    }
                }
            }
            (Expect::Err(err), Ok(o)) => {
                ex_fail(at, format!("the example expects error `{err}`, but the script succeeded with {} (called as {who})", debug_string(o)))
            }
            (Expect::Ok { .. }, Err(e)) => {
                ex_fail(at, format!("the example expects success, but the script returned error `{}`: {} (called as {who})", error_code(s, e), debug_string(e)))
            }
            (Expect::Ok { checks, absent, page, html_contains, html_lacks }, Ok(o)) => {
                if let (Some(rule), Some(file)) = (sc.answers, file_of(o)) {
                    check_file(at, rule, file, &ex.file);
                }
                let mut fails: Vec<String> = Vec::new();
                for c in checks {
                    let (OutCheck::Int { field: k, .. }
                    | OutCheck::Float { field: k, .. }
                    | OutCheck::JsonText { field: k, .. }
                    | OutCheck::Time { field: k, .. }
                    | OutCheck::ListLen { field: k, .. }
                    | OutCheck::ListInts { field: k, .. }
                    | OutCheck::ListTexts { field: k, .. }
                    | OutCheck::Text { field: k, .. }
                    | OutCheck::Bool { field: k, .. }
                    | OutCheck::RowCount { field: k, .. }
                    | OutCheck::Json { field: k, .. }
                    | OutCheck::Present { field: k, .. }) = c;
                    let Some(got) = field(o, k) else { return Some(format!("Output has no field `{k}`")) };
                    let what = format!("output `{k}`");
                    let odd = || Some(format!("output `{k}` holds {}, which the example's value cannot be compared with", got.kind()));
                    let push = |fails: &mut Vec<String>, err: Option<String>| {
                        if let Some(m) = err {
                            fails.push(m);
                        }
                    };
                    match (c, got) {
                        (OutCheck::Int { optional: false, want, .. }, V::Int(g, _)) => push(&mut fails, kumi_rt::test::ex_same_err(&what, *g as i64, *want)),
                        (OutCheck::Int { optional: true, want, .. }, V::Opt(g)) => match g.as_deref() {
                            Some(V::Int(g, _)) => push(&mut fails, kumi_rt::test::ex_same_err(&what, Some(*g as i64), Some(*want))),
                            None => push(&mut fails, kumi_rt::test::ex_same_err(&what, None, Some(*want))),
                            _ => return odd(),
                        },
                        (OutCheck::Float { optional: false, want, .. }, V::Float(g)) => {
                            if !kumi_rt::test::float_eq(*g, *want) {
                                fails.push(format!("{what}: expected {want:?}, got {g:?}"));
                            }
                        }
                        (OutCheck::Float { optional: true, want, .. }, V::Opt(g)) => match g.as_deref() {
                            Some(V::Float(g)) => {
                                if !kumi_rt::test::float_eq(*g, *want) {
                                    fails.push(format!("{what}: expected Some({want:?}), got Some({g:?})"));
                                }
                            }
                            None => fails.push(format!("{what}: expected Some({want:?}), got None")),
                            _ => return odd(),
                        },
                        (OutCheck::Text { optional: false, want, .. }, V::Str(g)) => {
                            push(&mut fails, kumi_rt::test::ex_same_err(&what, g.as_str(), want.as_str()))
                        }
                        (OutCheck::Text { optional: true, want, .. }, V::Opt(g)) => match g.as_deref() {
                            Some(V::Str(g)) => push(&mut fails, kumi_rt::test::ex_same_err(&what, Some(g.as_str()), Some(want.as_str()))),
                            None => push(&mut fails, kumi_rt::test::ex_same_err(&what, None, Some(want.as_str()))),
                            _ => return odd(),
                        },
                        (OutCheck::JsonText { optional: false, want, .. }, V::Str(g)) => {
                            if !kumi_rt::test::json_eq(g, want) {
                                fails.push(format!("{what}: expected {want}, got {g}"));
                            }
                        }
                        (OutCheck::JsonText { optional: true, want, .. }, V::Opt(g)) => match g.as_deref() {
                            Some(V::Str(g)) => {
                                if !kumi_rt::test::json_eq(g, want) {
                                    fails.push(format!("{what}: expected Some({want}), got Some({g})"));
                                }
                            }
                            None => fails.push(format!("{what}: expected Some({want}), got None")),
                            _ => return odd(),
                        },
                        (OutCheck::Bool { optional: false, want, .. }, V::Bool(g)) => push(&mut fails, kumi_rt::test::ex_same_err(&what, *g, *want)),
                        (OutCheck::Bool { optional: true, want, .. }, V::Opt(g)) => match g.as_deref() {
                            Some(V::Bool(g)) => push(&mut fails, kumi_rt::test::ex_same_err(&what, Some(*g), Some(*want))),
                            None => push(&mut fails, kumi_rt::test::ex_same_err(&what, None, Some(*want))),
                            _ => return odd(),
                        },
                        (OutCheck::Time { optional: false, want, .. }, V::Date(_) | V::DateTime(_)) => {
                            push(&mut fails, kumi_rt::test::ex_same_err(&what, time_text(got).unwrap_or_default().as_str(), want.as_str()));
                        }
                        (OutCheck::Time { optional: true, want, .. }, V::Opt(g)) => match g.as_deref() {
                            None => push(&mut fails, kumi_rt::test::ex_same_err(&what, None, Some(want.clone()))),
                            Some(g @ (V::Date(_) | V::DateTime(_))) => push(&mut fails, kumi_rt::test::ex_same_err(&what, time_text(g), Some(want.clone()))),
                            _ => return odd(),
                        },
                        (OutCheck::RowCount { want, .. }, V::Vec(g)) => {
                            push(&mut fails, kumi_rt::test::ex_same_err(&format!("number of rows in `{k}`"), g.len() as i64, *want))
                        }
                        (OutCheck::ListLen { want, .. }, V::Vec(g)) => {
                            push(&mut fails, kumi_rt::test::ex_same_err(&format!("number of items in `{k}`"), g.len() as i64, *want))
                        }
                        (OutCheck::ListInts { want, .. }, V::Vec(_)) if fits_list(got, Ty::Int) => {
                            push(&mut fails, kumi_rt::test::ex_same_err(&what, ints_of(got), want.clone()))
                        }
                        (OutCheck::ListTexts { want, .. }, V::Vec(_)) if fits_list(got, Ty::Text) => {
                            push(&mut fails, kumi_rt::test::ex_same_err(&what, texts_of(got), want.clone()))
                        }
                        (OutCheck::Present { want, .. }, V::Opt(g)) => {
                            push(&mut fails, kumi_rt::test::ex_same_err(&format!("whether `{k}` is present"), g.is_some(), *want))
                        }
                        (OutCheck::Json { want, .. }, got) => {
                            let mut json = String::new();
                            value_json(s, got, &mut json);
                            push(&mut fails, kumi_rt::test::ex_json_err(&what, &json, want));
                        }
                        _ => return odd(),
                    }
                }
                for k in absent {
                    match field(o, k) {
                        Some(V::Opt(g)) => {
                            if let Some(m) = kumi_rt::test::ex_same_err(&format!("whether `{k}` is present"), g.is_some(), false) {
                                fails.push(m);
                            }
                        }
                        _ => return Some(format!("output `{k}` is not an optional field the interpreter can look into")),
                    }
                }
                if !ex.json_contains.is_empty() || !ex.json_lacks.is_empty() {
                    let mut rendered_json = String::new();
                    value_json(s, o, &mut rendered_json);
                    for needle in &ex.json_contains {
                        if !rendered_json.contains(needle.as_str()) {
                            fails.push(format!("the JSON output does not contain {needle:?}: {rendered_json}"));
                        }
                    }
                    for needle in &ex.json_lacks {
                        if rendered_json.contains(needle.as_str()) {
                            fails.push(format!("the JSON output contains {needle:?} (expected it to be absent): {rendered_json}"));
                        }
                    }
                }
                if !fails.is_empty() {
                    ex_fail(at, fails.join("\n"));
                }
                if let Some(want_status) = ex.status {
                    let got_status = fx.status.unwrap_or(s.success_status);
                    if got_status != want_status {
                        ex_fail(at, format!("expected HTTP status {want_status}, got {got_status}"));
                    }
                }
                if let Some(how) = page {
                    // A layout that shows the caller is rendered for the example's caller; no
                    // form was posted.
                    let caller = if *how == Render::ForCaller { shown.as_ref() } else { None };
                    let html = match render(sc, o, caller, FormState::none()) {
                        Ok(h) => h,
                        Err(e) => return Some(e),
                    };
                    if let Some(why) = kumi_rt::test::html_misses("the page", &html, &strs(html_contains), &strs(html_lacks)) {
                        ex_fail(at, why);
                    }
                    if let Some(want_hit) = ex.cache_hit {
                        let bucket_secs = s.cache.as_ref().map_or(0, |c| c.bucket_secs);
                        let tz = s.cache.as_ref().and_then(|c| c.tz.as_deref());
                        let authed = s.cache.as_ref().is_some_and(|c| c.mode != crate::spec::CacheMode::Public);
                        let input2 = input_value(&ex.input);
                        if ex.has_env && !ex.env_vars.is_empty() {
                            let pairs: Vec<(&str, &str)> = ex.env_vars.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
                            kumi_rt::run::set_test_env(&pairs);
                        }
                        let second = call(sc, &mut t.env(), shown.clone(), input2);
                        if ex.has_env {
                            kumi_rt::run::clear_test_env();
                        }
                        let html2 = match second {
                            Ended::Returned(Ok(o2), _) => match render(sc, &o2, caller, FormState::none()) {
                                Ok(h) => h,
                                Err(e) => return Some(e),
                            },
                            Ended::Returned(Err(e), _) => {
                                ex_fail(at, format!("cache_hit second call failed with `{}`: {}", error_code(s, &e), debug_string(&e)));
                            }
                            Ended::Panicked(msg) => panic!("{msg}"),
                            Ended::Unsupported(why) => return Some(why),
                        };
                        match kumi_rt::cache::verify_roundtrip(
                            bucket_secs,
                            tz,
                            t.now_ms,
                            html.as_bytes(),
                            html2.as_bytes(),
                            "text/html; charset=utf-8",
                            shown.is_some(),
                            authed,
                        ) {
                            Ok(hit) => ex_same(at, "response cache hit (cache_hit)", hit, want_hit),
                            Err(why) => ex_fail(at, format!("cache_hit verification failed: {why}")),
                        }
                    }
                } else if let Some(want_hit) = ex.cache_hit
                    && (s.json_page || sc.answers.is_some())
                {
                    let bucket_secs = s.cache.as_ref().map_or(0, |c| c.bucket_secs);
                    let tz = s.cache.as_ref().and_then(|c| c.tz.as_deref());
                    let authed = s.cache.as_ref().is_some_and(|c| c.mode != crate::spec::CacheMode::Public);
                    let input2 = input_value(&ex.input);
                    if ex.has_env && !ex.env_vars.is_empty() {
                        let pairs: Vec<(&str, &str)> = ex.env_vars.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
                        kumi_rt::run::set_test_env(&pairs);
                    }
                    let second = call(sc, &mut t.env(), shown.clone(), input2);
                    if ex.has_env {
                        kumi_rt::run::clear_test_env();
                    }
                    // What of an answer is kept: a file's bytes, or the JSON.
                    let kept = |o: &V, second: bool| match file_of(o) {
                        Some(f) => match f.made() {
                            Some(b) => b.to_vec(),
                            None if second => ex_fail(at, "cache_hit second call returned FileAnswer::kept".to_string()),
                            None => ex_fail(at, "cache_hit requires an in-memory file answer, not FileAnswer::kept".to_string()),
                        },
                        None => {
                            let mut json = String::new();
                            value_json(s, o, &mut json);
                            json.into_bytes()
                        }
                    };
                    let (first, second) = match second {
                        Ended::Returned(Ok(o2), _) => (kept(o, false), kept(&o2, true)),
                        Ended::Returned(Err(e), _) => {
                            ex_fail(at, format!("cache_hit second call failed with `{}`: {}", error_code(s, &e), debug_string(&e)));
                        }
                        Ended::Panicked(msg) => panic!("{msg}"),
                        Ended::Unsupported(why) => return Some(why),
                    };
                    match kumi_rt::cache::verify_roundtrip(
                        bucket_secs,
                        tz,
                        t.now_ms,
                        &first,
                        &second,
                        match (sc.answers, file_of(o)) {
                            (Some(rule), Some(f)) => rule.types.iter().find(|t| f.content_type() == Some(**t)).copied().unwrap_or("application/octet-stream"),
                            _ => "application/json; charset=utf-8",
                        },
                        shown.is_some(),
                        authed,
                    ) {
                        Ok(hit) => ex_same(at, "response cache hit (cache_hit)", hit, want_hit),
                        Err(why) => ex_fail(at, format!("cache_hit verification failed: {why}")),
                    }
                }
            }
        }
        // A failed example of an action with a `form`: the form's page as a browser gets it
        // again, with what was typed and why it was refused.
        if let (Some((form, page)), Err(e)) = (&again, &result) {
            let state =
                FormState::failed(form.typed.clone(), error_detail(e), &error_message(s, e)).with_context(&s.id, s.form_anchor.as_deref().unwrap_or(""));
            let html = match call(page, &mut t.env(), shown.clone(), input_value(&form.input)) {
                Ended::Returned(Ok(o), _) => match render(page, &o, shown.as_ref(), &state) {
                    Ok(h) => h,
                    Err(e) => return Some(e),
                },
                Ended::Returned(Err(e), _) => ex_fail(
                    at,
                    format!("the form's page `{}` did not render again: it returned error `{}`: {}", form.page_id, error_code(page.spec, &e), debug_string(&e)),
                ),
                Ended::Panicked(msg) => panic!("{msg}"),
                Ended::Unsupported(why) => return Some(why),
            };
            if let Some(why) = kumi_rt::test::html_misses("the form's page, shown again,", &html, &strs(&form.html_contains), &strs(&form.html_lacks)) {
                ex_fail(at, why);
            }
        }
        if let Some(n) = ex.mails {
            ex_same(at, "number of mails queued", fx.mails.len() as i64, n);
        }
        for needle in &ex.mail_contains {
            let needle = needle.as_str();
            if !fx.mails.iter().any(|m| m.contains(needle)) {
                ex_fail(at, format!("no queued mail contains {needle:?}; queued: {:?}", fx.mails));
            }
        }
        for needle in &ex.mail_lacks {
            let needle = needle.as_str();
            if let Some(m) = fx.mails.iter().find(|m| m.contains(needle)) {
                ex_fail(at, format!("a queued mail contains {needle:?}, which the example's mail_lacks says none may; mail: {m:?}"));
            }
        }
        for mc in &ex.mail {
            let matched = fx.mails.iter().any(|m| {
                mc.to.as_deref().is_none_or(|to| m.to == to)
                    && mc.subject.as_deref().is_none_or(|subj| m.subject.contains(subj))
                    && mc.contains.iter().all(|n| m.contains(n))
                    && mc.lacks.iter().all(|n| !m.contains(n))
            });
            if !matched {
                let scoped: Vec<&Mail> = match mc.to.as_deref() {
                    Some(to) => fx.mails.iter().filter(|m| m.to == to).collect(),
                    None => fx.mails.iter().collect(),
                };
                let shown_mails = if scoped.is_empty() {
                    format!("all queued: {:?}", fx.mails)
                } else {
                    format!("queued to {:?}: {scoped:?}", mc.to.as_deref().unwrap_or(""))
                };
                ex_fail(
                    at,
                    format!(
                        "no queued mail matched mail check (to={:?}, subject={:?}, contains={:?}, lacks={:?}); {shown_mails}",
                        mc.to, mc.subject, mc.contains, mc.lacks
                    ),
                );
            }
        }
        if !ex.headers_contain.is_empty() {
            let is_unauth = matches!(&result, Err(V::Enum(_, variant, _)) if variant.as_ref() == "Unauthorized");
            let mut joined: String = ex
                .effective_headers
                .iter()
                .filter(|(k, _)| is_unauth || !k.eq_ignore_ascii_case("www-authenticate"))
                .map(|(k, v)| format!("{k}: {v}"))
                .collect::<Vec<_>>()
                .join("\n");
            for (k, v) in result.as_ref().ok().and_then(file_of).map(|f| f.headers()).unwrap_or_default() {
                if !joined.is_empty() {
                    joined.push('\n');
                }
                joined.push_str(&format!("{k}: {v}"));
            }
            if let Err(V::Enum(_, variant, payload)) = &result
                && variant.as_ref() == "Redirect"
                && let Some(V::Str(to)) = payload.first()
            {
                for (k, v) in kumi_rt::http::Resp::redirect_safe(303, to).headers {
                    if !joined.is_empty() {
                        joined.push('\n');
                    }
                    joined.push_str(&k);
                    joined.push_str(": ");
                    joined.push_str(&v);
                }
            }
            if let Err(e) = &result
                && let Some(secs) = fx.retry_after.or_else(|| error_retry_after(s, e))
            {
                if !joined.is_empty() {
                    joined.push('\n');
                }
                joined.push_str(&format!("retry-after: {secs}"));
            }
            for needle in &ex.headers_contain {
                if !joined.contains(needle.as_str()) {
                    ex_fail(at, format!("response headers do not contain {needle:?}; headers:\n{joined}"));
                }
            }
        }
        match ex.session {
            Some(SessionWant::SignedIn) => ex_same(at, "the session change", matches!(fx.session, Some(SessionChange::SignIn { .. })), true),
            Some(SessionWant::SignedOut) => ex_same(at, "the session change", matches!(fx.session, Some(SessionChange::SignOut)), true),
            Some(SessionWant::Unchanged) => ex_same(at, "the session change", fx.session.is_none(), true),
            None => {}
        }
        for (name, want_val) in &ex.cookies_set {
            let got = fx.cookies.iter().find_map(|c| match c {
                kumi_rt::run::CookieChange::Set { name: n, value, .. } if n == name => Some(value.as_str()),
                _ => None,
            });
            ex_same(at, &format!("cookie `{name}` set"), got, Some(want_val.as_str()));
        }
        for name in &ex.cookies_cleared {
            ex_same(
                at,
                &format!("cookie `{name}` cleared"),
                fx.cookies.iter().any(|c| matches!(c, kumi_rt::run::CookieChange::Clear { name: n } if n == name)),
                true,
            );
        }
        if let Some(n) = ex.jobs {
            ex_same(at, "number of jobs queued", fx.jobs.len() as i64, n);
        }
        if let Some(want_next) = &ex.next_step {
            ex_same(at, "next step", fx.next_step.as_ref().map(|(s, _)| s.as_str()), want_next.as_deref());
        }
        for jc in &ex.jobs_queued {
            let matched = fx.jobs.iter().any(|j| {
                jc.script.as_deref().is_none_or(|s| j.script == s)
                    && jc.key.as_deref().is_none_or(|k| j.key.as_deref() == Some(k))
                    && jc.input.as_deref().is_none_or(|exp| kumi_rt::json::matches_subset(&j.payload, exp))
                    && jc.contains.iter().all(|n| j.payload.contains(n.as_str()))
                    && jc.lacks.iter().all(|n| !j.payload.contains(n.as_str()))
            });
            if !matched {
                ex_fail(
                    at,
                    format!(
                        "no queued job matched jobs_queued check (script={:?}, key={:?}, input={:?}, contains={:?}, lacks={:?}); queued: {:?}",
                        jc.script, jc.key, jc.input, jc.contains, jc.lacks, fx.jobs
                    ),
                );
            }
        }
        if let Some(n) = ex.http_sent {
            ex_same(at, "number of requests to other servers, made or stored", fx.http.len() as i64, n);
        }
        for needle in &ex.http_contains {
            if !fx.http.iter().any(|r| r.shown().contains(needle.as_str())) {
                let requests: Vec<String> = fx.http.iter().map(|r| r.shown()).collect();
                ex_fail(at, format!("no request to another server contains {needle:?}; requests: {requests:?}"));
            }
        }
        for needle in &ex.http_lacks {
            if let Some(r) = fx.http.iter().map(|r| r.shown()).find(|r| r.contains(needle.as_str())) {
                ex_fail(at, format!("a request to another server contains {needle:?}, which the example's http_lacks says none may; the request: {r:?}"));
            }
        }
        // The compiled plan checks SQL arrays only. For a table-count example,
        // require independent confirmation before claiming agreement. A mismatch
        // is not a compiled failure: name the unsupported check and its SQL form.
        if let Some(counts) = s.written.get("example").and_then(|examples| examples.get(i)).and_then(|e| e.get("db")).and_then(super::known::row_counts) {
            for (table, count) in counts {
                let sql = format!("SELECT COUNT(*) FROM \"{table}\"");
                let got = guarded(|| t.int(&sql));
                if got.as_ref().ok() != Some(&count) {
                    let actual = got.map_or_else(|e| e, |n| n.to_string());
                    return Some(format!(
                        "{at}: expected {count} rows in `{table}`, got {actual}. Use db = [{{ sql = '{sql}', is = {count} }}] for a compiled check"
                    ));
                }
            }
        }
        for (sql, want) in &ex.db {
            let what = format!("db check `{sql}`");
            match want {
                DbWant::Int(n) => ex_same(at, &what, t.int(sql), *n),
                DbWant::Float(f) => {
                    let got = t.float(sql);
                    if !kumi_rt::test::float_eq(got, *f) {
                        ex_fail(at, format!("{what}: expected {f:?}, got {got:?}"));
                    }
                }
                DbWant::Text(x) => ex_same(at, &what, t.text(sql).as_str(), x.as_str()),
                DbWant::Flag(b) => ex_same(at, &what, t.int(sql) != 0, *b),
                DbWant::Opens(expected) => {
                    let raw = t.text(sql);
                    match kumi_rt::crypto::Crypto::for_call(0, true).try_open(&raw) {
                        Ok(plain) => ex_same(at, &what, plain.as_str(), expected.as_str()),
                        Err(why) => ex_fail(at, format!("{what}: expected sealed value opening to {expected:?}, but open failed ({why}; raw={raw:?})")),
                    }
                }
            }
        }
        for (sql, n) in &ex.db_rows {
            ex_same(at, &format!("the number of rows of db check `{sql}`"), t.int(&rows_of(sql)), *n);
        }
        t.check(&invariants, at);
        None
    });
    if can_reuse && checked.is_ok() && post_seed_changes.is_some() && t.conn.changes() == post_seed_changes {
        *reuse = Some(ReusableDb { db: t, seeds: ex.seeds.clone(), now: ex.now, seed_checked, post_seed_changes });
    }
    match checked {
        Ok(None) => Verdict::Behaved,
        Ok(Some(why)) => Verdict::NotRun(why),
        Err(msg) => Verdict::Failed(msg),
    }
}

/// The property test of the plan: the sequences `PropertyPlan::rust_head` writes out, with
/// the runtime's database, generator and failure report.
pub fn run_property(sc: &Script, mut trace: Option<&mut String>) -> Verdict {
    let (app, s) = (sc.app, sc.spec);
    let p = &sc.plan.property;
    if let Some(w) = trace.as_mut() {
        let _ = writeln!(w, "## {} property", s.id);
    }
    let (database, schema, app_seed, seed_file) = (app.database.name(), app.schema.as_str(), app.seed.as_deref().unwrap_or(""), sc.seed_file);
    let invariants: Vec<(&str, &str, i64)> = sc.plan.invariants.iter().map(|(n, q, is)| (n.as_str(), q.as_str(), *is)).collect();
    let mut t = match guarded(|| TestDb::open(database, schema)) {
        Ok(t) => t,
        Err(msg) => return Verdict::Failed(msg),
    };
    if p.plain_db {
        t.keep_plain();
    }
    let mut verdict = Verdict::Behaved;
    // With a trace the run goes on after a failure, so that both engines record every call.
    let tracing = trace.is_some();
    for seq in 0..SEQUENCES {
        if super::stopped() {
            return Verdict::NotRun(super::STOPPED.to_string());
        }
        if super::script_timed_out() {
            return Verdict::NotRun(super::TOO_LONG.to_string());
        }
        let started = guarded(|| {
            if p.fresh_rows {
                if seq > 0 {
                    t.restart(database, schema);
                }
                if !app_seed.is_empty() {
                    t.seed_from(seed_file, app_seed);
                }
            } else if seq == 0 && !app_seed.is_empty() {
                t.seed_from(seed_file, app_seed);
            }
            if seq == 0 {
                t.check(
                    &invariants,
                    &if seed_file.is_empty() {
                        "an empty database, before any call".to_string()
                    } else {
                        format!("{seed_file}, before any call (the seed's own rows)")
                    },
                );
            }
            t.calls_from(seq as u64 * 1000);
        });
        if let Err(msg) = started {
            return Verdict::Failed(msg);
        }
        let mut g = Gen::new(p.seed, seq, sc.seed_ids);
        // Defer formatting `debug_string(&input)` until a trace is requested or a call fails.
        let mut calls: Vec<(V, Option<Actor>)> = Vec::new();
        // The runtime's report of a failed sequence, with the calls made so far.
        let report = |calls: &[(V, Option<Actor>)]| {
            let mut tr = Trace::new(sc.file_name, seed_file, seq);
            for (inp, act) in calls {
                tr.call(format!("{} as {act:?}", debug_string(inp)));
            }
            tr
        };
        for n in 0..sequence_len(seq) {
            g.call(n);
            let actor = draw_caller(&p.caller, &mut g);
            let input = V::object(Rc::from("Input"), p.fields.iter().map(|f| (Rc::from(f.name.as_str()), draw_field(s, f, &mut g))).collect());
            if let Some(w) = trace.as_mut() {
                let _ = writeln!(w, "input {} as {actor:?}", debug_string(&input));
            }
            calls.push((input.clone(), actor.clone()));
            if p.http {
                // The answers change from call to call: the declared one, a 500, none at all.
                kumi_rt::outbound::test_mode((seq * 7 + n) as u64);
            }
            let ended = call(sc, &mut t.env(), actor, input);
            record(sc, &ended, &mut t, &mut trace);
            let failed = match &ended {
                Ended::Unsupported(why) => Some(Verdict::NotRun(why.clone())),
                Ended::Panicked(msg) => Some(Verdict::Failed(format!("{msg}\n{}", report(&calls).fail("the script panicked (the message is above)")))),
                Ended::Returned(Err(V::Enum(_, v, payload)), _) if v.as_ref() == "Db" => {
                    let e = DbError(match payload.first() {
                        Some(V::DbErr(e)) => e.clone(),
                        _ => String::new(),
                    });
                    // A call PostgreSQL stopped for colliding with another one is not the script's doing.
                    if p.retries && kumi_rt::postgres::retryable(&e) { None } else { Some(Verdict::Failed(report(&calls).db_error(&e))) }
                }
                Ended::Returned(Ok(o), _) if p.page => render(sc, o, None, FormState::none()).err().map(Verdict::NotRun),
                Ended::Returned(Ok(o), _) if sc.answers.is_some() => match (sc.answers, file_of(o)) {
                    // Whatever the input, the file is one the spec allows.
                    (Some(rule), Some(file)) => {
                        kumi_rt::files::check_answer(rule, file).err().map(|why| Verdict::Failed(report(&calls).fail(&format!("the script {why}"))))
                    }
                    _ => Some(Verdict::NotRun("an Output without a file".into())),
                },
                Ended::Returned(..) => None,
            };
            let failed = failed.or_else(|| match guarded(|| t.broken(&invariants)) {
                Ok(None) => None,
                Ok(Some(b)) => Some(Verdict::Failed(report(&calls).broken(&b))),
                Err(msg) => Some(Verdict::Failed(msg)),
            });
            if let Some(f) = failed {
                if verdict == Verdict::Behaved {
                    verdict = f;
                }
                if !tracing || matches!(verdict, Verdict::NotRun(_)) {
                    return verdict;
                }
            }
        }
    }
    verdict
}
