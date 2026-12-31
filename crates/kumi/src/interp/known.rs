//! What of `spec.toml` and `kumi.toml` the interpreter has been taught: every key, with the
//! kind of value it holds, and every type and keyword a key may name.
//!
//! This is the allow-list for the spec, as `eval.rs` is for the body. A script whose
//! `spec.toml` holds a key, a kind of value or a type that is not in the list below is not run
//! by the interpreter (its shard gets its compiled tests), and so is every script of an app
//! whose `kumi.toml` does. The spec format grows: an example gains a key for something new
//! to expect, an input a new type, a script a new capability. Whoever adds one to `spec.rs`
//! and to the generated code has changed what a test means, and the interpreter must not go on
//! as if nothing had been written there. So it does not read the structures `spec.rs` builds
//! for this (a new field would simply not be looked at): it reads the file's own keys.
//!
//! An entry is a path and what is there: `example.mails:integer`, `input.*.type=text`.
//! `*` stands for a name the app chooses (a field, a query, an error). A path that ends in `=`
//! and a word is a text whose value matters; the others say only the kind of value.
use crate::spec::{App, Spec};
use std::collections::BTreeSet;
use toml::{Table, Value};

/// Tables whose keys are the app's own names, written `*` in a path.
const NAMES: &[&str] = &[
    "input",
    "output",
    "errors",
    "query",
    "query.*.args",
    "query.*.cols",
    "example.input",
    "example.ok",
    "example.pushes.input",
    "example.secrets",
    "example.env",
    "example.cookies",
    "example.cookies_set",
    "examples.secrets",
    "examples.env",
    "fixtures",
    "headers",
    "words",
    "types",
    "types.*",
    "effects.http.json_secrets",
    "example.http.headers",
];

/// Tables below which every key is a name of the app's, however deep: the fields of a
/// nested value an example gives or expects.
const NAMES_BELOW: &[&str] = &["example.input.*", "example.ok.*", "example.jobs_queued.input"];

/// Texts whose value is a type or a keyword, and numbers that name a version: the value is
/// part of the entry.
const WORDS: &[&str] = &[
    "kind",
    "actor",
    "input.*",
    "input.*.type",
    "output.*",
    "query.*.args.*",
    "query.*.cols.*",
    "query.*.returns",
    "example.session",
    "database",
    "format",
    "types.*.*",
    "types.*.*.type",
];

/// Words that are followed by a name of the app's (`role:admin`, `rows:lines`): the name is left out.
const WITH_NAME: &[&str] = &["role:", "rows:", "row?:", "row:"];

/// The keys of `kumi.toml` that say nothing about how a script or its tests behave.
// (`api_keys`: who a request with a key is made by, which the server decides before a script runs;
// `kumi`: CLI version pin checked when loading kumi.toml.)
const APP_APART: &[&str] = &[
    "kumi",
    "mobile",
    "desktop",
    "api_keys",
    "jwt",
    "jwks_url",
    "jwks_url_env",
    "issuer",
    "issuer_env",
    "audience",
    "audience_env",
    "role",
    "role_claim",
    "resource_metadata",
    "query",
    "used",
    "header",
    "headers",
    "cors",
    "origins",
    "origins_env",
    "max_age",
    "ui",
    "tailwind",
    "css",
    "preflight",
    "lang",
    "nav",
    "default_layout",
    "security",
    "headers",
    "dev",
    "img_src",
    "media_src",
    "connect_src",
    "font_src",
    "frame_src",
    "style_src",
    "script_src",
    "worker_src",
    "vendors",
    "sessions",
    "jobs",
    "schedules_default",
    "max_age",
    "idle_timeout",
    "messages",
    "unauthorized",
    "forbidden",
    "not_found",
    "rate_limited",
    "cross_origin",
    "invalid",
    "internal",
    "script_stuck",
    "insufficient_storage",
    "envelope",
    "static",
    "root",
    "http",
    "user_agent",
    "locale",
    "time_zone",
    "decimal",
    "thousands",
    "currency_prefix",
    "currency_suffix",
    "date_format",
    "db",
    "migrations",
    "runtime_schema",
    "live_triggers",
    "server_version",
    "cloud",
    "ops",
    "dashboard",
    "replay",
    "errors",
    "call_log",
];

/// The keys `spec.rs` accepts that are left out of the list below on purpose: a script that
/// uses one is not run by the interpreter and is named, and its compiled tests give the answer.
/// `accept` (the rule of a `file` input): an uploaded multipart file, which the interpreter has
/// no value for; the input type `file` is not in the list either.
#[cfg(test)]
const NOT_TAUGHT: &[&str] = &["accept"];

/// Everything a `spec.toml` may hold that the interpreter knows what to do with (or knows to
/// be of no concern to a test: a route, a doc line, a schedule).
const SPEC: &[&str] = &[
    "kind=action",
    "kind=page",
    "kind=job",
    "format=html",
    "format=json",
    "cors:string",
    "cors:array",
    "cors:table",
    "cors.origins:string",
    "cors.origins:array",
    "cors.origins_env:string",
    "cors.headers:string",
    "cors.headers:array",
    "cors.max_age:integer",
    "route:string",
    "jwt_skip_query:boolean",
    "doc:string",
    "redirect:string",
    "redirect:table",
    "redirect.to:string",
    "redirect.back:string",
    "redirect.status:integer",
    "title:string",
    "layout:string",
    // The page that holds the action's form: a failed example renders it again, with what was
    // typed and why it was refused (`harness::run_example`).
    "form:string",
    "form_anchor:string",
    "schedule:string",
    "retry:integer",
    "retry:table",
    "retry.max:integer",
    "retry.backoff:string",
    "retry.max_backoff:string",
    "timeout:string",
    "concurrency:integer",
    "concurrency:table",
    "concurrency.key:string",
    "concurrency.limit:integer",
    "steps:array",
    "steps:string",
    // The server's rate limit and fixed HTTP response headers: nothing a test sees.
    "limit:string",
    "limit_unless_role:string",
    "limit_unless_role:array",
    "limit_bucket:string",
    "status:integer",
    "headers:table",
    "headers.*:string",
    "frame_ancestors:string",
    "frame_ancestors:array",
    "sandbox:boolean",
    "vendors:array",
    "vendors:string",
    "words:table",
    "words.*:string",
    "isolation:string",
    "security:table",
    "security.img_src:array",
    "security.img_src:string",
    "security.media_src:array",
    "security.media_src:string",
    "security.connect_src:array",
    "security.connect_src:string",
    "security.font_src:array",
    "security.font_src:string",
    "security.frame_src:array",
    "security.frame_src:string",
    "security.style_src:array",
    "security.style_src:string",
    "security.script_src:array",
    "security.script_src:string",
    "security.worker_src:array",
    "security.worker_src:string",
    "live:boolean",
    "omit_none:boolean",
    "watch:array",
    "watch:string",
    "webhook:table",
    "webhook.secret:string",
    "webhook.scheme:string",
    "webhook.header:string",
    "webhook.encoding:string",
    "webhook.prefix:string",
    "webhook.timestamp:string",
    "webhook.tolerance:integer",
    "webhook.optional:boolean",
    "cache:boolean",
    "cache:table",
    "cache.until:string",
    "cache.tz:string",
    "cache.shared:boolean",
    "cache.per:string",
    "cache.watch:boolean",
    // Who may call.
    "actor=public",
    "actor=user",
    "actor=key",
    "actor=role:",
    "actor:array",
    // Input: a type, or a table with the type and its rules.
    // Declared types: objects with fields written as input fields are, which input and
    // output fields may hold (`<type>` stands for the name of one).
    "types:table",
    "types.*:table",
    "types.*.*:table",
    "types.*.*=int",
    "types.*.*.type=int",
    "types.*.*=float",
    "types.*.*.type=float",
    "types.*.*=text",
    "types.*.*.type=text",
    "types.*.*=bool",
    "types.*.*.type=bool",
    "types.*.*=date",
    "types.*.*.type=date",
    "types.*.*=datetime",
    "types.*.*.type=datetime",
    "types.*.*=uuid",
    "types.*.*.type=uuid",
    "types.*.*=json",
    "types.*.*.type=json",
    "types.*.*=int?",
    "types.*.*.type=int?",
    "types.*.*=float?",
    "types.*.*.type=float?",
    "types.*.*=text?",
    "types.*.*.type=text?",
    "types.*.*=bool?",
    "types.*.*.type=bool?",
    "types.*.*=date?",
    "types.*.*.type=date?",
    "types.*.*=datetime?",
    "types.*.*.type=datetime?",
    "types.*.*=uuid?",
    "types.*.*.type=uuid?",
    "types.*.*=json?",
    "types.*.*.type=json?",
    "types.*.*=list:int",
    "types.*.*.type=list:int",
    "types.*.*=list:text",
    "types.*.*.type=list:text",
    "types.*.*=list:uuid",
    "types.*.*.type=list:uuid",
    "types.*.*=<type>",
    "types.*.*.type=<type>",
    "types.*.*=<type>?",
    "types.*.*.type=<type>?",
    "types.*.*=list:<type>",
    "types.*.*.type=list:<type>",
    "types.*.*.min:integer",
    "types.*.*.max:integer",
    "types.*.*.min:float",
    "types.*.*.max:float",
    "types.*.*.min_items:integer",
    "types.*.*.max_items:integer",
    "types.*.*.optional:boolean",
    "types.*.*.trim:boolean",
    "types.*.*.param:string",
    "types.*.*.one_of:array",
    "types.*.*.one_of:string",
    "input.*=<type>",
    "input.*.type=<type>",
    "output.*=<type>",
    "input.*=<type>?",
    "input.*.type=<type>?",
    "output.*=<type>?",
    "input.*=list:<type>",
    "input.*.type=list:<type>",
    "output.*=list:<type>",
    // Whether the script's calls may be recorded (`KUMI_RECORD`): nothing a test sees.
    "record:boolean",
    "input:table",
    "input.*=int",
    "input.*=float",
    "input.*=text",
    "input.*=bool",
    "input.*=int?",
    "input.*=float?",
    "input.*=text?",
    "input.*=bool?",
    "input.*=date",
    "input.*=datetime",
    "input.*=date?",
    "input.*=datetime?",
    "input.*=uuid",
    "input.*=uuid?",
    "input.*=json",
    "input.*=json?",
    "input.*:table",
    "input.*.type=int",
    "input.*.type=float",
    "input.*.type=text",
    "input.*.type=bool",
    "input.*.type=int?",
    "input.*.type=float?",
    "input.*.type=text?",
    "input.*.type=bool?",
    "input.*.type=date",
    "input.*.type=datetime",
    "input.*.type=date?",
    "input.*.type=datetime?",
    "input.*.type=uuid",
    "input.*.type=uuid?",
    "input.*.type=json",
    "input.*.type=json?",
    // Scalar lists, with how many items they may hold.
    "input.*=list:int?",
    "input.*=list:text?",
    "input.*=list:uuid?",
    "input.*=list:float",
    "input.*=list:float?",
    "input.*=list:bool",
    "input.*=list:bool?",
    "input.*.type=list:int?",
    "input.*.type=list:text?",
    "input.*.type=list:uuid?",
    "input.*.type=list:float",
    "input.*.type=list:float?",
    "input.*.type=list:bool",
    "input.*.type=list:bool?",
    "input.*=list:int",
    "input.*=list:text",
    "input.*=list:uuid",
    "input.*.type=list:int",
    "input.*.type=list:text",
    "input.*.type=list:uuid",
    "input.*.min_items:integer",
    "input.*.max_items:integer",
    "input.*.optional:boolean",
    "input.*.nullable:boolean",
    // A secret is never written down: left out of a recorded call and of a form shown again.
    "input.*.secret:boolean",
    "input.*.param:string",
    "input.*.min:integer",
    "input.*.max:integer",
    "input.*.min:float",
    "input.*.max:float",
    "input.*.one_of:array",
    "input.*.one_of:string",
    "input.*.trim:boolean",
    // Output: plain values and rows of a query.
    "output:table",
    "output.*=int",
    "output.*=float",
    "output.*=text",
    "output.*=bool",
    "output.*=int?",
    "output.*=float?",
    "output.*=text?",
    "output.*=bool?",
    "output.*=date",
    "output.*=datetime",
    "output.*=date?",
    "output.*=datetime?",
    "output.*=uuid",
    "output.*=uuid?",
    "output.*=json",
    "output.*=json?",
    "output.*=list:int",
    "output.*=list:text",
    "output.*=list:uuid",
    "output.*=rows:",
    "output.*=row:",
    "output.*=row?:",
    // The one output of a script that answers a file.
    "output.*:table",
    "output.*.types:array",
    "output.*.types:string",
    "output.*.max_bytes:integer",
    // Errors: a status, or a status and a sentence.
    "errors:table",
    "errors.*:integer",
    "errors.*:table",
    "errors.*.status:integer",
    "errors.*.message:string",
    "errors.*.detail:boolean",
    "errors.*.json:boolean",
    "errors.*.retry_after:integer",
    "errors.*.keep_jobs:boolean",
    // Effects.
    "effects:table",
    "effects.read:array",
    "effects.read:string",
    "effects.write:array",
    "effects.write:string",
    "effects.mail:boolean",
    "effects.files:boolean",
    "effects.session:boolean",
    "effects.password:boolean",
    "effects.crypto:boolean",
    "effects.request_meta:boolean",
    "effects.request_meta:table",
    "effects.request_meta.client_ip:boolean",
    "effects.cookies:array",
    "effects.cookies:string",
    "effects.secrets:array",
    "effects.secrets:string",
    "effects.env:array",
    "effects.env:string",
    "effects.flags:string",
    // The hosts a script may send requests to. In a test the runtime answers them, in both
    // engines: what a key of a host means is `kumi_rt::outbound`'s alone.
    "effects.http:array",
    "effects.http:string",
    "effects.http:table",
    "effects.http.host:string",
    "effects.http.host_env:string",
    "effects.http.secret:string",
    "effects.http.header:string",
    "effects.http.answer:table",
    "effects.http.answer.status:integer",
    "effects.http.answer.body:string",
    "effects.http.headers:array",
    "effects.http.headers:string",
    "effects.http.bearer:boolean",
    "effects.http.field:string",
    "effects.http.timeout_secs:integer",
    "effects.http.max_bytes:integer",
    "effects.http.optional:boolean",
    "effects.http.user_agent:string",
    "effects.http.follow_redirects:boolean",
    "effects.http.basic:boolean",
    "effects.http.url_secret:boolean",
    "effects.http.raw_authorization:boolean",
    "effects.http.upgrade_http:boolean",
    "effects.http.allow_http:boolean",
    "effects.http.allow_private:boolean",
    "effects.http.json_secrets:table",
    "effects.http.json_secrets.*:string",
    "effects.jobs:array",
    "effects.jobs:string",
    // Queries.
    "use_queries:array",
    "use_queries:string",
    "query:table",
    "query.*:table",
    "query.*.sql:string",
    "query.*.use:string",
    "query.*.row_type:string",
    "query.*.allow_scan:boolean",
    "query.*.plan:string",
    "query.*.args:table",
    "query.*.args.*=int",
    "query.*.args.*=float",
    "query.*.args.*=text",
    "query.*.args.*=bool",
    "query.*.args.*=int?",
    "query.*.args.*=float?",
    "query.*.args.*=text?",
    "query.*.args.*=bool?",
    "query.*.args.*=date",
    "query.*.args.*=datetime",
    "query.*.args.*=date?",
    "query.*.args.*=datetime?",
    "query.*.args.*=uuid",
    "query.*.args.*=uuid?",
    "query.*.args.*=json",
    "query.*.args.*=json?",
    "query.*.args.*=list:int",
    "query.*.args.*=list:text",
    "query.*.args.*=list:uuid",
    "query.*.cols:table",
    "query.*.cols.*=int",
    "query.*.cols.*=float",
    "query.*.cols.*=text",
    "query.*.cols.*=bool",
    "query.*.cols.*=int?",
    "query.*.cols.*=float?",
    "query.*.cols.*=text?",
    "query.*.cols.*=bool?",
    "query.*.cols.*=date",
    "query.*.cols.*=datetime",
    "query.*.cols.*=date?",
    "query.*.cols.*=datetime?",
    "query.*.cols.*=uuid",
    "query.*.cols.*=uuid?",
    "query.*.cols.*=json",
    "query.*.cols.*=json?",
    "query.*.returns=one",
    "query.*.returns=one?",
    "query.*.returns=many",
    "query.*.returns=exec",
    "query.*.returns=id",
    "query.*.returns=scalar:int",
    "query.*.returns=scalar:float",
    "query.*.returns=scalar:text",
    "query.*.returns=scalar:bool",
    "query.*.returns=scalar:int?",
    "query.*.returns=scalar:float?",
    "query.*.returns=scalar:text?",
    "query.*.returns=scalar:bool?",
    "query.*.returns=scalar:date",
    "query.*.returns=scalar:datetime",
    "query.*.returns=scalar:date?",
    "query.*.returns=scalar:datetime?",
    "query.*.returns=scalar:uuid",
    "query.*.returns=scalar:uuid?",
    "query.*.returns=scalar:json",
    "query.*.returns=scalar:json?",
    // Examples: the rows, the caller, the clock, the input, and everything checked afterwards.
    "examples:table",
    "examples.seed:string",
    "examples.fixtures:array",
    "examples.fixtures:string",
    "examples.anonymous:boolean",
    "examples.actor:table",
    "examples.actor.id:integer",
    "examples.actor.sub:string",
    "examples.actor.role:string",
    "examples.actor.key_id:string",
    "examples.actor.key_id:integer",
    "examples.now:integer",
    "examples.now:string",
    "examples.secrets:table",
    "examples.secrets.*:string",
    "examples.env:table",
    "examples.env.*:string",
    "example:array",
    "example:table",
    "example.name:string",
    "example.seed:string",
    "example.fixtures:array",
    "example.fixtures:string",
    "example.api_key:table",
    "example.api_key.id:integer",
    "example.api_key.scope:string",
    "example.actor:table",
    "example.actor.id:integer",
    "example.actor.sub:string",
    "example.actor.role:string",
    "example.actor.key_id:string",
    "example.actor.key_id:integer",
    "example.meta:table",
    "example.meta.user_agent:string",
    "example.meta.referer:string",
    "example.meta.origin:string",
    "example.meta.ip_hash:string",
    "example.meta.client_ip:string",
    "example.cookies:table",
    "example.cookies.*:string",
    "example.cookies_set:table",
    "example.cookies_set.*:string",
    "example.cookies_cleared:array",
    "example.cookies_cleared:string",
    "example.meta.dnt:boolean",
    "example.meta.sec_gpc:boolean",
    "example.meta.accept_language:string",
    "example.anonymous:boolean",
    "example.now:integer",
    "example.now:string",
    // A nested value in an example: inline tables and lists, to any depth a type allows.
    "example.input.*:table",
    "example.input.*.*:table",
    "example.input.*.*:array",
    "example.input.*.*:string",
    "example.input.*.*:integer",
    "example.input.*.*:float",
    "example.input.*.*:boolean",
    "example.input.*.*:datetime",
    "example.input.*.*.*:table",
    "example.input.*.*.*:array",
    "example.input.*.*.*:string",
    "example.input.*.*.*:integer",
    "example.input.*.*.*:float",
    "example.input.*.*.*:boolean",
    "example.input.*.*.*:datetime",
    "example.input.*.*.*.*:table",
    "example.input.*.*.*.*:array",
    "example.input.*.*.*.*:string",
    "example.input.*.*.*.*:integer",
    "example.input.*.*.*.*:float",
    "example.input.*.*.*.*:boolean",
    "example.input.*.*.*.*:datetime",
    "example.ok.*:table",
    "example.ok.*.*:table",
    "example.ok.*.*:array",
    "example.ok.*.*:string",
    "example.ok.*.*:integer",
    "example.ok.*.*:float",
    "example.ok.*.*:boolean",
    "example.ok.*.*:datetime",
    "example.ok.*.*.*:table",
    "example.ok.*.*.*:array",
    "example.ok.*.*.*:string",
    "example.ok.*.*.*:integer",
    "example.ok.*.*.*:float",
    "example.ok.*.*.*:boolean",
    "example.ok.*.*.*:datetime",
    "example.ok.*.*.*.*:table",
    "example.ok.*.*.*.*:array",
    "example.ok.*.*.*.*:string",
    "example.ok.*.*.*.*:integer",
    "example.ok.*.*.*.*:float",
    "example.ok.*.*.*.*:boolean",
    "example.ok.*.*.*.*:datetime",
    "example.input:table",
    "example.input.*:integer",
    "example.input.*:float",
    "example.input.*:string",
    "example.input.*:boolean",
    "example.input.*:array",
    "example.input.*:datetime",
    "example.nulls:array",
    "example.nulls:string",
    "example.ok:table",
    "example.ok.*:integer",
    "example.ok.*:float",
    "example.ok.*:string",
    "example.ok.*:boolean",
    "example.ok.*:array",
    "example.ok.*:datetime",
    "example.absent:array",
    "example.absent:string",
    "example.err:string",
    "example.err_detail:string",
    "example.mails:integer",
    "example.mail_contains:array",
    "example.mail_contains:string",
    "example.mail_lacks:array",
    "example.mail_lacks:string",
    "example.mail:array",
    "example.mail:table",
    "example.mail.to:string",
    "example.mail.subject:string",
    "example.mail.contains:array",
    "example.mail.contains:string",
    "example.mail.lacks:array",
    "example.mail.lacks:string",
    "example.cache_hit:boolean",
    "example.file_name:string",
    "example.file_type:string",
    "example.file_text_contains:array",
    "example.file_text_contains:string",
    "example.file_text_lacks:array",
    "example.file_text_lacks:string",
    "example.file_bytes:integer",
    "example.file_kept:integer",
    "example.jobs:integer",
    "example.jobs_queued:array",
    "example.jobs_queued:table",
    "example.jobs_queued.script:string",
    "example.jobs_queued.input:table",
    "example.jobs_queued.input.*:string",
    "example.jobs_queued.input.*:integer",
    "example.jobs_queued.input.*:float",
    "example.jobs_queued.input.*:boolean",
    "example.jobs_queued.input.*:array",
    "example.jobs_queued.input.*:table",
    "example.jobs_queued.input.*.*:string",
    "example.jobs_queued.input.*.*:integer",
    "example.jobs_queued.input.*.*:float",
    "example.jobs_queued.input.*.*:boolean",
    "example.jobs_queued.input.*.*:array",
    "example.jobs_queued.input.*.*:table",
    "example.jobs_queued.contains:array",
    "example.jobs_queued.contains:string",
    "example.jobs_queued.lacks:array",
    "example.jobs_queued.lacks:string",
    "example.jobs_queued.key:string",
    "example.http:array",
    "example.http:table",
    "example.http.status:integer",
    "example.http.body:string",
    "example.http.headers:table",
    "example.http.headers.*:string",
    "example.http.error:string",
    "example.http_sent:integer",
    "example.http_contains:array",
    "example.http_contains:string",
    "example.http_lacks:array",
    "example.http_lacks:string",
    "example.json_contains:array",
    "example.json_contains:string",
    "example.json_lacks:array",
    "example.json_lacks:string",
    "example.signed:boolean",
    "example.signed_at:integer",
    "example.payload:string",
    "example.session=signed_in",
    "example.session=signed_out",
    "example.session=unchanged",
    "example.html_contains:array",
    "example.html_contains:string",
    "example.html_lacks:array",
    "example.html_lacks:string",
    "example.headers_contain:array",
    "example.headers_contain:string",
    "example.auth_refused:boolean",
    "example.auth_refused:string",
    "example.status:integer",
    "example.step:string",
    "example.next_step:string",
    "example.next_step:boolean",
    "example.attempt:integer",
    "example.secrets:table",
    "example.secrets.*:string",
    "example.env:table",
    "example.env.*:string",
    "example.db:array",
    "example.db.*.count:integer",
    "example.db:table",
    "example.db.sql:string",
    "example.db.is:integer",
    "example.db.is:float",
    "example.db.is:string",
    "example.db.is:boolean",
    "example.db.rows:integer",
    "example.db.opens:string",
    // Which live pages the call pushes: checked with the test database's own change tracking.
    "example.pushes:array",
    "example.pushes:table",
    "example.pushes.page:string",
    "example.pushes.input:table",
    "example.pushes.input.*:integer",
    "example.pushes.input.*:string",
    "example.pushes.input.*:boolean",
    "example.pushes.actor:table",
    "example.pushes.actor.id:integer",
    "example.pushes.actor.sub:string",
    "example.pushes.not:boolean",
    // Invariants of the script.
    "invariant:array",
    "invariant:table",
    "invariant.name:string",
    "invariant.sql:string",
    "invariant.is:integer",
];

/// The same for `kumi.toml`.
const APP: &[&str] = &[
    "name:string",
    // The format the app's files are written in. A later format is a later meaning.
    "format=1",
    "database=sqlite",
    "database=postgres",
    "schema:string",
    "seed:string",
    "login:string",
    "fixtures:table",
    "fixtures.*:string",
    "invariant:array",
    "invariant:table",
    "invariant.name:string",
    "invariant.sql:string",
    "invariant.is:integer",
];

fn kind_of(v: &Value) -> &'static str {
    match v {
        Value::String(_) => "string",
        Value::Integer(_) => "integer",
        Value::Float(_) => "float",
        Value::Boolean(_) => "boolean",
        Value::Datetime(_) => "datetime",
        Value::Array(_) => "array",
        Value::Table(_) => "table",
    }
}

/// Every entry a value gives rise to, in the order it is written.
fn entries(path: &str, v: &Value, out: &mut Vec<String>) {
    match v {
        Value::String(s) if WORDS.contains(&path) => {
            let word = WITH_NAME.iter().find(|w| s.starts_with(**w)).copied().unwrap_or(s.as_str());
            // The name of a declared type is the app's: what is taught is that there is one.
            let word = match crate::spec::type_ref(word) {
                Some((_, true, _)) => "list:<type>",
                Some((_, false, true)) => "<type>?",
                Some((_, false, false)) => "<type>",
                None => word,
            };
            out.push(format!("{path}={word}"));
        }
        Value::Integer(n) if WORDS.contains(&path) => out.push(format!("{path}={n}")),
        Value::Array(items) => {
            out.push(format!("{path}:array"));
            for item in items {
                entries(path, item, out);
            }
        }
        Value::Table(t) => {
            out.push(format!("{path}:table"));
            table(path, t, out);
        }
        other => out.push(format!("{path}:{}", kind_of(other))),
    }
}

/// Only the exact table-count shorthand is understood here. The shared plan
/// already handles SQL arrays, but does not include table-form checks.
pub(super) fn row_counts(db: &Value) -> Option<Vec<(&str, i64)>> {
    db.as_table()?
        .iter()
        .map(|(name, check)| {
            let fields = check.as_table()?;
            let count = fields.get("count")?.as_integer()?;
            (crate::spec::is_ident(name) && fields.len() == 1 && count >= 0).then_some((name.as_str(), count))
        })
        .collect()
}

fn table(path: &str, t: &Table, out: &mut Vec<String>) {
    for (key, v) in t {
        let seg = if NAMES.contains(&path) || NAMES_BELOW.iter().any(|below| path.starts_with(below)) { "*" } else { key.as_str() };
        let at = if path.is_empty() { seg.to_string() } else { format!("{path}.{seg}") };
        if at == "example.db" && row_counts(v).is_some() {
            out.push("example.db:table".into());
            out.push("example.db.*.count:integer".into());
        } else {
            entries(&at, v, out);
        }
    }
}

/// Entries the interpreter is to treat as never taught, for kumi's own tests of what then
/// happens: `KUMI_INTERP_UNTAUGHT=example.mails:integer,input.*.type=bool`. It can only
/// take entries away, so it can only make the interpreter run less.
fn untaught() -> &'static BTreeSet<String> {
    static SET: std::sync::OnceLock<BTreeSet<String>> = std::sync::OnceLock::new();
    SET.get_or_init(|| {
        std::env::var("KUMI_INTERP_UNTAUGHT").map(|v| v.split(',').map(|e| e.trim().to_string()).filter(|e| !e.is_empty()).collect()).unwrap_or_default()
    })
}

/// The first thing written in `t` that is not in `taught`, as a sentence for "not run".
fn first_unknown(t: &Table, taught: &[&str], apart: &[&str], file: &str, forgotten: &BTreeSet<String>) -> Option<String> {
    let mut all = Vec::new();
    table("", t, &mut all);
    let stranger = all.iter().find(|e| {
        let top = e.split(['.', ':', '=']).next().unwrap_or("");
        !apart.contains(&top) && (!taught.contains(&e.as_str()) || forgotten.contains(*e))
    })?;
    let what = match stranger.split_once('=') {
        Some((path, word)) => format!("`{path}` is `{word}`"),
        None => {
            let (path, kind) = stranger.rsplit_once(':').unwrap_or((stranger, "value"));
            format!("`{path}` (a{} {kind})", if kind.starts_with(['a', 'i']) { "n" } else { "" })
        }
    };
    Some(format!("{file}: {what}, which kumi's interpreter has not been taught: it runs only what it knows the meaning of. The compiled tests know it"))
}

/// Why the interpreter does not take this script on, if its `spec.toml` holds something the
/// interpreter has not been taught.
pub fn stranger_in_spec(s: &Spec) -> Option<String> {
    first_unknown(&s.written, SPEC, &[], "spec.toml", untaught())
}

/// The same for the app's `kumi.toml`: then no script of the app is run.
pub fn stranger_in_app(app: &App) -> Option<String> {
    first_unknown(&app.written, APP, APP_APART, "kumi.toml", untaught())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unknown(spec: &str) -> Option<String> {
        first_unknown(&spec.parse::<Table>().unwrap(), SPEC, &[], "spec.toml", &BTreeSet::new())
    }

    const PLAIN: &str = r#"kind = "action"
route = "POST /notes"
actor = ["role:agent", "role:admin"]

[input]
id = "int"
note = { type = "text", max = 200, optional = true, trim = true }
state = { type = "text", one_of = ["open", "done"] }

[output]
id = "int"
lines = "rows:lines"
first = "row?:first"

[errors]
not_found = 404
taken = { status = 409, message = "Taken." }

[effects]
read = ["notes"]
write = ["notes"]
mail = true
jobs = ["notes/later"]

[query.lines]
sql = "SELECT id FROM notes"
args = { id = "int", note = "text?" }
returns = "many"
allow_scan = true

[query.count]
sql = "SELECT COUNT(*) FROM notes"
returns = "scalar:int"

[[example]]
name = "works"
fixtures = ["ada"]
seed = "INSERT INTO notes (id) VALUES (1)"
actor = { id = 7, role = "admin" }
now = 5
input = { id = 1, note = "x", state = "open" }
ok = { id = 1, lines = 2, first = true }
mails = 1
mail_contains = ["a@b.c"]
jobs = 1
session = "unchanged"
db = [{ sql = "SELECT 1", is = 1 }, { sql = "SELECT 'a'", is = "a" }, { sql = "SELECT 1", is = true }]

[[example]]
name = "fails"
anonymous = true
input = { id = 1, state = "done" }
err = "unauthorized"

[[invariant]]
name = "n"
sql = "SELECT 0"
is = 0
"#;

    #[test]
    fn a_spec_of_known_keys_and_types_has_no_stranger() {
        assert_eq!(unknown(PLAIN), None);
    }

    /// Each line is something the spec format does not have today and may have tomorrow. With
    /// any one of them written into a spec, the interpreter must say that it does not know it.
    #[test]
    fn a_key_a_kind_of_value_or_a_type_it_was_not_taught_is_named_not_passed_over() {
        let with = |from: &str, to: &str| {
            assert!(PLAIN.contains(from), "{from}");
            unknown(&PLAIN.replacen(from, to, 1)).unwrap_or_else(|| panic!("`{to}` was passed over"))
        };
        for (from, to, said) in [
            // A new key of an example: something more to expect of a call.
            ("mails = 1", "mails = 1\nlive = [\"notes\"]", "`example.live` (an array)"),
            ("mails = 1", "mails = 1\nhtml_lacks = 3", "`example.html_lacks` (an integer)"),
            ("mails = 1", "mails = 1\nhttp = [{ url = \"https://x\" }]", "`example.http.url` (a string)"),
            // A known key with another kind of value.
            ("now = 5", "now = 5.5", "`example.now` (a float)"),
            ("now = 5", "now = true", "`example.now` (a boolean)"),
            ("mails = 1", "mails = true", "`example.mails` (a boolean)"),
            // A new type, for an input, an output, a query's argument and its result.
            ("id = \"int\"\nnote", "id = \"decimal\"\nnote", "`input.*` is `decimal`"),
            ("type = \"text\", max = 200", "type = \"list:decimal\", max = 200", "`input.*.type` is `list:decimal`"),
            ("lines = \"rows:lines\"", "lines = \"map:text\"", "`output.*` is `map:text`"),
            ("args = { id = \"int\", note = \"text?\" }", "args = { id = \"decimal\" }", "`query.*.args.*` is `decimal`"),
            ("returns = \"scalar:int\"", "returns = \"scalar:decimal\"", "`query.*.returns` is `scalar:decimal`"),
            ("returns = \"many\"", "returns = \"stream\"", "`query.*.returns` is `stream`"),
            // A new rule for an input, a new effect, a new capability, a new kind of script or caller.
            ("max = 200", "max = 200, pattern = \"[a-z]+\"", "`input.*.pattern` (a string)"),
            ("mail = true", "mail = true\nhttp = [{ host = \"api.example.com\", mirror = true }]", "`effects.http.mirror` (a boolean)"),
            ("mail = true", "mail = true\nflags = [\"beta\"]", "`effects.flags` (an array)"),
            ("mail = true", "mail = true\npasswords = true", "`effects.passwords` (a boolean)"),
            ("kind = \"action\"", "kind = \"stream\"", "`kind` is `stream`"),
            ("actor = [\"role:agent\", \"role:admin\"]", "actor = \"owner\"", "`actor` is `owner`"),
            ("session = \"unchanged\"", "session = \"expired\"", "`example.session` is `expired`"),
            ("allow_scan = true", "allow_scan = true\ncache = 60", "`query.*.cache` (an integer)"),
            ("route = \"POST /notes\"", "route = \"POST /notes\"\n[limits]\nper_minute = 5\n[more]\nx = 1", "`limits` (a table)"),
        ] {
            let why = with(from, to);
            assert!(why.starts_with(&format!("spec.toml: {said}, which kumi's interpreter has not been taught")), "{to}: {why}");
        }
        // And in kumi.toml, where a table that has nothing to do with tests is passed over by name.
        let app = |text: &str| first_unknown(&text.parse::<Table>().unwrap(), APP, APP_APART, "kumi.toml", &BTreeSet::new());
        assert_eq!(
            app(
                "name = \"a\"\nseed = \"seed.sql\"\n[fixtures]\nada = \"INSERT\"\n[mobile]\nname = \"A\"\nanything = { at = \"all\" }\n[[invariant]]\nname = \"n\"\nsql = \"s\"\nis = 0\n"
            ),
            None
        );
        assert_eq!(app("name = \"a\"\n[http]\nuser_agent = \"MyBot/1.0\"\n"), None);
        assert!(app("name = \"a\"\n[proxy]\nallow = [\"api.example.com\"]\n").unwrap().starts_with("kumi.toml: `proxy` (a table), which"));
        assert!(app("name = \"a\"\ndatabase = \"mysql\"\n").unwrap().starts_with("kumi.toml: `database` is `mysql`"));
        // The format of the app's files: the one it was taught, and no later one.
        assert_eq!(app("name = \"a\"\nformat = 1\n"), None);
        assert!(app("name = \"a\"\nformat = 2\n").unwrap().starts_with("kumi.toml: `format` is `2`"));
        // The test hook takes an entry away.
        let forgotten: BTreeSet<String> = ["example.mails:integer".to_string()].into();
        let why = first_unknown(&PLAIN.parse::<Table>().unwrap(), SPEC, &[], "spec.toml", &forgotten).unwrap();
        assert!(why.starts_with("spec.toml: `example.mails` (an integer)"), "{why}");
    }

    /// The list above against the keys `spec.rs` accepts: a key added there without a line
    /// here is a key the interpreter refuses, and this test says which keys those are.
    #[test]
    fn every_key_spec_rs_accepts_today_is_one_the_interpreter_was_taught() {
        let src = include_str!("../spec.rs");
        // The key lists of `spec.rs` are the arrays handed to its `known(..)`.
        let mut lists = Vec::new();
        let mut rest = src;
        while let Some(at) = rest.find("known(") {
            rest = &rest[at + 6..];
            let Some(open) = rest.find("&[") else { break };
            let Some(close) = rest[open..].find(']') else { break };
            // Only a list that follows the call's first argument at once.
            if rest[..open].matches(',').count() == 1 && !rest[..open].contains(';') {
                // The function's own definition has a type there, not a list of keys.
                let keys: Vec<String> =
                    rest[open + 2..open + close].split(',').map(str::trim).filter_map(|k| k.strip_prefix('"')?.strip_suffix('"')).map(str::to_string).collect();
                if keys.is_empty() {
                    continue;
                }
                lists.push(keys);
            }
        }
        assert!(lists.len() >= 8, "the key lists of spec.rs were not found: {lists:?}");
        let taught: BTreeSet<&str> = SPEC.iter().chain(APP).map(|e| e.split([':', '=']).next().unwrap()).collect();
        let last: BTreeSet<&str> =
            taught.iter().map(|p| p.rsplit('.').next().unwrap()).chain(APP_APART.iter().copied()).chain(NOT_TAUGHT.iter().copied()).collect();
        for key in NOT_TAUGHT {
            assert!(!taught.iter().any(|p| p.rsplit('.').next() == Some(*key)), "`{key}` is both taught and left out on purpose");
        }
        for list in &lists {
            for key in list {
                assert!(
                    last.contains(key.as_str()),
                    "spec.rs accepts the key `{key}`, and interp/known.rs has no entry that ends in it: teach the interpreter what it means, or leave it out on purpose and say so here"
                );
            }
        }
    }
}
